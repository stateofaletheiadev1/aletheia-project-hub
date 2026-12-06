//! Contracts calling contracts (ADR-079, protocol version 4), end to end: Arno 0.2 sources
//! compiled by the real compiler, deployed and called by transactions on a devnet upgraded to
//! version 4. Every block also passes the supply check, including coins moved between
//! contracts at run time.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use aletheia_core::monetary::{Attachment, ContractCall, ContractDeploy};
use aletheia_core::{AceEncode, Address, AssetId, ErrorCode, Payload};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT};

const USER: usize = 0;

/// Adds amounts up to 100; remembers who added last. Its `Signer` is whoever called it.
const COUNTER: &str = r#"
contract Counter {
    version 0.2;
    uses Auth;

    error TooBig "The amount is above 100.";
    event Added(Address by, UInt64 amount);

    private UInt64 total;

    public function add(Signer caller, UInt64 amount) changes storage, emits events {
        require amount <= 100 otherwise TooBig;
        total = total + amount;
        emit Added(caller.address, amount);
    }

    public view function get() returns UInt64 {
        return total;
    }
}
"#;

/// Calls a counter, with and without `try`.
const RELAY: &str = r#"
contract Relay {
    version 0.2;
    uses Auth, Chain, Contracts;

    interface Counter {
        function add(Signer caller, UInt64 amount);
        function get() returns UInt64;
    }

    // The same counter declared with the wrong result type.
    interface WrongCounter {
        function get() returns UInt128;
    }

    event Relayed(UInt64 total);
    event Tried(Boolean ok);
    event Probed(Boolean found, Address me, UInt32 chain);

    private UInt64 attempts;

    public function relay(Signer caller, Address counter, UInt64 amount)
        changes storage, emits events, calls contracts
    {
        attempts = attempts + 1;
        Counter c = Counter(counter);
        c.add(amount);
        emit Relayed(c.get());
    }

    public function attempt(Signer caller, Address counter, UInt64 amount)
        changes storage, emits events, calls contracts
    {
        attempts = attempts + 1;
        Boolean ok = try Counter(counter).add(amount);
        emit Tried(ok);
    }

    public function probe(Signer caller, Address counter) emits events, calls contracts {
        Optional of UInt128 found = try WrongCounter(counter).get();
        emit Probed(found.isSome, Chain.contract, Chain.id);
    }
}
"#;

/// Calls itself through its own address: refused unless the routine is `reentrant`, and
/// never deeper than eight contracts.
const LOOP: &str = r#"
contract Loop {
    version 0.2;
    uses Auth, Chain, Contracts;

    interface Self {
        function down(Signer caller, UInt64 n);
        function plain(Signer caller, UInt64 n);
    }

    public reentrant function down(Signer caller, UInt64 n) calls contracts {
        if n > 0 {
            Self(Chain.contract).down(n - 1);
        }
    }

    public function plain(Signer caller, UInt64 n) calls contracts {
        if n > 0 {
            Self(Chain.contract).plain(n - 1);
        }
    }
}
"#;

/// Keeps what it is given, refusing gifts under 1 AEY.
const BANK: &str = r#"
contract Bank {
    version 0.2;
    uses Auth, Coins;

    error TooSmall "Deposits start at 1 AEY.";

    private Vault of AEY funds;

    public function deposit(Signer from, Coins of AEY payment) changes storage, receives coins {
        require payment.value >= 1000000000000000000 otherwise TooSmall;
        funds.deposit(move payment);
    }
}
"#;

/// Passes the coins it receives straight on to a bank.
const PAYER: &str = r#"
contract Payer {
    version 0.2;
    uses Auth, Coins, Contracts;

    interface Bank {
        function deposit(Signer from, Coins of AEY payment);
    }

    public function pay(Signer caller, Address bank, Coins of AEY payment)
        receives coins, sends coins, calls contracts
    {
        Bank(bank).deposit(move payment);
    }
}
"#;

fn compile(source: &str) -> Vec<u8> {
    aletheia_arno::compile(&aletheia_arno::SourceFile::new("x.arno", source)).unwrap()
}

fn submit(net: &mut Devnet, payload: Payload, eu_limit: u64) -> Receipt {
    let nonce = net.next_nonce(USER);
    let mut body = net.body(USER, nonce, payload);
    body.fee.eu_limit = eu_limit;
    body.fee.max_fee = u128::from(eu_limit);
    let tx = net.sign(USER, body);
    let (_, executed) = net.produce(vec![tx]).expect("the block is valid");
    executed.receipts[0].clone()
}

