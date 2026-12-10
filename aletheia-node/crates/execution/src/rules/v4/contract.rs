//! Arno contracts, protocol version 4 (ADR-079): version 1's deploy and call, plus calls from
//! one contract to another.
//!
//! ```text
//! deploy  as version 1, but packages of format 2 verify too
//! call    as version 1; the running contract may call others through the host
//! XCALL   depth ≤ 8 → contract exists → load code (charged) → routine by exact name →
//!         reentrancy → signature hash → arguments by the callee's types → nested
//!         checkpoint → coins → run → commit, or revert everything the callee did
//! ```
//!
//! A callee runs on the same overlay as its caller, under a checkpoint of its own: when it
//! fails, its storage, coins, balance changes and events are undone and only the failure
//! goes back to the caller. Its `Signer` is the calling contract.

use aletheia_core::monetary::{Attachment, ContractCall, ContractDeploy};
use aletheia_core::{
    AceDecode, AceEncode, AceReader, Address, AletheiaError, AssetId, ErrorCode, Hash32,
};
use aletheia_crypto::{Ed25519PublicKey, Ed25519Signature};
use aletheia_state::StateOverlay;
use aletheia_vm::package::{
    FLAG_CONSTRUCTOR, FLAG_ENTRY, FLAG_REENTRANT, FLAG_VIEW, LATEST_FORMAT,
};
use aletheia_vm::{
    CallFailure, CallRequest, CallReturn, ChainInfo, Host, Package, Trap, TypeDef, Value, cost,
    signature,
};

use crate::context::{BlockContext, Meter, OutOfEu};
use crate::model::{ContractMeta, Records};
use crate::receipt::{Event, MAX_RETURN_DATA, event_type};
use crate::rules::v1::Touched;
use crate::rules::v1::balances::{credit, debit};
use crate::rules::v1::contract::MAX_STORAGE_VALUE;
use crate::stateless::VerifiedTransaction;

type Step = Result<Result<(), OutOfEu>, AletheiaError>;

/// What a contract deploy or call leaves in its receipt's `return_data` (ADR-081).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallData {
    /// The routine's result in its canonical encoding, when the routine returns one.
    Returned(Vec<u8>),
    /// `ABORT` ended the transaction: the aborting contract's address (20 bytes) and the
    /// error's index in its package (`UInt16`), in canonical encoding.
    Aborted(Vec<u8>),
}

fn aborted(contract: &Address, error: u16) -> Vec<u8> {
    let mut out = contract.to_ace_bytes();
    out.extend(error.to_ace_bytes());
    out
}

fn fail(code: ErrorCode, detail: String) -> AletheiaError {
    AletheiaError::new(code, detail)
}

fn host_error(error: &AletheiaError) -> Trap {
    if error.is_fail_stop() {
        Trap::Internal("state read failed")
    } else {
        Trap::Host(error.code())
    }
}

/// The node side of one running contract: its storage, coins and events on the overlay, and
/// the contracts above it on the call stack.
struct OverlayHost<'a, 'o> {
    records: &'a Records,
    overlay: &'a mut StateOverlay<'o>,
    contract: Address,
    chain: ChainInfo,
    event_names: Vec<String>,
    events: Vec<Event>,
    touched: &'a mut Touched,
    /// Where the current attempt began, in `touched`.
    attempt_touched: usize,
    /// Every contract on the call stack, outermost first; the last is this one.
    stack: Vec<Address>,
    /// Why the last callee failed, for the receipt when the failure ends this contract.
    call_failure: Option<String>,
    /// The contract and error of the `ABORT` behind the last callee failure, if one was.
    call_abort: Option<(Address, u16)>,
}

impl OverlayHost<'_, '_> {
    fn new<'a, 'o>(
        records: &'a Records,
        overlay: &'a mut StateOverlay<'o>,
        touched: &'a mut Touched,
        package: &Package,
        contract: Address,
        chain: ChainInfo,
        stack: Vec<Address>,
    ) -> OverlayHost<'a, 'o> {
        OverlayHost {
            records,
            overlay,
            contract,
            chain: ChainInfo {
                contract: contract.to_bytes(),
                ..chain
            },
            event_names: package
                .events
                .iter()
                .map(|e| package.text(e.name).unwrap_or("?").to_owned())
                .collect(),
            events: Vec::new(),
            touched,
            attempt_touched: 0,
            stack,
            call_failure: None,
            call_abort: None,
        }
    }
}

