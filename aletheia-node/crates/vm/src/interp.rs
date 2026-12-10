//! The interpreter (spec Section 28) [CONSENSUS-CRITICAL].
//!
//! Interpreter only, no JIT. It runs a package the verifier accepted; anything the verifier
//! rules out that shows up anyway is [`Trap::Internal`] (fail-stop), never undefined
//! behaviour. Every host interaction goes through [`Host`], so state authority stays with
//! the node: the interpreter only computes.
//!
//! Metering is checked before each metered action, so execution stops at exactly
//! `eu_used == eu_limit`. Memory is counted per allocation (a deterministic running total,
//! never decreased): at most 4 MiB per call and 32 MiB per transaction, 3 EU per 32 bytes.

use aletheia_core::AceWriter;
use aletheia_monetary::{Rounding, mul_div};

use crate::cost;
use crate::opcode::{HostFn, Instr, Op};
use crate::package::{Constant, Package, TypeDef};
use crate::signature;
use crate::trap::Trap;
use crate::value::ADDRESS_BYTES;
use crate::value::{self, Value, from_wide, zero};

/// Read-only facts about the block and transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainInfo {
    pub height: u64,
    pub slot: u64,
    pub epoch: u64,
    pub protocol_time_ms: u64,
    pub tx_id: [u8; 32],
    /// The chain id (format-2 `Chain.id`, ADR-079).
    pub chain_id: u32,
    /// The running contract (format-2 `Chain.contract`).
    pub contract: [u8; ADDRESS_BYTES],
    /// Whether a UInt128 constant of 2^127 or more loads as itself: true from protocol
    /// version 4 (ADR-082). Before it, such a constant raises an internal error, as it always
    /// did, so earlier versions keep their behaviour.
    pub wide_constants: bool,
}

/// A call to another contract, as the caller's VM hands it to the node (ADR-079).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallRequest {
    pub target: [u8; ADDRESS_BYTES],
    pub routine: String,
    /// [`signature::of_call`] of the caller's declaration.
    pub signature: [u8; 32],
    /// The arguments after any `Signer`, canonical encoding, coins excluded.
    pub args: Vec<u8>,
    /// Coins handed to the callee's `Coins` parameter: asset and amount.
    pub coins: Option<(u32, u128)>,
    /// The caller's remaining EU: the most the callee (and its code load) may use.
    pub eu_limit: u64,
    /// Memory the transaction has used so far.
    pub tx_memory: u64,
}

/// A callee that returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallReturn {
    /// The result in the callee's canonical encoding, if the routine returns one.
    pub returned: Option<Vec<u8>>,
    pub eu_used: u64,
    pub tx_memory: u64,
}

/// A callee that failed; its effects are already undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFailure {
    pub trap: Trap,
    pub eu_used: u64,
    pub tx_memory: u64,
}

/// The node's side of a contract call: storage, coins and events of the called contract.
pub trait Host {
    fn chain(&self) -> ChainInfo;
    /// Whether storage `slot` (and map `key`; empty for plain slots and vaults) has a value.
    fn storage_contains(&mut self, slot: u16, key: &[u8]) -> Result<bool, Trap>;
    fn storage_read(&mut self, slot: u16, key: &[u8]) -> Result<Option<Vec<u8>>, Trap>;
    /// `None` removes the key.
    fn storage_write(&mut self, slot: u16, key: &[u8], value: Option<&[u8]>) -> Result<(), Trap>;
    /// Moves `amount` of `asset` from the contract's account to `to`.
    fn transfer(&mut self, asset: u32, amount: u128, to: &[u8; ADDRESS_BYTES]) -> Result<(), Trap>;
    /// `topics` are derived from the event's topic fields (ADR-083); empty in format 1.
    fn emit(&mut self, event: u16, topics: Vec<[u8; 32]>, data: Vec<u8>) -> Result<(), Trap>;
    fn verify_ed25519(&self, key: &[u8; 32], digest: &[u8; 32], signature: &[u8; 64]) -> bool;
    /// Runs another contract's routine (format 2, ADR-079). Hosts that serve only format-1
    /// packages never see this; the default refuses as a VM bug would.
    fn call_contract(&mut self, request: CallRequest) -> Result<CallReturn, CallFailure> {
        Err(CallFailure {
            trap: Trap::Internal("this host cannot call contracts"),
            eu_used: 0,
            tx_memory: request.tx_memory,
        })
    }
    /// The code hash of the contract at `address`, if one is deployed there (format 2).
    fn code_hash_of(&mut self, address: &[u8; ADDRESS_BYTES]) -> Result<Option<[u8; 32]>, Trap> {
        let _ = address;
        Err(Trap::Internal("this host cannot read code hashes"))
    }

    /// An executor is about to (re)run the call: everything until `commit_attempt` or
    /// `abandon_attempt` belongs to this attempt.
    fn begin_attempt(&mut self) {}
    /// The attempt finished; keep its effects.
    fn commit_attempt(&mut self) {}
    /// The executor failed mid-call: undo everything the attempt did, so a retry starts clean.
    fn abandon_attempt(&mut self) {}
}

/// How a successful call ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub returned: Option<Value>,
    pub eu_used: u64,
    /// The transaction's memory total after the call (ADR-079: one budget per transaction).
    pub tx_memory: u64,
}

/// How a failed call ended, and the EU it used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub trap: Trap,
    pub eu_used: u64,
    pub tx_memory: u64,
}