fn deploy(net: &mut Devnet, source: &str) -> Result<Address, Box<Receipt>> {
    let package = compile(source);
    let code_hash = aletheia_vm::Package::from_bytes(&package)
        .unwrap()
        .code_hash();
    let nonce = net.next_nonce(USER);
    let receipt = submit(
        net,
        Payload::ContractDeploy(Box::new(ContractDeploy {
            package,
            args: Vec::new(),
            attach: None,
        })),
        2_000_000,
    );
    if receipt.status != ReceiptStatus::Success {
        return Err(Box::new(receipt));
    }
    Ok(aletheia_crypto::address::contract_account(
        &net.network,
        &net.address(USER),
        nonce,
        &code_hash,
    ))
}

fn call(contract: Address, routine: &str, args: Vec<u8>, attach: Option<u128>) -> Payload {
    Payload::ContractCall(Box::new(ContractCall {
        contract,
        routine: routine.to_owned(),
        args,
        attach: attach.map(|amount| Attachment {
            asset: AssetId::AEY,
            amount,
        }),
    }))
}

/// The part of the fee paid in AEY (devnet fees may be paid in ALnT).
fn aey_fee(receipt: &Receipt) -> u128 {
    if receipt.fee_asset == AssetId::AEY {
        receipt.fee_amount
    } else {
        0
    }
}

fn args(address: &Address, amount: u64) -> Vec<u8> {
    let mut out = address.to_ace_bytes();
    out.extend(amount.to_ace_bytes());
    out
}

/// A devnet running protocol version 4 from height 2.
fn upgraded() -> Devnet {
    let mut net = Devnet::new(3, 100 * ONE_AEY, 10_000 * ONE_ALNT);
    net.schedule_upgrade(2, 2);
    net.schedule_upgrade(3, 2);
    net.schedule_upgrade(4, 2);
    let to = net.address(1);
    let first = net.transfer(USER, 0, to, AssetId::AEY, 1);
    net.produce(vec![first]).unwrap();
    net
}

struct World {
    net: Devnet,
    counter: Address,
    relay: Address,
}

fn world() -> World {
    let mut net = upgraded();
    let counter = deploy(&mut net, COUNTER).unwrap();
    let relay = deploy(&mut net, RELAY).unwrap();
    World {
        net,
        counter,
        relay,
    }
}

/// The value of the last event the relay emitted in `receipt`.
fn relayed(receipt: &Receipt, relay: &Address) -> Vec<u8> {
    receipt
        .events
        .iter()
        .rev()
        .find(|e| e.emitter == *relay)
        .expect("the relay emitted an event")
        .data
        .clone()
}

#[test]
fn format_2_packages_deploy_only_from_version_4() {
    let mut net = Devnet::new(3, 100 * ONE_AEY, 10_000 * ONE_ALNT);
    // Plain contracts still compile to format 1 under Arno 0.2.
    let counter = aletheia_vm::Package::from_bytes(&compile(COUNTER)).unwrap();
    assert_eq!(counter.format, aletheia_vm::package::FORMAT_VERSION);
    let relay = aletheia_vm::Package::from_bytes(&compile(RELAY)).unwrap();
    assert_eq!(relay.format, aletheia_vm::package::FORMAT_VERSION_2);

    let refused = deploy(&mut net, RELAY).unwrap_err();
    assert_eq!(
        refused.error(),
        Some(ErrorCode::VmVerifyFailed),
        "{refused:?}"
    );
    // Committed with block 2 (still version 1, where the format-1 counter deploys); version 4
    // runs from block 3.
    net.schedule_upgrade(2, 3);
    net.schedule_upgrade(3, 3);
    net.schedule_upgrade(4, 3);
    deploy(&mut net, COUNTER).unwrap();
    deploy(&mut net, RELAY).unwrap();
}

