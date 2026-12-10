//! Topics on contract events (ADR-083), end to end on a devnet: from version 4 a contract's
//! event carries the topics derived from its declared topic fields, in the receipt the block
//! commits to; the event type and data are what they were without topics.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use aletheia_core::monetary::{ContractCall, ContractDeploy};
use aletheia_core::{AssetId, Hash32, Payload};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT};
use aletheia_vm::Package;

const USER: usize = 0;
const EU: u64 = 2_000_000;

const SOURCE: &str = "contract Ledger {
    version 0.2;
    uses Auth;
    event Paid(Address payee, UInt128 amount, Hash invoice) topics payee, invoice;
    public function pay(Signer caller, Address payee, Hash invoice) emits events {
        emit Paid(payee, 250, invoice);
    }
}";

fn submit(net: &mut Devnet, payload: Payload) -> Receipt {
    let nonce = net.next_nonce(USER);
    let mut body = net.body(USER, nonce, payload);
    body.fee.eu_limit = EU;
    body.fee.max_fee = u128::from(EU);
    let tx = net.sign(USER, body);
    let (_, executed) = net.produce(vec![tx]).expect("the block is valid");
    executed.receipts[0].clone()
}

#[test]
fn from_version_4_a_contract_event_carries_its_declared_topics() {
    let mut net = Devnet::new(3, 100 * ONE_AEY, 10_000 * ONE_ALNT);
    net.schedule_upgrade(2, 2);
    net.schedule_upgrade(3, 2);
    net.schedule_upgrade(4, 2);
    let to = net.address(1);
    let first = net.transfer(USER, 0, to, AssetId::AEY, 1);
    net.produce(vec![first]).unwrap();

    let bytes = aletheia_arno::compile(&aletheia_arno::SourceFile::new("l.arno", SOURCE)).unwrap();
    let code_hash = Package::from_bytes(&bytes).unwrap().code_hash();
    let nonce = net.next_nonce(USER);
    let r = submit(
        &mut net,
        Payload::ContractDeploy(Box::new(ContractDeploy {
            package: bytes,
            args: Vec::new(),
            attach: None,
        })),
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let contract = aletheia_crypto::address::contract_account(
        &net.network,
        &net.address(USER),
        nonce,
        &code_hash,
    );

    let payee = net.address(2);
    let invoice = [0x5a; 32];
    let mut args = payee.as_bytes().to_vec();
    args.extend(invoice);
    let r = submit(
        &mut net,
        Payload::ContractCall(Box::new(ContractCall {
            contract,
            routine: "pay".to_owned(),
            args,
            attach: None,
        })),
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let event = &r.events[0];
    assert_eq!(event.emitter, contract);
    assert_eq!(
        event.topics,
        vec![payee.to_word(), Hash32::from_bytes(invoice)],
        "the payee as a 32-byte word, as native transfers write it, then the invoice"
    );
    let mut data = payee.as_bytes().to_vec();
    data.extend(250u128.to_le_bytes());
    data.extend(invoice);
    assert_eq!(event.data, data, "every field is still in the data");
}