struct Machine<'a, H: Host + ?Sized> {
    package: &'a Package,
    /// [`value::zero_sizes`] of the package, so a frame is sized before it is built.
    zero_sizes: Vec<u64>,
    code: Vec<Vec<Instr>>,
    host: &'a mut H,
    eu_used: u64,
    eu_limit: u64,
    tx_memory: u64,
    /// [`ChainInfo::wide_constants`] for this run.
    wide_constants: bool,
}

struct Frame {
    regs: Vec<Value>,
    types: Vec<u16>,
    memory: u64,
}

/// An event topic from a topic field's value, and its cost (ADR-083): an address is its
/// 32-byte word, a hash is itself, any other value is its `hashOf` digest (ADR-080).
fn topic(package: &Package, ty: u16, value: &Value) -> Result<([u8; 32], u64), Trap> {
    match value {
        Value::Address(address) => {
            let mut word = [0u8; 32];
            for (byte, &source) in word.iter_mut().skip(32 - ADDRESS_BYTES).zip(address) {
                *byte = source;
            }
            Ok((word, cost::EVENT_TOPIC))
        }
        Value::Hash(hash) => Ok((*hash, cost::EVENT_TOPIC)),
        _ => {
            let bytes = value::to_bytes(package, ty, value)?;
            let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
            let hashing =
                cost::BLAKE3.saturating_add(cost::per_unit(len, 64, cost::BLAKE3_PER_64_BYTES));
            Ok((
                crate::hash_of_encoding(&bytes),
                cost::EVENT_TOPIC.saturating_add(hashing),
            ))
        }
    }
}

fn internal(what: &'static str) -> Trap {
    Trap::Internal(what)
}

