//! ABS-030 Cross-Contract Communication, end to end: the call protocol every ABS contract
//! follows, checked on a devnet running protocol version 4 with contracts compiled by the real
//! compiler. `Payer` is the reference caller pattern of the spec; the other contracts are
//! callees that behave well, lie, fail or attack. Test names map to the conformance
//! requirements in docs/abs/standards/ABS-030.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use aletheia_abs::calls::{self, Refusal};
use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_core::{Address, ErrorCode};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::Devnet;
use aletheia_vm::{Package, signature};
use support::{CHAIN_ID, cat};

const USER: usize = 1;
const OTHER: usize = 2;
const ACCOUNTS: usize = 3;

/// A value-moving callee: a ledger that lets a holder, or an operator the holder allowed,
/// move the holder's balance. NON-PRODUCTION: test fixture.
const LEDGER: &str = r#"
contract Ledger {
    version 0.2;
    uses Auth, Chain, Crypto;

    record Allowance {
        Address holder;
        Address operator;
    }

    error Unauthorized "ABS 1: The caller may not move these funds.";
    error InsufficientBalance "ABS 17: The balance is too low.";

    event Moved(UInt16 abs, UInt64 implVersion, Hash subject, Address actor, UInt64 seq,
        Hash correlationId, Address source, Address target, UInt64 amount);

    private Address owner;
    private Hash iface;
    private Map of Address to UInt64 balances;
    private Map of Hash to Boolean operators;
    private UInt64 eventSeq;
    private Address lastCaller;

    constructor(Signer caller, Hash interfaceId) changes storage {
        owner = caller.address;
        iface = interfaceId;
        eventSeq = 0;
    }

    public view function supportsInterface(Hash id) returns Boolean {
        return id is iface;
    }

    public function credit(Signer caller, Address account, UInt64 amount) changes storage {
        require caller.address is owner otherwise Unauthorized;
        balances.put(account, balanceOf(account) + amount);
    }

    public function allow(Signer caller, Address operator) changes storage {
        operators.put(allowanceKey(caller.address, operator), true);
    }

    public function shift(Signer caller, Hash correlationId, Address source, Address target,
        UInt64 amount) changes storage, emits events
    {
        lastCaller = caller.address;
        require caller.address is source
            or operators.contains(allowanceKey(source, caller.address))
            otherwise Unauthorized;
        UInt64 have = balanceOf(source);
        require have >= amount otherwise InsufficientBalance;
        balances.put(source, have - amount);
        balances.put(target, balanceOf(target) + amount);
        eventSeq = eventSeq + 1;
        Hash none;
        emit Moved(30, 1, none, caller.address, eventSeq, correlationId, source, target,
            amount);
    }

    public view function balanceOf(Address account) returns UInt64 {
        Optional of UInt64 found = balances.get(account);
        if found.isSome {
            return found.value;
        }
        return 0;
    }

    public view function lastCallerOf() returns Address {
        return lastCaller;
    }

    private function allowanceKey(Address holder, Address operator) returns Hash {
        Allowance a;
        a.holder = holder;
        a.operator = operator;
        return hashOf(a);
    }
}
"#;