/// The receipt text for a contract that ended with `trap`.
fn describe(package: &Package, trap: &Trap, call_failure: Option<&str>) -> String {
    match trap {
        Trap::Abort(error) => {
            let (name, message) = package
                .errors
                .get(usize::from(*error))
                .map_or(("?", "?"), |e| {
                    (
                        package.text(e.name).unwrap_or("?"),
                        package.text(e.message).unwrap_or("?"),
                    )
                });
            format!("{name}: {message}")
        }
        Trap::Host(ErrorCode::VmCallFailed) => match call_failure {
            Some(why) => why.to_owned(),
            None => "a called contract failed".to_owned(),
        },
        trap => format!("contract trapped: {trap:?}"),
    }
}

/// What a contract call costs and how it ended, before the callee runs.
struct Refused {
    trap: Trap,
    eu_used: u64,
}

impl Refused {
    fn code(code: ErrorCode, eu_used: u64) -> Refused {
        Refused {
            trap: Trap::Host(code),
            eu_used,
        }
    }
}

impl OverlayHost<'_, '_> {
    fn target_text(&self, target: &Address) -> String {
        target.to_text(self.records.network().network_kind())
    }

    /// Finds, loads and checks the callee. Each refusal carries the EU spent finding out.
    fn prepare(
        &mut self,
        request: &CallRequest,
    ) -> Result<(Address, Vec<u8>, Package, usize, u64), Refused> {
        if self.stack.len() >= usize::try_from(cost::MAX_CONTRACT_DEPTH).unwrap_or(usize::MAX) {
            return Err(Refused::code(ErrorCode::VmCallDepthExceeded, 0));
        }
        let target = Address::from_bytes(request.target);
        let budget = request.eu_limit;
        let lookup = cost::STORAGE_READ;
        if lookup > budget {
            return Err(Refused {
                trap: Trap::OutOfEu,
                eu_used: budget,
            });
        }
        let internal = |error: &AletheiaError| Refused {
            trap: host_error(error),
            eu_used: lookup,
        };
        let Some(meta) = self
            .records
            .contract_meta(&*self.overlay, &target)
            .map_err(|e| internal(&e))?
        else {
            return Err(Refused::code(ErrorCode::VmCallTargetUnknown, lookup));
        };
        let bytes = self
            .overlay
            .get(&self.records.contract_code_key(&meta.code_hash))
            .map_err(|e| internal(&e))?
            .ok_or(Refused {
                trap: Trap::Internal("the code of a deployed contract is missing"),
                eu_used: lookup,
            })?;
        let load = lookup.saturating_add(
            u64::try_from(bytes.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(cost::CODE_LOAD_BYTE),
        );
        if load > budget {
            return Err(Refused {
                trap: Trap::OutOfEu,
                eu_used: budget,
            });
        }
        let package = Package::from_bytes(&bytes).map_err(|_| Refused {
            trap: Trap::Internal("stored code does not decode"),
            eu_used: load,
        })?;
        let index = package
            .functions
            .iter()
            .position(|f| {
                f.flags & (FLAG_ENTRY | FLAG_VIEW) != 0
                    && package.text(f.name) == Some(request.routine.as_str())
            })
            .ok_or(Refused::code(ErrorCode::VmCallTargetUnknown, load))?;
        let f = package
            .functions
            .get(index)
            .ok_or(Refused::code(ErrorCode::VmCallTargetUnknown, load))?;
        if self.stack.contains(&target) && f.flags & FLAG_REENTRANT == 0 {
            return Err(Refused::code(ErrorCode::VmReentrancyRefused, load));
        }
        let matches = signature::of_function(&package, f)
            .is_ok_and(|hash| hash.into_bytes() == request.signature);
        if !matches {
            return Err(Refused::code(ErrorCode::VmCallSignatureMismatch, load));
        }
        Ok((target, bytes, package, index, load))
    }

    /// The callee's arguments, decoded by its own parameter types.
    fn arguments(
        &self,
        package: &Package,
        index: usize,
        request: &CallRequest,
    ) -> Result<Vec<Value>, ErrorCode> {
        let mismatch = ErrorCode::VmCallSignatureMismatch;
        let f = package.functions.get(index).ok_or(mismatch)?;
        let params = f.registers.get(..usize::from(f.params)).ok_or(mismatch)?;
        let mut values = Vec::with_capacity(params.len());
        let mut input = AceReader::new(&request.args);
        let mut coins = request.coins;
        for (position, ty) in params.iter().enumerate() {
            let value = match package.types.get(usize::from(*ty)).ok_or(mismatch)? {
                TypeDef::Signer if position == 0 => Value::Signer(self.contract.to_bytes()),
                TypeDef::Coins { asset } => match coins.take() {
                    Some((sent, amount)) if sent == *asset => Value::Coins {
                        asset: *asset,
                        amount,
                    },
                    _ => return Err(mismatch),
                },
                _ => aletheia_vm::value::decode(package, *ty, &mut input).map_err(|_| mismatch)?,
            };
            values.push(value);
        }
        input.finish().map_err(|_| mismatch)?;
        if coins.is_some() {
            return Err(mismatch);
        }
        Ok(values)
    }
}

impl Host for OverlayHost<'_, '_> {
    fn chain(&self) -> ChainInfo {
        self.chain
    }