#[test]
fn a_call_runs_the_callee_as_the_calling_contract() {
    let World {
        mut net,
        counter,
        relay,
    } = world();
    let r = submit(
        &mut net,
        call(relay, "relay", args(&counter, 5), None),
        2_000_000,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    // The callee's event comes first, at the point of the call, from the callee.
    assert_eq!(r.events.len(), 2, "{:?}", r.events);
    assert_eq!(r.events[0].emitter, counter);
    let mut added = relay.to_ace_bytes();
    added.extend(5u64.to_ace_bytes());
    assert_eq!(r.events[0].data, added, "the callee's Signer is the relay");
    assert_eq!(r.events[1].emitter, relay);
    assert_eq!(relayed(&r, &relay), 5u64.to_ace_bytes());

    let r = submit(
        &mut net,
        call(relay, "relay", args(&counter, 7), None),
        2_000_000,
    );
    assert_eq!(relayed(&r, &relay), 12u64.to_ace_bytes());
}

#[test]
fn a_failed_callee_fails_the_caller_and_undoes_both() {
    let World {
        mut net,
        counter,
        relay,
    } = world();
    let r = submit(
        &mut net,
        call(relay, "relay", args(&counter, 101), None),
        2_000_000,
    );
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    assert!(r.events.is_empty());
    let r = submit(
        &mut net,
        call(relay, "relay", args(&counter, 1), None),
        2_000_000,
    );
    assert_eq!(
        relayed(&r, &relay),
        1u64.to_ace_bytes(),
        "nothing of the failed call stayed"
    );

    // A target that is not a contract is a failed call too.
    let nobody = net.address(2);
    let r = submit(
        &mut net,
        call(relay, "relay", args(&nobody, 1), None),
        2_000_000,
    );
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
}

#[test]
fn try_turns_a_failed_call_into_a_value() {
    let World {
        mut net,
        counter,
        relay,
    } = world();
    let r = submit(
        &mut net,
        call(relay, "attempt", args(&counter, 101), None),
        2_000_000,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(r.events.len(), 1, "the refused callee left no event");
    assert_eq!(relayed(&r, &relay), vec![0]);

    let r = submit(
        &mut net,
        call(relay, "attempt", args(&counter, 3), None),
        2_000_000,
    );
    assert_eq!(relayed(&r, &relay), vec![1]);
    let nobody = net.address(2);
    let r = submit(
        &mut net,
        call(relay, "attempt", args(&nobody, 3), None),
        2_000_000,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(relayed(&r, &relay), vec![0]);

    let r = submit(
        &mut net,
        call(relay, "relay", args(&counter, 0), None),
        2_000_000,
    );
    assert_eq!(
        relayed(&r, &relay),
        3u64.to_ace_bytes(),
        "only the successful try added"
    );
}

#[test]
fn a_signature_that_does_not_match_is_refused_and_can_be_probed() {
    let World {
        mut net,
        counter,
        relay,
    } = world();
    let r = submit(
        &mut net,
        call(relay, "probe", counter.to_ace_bytes(), None),
        2_000_000,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let data = relayed(&r, &relay);
    assert_eq!(data[0], 0, "UInt128 get() does not match UInt64 get()");
    assert_eq!(
        &data[1..21],
        relay.to_ace_bytes().as_slice(),
        "Chain.contract"
    );
    assert_eq!(
        &data[21..25],
        net.network.chain_id().get().to_ace_bytes().as_slice(),
        "Chain.id"
    );
}

#[test]
fn reentry_needs_reentrant_and_the_stack_stops_at_eight() {
    let mut net = upgraded();
    let looped = deploy(&mut net, LOOP).unwrap();
    let n = |n: u64| n.to_ace_bytes();

    let r = submit(&mut net, call(looped, "plain", n(0), None), 2_000_000);
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let r = submit(&mut net, call(looped, "plain", n(1), None), 2_000_000);
    assert_eq!(
        r.error(),
        Some(ErrorCode::VmCallFailed),
        "not reentrant: {r:?}"
    );

    // `down(n)` puts n + 1 contracts on the stack.
    let r = submit(&mut net, call(looped, "down", n(7), None), 5_000_000);
    assert_eq!(r.status, ReceiptStatus::Success, "eight deep: {r:?}");
    let r = submit(&mut net, call(looped, "down", n(8), None), 5_000_000);
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "nine deep: {r:?}");
}

#[test]
fn coins_move_with_the_call_and_back_when_it_fails() {
    let mut net = upgraded();
    let bank = deploy(&mut net, BANK).unwrap();
    let payer = deploy(&mut net, PAYER).unwrap();
    let aey = |net: &Devnet, a: &Address| net.balance(a, AssetId::AEY).available;
    let user = net.address(USER);

    let before = aey(&net, &user);
    let r = submit(
        &mut net,
        call(payer, "pay", bank.to_ace_bytes(), Some(2 * ONE_AEY)),
        2_000_000,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert_eq!(aey(&net, &bank), 2 * ONE_AEY);
    assert_eq!(aey(&net, &payer), 0);
    assert_eq!(aey(&net, &user), before - 2 * ONE_AEY - aey_fee(&r));

    let before = aey(&net, &user);
    let r = submit(
        &mut net,
        call(payer, "pay", bank.to_ace_bytes(), Some(ONE_AEY / 2)),
        2_000_000,
    );
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    assert_eq!(aey(&net, &bank), 2 * ONE_AEY, "the refused deposit undone");
    assert_eq!(aey(&net, &payer), 0);
    assert_eq!(
        aey(&net, &user),
        before - aey_fee(&r),
        "only the fee was kept"
    );
}

#[test]
fn the_callee_runs_on_the_callers_eu() {
    let World {
        mut net,
        counter,
        relay,
    } = world();
    // The first call creates storage keys; later identical calls cost the same.
    submit(
        &mut net,
        call(relay, "relay", args(&counter, 1), None),
        2_000_000,
    );
    let r = submit(
        &mut net,
        call(relay, "relay", args(&counter, 1), None),
        2_000_000,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    let full = r.eu_used;
    assert!(
        full > 2 * aletheia_vm::cost::CONTRACT_CALL,
        "two calls, each with a code load: {full}"
    );
    let r = submit(
        &mut net,
        call(relay, "relay", args(&counter, 1), None),
        full - 1,
    );
    assert_eq!(r.status, ReceiptStatus::OutOfEu, "{r:?}");
}

/// ADR-081: a contract call's receipt carries its result, or the aborting contract and error.
#[test]
fn receipts_carry_results_and_the_aborting_contract() {
    let World {
        mut net,
        counter,
        relay,
    } = world();
    let r = submit(
        &mut net,
        call(relay, "relay", args(&counter, 5), None),
        2_000_000,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert!(r.return_data.is_empty(), "an entry routine returns nothing");

    // A view called by a transaction (or simulated) returns its result.
    let r = submit(&mut net, call(counter, "get", Vec::new(), None), 2_000_000);
    assert_eq!(r.return_data, 5u64.to_ace_bytes());

    // The counter's own ABORT: its address and error 0 (TooBig).
    let r = submit(
        &mut net,
        call(counter, "add", 101u64.to_ace_bytes(), None),
        2_000_000,
    );
    assert_eq!(r.error(), Some(ErrorCode::VmContractAborted), "{r:?}");
    let mut expected = counter.to_ace_bytes();
    expected.extend(0u16.to_ace_bytes());
    assert_eq!(r.return_data, expected);

    // Through the relay the failure is VM_CALL_FAILED, but the receipt still names the
    // counter and its error.
    let r = submit(
        &mut net,
        call(relay, "relay", args(&counter, 101), None),
        2_000_000,
    );
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    assert_eq!(r.return_data, expected);

    // A failure caught by try leaves nothing; nor does a failure that is not an ABORT.
    let r = submit(
        &mut net,
        call(relay, "attempt", args(&counter, 101), None),
        2_000_000,
    );
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert!(r.return_data.is_empty());
    let r = submit(
        &mut net,
        call(relay, "relay", args(&relay, 1), None),
        2_000_000,
    );
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    assert!(r.return_data.is_empty(), "{r:?}");
}

/// Before version 4 receipts keep empty return data, as they always had.
#[test]
fn receipts_before_version_4_keep_empty_return_data() {
    let mut net = Devnet::new(3, 100 * ONE_AEY, 10_000 * ONE_ALNT);
    let counter = deploy(&mut net, COUNTER).unwrap();
    let r = submit(&mut net, call(counter, "get", Vec::new(), None), 2_000_000);
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    assert!(r.return_data.is_empty());
    let r = submit(
        &mut net,
        call(counter, "add", 101u64.to_ace_bytes(), None),
        2_000_000,
    );
    assert_eq!(r.error(), Some(ErrorCode::VmContractAborted), "{r:?}");
    assert!(r.return_data.is_empty());
}