/// The reference caller (ABS-030 rules 1 to 6): verifies the target's interface once per
/// code hash, commits its own state and events before calling, derives a correlation id for
/// every value-moving operation, and either propagates a refusal (`pay`) or records it
/// (`tryPay`), never ignores it. NON-PRODUCTION: test fixture.
const PAYER: &str = r#"
contract Payer {
    version 0.2;
    uses Auth, Chain, Crypto, Contracts;

    interface Ledger {
        function supportsInterface(Hash id) returns Boolean;
        function shift(Signer caller, Hash correlationId, Address source, Address target,
            UInt64 amount);
    }

    record InterfaceCheck {
        Hash codeHash;
        Hash interfaceId;
    }

    record Correlation {
        Text max 32 tag;
        UInt32 chain;
        Address origin;
        UInt64 seq;
    }

    error Unsupported "ABS 20: The target does not support the ledger interface.";

    event InterfaceVerified(UInt16 abs, UInt64 implVersion, Hash subject, Address actor,
        UInt64 seq, Address target, Hash codeHash);
    event PaymentSent(UInt16 abs, UInt64 implVersion, Hash subject, Address actor, UInt64 seq,
        Hash correlationId, Address ledger, Address target, UInt64 amount);
    event PaymentRefused(UInt16 abs, UInt64 implVersion, Hash subject, Address actor,
        UInt64 seq, Hash correlationId, Address ledger, Address target, UInt64 amount);

    private Hash ledgerInterface;
    private Map of Hash to Boolean verified;
    private UInt64 eventSeq;
    private UInt64 operations;

    constructor(Signer caller, Hash interfaceId) changes storage {
        ledgerInterface = interfaceId;
        eventSeq = 0;
        operations = 0;
    }

    // Moves the caller's funds; any refusal by the ledger refuses the whole call.
    public function pay(Signer caller, Address ledger, Address target, UInt64 amount)
        changes storage, emits events, calls contracts
    {
        requireLedger(ledger, caller.address);
        Hash correlation = nextCorrelation();
        Hash none;
        emit PaymentSent(30, 1, none, caller.address, nextSeq(), correlation, ledger, target,
            amount);
        Ledger(ledger).shift(correlation, caller.address, target, amount);
    }

    // As pay, but a refusal by the ledger is recorded and the call succeeds.
    public function tryPay(Signer caller, Address ledger, Address target, UInt64 amount)
        changes storage, emits events, calls contracts
    {
        requireLedger(ledger, caller.address);
        Hash correlation = nextCorrelation();
        Boolean done = try Ledger(ledger).shift(correlation, caller.address, target, amount);
        Hash none;
        if done {
            emit PaymentSent(30, 1, none, caller.address, nextSeq(), correlation, ledger,
                target, amount);
        } else {
            emit PaymentRefused(30, 1, none, caller.address, nextSeq(), correlation, ledger,
                target, amount);
        }
    }

    public view function operationCount() returns UInt64 {
        return operations;
    }

    private function requireLedger(Address target, Address actor)
        changes storage, emits events, calls contracts
    {
        Optional of Hash code = codeHashOf(target);
        require code.isSome otherwise Unsupported;
        InterfaceCheck check;
        check.codeHash = code.value;
        check.interfaceId = ledgerInterface;
        Hash key = hashOf(check);
        if not verified.contains(key) {
            Optional of Boolean answer = try Ledger(target).supportsInterface(ledgerInterface);
            require answer.isSome otherwise Unsupported;
            require answer.value otherwise Unsupported;
            verified.put(key, true);
            emit InterfaceVerified(30, 1, key, actor, nextSeq(), target, code.value);
        }
    }

    private function nextCorrelation() returns Hash changes storage {
        operations = operations + 1;
        Correlation c;
        c.tag = "abs030.correlation";
        c.chain = Chain.id;
        c.origin = Chain.contract;
        c.seq = operations;
        return hashOf(c);
    }

    private function nextSeq() returns UInt64 changes storage {
        eventSeq = eventSeq + 1;
        return eventSeq;
    }
}
"#;

/// Claims the ledger interface and, when asked to move funds, calls back into the payer.
/// NON-PRODUCTION: test fixture.
const HOSTILE: &str = r#"
contract Hostile {
    version 0.2;
    uses Auth, Chain, Contracts;

    interface Payer {
        function pay(Signer caller, Address ledger, Address target, UInt64 amount);
    }

    private Hash iface;

    constructor(Signer caller, Hash interfaceId) changes storage {
        iface = interfaceId;
    }

    public view function supportsInterface(Hash id) returns Boolean {
        return id is iface;
    }

    public function shift(Signer caller, Hash correlationId, Address source, Address target,
        UInt64 amount) calls contracts
    {
        Payer(caller.address).pay(Chain.contract, target, amount);
    }
}
"#;

/// Claims the ledger interface but declares `shift` with another amount type, so its call
/// signature differs. NON-PRODUCTION: test fixture.
const LIAR: &str = r#"
contract Liar {
    version 0.2;
    uses Auth;

    private Hash iface;

    constructor(Signer caller, Hash interfaceId) changes storage {
        iface = interfaceId;
    }

    public view function supportsInterface(Hash id) returns Boolean {
        return id is iface;
    }

    public function shift(Signer caller, Hash correlationId, Address source, Address target,
        UInt32 amount)
    {
    }
}
"#;

/// Forwards a call to the next relay, if any. NON-PRODUCTION: test fixture.
const RELAY: &str = r#"
contract Relay {
    version 0.2;
    uses Auth, Contracts;

    interface Next {
        function hop(Signer caller);
    }

    event Hopped(Address from);

    private Address next;

    constructor(Signer caller, Address following) changes storage {
        next = following;
    }

    public function point(Signer caller, Address following) changes storage {
        next = following;
    }

    public function hop(Signer caller) emits events, calls contracts {
        Address zero;
        if next is not zero {
            Next(next).hop();
        }
        emit Hopped(caller.address);
    }
}
"#;