    fn storage_contains(&mut self, slot: u16, key: &[u8]) -> Result<bool, Trap> {
        let state_key = self.records.contract_storage_key(&self.contract, slot, key);
        self.overlay
            .get(&state_key)
            .map(|v| v.is_some())
            .map_err(|e| host_error(&e))
    }

    fn storage_read(&mut self, slot: u16, key: &[u8]) -> Result<Option<Vec<u8>>, Trap> {
        let state_key = self.records.contract_storage_key(&self.contract, slot, key);
        self.overlay.get(&state_key).map_err(|e| host_error(&e))
    }

    fn storage_write(&mut self, slot: u16, key: &[u8], value: Option<&[u8]>) -> Result<(), Trap> {
        let state_key = self.records.contract_storage_key(&self.contract, slot, key);
        match value {
            Some(bytes) if bytes.len() > MAX_STORAGE_VALUE => {
                return Err(Trap::StorageValueTooLarge);
            }
            Some(bytes) => self.overlay.put(state_key, bytes.to_vec()),
            None => self.overlay.delete(state_key),
        }
        Ok(())
    }

    fn transfer(&mut self, asset: u32, amount: u128, to: &[u8; 20]) -> Result<(), Trap> {
        let recipient =
            Address::from_ace_bytes(to).map_err(|_| Trap::Host(ErrorCode::AddrMalformed))?;
        let asset = AssetId::new(asset);
        debit(self.records, self.overlay, &self.contract, asset, amount)
            .map_err(|e| host_error(&e))?;
        credit(self.records, self.overlay, &recipient, asset, amount)
            .map_err(|e| host_error(&e))?;
        self.touched.push((self.contract, asset));
        self.touched.push((recipient, asset));
        Ok(())
    }

    fn emit(&mut self, event: u16, topics: Vec<[u8; 32]>, data: Vec<u8>) -> Result<(), Trap> {
        let name = self
            .event_names
            .get(usize::from(event))
            .cloned()
            .ok_or(Trap::Internal("event out of range"))?;
        self.events.push(Event {
            emitter: self.contract,
            event_type: event_type(&format!("arno.{name}")),
            // Derived by the VM from the event's declared topic fields (ADR-083).
            topics: topics.into_iter().map(Hash32::from_bytes).collect(),
            data,
        });
        Ok(())
    }