impl<H: Host + ?Sized> Machine<'_, H> {
    fn charge(&mut self, cost: u64) -> Result<(), Trap> {
        let total = self.eu_used.saturating_add(cost);
        if total > self.eu_limit {
            self.eu_used = self.eu_limit;
            return Err(Trap::OutOfEu);
        }
        self.eu_used = total;
        Ok(())
    }

    /// Accounts for `bytes` of new memory in this frame and transaction.
    fn allocate(&mut self, frame: &mut Frame, bytes: u64) -> Result<(), Trap> {
        self.charge(cost::per_unit(bytes, 32, cost::MEMORY_PER_32_BYTES))?;
        frame.memory = frame.memory.saturating_add(bytes);
        self.tx_memory = self.tx_memory.saturating_add(bytes);
        if frame.memory > cost::MAX_CALL_MEMORY || self.tx_memory > cost::MAX_TX_MEMORY {
            return Err(Trap::MemoryLimit);
        }
        Ok(())
    }

    fn ty(&self, index: u16) -> Result<&TypeDef, Trap> {
        self.package
            .types
            .get(usize::from(index))
            .ok_or(internal("type out of range"))
    }

    fn storage_ty(&self, slot: u16) -> Result<u16, Trap> {
        self.package
            .storage
            .get(usize::from(slot))
            .map(|s| s.ty)
            .ok_or(internal("storage slot out of range"))
    }

    fn read_storage(&mut self, slot: u16, key: &[u8]) -> Result<Option<Vec<u8>>, Trap> {
        self.charge(cost::STORAGE_READ)?;
        let value = self.host.storage_read(slot, key)?;
        let len = value.as_ref().map_or(0, Vec::len);
        self.charge(
            u64::try_from(len)
                .unwrap_or(u64::MAX)
                .saturating_mul(cost::STORAGE_READ_BYTE),
        )?;
        Ok(value)
    }

    fn write_storage(&mut self, slot: u16, key: &[u8], value: Option<&[u8]>) -> Result<(), Trap> {
        match value {
            Some(bytes) => {
                let existed = self.host.storage_contains(slot, key)?;
                let base = if existed {
                    cost::STORAGE_WRITE_EXISTING
                } else {
                    cost::STORAGE_WRITE_NEW
                };
                let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                self.charge(base.saturating_add(len.saturating_mul(cost::STORAGE_WRITE_BYTE)))?;
            }
            None => self.charge(cost::STORAGE_DELETE)?,
        }
        self.host.storage_write(slot, key, value)
    }

    fn vault_balance(&mut self, slot: u16) -> Result<u128, Trap> {
        match self.read_storage(slot, &[])? {
            None => Ok(0),
            Some(bytes) => {
                let array: [u8; 16] = bytes
                    .try_into()
                    .map_err(|_| internal("vault balance is not 16 bytes"))?;
                Ok(u128::from_le_bytes(array))
            }
        }
    }

    fn set_vault(&mut self, slot: u16, amount: u128) -> Result<(), Trap> {
        self.write_storage(slot, &[], Some(&amount.to_le_bytes()))
    }

    fn get<'f>(&self, frame: &'f Frame, r: u8) -> Result<&'f Value, Trap> {
        frame
            .regs
            .get(usize::from(r))
            .ok_or(internal("register out of range"))
    }

    fn reg_ty(&self, frame: &Frame, r: u8) -> Result<u16, Trap> {
        frame
            .types
            .get(usize::from(r))
            .copied()
            .ok_or(internal("register out of range"))
    }

    /// Charges and counts a copy of `value` the way [`Machine::set`] does, for writes that
    /// land inside a record, array or list rather than in a register.
    fn account_copy(&mut self, frame: &mut Frame, value: &Value) -> Result<(), Trap> {
        let size = value.size();
        if size > 16 {
            self.allocate(frame, size)?;
        }
        Ok(())
    }

    fn set(&mut self, frame: &mut Frame, r: u8, value: Value) -> Result<(), Trap> {
        self.account_copy(frame, &value)?;
        let slot = frame
            .regs
            .get_mut(usize::from(r))
            .ok_or(internal("register out of range"))?;
        *slot = value;
        Ok(())
    }

    fn take(&self, frame: &mut Frame, r: u8) -> Result<Value, Trap> {
        let slot = frame
            .regs
            .get_mut(usize::from(r))
            .ok_or(internal("register out of range"))?;
        Ok(core::mem::replace(slot, Value::Empty))
    }

    fn arith(&mut self, op: Op, ty: &TypeDef, a: &Value, b: &Value) -> Result<Value, Trap> {
        if let (Value::U128(x), Value::U128(y)) = (a, b) {
            if matches!(op, Op::Mul | Op::Div | Op::Mod) {
                self.charge(cost::WIDE_MUL_DIV)?;
            }
            let result = match op {
                Op::Add => x.checked_add(*y).ok_or(Trap::Overflow)?,
                Op::Sub => x.checked_sub(*y).ok_or(Trap::Overflow)?,
                Op::Mul => x.checked_mul(*y).ok_or(Trap::Overflow)?,
                Op::Div => x.checked_div(*y).ok_or(Trap::DivisionByZero)?,
                Op::Mod => x.checked_rem(*y).ok_or(Trap::DivisionByZero)?,
                Op::Min => *x.min(y),
                Op::Max => *x.max(y),
                _ => return Err(internal("not an arithmetic opcode")),
            };
            return Ok(Value::U128(result));
        }
        let (x, y) = (
            a.as_wide().ok_or(internal("operand is not an integer"))?,
            b.as_wide().ok_or(internal("operand is not an integer"))?,
        );
        let result = match op {
            Op::Add => x.checked_add(y).ok_or(Trap::Overflow)?,
            Op::Sub => x.checked_sub(y).ok_or(Trap::Overflow)?,
            Op::Mul => x.checked_mul(y).ok_or(Trap::Overflow)?,
            // Toward zero, and the remainder takes the dividend's sign.
            Op::Div => {
                if y == 0 {
                    return Err(Trap::DivisionByZero);
                }
                x.checked_div(y).ok_or(Trap::Overflow)?
            }
            Op::Mod => {
                if y == 0 {
                    return Err(Trap::DivisionByZero);
                }
                x.checked_rem(y).ok_or(Trap::Overflow)?
            }
            Op::Min => x.min(y),
            Op::Max => x.max(y),
            _ => return Err(internal("not an arithmetic opcode")),
        };
        from_wide(ty, result).ok_or(Trap::Overflow)
    }

    fn ordered(a: &Value, b: &Value) -> Result<core::cmp::Ordering, Trap> {
        match (a, b) {
            (Value::U128(x), Value::U128(y)) => Ok(x.cmp(y)),
            _ => Ok(a
                .as_wide()
                .ok_or(internal("not ordered"))?
                .cmp(&b.as_wide().ok_or(internal("not ordered"))?)),
        }
    }

    fn call(&mut self, index: u8, args: Vec<Value>, depth: usize) -> Result<Option<Value>, Trap> {
        if depth >= crate::verifier::MAX_CALL_DEPTH {
            return Err(internal("call depth beyond the verified limit"));
        }
        let package = self.package;
        let f = package
            .functions
            .get(usize::from(index))
            .ok_or(internal("function out of range"))?;
        // Size the frame before building it: arguments as passed, other registers as zero
        // values. Charge and check that first, so no frame is ever built that the call could
        // not pay for or that exceeds its memory.
        let params = usize::from(f.params);
        let arg_bytes = args.iter().map(Value::size).fold(0u64, u64::saturating_add);
        let zero_bytes = f
            .registers
            .iter()
            .skip(params)
            .map(|ty| self.zero_sizes.get(usize::from(*ty)).copied().unwrap_or(0))
            .fold(0u64, u64::saturating_add);
        let frame_bytes = arg_bytes.saturating_add(zero_bytes);
        if frame_bytes > cost::MAX_CALL_MEMORY {
            return Err(Trap::MemoryLimit);
        }
        self.charge(cost::per_unit(
            frame_bytes.saturating_sub(cost::FREE_FRAME_BYTES),
            32,
            cost::MEMORY_PER_32_BYTES,
        ))?;
        let mut frame = Frame {
            regs: Vec::with_capacity(f.registers.len()),
            types: f.registers.clone(),
            memory: 0,
        };
        let mut args = args.into_iter();
        for (r, ty) in f.registers.iter().enumerate() {
            let value = if r < params {
                args.next().ok_or(internal("missing argument"))?
            } else {
                zero(package, *ty)?
            };
            frame.memory = frame.memory.saturating_add(value.size());
            frame.regs.push(value);
        }
        self.allocate(&mut frame, 0)?;
        let mut pc = 0usize;
        loop {
            let instr = self
                .code
                .get(usize::from(index))
                .and_then(|c| c.get(pc))
                .copied()
                .ok_or(internal("ran past the end of a function"))?;
            self.charge(cost::BASE)?;
            pc = pc.saturating_add(1);
            if let Some(result) = self.step(&mut frame, instr, &mut pc, depth)? {
                return Ok(result);
            }
        }
    }

    /// `XCALL` / `XTRY` (ADR-079): encode the arguments, let the node run the callee on the
    /// remaining EU, then charge what it used and decode its result by our own declaration.
    fn call_contract(&mut self, frame: &mut Frame, i: Instr) -> Result<(), Trap> {
        let package = self.package;
        let trying = i.op == Op::XTry;
        self.charge(cost::CONTRACT_CALL)?;
        let sig = package
            .calls
            .get(usize::from(i.b))
            .ok_or(internal("call signature out of range"))?;
        let Value::Address(target) = *self.get(frame, i.a)? else {
            return Err(internal("XCALL needs a target address"));
        };
        let mut out = AceWriter::new();
        let mut coins = None;
        for (k, ty) in (1u8..).zip(&sig.params) {
            let r = i.a.checked_add(k).ok_or(internal("register"))?;
            if self.ty(*ty)?.is_coins() {
                let Value::Coins { asset, amount } = self.take(frame, r)? else {
                    return Err(internal("XCALL coins argument is empty"));
                };
                coins = Some((asset, amount));
            } else {
                value::encode(package, *ty, self.get(frame, r)?, &mut out)?;
            }
        }
        let args = out.into_bytes();
        // The encoded arguments are a copy the callee will hold: count them as memory.
        self.allocate(frame, u64::try_from(args.len()).unwrap_or(u64::MAX))?;
        let routine = package
            .text(sig.name)
            .ok_or(internal("call signature name"))?
            .to_owned();
        let signature = signature::of_call(package, sig)
            .map_err(|_| internal("unverified call signature"))?
            .into_bytes();
        let request = CallRequest {
            target,
            routine,
            signature,
            args,
            coins,
            eu_limit: self.eu_limit.saturating_sub(self.eu_used),
            tx_memory: self.tx_memory,
        };
        let (result, eu_used, tx_memory) = match self.host.call_contract(request) {
            Ok(done) => (Ok(done.returned), done.eu_used, done.tx_memory),
            Err(failed) => (Err(failed.trap), failed.eu_used, failed.tx_memory),
        };
        self.charge(eu_used)?;
        self.tx_memory = self.tx_memory.max(tx_memory);
        if self.tx_memory > cost::MAX_TX_MEMORY {
            return Err(Trap::MemoryLimit);
        }
        let value = match result {
            Ok(returned) => match (sig.returns, returned) {
                (Some(ty), Some(bytes)) => {
                    Some(value::from_bytes(package, ty, &bytes).map_err(|_| {
                        Trap::Host(aletheia_core::ErrorCode::VmCallSignatureMismatch)
                    })?)
                }
                (None, None) => None,
                _ => {
                    return Err(Trap::Host(
                        aletheia_core::ErrorCode::VmCallSignatureMismatch,
                    ));
                }
            },
            // Never caught: the transaction ends as it would without the call.
            Err(trap @ (Trap::OutOfEu | Trap::Internal(_))) => return Err(trap),
            Err(_) if trying => {
                let nothing = if sig.returns.is_some() {
                    Value::Optional(None)
                } else {
                    Value::Bool(false)
                };
                return self.set(frame, i.c, nothing);
            }
            Err(_) => return Err(Trap::Host(aletheia_core::ErrorCode::VmCallFailed)),
        };
        match (value, trying) {
            (Some(v), false) => self.set(frame, i.c, v),
            (Some(v), true) => self.set(frame, i.c, Value::Optional(Some(Box::new(v)))),
            (None, true) => self.set(frame, i.c, Value::Bool(true)),
            (None, false) => Ok(()),
        }
    }

    /// Executes one instruction. `Some` ends the frame with that result.
    #[allow(
        clippy::too_many_lines,
        reason = "one arm per opcode reads best as one table"
    )]
    fn step(
        &mut self,
        frame: &mut Frame,
        i: Instr,
        pc: &mut usize,
        depth: usize,
    ) -> Result<Option<Option<Value>>, Trap> {
        let package = self.package;
        let (a, b, c, bx) = (i.a, i.b, i.c, i.bx());
        match i.op {
            Op::Nop => {}
            Op::Mov => {
                let v = self.get(frame, b)?.clone();
                self.set(frame, a, v)?;
            }
            Op::LoadK => {
                let ty = self.reg_ty(frame, a)?;
                let value = match (package.constants.get(usize::from(bx)), self.ty(ty)?) {
                    // From version 4 any UInt128 constant loads as itself (ADR-082). Through
                    // the signed path below, 2^127 and above raise an internal error, which
                    // stops the node instead of the transaction; below 2^127 both paths give
                    // the same value.
                    (Some(Constant::Int(v)), TypeDef::U128) if self.wide_constants => {
                        Value::U128(*v)
                    }
                    (Some(Constant::Int(v)), def) => from_wide(
                        def,
                        i128::try_from(*v).map_err(|_| internal("constant too large"))?,
                    )
                    .ok_or(internal("constant does not fit"))?,
                    (Some(Constant::Text(t)), TypeDef::Text { .. }) => Value::Text(t.clone()),
                    (Some(Constant::Bytes(bytes)), TypeDef::Address) => Value::Address(
                        bytes
                            .as_slice()
                            .try_into()
                            .map_err(|_| internal("address length"))?,
                    ),
                    (Some(Constant::Bytes(bytes)), TypeDef::Hash) => Value::Hash(
                        bytes
                            .as_slice()
                            .try_into()
                            .map_err(|_| internal("hash length"))?,
                    ),
                    (Some(Constant::Bytes(bytes)), _) => Value::Bytes(bytes.clone()),
                    _ => return Err(internal("constant does not fit its register")),
                };
                self.set(frame, a, value)?;
            }
            Op::LoadI => {
                let ty = self.reg_ty(frame, a)?;
                let value = match self.ty(ty)? {
                    TypeDef::Bool => Value::Bool(bx != 0),
                    TypeDef::Enum { .. } => Value::Enum(bx),
                    def => {
                        from_wide(def, i128::from(bx)).ok_or(internal("immediate does not fit"))?
                    }
                };
                self.set(frame, a, value)?;
            }
            Op::LoadNothing => self.set(frame, a, Value::Optional(None))?,
            Op::Move => {
                let v = self.take(frame, b)?;
                self.set(frame, a, v)?;
            }
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Min | Op::Max => {
                let ty = self.ty(self.reg_ty(frame, a)?)?.clone();
                let (x, y) = (self.get(frame, b)?.clone(), self.get(frame, c)?.clone());
                let v = self.arith(i.op, &ty, &x, &y)?;
                self.set(frame, a, v)?;
            }
            Op::Neg => {
                let Value::I64(x) = self.get(frame, b)? else {
                    return Err(internal("NEG needs Int64"));
                };
                let v = x.checked_neg().ok_or(Trap::Overflow)?;
                self.set(frame, a, Value::I64(v))?;
            }
            Op::MulDiv | Op::MulDivUp => {
                self.charge(cost::WIDE_MUL_DIV)?;
                let read = |k: u8| -> Result<u128, Trap> {
                    match self.get(frame, b.checked_add(k).ok_or(internal("register"))?)? {
                        Value::U128(v) => Ok(*v),
                        _ => Err(internal("MULDIV needs UInt128")),
                    }
                };
                let (x, y, z) = (read(0)?, read(1)?, read(2)?);
                let rounding = if i.op == Op::MulDivUp {
                    Rounding::Ceil
                } else {
                    Rounding::Floor
                };
                let v = mul_div(x, y, z, rounding).map_err(|e| {
                    if e.code() == aletheia_core::ErrorCode::ArithmeticDivisionByZero {
                        Trap::DivisionByZero
                    } else {
                        Trap::Overflow
                    }
                })?;
                self.set(frame, a, Value::U128(v))?;
            }
            Op::And | Op::Or | Op::Xor => {
                let (Value::Bool(x), Value::Bool(y)) = (self.get(frame, b)?, self.get(frame, c)?)
                else {
                    return Err(internal("logic needs Booleans"));
                };
                let v = match i.op {
                    Op::And => *x && *y,
                    Op::Or => *x || *y,
                    _ => *x != *y,
                };
                self.set(frame, a, Value::Bool(v))?;
            }
            Op::Not => {
                let Value::Bool(x) = self.get(frame, b)? else {
                    return Err(internal("NOT needs a Boolean"));
                };
                let v = !*x;
                self.set(frame, a, Value::Bool(v))?;
            }
            Op::Eq | Op::Ne => {
                let larger = self.get(frame, b)?.size().max(self.get(frame, c)?.size());
                if larger > cost::FREE_COMPARE_BYTES {
                    self.charge(cost::per_unit(larger, 32, cost::COMPARE_PER_32_BYTES))?;
                }
                let equal = self.get(frame, b)? == self.get(frame, c)?;
                self.set(frame, a, Value::Bool(equal == (i.op == Op::Eq)))?;
            }
            Op::Lt | Op::Le => {
                let ordering = Self::ordered(self.get(frame, b)?, self.get(frame, c)?)?;
                let v = if i.op == Op::Lt {
                    ordering.is_lt()
                } else {
                    ordering.is_le()
                };
                self.set(frame, a, Value::Bool(v))?;
            }
            Op::Conv => {
                let ty = self.ty(self.reg_ty(frame, a)?)?.clone();
                let source = self.get(frame, b)?.clone();
                let v = match (&source, &ty) {
                    (Value::U128(x), TypeDef::U128) => Value::U128(*x),
                    _ => {
                        let wide = source.as_wide().ok_or(Trap::ConversionOutOfRange)?;
                        from_wide(&ty, wide).ok_or(Trap::ConversionOutOfRange)?
                    }
                };
                self.set(frame, a, v)?;
            }
            Op::Jmp => *pc = usize::from(bx),
            Op::JmpIf | Op::JmpIfNot => {
                let Value::Bool(test) = self.get(frame, a)? else {
                    return Err(internal("branch needs a Boolean"));
                };
                if *test == (i.op == Op::JmpIf) {
                    *pc = usize::from(bx);
                }
            }
            Op::Loop => {
                let Value::U64(left) = self.get(frame, a)? else {
                    return Err(internal("loop counter is not UInt64"));
                };
                let left = left.checked_sub(1).ok_or(Trap::LoopBoundExceeded)?;
                self.set(frame, a, Value::U64(left))?;
                *pc = usize::from(bx);
            }
            Op::Call => {
                self.charge(cost::NESTED_CALL)?;
                let callee = package
                    .functions
                    .get(usize::from(b))
                    .ok_or(internal("function out of range"))?;
                let mut args = Vec::with_capacity(usize::from(callee.params));
                for k in 0..callee.params {
                    let r = a.checked_add(k).ok_or(internal("register"))?;
                    let ty = self.reg_ty(frame, r)?;
                    let arg = if self.ty(ty)?.is_coins() {
                        self.take(frame, r)?
                    } else {
                        self.get(frame, r)?.clone()
                    };
                    args.push(arg);
                }
                let result = self.call(b, args, depth.saturating_add(1))?;
                if let Some(value) = result {
                    self.set(frame, c, value)?;
                }
            }
            Op::Ret => {
                let ty = self.reg_ty(frame, a)?;
                let v = if self.ty(ty)?.is_coins() {
                    self.take(frame, a)?
                } else {
                    self.get(frame, a)?.clone()
                };
                return Ok(Some(Some(v)));
            }
            Op::RetV => return Ok(Some(None)),
            Op::Abort => return Err(Trap::Abort(bx)),
            Op::Assert => {
                if self.get(frame, a)? != &Value::Bool(true) {
                    return Err(Trap::Abort(bx));
                }
            }
            Op::SLoad => {
                let ty = self.storage_ty(bx)?;
                let v = match self.read_storage(bx, &[])? {
                    Some(bytes) => value::from_bytes(package, ty, &bytes)?,
                    None => zero(package, ty)?,
                };
                self.set(frame, a, v)?;
            }
            Op::SStore => {
                let ty = self.storage_ty(bx)?;
                let bytes = value::to_bytes(package, ty, self.get(frame, a)?)?;
                self.write_storage(bx, &[], Some(&bytes))?;
            }
            Op::MGet | Op::MPut | Op::MDel | Op::MHas => {
                let slot = u16::from(b);
                let TypeDef::Map {
                    key,
                    value: value_ty,
                } = self.ty(self.storage_ty(slot)?)?.clone()
                else {
                    return Err(internal("not a map slot"));
                };
                let key_bytes = value::to_bytes(package, key, self.get(frame, c)?)?;
                match i.op {
                    Op::MGet => {
                        let v = match self.read_storage(slot, &key_bytes)? {
                            Some(bytes) => Value::Optional(Some(Box::new(value::from_bytes(
                                package, value_ty, &bytes,
                            )?))),
                            None => Value::Optional(None),
                        };
                        self.set(frame, a, v)?;
                    }
                    Op::MHas => {
                        self.charge(cost::STORAGE_READ)?;
                        let present = self.host.storage_contains(slot, &key_bytes)?;
                        self.set(frame, a, Value::Bool(present))?;
                    }
                    Op::MPut => {
                        let bytes = value::to_bytes(package, value_ty, self.get(frame, a)?)?;
                        self.write_storage(slot, &key_bytes, Some(&bytes))?;
                    }
                    _ => self.write_storage(slot, &key_bytes, None)?,
                }
            }
            Op::New => {
                let ty = self.reg_ty(frame, a)?;
                let v = zero(package, ty)?;
                self.set(frame, a, v)?;
            }
            Op::GetF => {
                let Value::Record(fields) = self.get(frame, b)? else {
                    return Err(internal("GETF needs a record"));
                };
                let v = fields
                    .get(usize::from(c))
                    .cloned()
                    .ok_or(internal("field out of range"))?;
                self.set(frame, a, v)?;
            }
            Op::SetF => {
                let v = self.get(frame, c)?.clone();
                self.account_copy(frame, &v)?;
                let Some(Value::Record(fields)) = frame.regs.get_mut(usize::from(a)) else {
                    return Err(internal("SETF needs a record"));
                };
                let slot = fields
                    .get_mut(usize::from(b))
                    .ok_or(internal("field out of range"))?;
                *slot = v;
            }
            Op::GetI => {
                let Value::U64(index) = self.get(frame, c)? else {
                    return Err(internal("index is not UInt64"));
                };
                let position = usize::try_from(index.checked_sub(1).ok_or(Trap::IndexOutOfRange)?)
                    .map_err(|_| Trap::IndexOutOfRange)?;
                let (Value::Array(items) | Value::List(items)) = self.get(frame, b)? else {
                    return Err(internal("GETI needs an array or list"));
                };
                let v = items.get(position).cloned().ok_or(Trap::IndexOutOfRange)?;
                self.set(frame, a, v)?;
            }
            Op::SetI => {
                let Value::U64(index) = self.get(frame, b)? else {
                    return Err(internal("index is not UInt64"));
                };
                let position = usize::try_from(index.checked_sub(1).ok_or(Trap::IndexOutOfRange)?)
                    .map_err(|_| Trap::IndexOutOfRange)?;
                let v = self.get(frame, c)?.clone();
                self.account_copy(frame, &v)?;
                let Some(Value::Array(items) | Value::List(items)) =
                    frame.regs.get_mut(usize::from(a))
                else {
                    return Err(internal("SETI needs an array or list"));
                };
                let slot = items.get_mut(position).ok_or(Trap::IndexOutOfRange)?;
                *slot = v;
            }
            Op::Len => {
                let len = match self.get(frame, b)? {
                    Value::Array(items) | Value::List(items) => items.len(),
                    Value::Text(bytes) | Value::Bytes(bytes) => bytes.len(),
                    _ => return Err(internal("LEN needs a collection")),
                };
                self.set(
                    frame,
                    a,
                    Value::U64(u64::try_from(len).map_err(|_| internal("length"))?),
                )?;
            }
            Op::Push => {
                let ty = self.reg_ty(frame, a)?;
                let TypeDef::List { max, .. } = self.ty(ty)? else {
                    return Err(internal("PUSH needs a list"));
                };
                let max = usize::try_from(*max).unwrap_or(usize::MAX);
                let item = self.get(frame, b)?.clone();
                self.allocate(frame, item.size())?;
                let Some(Value::List(items)) = frame.regs.get_mut(usize::from(a)) else {
                    return Err(internal("PUSH needs a list"));
                };
                if items.len() >= max {
                    return Err(Trap::ListFull);
                }
                items.push(item);
            }
            Op::Some => {
                let v = self.get(frame, b)?.clone();
                self.set(frame, a, Value::Optional(Some(Box::new(v))))?;
            }
            Op::IsSome => {
                let Value::Optional(inner) = self.get(frame, b)? else {
                    return Err(internal("ISSOME needs an optional"));
                };
                let v = inner.is_some();
                self.set(frame, a, Value::Bool(v))?;
            }
            Op::Unwrap => {
                let Value::Optional(inner) = self.get(frame, b)? else {
                    return Err(internal("UNWRAP needs an optional"));
                };
                let v = inner.as_deref().cloned().ok_or(Trap::NothingToUnwrap)?;
                self.set(frame, a, v)?;
            }
            Op::VDeposit => {
                let slot = u16::from(b);
                let Value::Coins { amount, .. } = self.take(frame, a)? else {
                    return Err(internal("VDEPOSIT needs coins"));
                };
                let balance = self.vault_balance(slot)?;
                self.set_vault(slot, balance.checked_add(amount).ok_or(Trap::Overflow)?)?;
            }
            Op::VWithdraw | Op::VWithdrawAll => {
                let slot = u16::from(b);
                let TypeDef::Vault { asset } = *self.ty(self.storage_ty(slot)?)? else {
                    return Err(internal("not a vault slot"));
                };
                let balance = self.vault_balance(slot)?;
                let amount = if i.op == Op::VWithdrawAll {
                    balance
                } else {
                    match self.get(frame, c)? {
                        Value::U128(v) => *v,
                        _ => return Err(internal("amount is not UInt128")),
                    }
                };
                let left = balance.checked_sub(amount).ok_or(Trap::InsufficientVault)?;
                self.set_vault(slot, left)?;
                self.set(frame, a, Value::Coins { asset, amount })?;
            }
            Op::VBalance => {
                let balance = self.vault_balance(u16::from(b))?;
                self.set(frame, a, Value::U128(balance))?;
            }
            Op::VEmpty => self.set_vault(bx, 0)?,
            Op::CValue => {
                let Value::Coins { amount, .. } = self.get(frame, b)? else {
                    return Err(internal("CVALUE needs coins"));
                };
                let v = *amount;
                self.set(frame, a, Value::U128(v))?;
            }
            Op::CSplit => {
                let Value::U128(part) = *self.get(frame, c)? else {
                    return Err(internal("amount is not UInt128"));
                };
                let Some(Value::Coins { asset, amount }) = frame.regs.get_mut(usize::from(b))
                else {
                    return Err(internal("CSPLIT needs coins"));
                };
                *amount = amount.checked_sub(part).ok_or(Trap::InsufficientCoins)?;
                let asset = *asset;
                self.set(
                    frame,
                    a,
                    Value::Coins {
                        asset,
                        amount: part,
                    },
                )?;
            }
            Op::CJoin => {
                let Value::Coins { amount: other, .. } = self.take(frame, b)? else {
                    return Err(internal("CJOIN needs coins"));
                };
                let Some(Value::Coins { amount, .. }) = frame.regs.get_mut(usize::from(a)) else {
                    return Err(internal("CJOIN needs coins"));
                };
                *amount = amount.checked_add(other).ok_or(Trap::Overflow)?;
            }
            Op::Transfer => {
                self.charge(cost::TRANSFER)?;
                let Value::Address(to) = *self.get(frame, b)? else {
                    return Err(internal("TRANSFER needs an address"));
                };
                let Value::Coins { asset, amount } = self.take(frame, a)? else {
                    return Err(internal("TRANSFER needs coins"));
                };
                self.host.transfer(asset, amount, &to)?;
            }
            Op::SignerAddr => {
                let Value::Signer(address) = *self.get(frame, b)? else {
                    return Err(internal("SIGNERADDR needs a signer"));
                };
                self.set(frame, a, Value::Address(address))?;
            }
            Op::Emit => {
                let event = package
                    .events
                    .get(usize::from(b))
                    .ok_or(internal("event out of range"))?;
                let mut out = AceWriter::new();
                for (k, (_, ty)) in (0u8..).zip(&event.fields) {
                    let r = a.checked_add(k).ok_or(internal("register"))?;
                    value::encode(package, *ty, self.get(frame, r)?, &mut out)?;
                }
                let data = out.into_bytes();
                let len = u64::try_from(data.len()).unwrap_or(u64::MAX);
                self.charge(cost::EVENT.saturating_add(len.saturating_mul(cost::EVENT_BYTE)))?;
                let mut topics = Vec::with_capacity(event.topics.len());
                for &field in &event.topics {
                    let &(_, ty) = event
                        .fields
                        .get(usize::from(field))
                        .ok_or(internal("topic out of range"))?;
                    let r = a.checked_add(field).ok_or(internal("register"))?;
                    let (topic, cost) = topic(package, ty, self.get(frame, r)?)?;
                    self.charge(cost)?;
                    topics.push(topic);
                }
                self.host.emit(u16::from(b), topics, data)?;
            }
            Op::XCall | Op::XTry => self.call_contract(frame, i)?,
            Op::Host => {
                let host = HostFn::from_id(bx).ok_or(internal("unknown host function"))?;
                let arg = |k: u8| -> Result<&Value, Trap> {
                    self.get(frame, a.checked_add(k).ok_or(internal("register"))?)
                };
                let chain = self.host.chain();
                let v = match host {
                    HostFn::ChainHeight => Value::Height(chain.height),
                    HostFn::ChainSlot => Value::Slot(chain.slot),
                    HostFn::ChainEpoch => Value::Epoch(chain.epoch),
                    HostFn::ChainProtocolTime => Value::U64(chain.protocol_time_ms),
                    HostFn::ChainTxId => Value::Hash(chain.tx_id),
                    HostFn::ChainId => Value::U32(chain.chain_id),
                    HostFn::ContractAddress => Value::Address(chain.contract),
                    HostFn::CodeHashOf => {
                        let Value::Address(address) = *arg(1)? else {
                            return Err(internal("CodeHashOf needs an address"));
                        };
                        self.charge(cost::STORAGE_READ)?;
                        let found = self.host.code_hash_of(&address)?;
                        Value::Optional(found.map(|h| Box::new(Value::Hash(h))))
                    }
                    HostFn::Blake3 => {
                        let bytes = match arg(1)? {
                            Value::Text(b) | Value::Bytes(b) => b.clone(),
                            Value::Hash(h) => h.to_vec(),
                            _ => return Err(internal("BLAKE3 needs bytes")),
                        };
                        let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                        self.charge(cost::BLAKE3.saturating_add(cost::per_unit(
                            len,
                            64,
                            cost::BLAKE3_PER_64_BYTES,
                        )))?;
                        Value::Hash(*blake3::hash(&bytes).as_bytes())
                    }
                    HostFn::HashOf => {
                        let r = a.checked_add(1).ok_or(internal("register"))?;
                        let ty = *frame
                            .types
                            .get(usize::from(r))
                            .ok_or(internal("register out of range"))?;
                        let bytes = value::to_bytes(package, ty, arg(1)?)?;
                        let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                        self.charge(cost::BLAKE3.saturating_add(cost::per_unit(
                            len,
                            64,
                            cost::BLAKE3_PER_64_BYTES,
                        )))?;
                        Value::Hash(crate::hash_of_encoding(&bytes))
                    }
                    HostFn::VerifyEd25519 => {
                        let (Value::Bytes(key), Value::Hash(digest), Value::Bytes(signature)) =
                            (arg(1)?, arg(2)?, arg(3)?)
                        else {
                            return Err(internal("VerifyEd25519 argument types"));
                        };
                        let key: [u8; 32] = key
                            .as_slice()
                            .try_into()
                            .map_err(|_| internal("key length"))?;
                        let signature: [u8; 64] = signature
                            .as_slice()
                            .try_into()
                            .map_err(|_| internal("signature length"))?;
                        let digest = *digest;
                        self.charge(cost::ED25519_VERIFY)?;
                        Value::Bool(self.host.verify_ed25519(&key, &digest, &signature))
                    }
                };
                self.set(frame, a, v)?;
            }
        }
        Ok(None)
    }
}

