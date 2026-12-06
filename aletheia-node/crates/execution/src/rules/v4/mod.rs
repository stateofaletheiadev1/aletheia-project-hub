//! Protocol version 4: version 3 plus contract-to-contract calls (ADR-079). Packages of
//! format 2 deploy, `XCALL`/`XTRY` reach other contracts, and contracts can read the chain id,
//! their own address and other contracts' code hashes. Every version-3 behaviour is reused
//! unchanged; only the contract rule is version 4's own.

pub mod contract;

use aletheia_core::{AletheiaError, AssetId, Payload, TxType};
use aletheia_state::StateOverlay;

use crate::context::{BlockContext, Meter, PayloadOutcome, outcome};
use crate::model::Records;
use crate::receipt::{Event, Receipt};
use crate::rules::{v1, v3};
use crate::stateless::VerifiedTransaction;

/// Version 4 adds no transaction type.
pub fn tx_type_active(tx_type: TxType) -> bool {
    v3::tx_type_active(tx_type)
}

pub(crate) fn run_payload(
    records: &Records,
    overlay: &mut StateOverlay<'_>,
    verified: &VerifiedTransaction,
    ctx: &BlockContext,
    meter: &mut Meter,
    events: &mut Vec<Event>,
    touched: &mut v1::Touched,
) -> Result<PayloadOutcome, AletheiaError> {
    match &verified.transaction().body.payload {
        Payload::ContractDeploy(deploy) => outcome(contract::deploy(
            records, overlay, verified, deploy, ctx, meter, events, touched,
        )),
        Payload::ContractCall(call) => outcome(contract::call(
            records, overlay, verified, call, ctx, meter, events, touched,
        )),
        _ => v3::run_payload(records, overlay, verified, ctx, meter, events, touched),
    }
}

pub fn apply_transaction(
    records: &Records,
    overlay: &mut StateOverlay<'_>,
    verified: &VerifiedTransaction,
    ctx: &BlockContext,
    index: u32,
) -> Result<(Receipt, v1::Touched), AletheiaError> {
    v1::apply_transaction_with(records, overlay, verified, ctx, index, run_payload)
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