    fn verify_ed25519(&self, key: &[u8; 32], digest: &[u8; 32], signature: &[u8; 64]) -> bool {
        Ed25519PublicKey::from_bytes(key)
            .and_then(|k| {
                k.verify(
                    &Hash32::from_bytes(*digest),
                    &Ed25519Signature::from_bytes(*signature),
                )
            })
            .is_ok()
    }

    fn call_contract(&mut self, request: CallRequest) -> Result<CallReturn, CallFailure> {
        let tx_memory = request.tx_memory;
        let routine = request.routine.clone();
        let refuse = |this: &mut Self,
                      target: &Address,
                      refused: Refused|
         -> Result<CallReturn, CallFailure> {
            this.call_failure = Some(format!(
                "call to {} routine '{routine}' refused: {:?}",
                this.target_text(target),
                refused.trap
            ));
            this.call_abort = None;
            Err(CallFailure {
                trap: refused.trap,
                eu_used: refused.eu_used,
                tx_memory,
            })
        };
        let target = Address::from_bytes(request.target);
        let (target, bytes, package, index, load) = match self.prepare(&request) {
            Ok(prepared) => prepared,
            Err(refused) => return refuse(self, &target, refused),
        };
        let values = match self.arguments(&package, index, &request) {
            Ok(values) => values,
            Err(code) => return refuse(self, &target, Refused::code(code, load)),
        };
        let Ok(function) = u8::try_from(index) else {
            return refuse(
                self,
                &target,
                Refused::code(ErrorCode::VmCallTargetUnknown, load),
            );
        };

        // Everything from here on is the callee's and is undone if it fails.
        self.overlay.checkpoint();
        let touched_before = self.touched.len();
        if let Some((asset, amount)) = request.coins {
            let asset = AssetId::new(asset);
            let moved = debit(self.records, self.overlay, &self.contract, asset, amount)
                .and_then(|()| credit(self.records, self.overlay, &target, asset, amount));
            if let Err(error) = moved {
                let _ = self.overlay.revert_to_checkpoint();
                return refuse(
                    self,
                    &target,
                    Refused {
                        trap: host_error(&error),
                        eu_used: load,
                    },
                );
            }
            self.touched.push((self.contract, asset));
            self.touched.push((target, asset));
        }
        let mut stack = self.stack.clone();
        stack.push(target);
        let caller = self.contract;
        let mut callee = OverlayHost::new(
            self.records,
            self.overlay,
            self.touched,
            &package,
            target,
            self.chain,
            stack,
        );
        let result = crate::runner::current().run(
            &package,
            &bytes,
            function,
            values,
            &mut callee,
            request.eu_limit.saturating_sub(load),
            tx_memory,
        );
        let produced = core::mem::take(&mut callee.events);
        let nested = callee.call_failure.take();
        let nested_abort = callee.call_abort.take();
        drop(callee);
        let returned = result.and_then(|outcome| {
            let f = package.functions.get(index);
            let encoded = match (f.and_then(|f| f.returns), outcome.returned) {
                (Some(ty), Some(value)) => aletheia_vm::value::to_bytes(&package, ty, &value)
                    .map(Some)
                    .map_err(|trap| (trap, outcome.eu_used)),
                (None, None) => Ok(None),
                _ => Err((
                    Trap::Internal("a routine's result does not match its declaration"),
                    outcome.eu_used,
                )),
            };
            encoded
                .map(|r| (r, outcome.eu_used, outcome.tx_memory))
                .map_err(|(trap, eu_used)| aletheia_vm::Failure {
                    trap,
                    eu_used,
                    tx_memory: outcome.tx_memory,
                })
        });
        match returned {
            Ok((returned, eu_used, tx_memory)) => {
                self.overlay.commit_checkpoint();
                self.events.extend(produced);
                Ok(CallReturn {
                    returned,
                    eu_used: load.saturating_add(eu_used),
                    tx_memory,
                })
            }
            Err(failure) => {
                let _ = self.overlay.revert_to_checkpoint();
                self.touched.truncate(touched_before);
                self.call_failure = Some(format!(
                    "call from {} to {} routine '{routine}' failed: {}",
                    self.target_text(&caller),
                    self.target_text(&target),
                    describe(&package, &failure.trap, nested.as_deref())
                ));
                self.call_abort = match failure.trap {
                    Trap::Abort(error) => Some((target, error)),
                    Trap::Host(ErrorCode::VmCallFailed) => nested_abort,
                    _ => None,
                };
                Err(CallFailure {
                    trap: failure.trap,
                    eu_used: load.saturating_add(failure.eu_used),
                    tx_memory: failure.tx_memory,
                })
            }
        }
    }

