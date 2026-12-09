//! Devnet plumbing shared by the ABS standard suites: a chain running protocol version 4,
//! signed transactions, deployments, reads through simulation and the contract error a
//! refused call names (ADR-081). NON-PRODUCTION: test support only.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use aletheia_core::monetary::{ContractCall, ContractDeploy};
use aletheia_core::{Address, ErrorCode, Payload};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, GENESIS_TIME_MS, ONE_AEY, ONE_ALNT, SLOT_MS};
use aletheia_vm::Package;

pub(crate) const DEPLOYER: usize = 0;
pub(crate) const EU: u64 = 20_000_000;
pub(crate) const CHAIN_ID: u32 = 7771;

/// A funded devnet with `accounts` accounts, running protocol version 4 from height 2.
pub(crate) fn upgraded(accounts: usize) -> Devnet {
    upgrade(Devnet::new(
        accounts,
        100 * ONE_AEY,
        1_000_000_000 * ONE_ALNT,
    ))
}

/// As `upgraded`, with `extra` appended to the genesis file (a `[monetary]` section, say).
pub(crate) fn upgraded_with_genesis(accounts: usize, extra: &str) -> Devnet {
    upgrade(Devnet::with_genesis_extra(
        accounts,
        100 * ONE_AEY,
        1_000_000_000 * ONE_ALNT,
        extra,
    ))
}

fn upgrade(mut net: Devnet) -> Devnet {
    net.schedule_upgrade(2, 2);
    net.schedule_upgrade(3, 2);
    net.schedule_upgrade(4, 2);
    let to = net.address(1);
    let first = net.transfer(DEPLOYER, 0, to, aletheia_core::AssetId::AEY, 1);
    net.produce(vec![first]).unwrap();
    net
}

pub(crate) fn source(relative: &str) -> String {
    std::fs::read_to_string(aletheia_abs::abs_dir().join(relative)).unwrap()
}

pub(crate) fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn signed(net: &Devnet, from: usize, payload: Payload) -> aletheia_core::SignedTransaction {
    let nonce = net.next_nonce(from);
    let mut body = net.body(from, nonce, payload);
    body.fee.eu_limit = EU;
    body.fee.max_fee = u128::from(EU);
    // Valid from the next slot for the default span, so tests that skip days of slots still
    // sign.
    let next = net.next_slot().get();
    body.valid_from_slot = aletheia_core::Slot::new(next);
    body.expiry_slot = aletheia_core::Slot::new(next + 7_000);
    net.sign(from, body)
}

/// Signs and executes one transaction in its own block.
pub(crate) fn submit(net: &mut Devnet, from: usize, payload: Payload) -> Receipt {
    let tx = signed(net, from, payload);
    let (_, executed) = net.produce(vec![tx]).expect("the block is valid");
    executed.receipts[0].clone()
}

/// As `submit`; also the transaction's id, which a native operation is known by.
pub(crate) fn submit_with_id(
    net: &mut Devnet,
    from: usize,
    payload: Payload,
) -> (Receipt, [u8; 32]) {
    let tx = signed(net, from, payload);
    let id = *tx.body.tx_id(&net.network).hash().as_bytes();
    let (_, executed) = net.produce(vec![tx]).expect("the block is valid");
    (executed.receipts[0].clone(), id)
}

fn contract_call(contract: Address, routine: &str, args: Vec<u8>) -> Payload {
    Payload::ContractCall(Box::new(ContractCall {
        contract,
        routine: routine.to_owned(),
        args,
        attach: None,
    }))
}

pub(crate) fn call(
    net: &mut Devnet,
    from: usize,
    contract: Address,
    routine: &str,
    args: Vec<u8>,
) -> Receipt {
    submit(net, from, contract_call(contract, routine, args))
}

/// Runs a routine as the next block's first transaction without committing it.
pub(crate) fn simulate(net: &Devnet, contract: Address, routine: &str, args: Vec<u8>) -> Receipt {
    let tx = signed(net, DEPLOYER, contract_call(contract, routine, args));
    net.simulate(&tx).unwrap()
}

/// A view's result; panics if the view refuses.
pub(crate) fn view(net: &Devnet, contract: Address, routine: &str, args: Vec<u8>) -> Vec<u8> {
    let r = simulate(net, contract, routine, args);
    assert_eq!(r.status, ReceiptStatus::Success, "view {routine}: {r:?}");
    r.return_data
}

/// Compiles and deploys `source`; the contract's address and package, or the refusal.
pub(crate) fn deploy(
    net: &mut Devnet,
    source: &str,
    args: Vec<u8>,
) -> Result<(Address, Package), Box<Receipt>> {
    let bytes = aletheia_abs::compile("contract.arno", source).unwrap();
    let package = Package::from_bytes(&bytes).unwrap();
    let nonce = net.next_nonce(DEPLOYER);
    let r = submit(
        net,
        DEPLOYER,
        Payload::ContractDeploy(Box::new(ContractDeploy {
            package: bytes,
            args,
            attach: None,
        })),
    );
    if r.status != ReceiptStatus::Success {
        return Err(Box::new(r));
    }
    let at = aletheia_crypto::address::contract_account(
        &net.network,
        &net.address(DEPLOYER),
        nonce,
        &package.code_hash(),
    );
    Ok((at, package))
}

/// The declared error a refused call names: the receipt's return data holds the aborting
/// contract and the error's index in its package (ADR-081).
pub(crate) fn error_name(package: &Package, contract: Option<&Address>, r: &Receipt) -> String {
    assert_eq!(r.error(), Some(ErrorCode::VmContractAborted), "{r:?}");
    assert_eq!(r.return_data.len(), 22, "{r:?}");
    if let Some(contract) = contract {
        assert_eq!(&r.return_data[..20], &contract.to_bytes());
    }
    let index = u16::from_le_bytes([r.return_data[20], r.return_data[21]]);
    let error = &package.errors[usize::from(index)];
    package.text(error.name).unwrap().to_owned()
}

/// The protocol time, in milliseconds, of the next block.
pub(crate) fn next_block_ms(net: &Devnet) -> u64 {
    GENESIS_TIME_MS + net.next_slot().get() * SLOT_MS
}
