//! Protocol version 4: version 3 plus contract-to-contract calls (ADR-079). Packages of
//! format 2 deploy, `XCALL`/`XTRY` reach other contracts, and contracts can read the chain id,
//! their own address and other contracts' code hashes. Every version-3 behaviour is reused
//! unchanged; only the contract rule is version 4's own.

pub mod contract;

use contract::CallData;

use aletheia_core::{AletheiaError, AssetId, ErrorCode, Payload, TxType};
use aletheia_state::StateOverlay;

use crate::context::{BlockContext, Meter, PayloadOutcome, outcome};
use crate::model::Records;
use crate::receipt::{Event, Receipt, ReceiptStatus};
use crate::rules::{v1, v3};
use crate::stateless::VerifiedTransaction;

/// Version 4 adds no transaction type.
pub fn tx_type_active(tx_type: TxType) -> bool {
    v3::tx_type_active(tx_type)
}

/// Version 4's payloads without the receipt result: the test-only version runs through here.
#[cfg(feature = "test-protocol-v2")]
pub(crate) fn run_payload(
    records: &Records,
    overlay: &mut StateOverlay<'_>,
    verified: &VerifiedTransaction,
    ctx: &BlockContext,
    meter: &mut Meter,
    events: &mut Vec<Event>,
    touched: &mut v1::Touched,
) -> Result<PayloadOutcome, AletheiaError> {
    run_payload_with(
        records, overlay, verified, ctx, meter, events, touched, &mut None,
    )
}

#[allow(clippy::too_many_arguments, reason = "the payload runner's context")]
fn run_payload_with(
    records: &Records,
    overlay: &mut StateOverlay<'_>,
    verified: &VerifiedTransaction,
    ctx: &BlockContext,
    meter: &mut Meter,
    events: &mut Vec<Event>,
    touched: &mut v1::Touched,
    data: &mut Option<CallData>,
) -> Result<PayloadOutcome, AletheiaError> {
    match &verified.transaction().body.payload {
        Payload::ContractDeploy(deploy) => outcome(contract::deploy(
            records, overlay, verified, deploy, ctx, meter, events, touched, data,
        )),
        Payload::ContractCall(call) => outcome(contract::call(
            records, overlay, verified, call, ctx, meter, events, touched, data,
        )),
        _ => v3::run_payload(records, overlay, verified, ctx, meter, events, touched),
    }
}

/// Version 1's transaction, with the contract result or abort in `return_data` (ADR-081):
/// a routine's result when the transaction succeeded, the aborting contract and error when a
/// contract's `ABORT` failed it, nothing otherwise.
pub fn apply_transaction(
    records: &Records,
    overlay: &mut StateOverlay<'_>,
    verified: &VerifiedTransaction,
    ctx: &BlockContext,
    index: u32,
) -> Result<(Receipt, v1::Touched), AletheiaError> {
    let mut data = None;
    let (mut receipt, touched) = v1::apply_transaction_with(
        records,
        overlay,
        verified,
        ctx,
        index,
        |records, overlay, verified, ctx, meter, events, touched| {
            run_payload_with(
                records, overlay, verified, ctx, meter, events, touched, &mut data,
            )
        },
    )?;
    let aborted = receipt.status == ReceiptStatus::FailedExecution
        && matches!(
            receipt.error(),
            Some(ErrorCode::VmContractAborted | ErrorCode::VmCallFailed)
        );
    receipt.return_data = match data {
        Some(CallData::Returned(bytes)) if receipt.status == ReceiptStatus::Success => bytes,
        Some(CallData::Aborted(bytes)) if aborted => bytes,
        _ => Vec::new(),
    };
    Ok((receipt, touched))
}

/// Version 3's balances: contract calls report theirs at run time.
pub fn touched_balances(tx: &VerifiedTransaction) -> Vec<(aletheia_core::Address, AssetId)> {
    v3::touched_balances(tx)
}

/// Version 3's end of block.
pub fn end_block(
    records: &Records,
    overlay: &mut StateOverlay<'_>,
    ctx: &BlockContext,
) -> Result<v1::Touched, AletheiaError> {
    v3::end_block(records, overlay, ctx)
}