    fn code_hash_of(&mut self, address: &[u8; 20]) -> Result<Option<[u8; 32]>, Trap> {
        let target = Address::from_bytes(*address);
        self.records
            .contract_meta(&*self.overlay, &target)
            .map(|meta| meta.map(|m| m.code_hash.into_bytes()))
            .map_err(|e| host_error(&e))
    }

    fn begin_attempt(&mut self) {
        self.overlay.checkpoint();
        self.events.clear();
        self.call_failure = None;
        self.call_abort = None;
        self.attempt_touched = self.touched.len();
    }

    fn commit_attempt(&mut self) {
        self.overlay.commit_checkpoint();
    }

    fn abandon_attempt(&mut self) {
        // A failed executor's partial writes, events, transfers and callees are all undone.
        let _ = self.overlay.revert_to_checkpoint();
        self.events.clear();
        self.call_failure = None;
        self.call_abort = None;
        self.touched.truncate(self.attempt_touched);
    }
}

/// Calls routine `index` of `package`, deployed at `contract`, from a transaction.
#[allow(
    clippy::too_many_arguments,
    reason = "the full context of one contract invocation"
)]
fn invoke(
    records: &Records,
    overlay: &mut StateOverlay<'_>,
    verified: &VerifiedTransaction,
    package: &Package,
    package_bytes: &[u8],
    contract: Address,
    index: usize,
    args: &[u8],
    attach: Option<Attachment>,
    ctx: &BlockContext,
    meter: &mut Meter,
    events: &mut Vec<Event>,
    touched: &mut Touched,
    data: &mut Option<CallData>,
) -> Step {
    let sender = verified.transaction().body.sender;
    let f = package.functions.get(index).ok_or_else(|| {
        fail(
            ErrorCode::TxRoutineUnknown,
            "routine index out of range".to_owned(),
        )
    })?;
    let types: Vec<&TypeDef> = f
        .registers
        .iter()
        .take(usize::from(f.params))
        .map(|ty| package.types.get(usize::from(*ty)))
        .collect::<Option<_>>()
        .ok_or_else(|| fail(ErrorCode::VmInternal, "parameter type missing".to_owned()))?;
    let coins_params = types.iter().filter(|t| t.is_coins()).count();
    if coins_params > 1 {
        return Err(fail(
            ErrorCode::TxAttachmentInvalid,
            "a routine called from a transaction takes at most one Coins parameter".to_owned(),
        ));
    }
    let mut values = Vec::with_capacity(types.len());
    let mut input = AceReader::new(args);
    for (position, ty) in types.iter().enumerate() {
        let value = match ty {
            TypeDef::Signer if position == 0 => Value::Signer(sender.to_bytes()),
            TypeDef::Coins { asset } => {
                let Some(attach) = attach else {
                    return Err(fail(
                        ErrorCode::TxAttachmentInvalid,
                        "this routine takes coins; attach them".to_owned(),
                    ));
                };
                if attach.asset.get() != *asset || attach.amount == 0 {
                    return Err(fail(
                        ErrorCode::TxAttachmentInvalid,
                        format!(
                            "this routine takes asset {asset}; attached {} of asset {}",
                            attach.amount, attach.asset
                        ),
                    ));
                }
                debit(records, overlay, &sender, attach.asset, attach.amount)?;
                credit(records, overlay, &contract, attach.asset, attach.amount)?;
                touched.push((sender, attach.asset));
                touched.push((contract, attach.asset));
                Value::Coins {
                    asset: *asset,
                    amount: attach.amount,
                }
            }
            _ => {
                let ty_index = f.registers.get(position).copied().unwrap_or(u16::MAX);
                aletheia_vm::value::decode(package, ty_index, &mut input).map_err(|_| {
                    fail(
                        ErrorCode::TxArgsInvalid,
                        format!("argument {position} does not decode as its parameter type"),
                    )
                })?
            }
        };
        values.push(value);
    }
    input.finish().map_err(|_| {
        fail(
            ErrorCode::TxArgsInvalid,
            "the arguments have bytes left over".to_owned(),
        )
    })?;
    if coins_params == 0 && attach.is_some() {
        return Err(fail(
            ErrorCode::TxAttachmentInvalid,
            "this routine does not take coins".to_owned(),
        ));
    }

    let chain = ChainInfo {
        height: ctx.height.get(),
        slot: ctx.slot.get(),
        epoch: ctx.epoch.get(),
        protocol_time_ms: ctx.protocol_time_ms,
        tx_id: verified.tx_id().hash().into_bytes(),
        chain_id: verified.transaction().body.chain_id.get(),
        contract: contract.to_bytes(),
        wide_constants: true,
    };
    let mut host = OverlayHost::new(
        records,
        overlay,
        touched,
        package,
        contract,
        chain,
        vec![contract],
    );
    let function = u8::try_from(index).map_err(|_| {
        fail(
            ErrorCode::TxRoutineUnknown,
            "routine index out of range".to_owned(),
        )
    })?;
    let result = crate::runner::current().run(
        package,
        package_bytes,
        function,
        values,
        &mut host,
        meter.remaining(),
        0,
    );
    let produced = core::mem::take(&mut host.events);
    let call_failure = host.call_failure.take();
    let call_abort = host.call_abort.take();
    match result {
        Ok(outcome) => {
            if meter.charge(outcome.eu_used).is_err() {
                return Ok(Err(OutOfEu));
            }
            if let (Some(ty), Some(value)) = (f.returns, &outcome.returned) {
                let bytes = aletheia_vm::value::to_bytes(package, ty, value).map_err(|_| {
                    fail(ErrorCode::VmInternal, "a result does not encode".to_owned())
                })?;
                if bytes.len() > usize::try_from(MAX_RETURN_DATA).unwrap_or(usize::MAX) {
                    return Err(fail(
                        ErrorCode::VmReturnTooLarge,
                        format!(
                            "the routine returned {} bytes; a receipt holds {MAX_RETURN_DATA}",
                            bytes.len()
                        ),
                    ));
                }
                *data = Some(CallData::Returned(bytes));
            }
            events.extend(produced);
            Ok(Ok(()))
        }
        Err(failure) => {
            let _ = meter.charge(failure.eu_used);
            *data = match failure.trap {
                Trap::Abort(error) => Some(CallData::Aborted(aborted(&contract, error))),
                Trap::Host(ErrorCode::VmCallFailed) => {
                    call_abort.map(|(at, error)| CallData::Aborted(aborted(&at, error)))
                }
                _ => None,
            };
            match failure.trap {
                Trap::OutOfEu => Ok(Err(OutOfEu)),
                Trap::Internal(what) => Err(fail(
                    ErrorCode::VmInternal,
                    format!("VM internal error: {what}"),
                )),
                trap => Err(fail(
                    trap.code(),
                    describe(package, &trap, call_failure.as_deref()),
                )),
            }
        }
    }
}

