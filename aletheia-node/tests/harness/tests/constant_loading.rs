//! UInt128 constants of 2^127 or more (ADR-082), end to end on a devnet: under versions 1 to 3
//! such a constant raises `VM_INTERNAL` exactly as before, so history replays unchanged; from
//! version 4 it loads as itself. The package is hand-built from compiler output, as the
//! compiler itself refuses such literals (A5033).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use aletheia_core::monetary::{ContractCall, ContractDeploy};
use aletheia_core::{AceEncode, Address, AssetId, ErrorCode, Payload};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT};
use aletheia_vm::{Constant, Package};

const USER: usize = 0;
const EU: u64 = 2_000_000;

const SOURCE: &str = "contract Wide { version 0.1;\n\
    public view function top() returns UInt128 {\n\
      return 170141183460469231731687303715884105727;\n\
    }\n\
    public view function small() returns UInt128 {\n\
      return 70000;\n\
    } }";

/// The contract with its one large constant replaced by `value`.
fn package(value: u128) -> Vec<u8> {
    let compiled =
        aletheia_arno::compile(&aletheia_arno::SourceFile::new("wide.arno", SOURCE)).unwrap();
    let mut p = Package::from_bytes(&compiled).unwrap();
    for c in &mut p.constants {
        if let Constant::Int(v) = c
            && *v == u128::MAX >> 1
        {
            *v = value;
        }
    }
    p.to_bytes()
}

fn signed(net: &Devnet, payload: Payload) -> aletheia_core::SignedTransaction {
    let nonce = net.next_nonce(USER);
    let mut body = net.body(USER, nonce, payload);
    body.fee.eu_limit = EU;
    body.fee.max_fee = u128::from(EU);
    net.sign(USER, body)
}

fn submit(net: &mut Devnet, payload: Payload) -> Receipt {
    let tx = signed(net, payload);
    let (_, executed) = net.produce(vec![tx]).expect("the block is valid");
    executed.receipts[0].clone()
}

fn deploy(net: &mut Devnet, bytes: Vec<u8>) -> Address {
    let code_hash = Package::from_bytes(&bytes).unwrap().code_hash();
    let nonce = net.next_nonce(USER);
    let r = submit(
        net,
        Payload::ContractDeploy(Box::new(ContractDeploy {
            package: bytes,
            args: Vec::new(),
            attach: None,
        })),
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    aletheia_crypto::address::contract_account(&net.network, &net.address(USER), nonce, &code_hash)
}

fn call(contract: Address, routine: &str) -> Payload {
    Payload::ContractCall(Box::new(ContractCall {
        contract,
        routine: routine.to_owned(),
        args: Vec::new(),
        attach: None,
    }))
}

fn devnet() -> Devnet {
    let mut net = Devnet::new(3, 100 * ONE_AEY, 10_000 * ONE_ALNT);
    let to = net.address(1);
    let first = net.transfer(USER, 0, to, AssetId::AEY, 1);
    net.produce(vec![first]).unwrap();
    net
}

#[test]
fn from_version_4_a_constant_of_2_pow_127_or_more_loads_as_itself() {
    let mut net = devnet();
    net.schedule_upgrade(2, 3);
    net.schedule_upgrade(3, 3);
    net.schedule_upgrade(4, 3);
    for wide in [1u128 << 127, u128::MAX] {
        let at = deploy(&mut net, package(wide));
        let r = submit(&mut net, call(at, "top"));
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
        assert_eq!(r.return_data, wide.to_ace_bytes());
        let r = submit(&mut net, call(at, "small"));
        assert_eq!(r.return_data, 70_000u128.to_ace_bytes());
    }
}

#[test]
fn before_version_4_the_constant_loads_exactly_as_it_always_did() {
    let mut net = devnet();
    let at = deploy(&mut net, package(1 << 127));
    // A constant below 2^127 in the same contract runs normally.
    let r = submit(&mut net, call(at, "small"));
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    // The wide one raises the fail-stop it always raised: no block can hold such a call, so
    // no block of versions 1 to 3 replays differently. Nodes keep such contracts out of
    // their pools by admission policy until version 4.
    let tx = signed(&net, call(at, "top"));
    let error = net.produce(vec![tx]).unwrap_err();
    assert_eq!(error.code(), ErrorCode::VmInternal);
    assert!(error.is_fail_stop());
}