/// Runs function `function` of a verified package with `args` (in parameter order).
pub fn run<H: Host + ?Sized>(
    package: &Package,
    function: u8,
    args: Vec<Value>,
    host: &mut H,
    eu_limit: u64,
) -> Result<Outcome, Failure> {
    run_with(package, function, args, host, eu_limit, 0)
}

/// [`run`] for a callee (ADR-079): the transaction has already used `tx_memory` bytes.
pub fn run_with<H: Host + ?Sized>(
    package: &Package,
    function: u8,
    args: Vec<Value>,
    host: &mut H,
    eu_limit: u64,
    tx_memory: u64,
) -> Result<Outcome, Failure> {
    let mut code = Vec::with_capacity(package.functions.len());
    for f in &package.functions {
        let start = usize::try_from(f.code_offset).unwrap_or(usize::MAX);
        let end = start.saturating_add(usize::try_from(f.code_len).unwrap_or(0));
        let instrs: Option<Vec<Instr>> = package.code.get(start..end).and_then(|bytes| {
            bytes
                .chunks_exact(4)
                .map(|w| w.try_into().ok().and_then(Instr::decode))
                .collect()
        });
        match instrs {
            Some(instrs) => code.push(instrs),
            None => {
                return Err(Failure {
                    trap: internal("the package was not verified"),
                    eu_used: 0,
                    tx_memory,
                });
            }
        }
    }
    let wide_constants = host.chain().wide_constants;
    let mut machine = Machine {
        package,
        zero_sizes: value::zero_sizes(package),
        code,
        host,
        eu_used: 0,
        eu_limit,
        tx_memory,
        wide_constants,
    };
    match machine.call(function, args, 0) {
        Ok(returned) => Ok(Outcome {
            returned,
            eu_used: machine.eu_used,
            tx_memory: machine.tx_memory,
        }),
        Err(trap) => Err(Failure {
            trap,
            eu_used: machine.eu_used,
            tx_memory: machine.tx_memory,
        }),
    }
}