#[allow(clippy::too_many_arguments, reason = "the payload runner's context")]
pub(crate) fn deploy(
    records: &Records,
    overlay: &mut StateOverlay<'_>,
    verified: &VerifiedTransaction,
    deploy: &ContractDeploy,
    ctx: &BlockContext,
    meter: &mut Meter,
    events: &mut Vec<Event>,
    touched: &mut Touched,
    result: &mut Option<CallData>,
) -> Step {
    let len = u64::try_from(deploy.package.len()).unwrap_or(u64::MAX);
    if meter
        .charge(
            cost::CONTRACT_CREATE.saturating_add(len.saturating_mul(cost::CONTRACT_CREATE_BYTE)),
        )
        .is_err()
    {
        return Ok(Err(OutOfEu));
    }
    let package = aletheia_vm::verify_bytes_with(&deploy.package, LATEST_FORMAT)?;
    let body = &verified.transaction().body;
    let code_hash = package.code_hash();
    let contract = aletheia_crypto::address::contract_account(
        records.network(),
        &body.sender,
        body.nonce,
        &code_hash,
    );
    if records.contract_meta(overlay, &contract)?.is_some() {
        return Err(fail(
            ErrorCode::TxFieldOutOfRange,
            format!(
                "a contract already exists at {}",
                contract.to_text(records.network().network_kind())
            ),
        ));
    }
    let code_key = records.contract_code_key(&code_hash);
    if overlay.get(&code_key)?.is_none() {
        overlay.put(code_key, deploy.package.clone());
    }
    let meta = ContractMeta {
        code_hash,
        deployer: body.sender,
        arno_version: package.arno_version,
        storage_root_hint: Hash32::ZERO,
    };
    overlay.put(records.contract_meta_key(&contract), meta.to_ace_bytes());
    let mut data = contract.to_ace_bytes();
    data.extend_from_slice(code_hash.as_bytes());
    events.push(Event {
        emitter: crate::model::module_address(4),
        event_type: event_type("aletheia.contract.deployed.v1"),
        topics: vec![contract.to_word(), code_hash],
        data,
    });
    match package
        .functions
        .iter()
        .position(|f| f.flags & FLAG_CONSTRUCTOR != 0)
    {
        Some(index) => invoke(
            records,
            overlay,
            verified,
            &package,
            &deploy.package,
            contract,
            index,
            &deploy.args,
            deploy.attach,
            ctx,
            meter,
            events,
            touched,
            result,
        ),
        None if deploy.args.is_empty() && deploy.attach.is_none() => Ok(Ok(())),
        None => Err(fail(
            ErrorCode::TxArgsInvalid,
            "the contract has no constructor to take arguments or coins".to_owned(),
        )),
    }
}