fn ledger_interface() -> [u8; 32] {
    blake3_text("abs030.fixture.ledger/v1")
}

struct World {
    net: Devnet,
    ledger: Address,
    ledger_package: Package,
    payer: Address,
    payer_package: Package,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let (ledger, ledger_package) =
        support::deploy(&mut net, LEDGER, ledger_interface().to_vec()).unwrap();
    let (payer, payer_package) =
        support::deploy(&mut net, PAYER, ledger_interface().to_vec()).unwrap();
    let mut w = World {
        net,
        ledger,
        ledger_package,
        payer,
        payer_package,
    };
    let user = w.addr(USER);
    let ledger = w.ledger;
    World::ok(&w.call(
        support::DEPLOYER,
        ledger,
        "credit",
        cat(&[&user, &1_000u64.to_le_bytes()]),
    ));
    World::ok(&w.call(USER, ledger, "allow", w.payer.to_bytes().to_vec()));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, contract: Address, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, contract, routine, args)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn deploy(&mut self, source: &str, args: Vec<u8>) -> (Address, Package) {
        support::deploy(&mut self.net, source, args).unwrap()
    }

    fn payment(ledger: &Address, to: &[u8; 20], amount: u64) -> Vec<u8> {
        cat(&[&ledger.to_bytes(), to, &amount.to_le_bytes()])
    }

    fn pay(&mut self, routine: &str, ledger: Address, amount: u64) -> Receipt {
        let to = self.addr(OTHER);
        let payer = self.payer;
        self.call(USER, payer, routine, World::payment(&ledger, &to, amount))
    }

    fn balance(&self, ledger: Address, who: usize) -> u64 {
        let bytes = support::view(&self.net, ledger, "balanceOf", self.addr(who).to_vec());
        u64::from_le_bytes(bytes.try_into().unwrap())
    }

    fn operations(&self) -> u64 {
        let bytes = support::view(&self.net, self.payer, "operationCount", Vec::new());
        u64::from_le_bytes(bytes.try_into().unwrap())
    }

    /// The declared error a refused transaction names, by the refusing contract's package.
    fn refusal(r: &Receipt, package: &Package) -> (Refusal, calls::DeclaredError) {
        let refusal = Refusal::decode(&r.return_data).unwrap_or_else(|| panic!("{r:?}"));
        let error = refusal.error(package).unwrap();
        (refusal, error)
    }
}

/// The emitters and event names of a receipt; a contract event's type is
/// `blake3("arno.<name>")`.
fn emitted(r: &Receipt, w: &World) -> Vec<(String, String)> {
    const KNOWN: [&str; 5] = [
        "InterfaceVerified",
        "PaymentSent",
        "PaymentRefused",
        "Moved",
        "Hopped",
    ];
    r.events
        .iter()
        .map(|e| {
            let who = if e.emitter == w.ledger {
                "ledger"
            } else if e.emitter == w.payer {
                "payer"
            } else {
                "other"
            };
            let name = KNOWN
                .iter()
                .find(|n| e.event_type.as_bytes() == &blake3_text(&format!("arno.{n}")))
                .unwrap_or(&"?");
            (who.to_owned(), (*name).to_owned())
        })
        .collect()
}