#[allow(clippy::too_many_arguments, reason = "the payload runner's context")]
pub(crate) fn call(
    records: &Records,
    overlay: &mut StateOverlay<'_>,
    verified: &VerifiedTransaction,
    call: &ContractCall,
    ctx: &BlockContext,
    meter: &mut Meter,
    events: &mut Vec<Event>,
    touched: &mut Touched,
    data: &mut Option<CallData>,
) -> Step {
    let meta = records
        .contract_meta(overlay, &call.contract)?
        .ok_or_else(|| {
            fail(
                ErrorCode::TxContractUnknown,
                format!(
                    "no contract at {}",
                    call.contract.to_text(records.network().network_kind())
                ),
            )
        })?;
    let bytes = overlay
        .get(&records.contract_code_key(&meta.code_hash))?
        .ok_or_else(|| {
            fail(
                ErrorCode::StoCorrupt,
                format!("code {} of a deployed contract is missing", meta.code_hash),
            )
        })?;
    let read_cost =
        cost::STORAGE_READ.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
    if meter.charge(read_cost).is_err() {
        return Ok(Err(OutOfEu));
    }
    // Verified at deployment; decoding checks the code hash again.
    let package = Package::from_bytes(&bytes).map_err(|e| {
        fail(
            ErrorCode::StoCorrupt,
            format!("stored code does not decode: {}", e.detail()),
        )
    })?;
    let index = package
        .functions
        .iter()
        .position(|f| {
            f.flags & (FLAG_ENTRY | FLAG_VIEW) != 0
                && package
                    .text(f.name)
                    .is_some_and(|name| name.eq_ignore_ascii_case(&call.routine))
        })
        .ok_or_else(|| {
            fail(
                ErrorCode::TxRoutineUnknown,
                format!(
                    "the contract has no entry or view routine '{}'",
                    call.routine
                ),
            )
        })?;
    invoke(
        records,
        overlay,
        verified,
        &package,
        &bytes,
        call.contract,
        index,
        &call.args,
        call.attach,
        ctx,
        meter,
        events,
        touched,
        data,
    )
}