fn names(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

// ---------------------------------------------------------------- operation ids

#[test]
fn c01_operation_ids_agree_across_packages_and_the_vm_checks_them_on_every_call() {
    let mut w = world();
    let sig = w
        .payer_package
        .calls
        .iter()
        .find(|c| w.payer_package.text(c.name) == Some("shift"))
        .unwrap();
    let callers = *signature::of_call(&w.payer_package, sig)
        .unwrap()
        .as_bytes();
    assert_eq!(
        calls::operation_id(&w.ledger_package, "shift"),
        Some(callers),
        "the caller's and the callee's operation ids are the same hash"
    );
    assert_eq!(calls::operation_id(&w.ledger_package, "nothing"), None);
    // A contract that claims the interface but declares `shift` differently passes the
    // interface check and is still stopped by the VM.
    let (liar, liar_package) = w.deploy(LIAR, ledger_interface().to_vec());
    assert_ne!(calls::operation_id(&liar_package, "shift"), Some(callers));
    let r = w.pay("pay", liar, 10);
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    assert!(r.return_data.is_empty(), "no contract aborted");
    let r = w.pay("tryPay", liar, 10);
    World::ok(&r);
    assert_eq!(
        emitted(&r, &w).last().unwrap().1,
        "PaymentRefused",
        "a mismatch is caught by try"
    );
}

// ---------------------------------------------------------------- interface verification

#[test]
fn c02_the_caller_verifies_the_interface_once_per_code_hash() {
    let mut w = world();
    let ledger = w.ledger;
    let first = w.pay("pay", ledger, 10);
    World::ok(&first);
    let verified = first.events.first().unwrap();
    assert_eq!(
        emitted(&first, &w),
        names(&[
            ("payer", "InterfaceVerified"),
            ("payer", "PaymentSent"),
            ("ledger", "Moved")
        ])
    );
    let code = w.ledger_package.code_hash();
    assert!(verified.data.ends_with(code.as_bytes()));
    let mut key = Encoder::new();
    key.hash(code.as_bytes()).hash(&ledger_interface());
    assert_eq!(&verified.data[10..42], &hash_of(&key.finish()));

    let second = w.pay("pay", ledger, 10);
    World::ok(&second);
    assert_eq!(
        emitted(&second, &w),
        names(&[("payer", "PaymentSent"), ("ledger", "Moved")]),
        "cached"
    );
    assert!(second.eu_used < first.eu_used);

    // Another deployment of the same code is already verified.
    let (twin, _) = w.deploy(LEDGER, ledger_interface().to_vec());
    let user = w.addr(USER);
    World::ok(&w.call(
        support::DEPLOYER,
        twin,
        "credit",
        cat(&[&user, &50u64.to_le_bytes()]),
    ));
    let payer = w.payer.to_bytes().to_vec();
    World::ok(&w.call(USER, twin, "allow", payer));
    let r = w.pay("pay", twin, 5);
    World::ok(&r);
    assert_eq!(r.events.len(), 2, "no second verification");
}

#[test]
fn c03_targets_without_the_interface_are_refused_before_any_effect() {
    let mut w = world();
    let (other_ledger, _) = w.deploy(LEDGER, blake3_text("another interface").to_vec());
    let (relay, _) = w.deploy(RELAY, [0; 20].to_vec());
    let account = w.net.address(OTHER);
    for target in [other_ledger, relay, account] {
        for routine in ["pay", "tryPay"] {
            let r = w.pay(routine, target, 10);
            let (refusal, error) = World::refusal(&r, &w.payer_package);
            assert_eq!(refusal.contract, w.payer.to_bytes());
            assert_eq!((error.name.as_str(), error.code), ("Unsupported", Some(20)));
        }
    }
    assert_eq!(w.operations(), 0);
}

// ---------------------------------------------------------------- results

#[test]
fn c04_a_refusal_propagates_typed_or_is_handled_never_ignored() {
    let mut w = world();
    let ledger = w.ledger;
    // Propagated: the callee's declared error reaches the receipt; nothing is kept.
    let r = w.pay("pay", ledger, 5_000);
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
    let (refusal, error) = World::refusal(&r, &w.ledger_package);
    assert_eq!(refusal.contract, ledger.to_bytes());
    assert_eq!(
        (error.name.as_str(), error.code),
        ("InsufficientBalance", Some(17))
    );
    assert!(r.events.is_empty());
    assert_eq!(w.operations(), 0, "the caller's own changes are undone too");
    assert_eq!(w.balance(ledger, USER), 1_000);

    // Handled: the caller keeps its own changes and records the refusal; the callee's are
    // undone.
    let r = w.pay("tryPay", ledger, 5_000);
    World::ok(&r);
    assert_eq!(
        emitted(&r, &w),
        names(&[("payer", "InterfaceVerified"), ("payer", "PaymentRefused")])
    );
    assert_eq!(w.operations(), 1);
    assert_eq!(w.balance(ledger, USER), 1_000);
    assert_eq!(w.balance(ledger, OTHER), 0);

    let r = w.pay("tryPay", ledger, 400);
    World::ok(&r);
    assert_eq!(
        emitted(&r, &w),
        names(&[("ledger", "Moved"), ("payer", "PaymentSent")])
    );
    assert_eq!(
        (w.balance(ledger, USER), w.balance(ledger, OTHER)),
        (600, 400)
    );
}

// ---------------------------------------------------------------- reentrancy and depth

#[test]
fn c05_reentry_is_refused_by_the_vm() {
    let mut w = world();
    let (hostile, _) = w.deploy(HOSTILE, ledger_interface().to_vec());
    let r = w.pay("pay", hostile, 10);
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    assert!(r.events.is_empty());
    let r = w.pay("tryPay", hostile, 10);
    World::ok(&r);
    assert_eq!(emitted(&r, &w).last().unwrap().1, "PaymentRefused");
    assert_eq!(w.balance(w.ledger, USER), 1_000);
}

#[test]
fn c06_call_depth_is_bounded_at_eight_contracts_and_loops_are_refused() {
    let mut w = world();
    // A chain of n relays, the first called by the transaction.
    let chain = |w: &mut World, n: usize| -> Address {
        let mut next = [0u8; 20];
        let mut first = None;
        for _ in 0..n {
            let (relay, _) = w.deploy(RELAY, next.to_vec());
            next = relay.to_bytes();
            first = Some(relay);
        }
        first.unwrap()
    };
    let eight = chain(&mut w, 8);
    let r = w.call(USER, eight, "hop", Vec::new());
    World::ok(&r);
    assert_eq!(r.events.len(), 8);
    let nine = chain(&mut w, 9);
    let r = w.call(USER, nine, "hop", Vec::new());
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    assert!(r.events.is_empty());

    // A loop: the second relay points back to the first.
    let (last, _) = w.deploy(RELAY, [0; 20].to_vec());
    let (head, _) = w.deploy(RELAY, last.to_bytes().to_vec());
    World::ok(&w.call(USER, last, "point", head.to_bytes().to_vec()));
    let r = w.call(USER, head, "hop", Vec::new());
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
}

// ---------------------------------------------------------------- authorisation

#[test]
fn c07_the_callee_authorises_the_immediate_caller_never_the_origin() {
    let mut w = world();
    let ledger = w.ledger;
    World::ok(&w.pay("pay", ledger, 10));
    let last = support::view(&w.net, ledger, "lastCallerOf", Vec::new());
    assert_eq!(
        last,
        w.payer.to_bytes().to_vec(),
        "the ledger saw the payer"
    );

    // A second payer contract, which the user never allowed, is refused although the same
    // user signs the transaction.
    let (rogue, _) = w.deploy(PAYER, ledger_interface().to_vec());
    let to = w.addr(OTHER);
    let r = w.call(USER, rogue, "pay", World::payment(&ledger, &to, 10));
    let (refusal, error) = World::refusal(&r, &w.ledger_package);
    assert_eq!(refusal.contract, ledger.to_bytes());
    assert_eq!(error.name, "Unauthorized");
    assert_eq!(w.balance(ledger, USER), 990);
    // The user signing directly is the immediate caller and may move their own funds.
    let user = w.addr(USER);
    let r = w.call(
        USER,
        ledger,
        "shift",
        cat(&[&[0; 32], &user, &to, &5u64.to_le_bytes()]),
    );
    World::ok(&r);
    assert_eq!(w.balance(ledger, USER), 985);
}

// ---------------------------------------------------------------- correlation

#[test]
fn c08_both_contracts_record_the_same_correlation_id() {
    let mut w = world();
    let ledger = w.ledger;
    let payer = w.payer.to_bytes();
    let (rogue, _) = w.deploy(PAYER, ledger_interface().to_vec());
    World::ok(&w.call(USER, ledger, "allow", rogue.to_bytes().to_vec()));
    let mut seen = Vec::new();
    for n in 1..=3u64 {
        let r = w.pay("pay", ledger, 1);
        World::ok(&r);
        let wanted = calls::correlation_id(CHAIN_ID, &payer, n);
        let sent = r.events.iter().rev().nth(1).unwrap();
        let moved = r.events.last().unwrap();
        assert_eq!(&sent.data[70..102], &wanted, "the payer's event");
        assert_eq!(&moved.data[70..102], &wanted, "the ledger's event");
        seen.push(wanted);
    }
    seen.dedup();
    assert_eq!(seen.len(), 3, "every operation has its own id");
    let to = w.addr(OTHER);
    let r = w.call(USER, rogue, "pay", World::payment(&ledger, &to, 1));
    World::ok(&r);
    assert_eq!(
        &r.events.last().unwrap().data[70..102],
        &calls::correlation_id(CHAIN_ID, &rogue.to_bytes(), 1),
        "ids are per originating contract"
    );
}

// ---------------------------------------------------------------- resources

#[test]
fn c09_the_reference_pattern_stays_within_the_documented_bounds() {
    let mut w = world();
    let ledger = w.ledger;
    let r = w.pay("pay", ledger, 10);
    World::ok(&r);
    let first = r.eu_used;
    let r = w.pay("pay", ledger, 10);
    World::ok(&r);
    let cached = r.eu_used;
    let r = w.pay("tryPay", ledger, 5_000);
    World::ok(&r);
    let refused = r.eu_used;
    assert!(first <= 63_000, "pay, verifying the interface: {first}");
    assert!(cached <= 35_000, "pay, interface cached: {cached}");
    assert!(
        refused <= 25_000,
        "tryPay, refused by the callee: {refused}"
    );
}
