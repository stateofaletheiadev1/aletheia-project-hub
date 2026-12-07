//! ABS-002 National Currency (AEY), end to end: `Abs002NationalCurrency.arno`, the ABS-014
//! registry its monetary roles live in, and the ABS-029 oracle its settlements and reserves are
//! attested on, compiled by the real compiler and driven by signed transactions on a devnet
//! running protocol version 4. Orders, accounts, providers and native transaction ids are
//! synthetic. Test names map to the conformance requirements in docs/abs/standards/ABS-002.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use std::collections::BTreeMap;

use aletheia_abs::calls::Refusal;
use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::{AceReader, Address, ErrorCode, Hash32};
use aletheia_crypto::{Ed25519SigningKey, Secret};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const PROPOSER: usize = 4;
const APPROVER_A: usize = 5;
const APPROVER_B: usize = 6;
const APPROVER_C: usize = 7;
const EXECUTOR: usize = 8;
const TREASURY: usize = 9;
const RESERVE: usize = 10;
const OUTSIDER: usize = 11;
const RELAYER: usize = 12;
const ACCOUNTS: usize = 13;

const WINDOW: u64 = 20;
const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 86_400_000;
const ONE_AEY: u128 = 1_000_000_000_000_000_000;
const OPENING: u128 = 10_000 * ONE_AEY;
const CEILING: u128 = 1_000 * ONE_AEY;
const TIMELOCK: u64 = DAY_MS;

const ISSUE: u16 = 0;
const DESTROY: u16 = 1;

const PROPOSED: u16 = 0;
const APPROVED: u16 = 1;
const EXECUTED: u16 = 2;
const SETTLED: u16 = 3;
const CANCELLED: u16 = 4;

const THRESHOLD_AGGREGATION: u16 = 2;
const MEDIAN_AGGREGATION: u16 = 0;

const REGISTER_SOURCE: &str =
    "contracts/standards/abs-002-national-currency/Abs002NationalCurrency.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const ORACLE_SOURCE: &str =
    "contracts/standards/abs-029-oracle-attestation/Abs029OracleAttestation.arno";

/// A contract of the monetary authority that executes orders on its operators' behalf.
const DESK: &str = r"
contract Desk {
    version 0.2;
    uses Auth, Contracts;

    interface Register {
        function executeOrder(Signer caller, Hash id);
    }

    constructor(Signer caller) {
    }

    public function run(Signer caller, Address register, Hash id) calls contracts {
        Register(register).executeOrder(id);
    }
}
";

fn settlement_topic() -> [u8; 32] {
    blake3_text("abs.topic.monetary.aey-settlement")
}

fn reserve_topic() -> [u8; 32] {
    blake3_text("abs.topic.monetary.aey-reserves")
}

fn proposer_role() -> [u8; 32] {
    blake3_text("abs.role.monetary.proposer")
}

fn approver_role() -> [u8; 32] {
    blake3_text("abs.role.monetary.approver")
}

fn executor_role() -> [u8; 32] {
    blake3_text("abs.role.monetary.issuer")
}

fn provider_key(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x60 + n; 32]))
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://law.example/{n}"))
        .text("abs.source/v1");
}

// ---------------------------------------------------------------- encodings

#[derive(Clone)]
struct Policy {
    approvals: u8,
    timelock: u64,
    validity: u64,
    ceiling: Option<(u128, u64)>,
}

impl Policy {
    fn standard() -> Policy {
        Policy {
            approvals: 2,
            timelock: TIMELOCK,
            validity: 10 * DAY_MS,
            ceiling: Some((CEILING, 30 * DAY_MS)),
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.u8(self.approvals).u64(self.timelock).u64(self.validity);
        match self.ceiling {
            Some((amount, period)) => e.some().u128(amount).u64(period),
            None => e.nothing(),
        };
        cite(&mut e, 61);
        e.finish()
    }
}

#[derive(Clone)]
struct Setup {
    governors: Vec<[u8; 20]>,
    threshold: u8,
    window: u64,
    registry: [u8; 20],
    authority: [u8; 32],
    oracle: [u8; 20],
    topic: [u8; 32],
    policy: Policy,
    accounts: Vec<[u8; 20]>,
    opening: u128,
    opening_uri: &'static str,
}

impl Setup {
    fn args(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        addresses_into(&mut e, &self.governors);
        e.u8(self.threshold).u64(self.window);
        e.address(&self.registry)
            .hash(&self.authority)
            .address(&self.oracle)
            .hash(&self.topic);
        e.raw(&self.policy.encode());
        addresses_into(&mut e, &self.accounts);
        e.u128(self.opening)
            .hash(&[62; 32])
            .text(self.opening_uri)
            .text("abs.source/v1");
        e.finish()
    }
}

fn addresses_into(e: &mut Encoder, list: &[[u8; 20]]) {
    e.count(list.len());
    for a in list {
        e.address(a);
    }
}

fn request(kind: u16, amount: u128, account: &[u8; 20], expires: u64) -> Vec<u8> {
    let mut e = Encoder::new();
    e.variant(kind).u128(amount).address(account);
    cite(&mut e, 63);
    e.u64(expires);
    e.finish()
}

fn list_change(account: &[u8; 20], listed: bool) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(account).boolean(listed);
    cite(&mut e, 64);
    e.finish()
}

fn reserve_change(config: Option<([u8; 32], u16)>) -> Vec<u8> {
    let mut e = Encoder::new();
    match config {
        Some((topic, bps)) => e.some().hash(&topic).u16(bps),
        None => e.nothing(),
    };
    cite(&mut e, 65);
    e.finish()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Order {
    id: [u8; 32],
    kind: u16,
    amount: u128,
    account: [u8; 20],
    proposer: [u8; 20],
    expires: u64,
    needed: u8,
    approvals: u8,
    timelock: u64,
    ready: u64,
    status: u16,
    executed_at: u64,
    native_tx: [u8; 32],
}

fn decode_order(bytes: &[u8]) -> Order {
    let mut r = AceReader::new(bytes);
    let id = r.array().unwrap();
    let kind = r.u16().unwrap();
    let amount = r.u128().unwrap();
    let account = r.array().unwrap();
    let _basis: [u8; 32] = r.array().unwrap();
    let proposer = r.array().unwrap();
    let _created = r.u64().unwrap();
    let expires = r.u64().unwrap();
    let needed = r.u8().unwrap();
    let approvals = r.u8().unwrap();
    let timelock = r.u64().unwrap();
    let ready = r.u64().unwrap();
    let status = r.u16().unwrap();
    let executed_at = r.u64().unwrap();
    let native_tx = r.array().unwrap();
    r.finish().unwrap();
    Order {
        id,
        kind,
        amount,
        account,
        proposer,
        expires,
        needed,
        approvals,
        timelock,
        ready,
        status,
        executed_at,
        native_tx,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Totals {
    opening: u128,
    executed_issued: u128,
    executed_destroyed: u128,
    settled_issued: u128,
    settled_destroyed: u128,
    period_start: u64,
    period_issued: u128,
}

fn decode_totals(bytes: &[u8]) -> Totals {
    let mut r = AceReader::new(bytes);
    let t = Totals {
        opening: r.u128().unwrap(),
        executed_issued: r.u128().unwrap(),
        executed_destroyed: r.u128().unwrap(),
        settled_issued: r.u128().unwrap(),
        settled_destroyed: r.u128().unwrap(),
        period_start: r.u64().unwrap(),
        period_issued: r.u128().unwrap(),
    };
    r.finish().unwrap();
    t
}

fn event_named<'a>(r: &'a Receipt, name: &str) -> Vec<&'a [u8]> {
    let wanted = blake3_text(&format!("arno.{name}"));
    r.events
        .iter()
        .filter(|e| e.event_type.as_bytes() == &wanted)
        .map(|e| e.data.as_slice())
        .collect()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    register: Address,
    package: Package,
    registry: Address,
    oracle: Address,
    oracle_package: Package,
    desk: Address,
    authority: [u8; 32],
    providers: [[u8; 32]; 2],
    setup: Setup,
    reference: u8,
    nonces: [u64; 3],
}

/// Carries out an M-of-N change on an ABS registry run by G1, G2 and G3 at epoch 1.
fn by_registrars(net: &mut Devnet, at: Address, kind: &str, routine: &str, params: &[u8], n: u8) {
    let reference = [0xE0 + n; 32];
    let mut a = Encoder::new();
    a.text(kind)
        .u32(CHAIN_ID)
        .address(&at.to_bytes())
        .u64(1)
        .hash(&hash_of(params))
        .hash(&reference);
    let action = hash_of(&a.finish());
    for who in [G1, G2] {
        World::ok(&support::call(net, who, at, "approve", action.to_vec()));
    }
    World::ok(&support::call(
        net,
        G3,
        at,
        routine,
        cat(&[params, &reference]),
    ));
}

fn world() -> World {
    world_with(|_| {})
}

fn world_with(edit: impl Fn(&mut Setup)) -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors: Vec<[u8; 20]> = [G1, G2, G3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();
    let mut registrars = Encoder::new();
    addresses_into(&mut registrars, &governors);
    registrars.u8(2).u64(WINDOW).u64(12);
    let (registry, _) = support::deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        registrars.finish(),
    )
    .unwrap();
    let (desk, _) = support::deploy(&mut net, DESK, Vec::new()).unwrap();

    // The monetary authority and its role holders.
    let mut e = Encoder::new();
    e.text("Aletheia Monetary Authority")
        .text("AMA")
        .variant(0)
        .nothing();
    cite(&mut e, 80);
    e.count(1).fixed(&[31; 32]).u8(1);
    let reps: Vec<([u8; 20], [u8; 32])> = vec![
        (
            net.address(G1).to_bytes(),
            blake3_text("abs.role.institution.keys"),
        ),
        (net.address(PROPOSER).to_bytes(), proposer_role()),
        (net.address(APPROVER_A).to_bytes(), approver_role()),
        (net.address(APPROVER_B).to_bytes(), approver_role()),
        (net.address(APPROVER_C).to_bytes(), approver_role()),
        (net.address(EXECUTOR).to_bytes(), executor_role()),
        (desk.to_bytes(), executor_role()),
    ];
    e.count(reps.len());
    for (account, role) in &reps {
        e.address(account).hash(role).u64(0).nothing();
    }
    by_registrars(
        &mut net,
        registry,
        "abs014.register",
        "register",
        &e.finish(),
        1,
    );
    let authority: [u8; 32] = support::view(
        &net,
        registry,
        "institutionId",
        Encoder::new().text("AMA").finish(),
    )
    .try_into()
    .unwrap();

    // The oracle, two providers and the two feeds.
    let mut o = Encoder::new();
    addresses_into(&mut o, &governors);
    o.u8(2).u64(WINDOW).address(&registry.to_bytes());
    let (oracle, oracle_package) =
        support::deploy(&mut net, &support::source(ORACLE_SOURCE), o.finish()).unwrap();
    let mut providers = [[0u8; 32]; 2];
    for n in 1..=2u8 {
        let code = format!("ATT{n}");
        let mut r = Encoder::new();
        r.text(&code).nothing();
        r.count(1).fixed(&provider_key(n).public_key().to_bytes());
        r.count(2).hash(&settlement_topic()).hash(&reserve_topic());
        r.nothing();
        cite(&mut r, 90);
        by_registrars(
            &mut net,
            oracle,
            "abs029.registerProvider",
            "registerProvider",
            &r.finish(),
            n,
        );
        providers[usize::from(n) - 1] = support::view(
            &net,
            oracle,
            "providerId",
            Encoder::new().text(&code).finish(),
        )
        .try_into()
        .unwrap();
    }
    for (n, topic, aggregation) in [
        (3u8, settlement_topic(), THRESHOLD_AGGREGATION),
        (4u8, reserve_topic(), MEDIAN_AGGREGATION),
    ] {
        let mut f = Encoder::new();
        f.hash(&topic)
            .count(2)
            .hash(&providers[0])
            .hash(&providers[1]);
        f.u8(2).u64(HOUR_MS).variant(aggregation).boolean(false);
        cite(&mut f, 91);
        by_registrars(
            &mut net,
            oracle,
            "abs029.configureFeed",
            "configureFeed",
            &f.finish(),
            n,
        );
    }

    let mut setup = Setup {
        governors,
        threshold: 2,
        window: WINDOW,
        registry: registry.to_bytes(),
        authority,
        oracle: oracle.to_bytes(),
        topic: settlement_topic(),
        policy: Policy::standard(),
        accounts: vec![
            net.address(TREASURY).to_bytes(),
            net.address(RESERVE).to_bytes(),
        ],
        opening: OPENING,
        opening_uri: "https://law.example/opening",
    };
    edit(&mut setup);
    let (register, package) =
        support::deploy(&mut net, &support::source(REGISTER_SOURCE), setup.args()).unwrap();
    World {
        net,
        register,
        package,
        registry,
        oracle,
        oracle_package,
        desk,
        authority,
        providers,
        setup,
        reference: 0,
        nonces: [0; 3],
    }
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let register = self.register;
        support::call(&mut self.net, from, register, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.register, routine, args)
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.register), r),
            error,
            "{r:?}"
        );
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn now(&self) -> u64 {
        next_block_ms(&self.net)
    }

    fn skip(&mut self, ms: u64) {
        self.net.skip_slots(ms / SLOT_MS);
    }

    fn order(&self, id: &[u8; 32]) -> Order {
        decode_order(&self.view("order", id.to_vec()))
    }

    fn totals(&self) -> Totals {
        decode_totals(&self.view("monetaryTotals", Vec::new()))
    }

    fn outstanding(&self) -> u128 {
        u128::from_le_bytes(self.view("outstanding", Vec::new()).try_into().unwrap())
    }

    fn next_id(&self) -> [u8; 32] {
        let next = self.view("nextSerial", Vec::new());
        self.view("orderId", next).try_into().unwrap()
    }

    /// The proposer creates an order expiring in five days; its id.
    fn create(&mut self, kind: u16, amount: u128, account: usize) -> [u8; 32] {
        let id = self.next_id();
        let expires = self.now() + 5 * DAY_MS;
        let to = self.addr(account);
        World::ok(&self.call(PROPOSER, "createOrder", request(kind, amount, &to, expires)));
        id
    }

    fn approve_by(&mut self, who: &[usize], id: &[u8; 32]) {
        for w in who {
            World::ok(&self.call(*w, "approve", id.to_vec()));
        }
    }

    /// Created, approved by A and B, timelock run.
    fn ready(&mut self, kind: u16, amount: u128, account: usize) -> [u8; 32] {
        let id = self.create(kind, amount, account);
        self.approve_by(&[APPROVER_A, APPROVER_B], &id);
        self.skip(TIMELOCK);
        id
    }

    fn executed(&mut self, kind: u16, amount: u128, account: usize) -> [u8; 32] {
        let id = self.ready(kind, amount, account);
        World::ok(&self.call(EXECUTOR, "executeOrder", id.to_vec()));
        id
    }

    fn settlement_hash(&self, id: &[u8; 32], native: &[u8; 32]) -> [u8; 32] {
        self.view("settlementHash", cat(&[id, native]))
            .try_into()
            .unwrap()
    }

    /// Both providers attest `value` with `value_hash` on `topic`.
    fn attest(&mut self, topic: [u8; 32], value: u128, value_hash: [u8; 32]) {
        for n in 1..=2u8 {
            self.nonces[usize::from(n)] += 1;
            let now = self.now();
            let mut body = Encoder::new();
            body.hash(&self.providers[usize::from(n) - 1])
                .hash(&topic)
                .u128(value)
                .hash(&value_hash);
            cite(&mut body, 92);
            // Observed in the block before this one: after the order's execution.
            body.u64(now - 1)
                .u64(now + HOUR_MS)
                .nothing()
                .u64(self.nonces[usize::from(n)]);
            let body = body.finish();
            let mut d = Encoder::new();
            d.text("abs029.submit")
                .u32(CHAIN_ID)
                .address(&self.oracle.to_bytes())
                .raw(&body);
            let digest = hash_of(&d.finish());
            let signature = provider_key(n).sign(&Hash32::from_bytes(digest)).to_bytes();
            let mut s = Encoder::new();
            s.raw(&body).u8(1).fixed(&signature);
            let oracle = self.oracle;
            World::ok(&support::call(
                &mut self.net,
                RELAYER,
                oracle,
                "submitAttestation",
                s.finish(),
            ));
        }
    }

    /// The attestors confirm the native operation `native` of order `id`.
    fn attest_settlement(&mut self, id: &[u8; 32], native: &[u8; 32], amount: u128) {
        let hash = self.settlement_hash(id, native);
        self.attest(settlement_topic(), amount, hash);
    }

    fn attest_reserves(&mut self, value: u128) {
        self.attest(reserve_topic(), value, hash_of(&value.to_le_bytes()));
    }

    fn settle(&mut self, id: &[u8; 32], native: [u8; 32]) -> Receipt {
        let amount = self.order(id).amount;
        self.attest_settlement(id, &native, amount);
        self.call(RELAYER, "reconcile", cat(&[id, &native]))
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        [self.reference; 32]
    }

    fn action(&self, kind: &str, params: &[u8], reference: &[u8; 32]) -> [u8; 32] {
        let epoch = u64::from_le_bytes(self.view("governorEpoch", Vec::new()).try_into().unwrap());
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&self.register.to_bytes())
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(reference);
        hash_of(&e.finish())
    }

    /// G1 and G2 approve; G3 carries it out.
    fn governed(&mut self, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let reference = self.next_reference();
        let action = self.action(kind, params, &reference);
        for who in [G1, G2] {
            World::ok(&self.call(who, "approve", action.to_vec()));
        }
        self.call(G3, routine, cat(&[params, &reference]))
    }
}

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 2, &Codes::load().unwrap()).is_empty());
    let mut currency = Encoder::new();
    currency
        .text("AEY")
        .text("Aletheian Guilder")
        .u8(18)
        .hash(&w.authority)
        .address(&w.registry.to_bytes())
        .address(&w.oracle.to_bytes())
        .hash(&settlement_topic());
    assert_eq!(w.view("currency", Vec::new()), currency.finish());
    assert_eq!(
        w.totals(),
        Totals {
            opening: OPENING,
            ..Totals::default()
        }
    );
    assert_eq!(w.outstanding(), OPENING);
    assert_eq!(
        w.view("reserveConfig", Vec::new()),
        vec![0],
        "no reserve claim by default"
    );
    assert_eq!(
        w.view("monetaryPolicy", Vec::new()),
        w.setup.policy.encode()
    );
    let mut accounts = Encoder::new();
    addresses_into(&mut accounts, &w.setup.accounts);
    assert_eq!(w.view("accountSet", Vec::new()), accounts.finish());
    assert_eq!(w.view("proposerRole", Vec::new()), proposer_role().to_vec());
    assert_eq!(w.view("approverRole", Vec::new()), approver_role().to_vec());
    assert_eq!(w.view("executorRole", Vec::new()), executor_role().to_vec());
    let mut info = Encoder::new();
    info.u16(2)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 2, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
}

#[test]
fn c02_the_constructor_refuses_bad_governance_links_policy_and_accounts() {
    let mut w = world();
    let base = w.setup.clone();
    let treasury = w.addr(TREASURY);
    let edit = |f: &dyn Fn(&mut Setup)| {
        let mut s = base.clone();
        f(&mut s);
        s
    };
    let policy = |f: &dyn Fn(&mut Policy)| {
        let mut s = base.clone();
        f(&mut s.policy);
        s
    };
    let cases: Vec<(Setup, &str)> = vec![
        (edit(&|s| s.threshold = 1), "InvalidInput"),
        (edit(&|s| s.threshold = 4), "InvalidInput"),
        (edit(&|s| s.governors[1] = s.governors[0]), "AlreadyExists"),
        (edit(&|s| s.window = 9), "InvalidInput"),
        (edit(&|s| s.registry = [0; 20]), "ZeroAddress"),
        (edit(&|s| s.oracle = [0; 20]), "ZeroAddress"),
        (edit(&|s| s.authority = [0; 32]), "InvalidInput"),
        (edit(&|s| s.topic = [0; 32]), "InvalidInput"),
        (policy(&|p| p.approvals = 1), "InvalidInput"),
        (policy(&|p| p.approvals = 17), "InvalidInput"),
        (policy(&|p| p.timelock = DAY_MS - 1), "InvalidInput"),
        (policy(&|p| p.timelock = 31 * DAY_MS), "InvalidInput"),
        (policy(&|p| p.validity = TIMELOCK), "InvalidInput"),
        (policy(&|p| p.validity = 91 * DAY_MS), "InvalidInput"),
        (policy(&|p| p.ceiling = Some((0, DAY_MS))), "InvalidInput"),
        (
            policy(&|p| p.ceiling = Some((CEILING, HOUR_MS - 1))),
            "InvalidInput",
        ),
        (edit(&|s| s.accounts = Vec::new()), "InvalidInput"),
        (
            edit(&|s| s.accounts = vec![treasury, treasury]),
            "AlreadyExists",
        ),
        (edit(&|s| s.accounts = vec![[0; 20]]), "ZeroAddress"),
        (edit(&|s| s.opening_uri = ""), "InvalidInput"),
    ];
    let source = support::source(REGISTER_SOURCE);
    for (setup, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, setup.args()).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

#[test]
fn c03_an_order_is_created_approved_by_others_timelocked_and_executed_once() {
    let mut w = world();
    let treasury = w.addr(TREASURY);
    let expires = w.now() + 5 * DAY_MS;
    let args = request(ISSUE, 100 * ONE_AEY, &treasury, expires);
    for who in [APPROVER_A, EXECUTOR, G1, OUTSIDER] {
        let r = w.call(who, "createOrder", args.clone());
        w.refused(&r, "RoleMissing");
    }
    let id = w.next_id();
    let r = w.call(PROPOSER, "createOrder", args);
    World::ok(&r);
    let created = event_named(&r, "IssuanceOrderCreated")[0];
    assert_eq!(&created[10..42], &id);
    let o = w.order(&id);
    assert_eq!(
        (o.kind, o.amount, o.account, o.proposer, o.status),
        (ISSUE, 100 * ONE_AEY, treasury, w.addr(PROPOSER), PROPOSED)
    );
    assert_eq!((o.needed, o.timelock, o.expires), (2, TIMELOCK, expires));

    // Approvers other than the proposer, once each.
    let r = w.call(PROPOSER, "approve", id.to_vec());
    w.refused(&r, "RoleMissing");
    for who in [EXECUTOR, G1, OUTSIDER] {
        let r = w.call(who, "approve", id.to_vec());
        w.refused(&r, "RoleMissing");
    }
    World::ok(&w.call(APPROVER_A, "approve", id.to_vec()));
    let r = w.call(APPROVER_A, "approve", id.to_vec());
    w.refused(&r, "AlreadyExists");
    assert_eq!(w.order(&id).status, PROPOSED);
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    w.refused(&r, "InvalidState");
    let at = w.now();
    World::ok(&w.call(APPROVER_B, "approve", id.to_vec()));
    let o = w.order(&id);
    assert_eq!(
        (o.status, o.approvals, o.ready),
        (APPROVED, 2, at + TIMELOCK)
    );
    let r = w.call(APPROVER_C, "approve", id.to_vec());
    w.refused(&r, "InvalidState");

    // After the timelock, by an executor only, once.
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    w.refused(&r, "TimelockActive");
    w.skip(TIMELOCK);
    for who in [PROPOSER, APPROVER_A, G1] {
        let r = w.call(who, "executeOrder", id.to_vec());
        w.refused(&r, "RoleMissing");
    }
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    World::ok(&r);
    let done = event_named(&r, "IssuanceOrderExecuted")[0];
    assert_eq!(
        &done[10..42],
        &id,
        "the order id is the MintAuthorization id"
    );
    assert_eq!(event_named(&r, "MonetaryRecord").len(), 1);
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    w.refused(&r, "InvalidState");
    let t = w.totals();
    assert_eq!(
        (t.executed_issued, t.period_issued),
        (100 * ONE_AEY, 100 * ONE_AEY)
    );
    assert_eq!(w.outstanding(), OPENING, "outstanding moves at settlement");
    assert_eq!(w.order(&id).status, EXECUTED);
}

#[test]
fn c04_requests_are_checked() {
    let mut w = world();
    let treasury = w.addr(TREASURY);
    let outsider = w.addr(OUTSIDER);
    // Expiries relative to the block each request runs in.
    let cases: [(u16, u128, [u8; 20], u64, &str); 6] = [
        (ISSUE, 0, treasury, 5 * DAY_MS, "ZeroAmount"),
        (ISSUE, 1, outsider, 5 * DAY_MS, "RecipientNotListed"),
        (DESTROY, 1, outsider, 5 * DAY_MS, "RecipientNotListed"),
        (ISSUE, 1, treasury, TIMELOCK, "InvalidInput"),
        (ISSUE, 1, treasury, 10 * DAY_MS + 1, "InvalidInput"),
        (
            ISSUE,
            u128::MAX / 2 + 1,
            treasury,
            5 * DAY_MS,
            "InvalidInput",
        ),
    ];
    for (kind, amount, account, after, wanted) in cases {
        let expires = w.now() + after;
        let r = w.call(
            PROPOSER,
            "createOrder",
            request(kind, amount, &account, expires),
        );
        w.refused(&r, wanted);
    }
    let mut no_basis = Encoder::new();
    no_basis
        .variant(ISSUE)
        .u128(1)
        .address(&treasury)
        .hash(&[1; 32])
        .text("")
        .text("")
        .u64(w.now() + 5 * DAY_MS);
    let r = w.call(PROPOSER, "createOrder", no_basis.finish());
    w.refused(&r, "InvalidInput");
    // The bounds themselves are accepted.
    let at = w.now();
    World::ok(&w.call(
        PROPOSER,
        "createOrder",
        request(ISSUE, 1, &treasury, at + 10 * DAY_MS),
    ));
    let at = w.now();
    World::ok(&w.call(
        PROPOSER,
        "createOrder",
        request(ISSUE, 1, &treasury, at + TIMELOCK + 1),
    ));
    assert_eq!(
        w.view("nextSerial", Vec::new()),
        3u64.to_le_bytes().to_vec()
    );
}

#[test]
fn c05_orders_expire() {
    let mut w = world();
    let id = w.create(ISSUE, ONE_AEY, TREASURY);
    World::ok(&w.call(APPROVER_A, "approve", id.to_vec()));
    w.skip(5 * DAY_MS);
    let r = w.call(APPROVER_B, "approve", id.to_vec());
    w.refused(&r, "Expired");
    // Approved but never executed before its expiry.
    let id = w.ready(ISSUE, ONE_AEY, TREASURY);
    w.skip(4 * DAY_MS);
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    w.refused(&r, "Expired");
    assert_eq!(w.totals().executed_issued, 0);
}

#[test]
fn c06_the_proposer_or_any_approver_cancels_before_execution() {
    let mut w = world();
    let id = w.create(ISSUE, ONE_AEY, TREASURY);
    World::ok(&w.call(APPROVER_A, "approve", id.to_vec()));
    World::ok(&w.call(APPROVER_A, "revokeApproval", id.to_vec()));
    let r = w.call(APPROVER_A, "revokeApproval", id.to_vec());
    w.refused(&r, "NotFound");
    assert_eq!(w.order(&id).approvals, 0);
    for who in [EXECUTOR, OUTSIDER, G1] {
        let r = w.call(who, "cancelOrder", id.to_vec());
        w.refused(&r, "RoleMissing");
    }
    let r = w.call(PROPOSER, "cancelOrder", id.to_vec());
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "IssuanceOrderCancelled")[0][70..72],
        &PROPOSED.to_le_bytes()
    );
    assert_eq!(w.order(&id).status, CANCELLED);
    let r = w.call(APPROVER_B, "approve", id.to_vec());
    w.refused(&r, "InvalidState");
    let r = w.call(PROPOSER, "cancelOrder", id.to_vec());
    w.refused(&r, "InvalidState");

    // An approved order: its approvals stand; any approver stops it.
    let id = w.ready(ISSUE, ONE_AEY, TREASURY);
    let r = w.call(APPROVER_A, "revokeApproval", id.to_vec());
    w.refused(&r, "InvalidState");
    World::ok(&w.call(APPROVER_C, "cancelOrder", id.to_vec()));
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    w.refused(&r, "InvalidState");

    let id = w.executed(ISSUE, ONE_AEY, TREASURY);
    let r = w.call(APPROVER_C, "cancelOrder", id.to_vec());
    w.refused(&r, "InvalidState");
    let r = w.call(OUTSIDER, "cancelOrder", [9; 32].to_vec());
    w.refused(&r, "NotFound");
}

#[test]
fn c07_issuance_stays_within_the_period_ceiling() {
    let mut w = world();
    let first = w.executed(ISSUE, 600 * ONE_AEY, TREASURY);
    let start = w.totals().period_start;
    assert!(start > 0);
    let second = w.ready(ISSUE, 400 * ONE_AEY + 1, RESERVE);
    let r = w.call(EXECUTOR, "executeOrder", second.to_vec());
    w.refused(&r, "CeilingExceeded");
    let exact = w.executed(ISSUE, 400 * ONE_AEY, RESERVE);
    assert_eq!(w.totals().period_issued, CEILING);
    // Destruction is not limited by the issuance ceiling.
    World::ok(&w.settle(&first, [1; 32]));
    World::ok(&w.settle(&exact, [2; 32]));
    let burn = w.executed(DESTROY, 50 * ONE_AEY, TREASURY);
    assert_eq!(w.order(&burn).status, EXECUTED);
    // A new period starts once the last one has run.
    let later = w.ready(ISSUE, ONE_AEY, TREASURY);
    let r = w.call(EXECUTOR, "executeOrder", later.to_vec());
    w.refused(&r, "CeilingExceeded");
    let left = start + 30 * DAY_MS - w.now();
    w.skip(left);
    // The order expired while waiting; a fresh one runs in the new period.
    let fresh = w.ready(ISSUE, ONE_AEY, TREASURY);
    World::ok(&w.call(EXECUTOR, "executeOrder", fresh.to_vec()));
    let t = w.totals();
    assert_eq!(t.period_issued, ONE_AEY);
    assert!(t.period_start >= start + 30 * DAY_MS);
}

#[test]
fn c08_where_configured_attested_reserves_must_cover_the_outstanding() {
    let mut w = world();
    let r = w.governed(
        "abs002.setReserve",
        "setReserve",
        &reserve_change(Some((reserve_topic(), 10_000))),
    );
    World::ok(&r);
    let id = w.ready(ISSUE, 100 * ONE_AEY, TREASURY);
    // No fresh reserve figure: the oracle refuses, and so does the execution.
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
    let refusal = Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, w.oracle.to_bytes());
    assert_eq!(
        refusal.error(&w.oracle_package).unwrap().name,
        "QuorumNotMet"
    );
    // Reserves one unit short of 100 % of 10,100 AEY.
    w.attest_reserves(OPENING + 100 * ONE_AEY - 1);
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    w.refused(&r, "ReservesInsufficient");
    w.attest_reserves(OPENING + 100 * ONE_AEY);
    World::ok(&w.call(EXECUTOR, "executeOrder", id.to_vec()));

    // 50 % coverage, rounded up to the unit.
    World::ok(&w.governed(
        "abs002.setReserve",
        "setReserve",
        &reserve_change(Some((reserve_topic(), 5_000))),
    ));
    let id = w.ready(ISSUE, 1, TREASURY);
    let out = OPENING + 100 * ONE_AEY + 1;
    w.attest_reserves(out / 2);
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    w.refused(&r, "ReservesInsufficient");
    w.attest_reserves(out / 2 + 1);
    World::ok(&w.call(EXECUTOR, "executeOrder", id.to_vec()));

    // Disabled: no reserve claim, no check.
    World::ok(&w.governed("abs002.setReserve", "setReserve", &reserve_change(None)));
    assert_eq!(w.view("reserveConfig", Vec::new()), vec![0]);
    let id = w.ready(ISSUE, ONE_AEY, TREASURY);
    w.skip(2 * HOUR_MS);
    World::ok(&w.call(EXECUTOR, "executeOrder", id.to_vec()));

    for (config, wanted) in [
        (Some((reserve_topic(), 0)), "InvalidInput"),
        (Some((reserve_topic(), 20_001)), "InvalidInput"),
        (Some(([0; 32], 10_000)), "InvalidInput"),
    ] {
        let r = w.governed("abs002.setReserve", "setReserve", &reserve_change(config));
        w.refused(&r, wanted);
    }
}

#[test]
fn c09_settlement_is_reconciled_from_the_attested_native_operation() {
    let mut w = world();
    let id = w.ready(ISSUE, 100 * ONE_AEY, TREASURY);
    let native = [0xA1; 32];
    let r = w.call(RELAYER, "reconcile", cat(&[&id, &native]));
    w.refused(&r, "InvalidState");
    World::ok(&w.call(EXECUTOR, "executeOrder", id.to_vec()));

    // Nothing attested yet.
    let r = w.call(RELAYER, "reconcile", cat(&[&id, &native]));
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
    // Attested for another native transaction, or another amount.
    w.attest_settlement(&id, &[0xA2; 32], 100 * ONE_AEY);
    let r = w.call(RELAYER, "reconcile", cat(&[&id, &native]));
    w.refused(&r, "SettlementMismatch");
    w.attest_settlement(&id, &native, 100 * ONE_AEY - 1);
    let r = w.call(RELAYER, "reconcile", cat(&[&id, &native]));
    w.refused(&r, "SettlementMismatch");

    w.attest_settlement(&id, &native, 100 * ONE_AEY);
    let r = w.call(RELAYER, "reconcile", cat(&[&id, &native]));
    World::ok(&r);
    assert_eq!(event_named(&r, "IssuanceOrderReconciled").len(), 1);
    let o = w.order(&id);
    assert_eq!((o.status, o.native_tx), (SETTLED, native));
    assert_eq!(w.outstanding(), OPENING + 100 * ONE_AEY);
    assert!(w.view("isNativeTxUsed", native.to_vec()) == vec![1]);
    let r = w.call(RELAYER, "reconcile", cat(&[&id, &native]));
    w.refused(&r, "InvalidState");

    // One native transaction settles one order.
    let other = w.executed(ISSUE, 100 * ONE_AEY, TREASURY);
    let r = w.call(RELAYER, "reconcile", cat(&[&other, &native]));
    w.refused(&r, "Replay");

    // A native operation observed before the order was executed does not settle it: the
    // authority must not mint ahead of the register.
    let early = w.ready(ISSUE, ONE_AEY, TREASURY);
    w.attest_settlement(&early, &[0xC1; 32], ONE_AEY);
    w.skip(SLOT_MS);
    World::ok(&w.call(EXECUTOR, "executeOrder", early.to_vec()));
    let r = w.call(RELAYER, "reconcile", cat(&[&early, &[0xC1; 32]]));
    w.refused(&r, "SettlementMismatch");
    World::ok(&w.settle(&early, [0xC1; 32]));

    // Destruction: the treasury burns, the attestors confirm.
    let burn = w.executed(DESTROY, 30 * ONE_AEY, TREASURY);
    let r = w.settle(&burn, [0xB1; 32]);
    World::ok(&r);
    assert_eq!(event_named(&r, "CurrencyDestroyed").len(), 1);
    let t = w.totals();
    assert_eq!(
        (t.settled_issued, t.settled_destroyed, t.executed_destroyed),
        (101 * ONE_AEY, 30 * ONE_AEY, 30 * ONE_AEY)
    );
    assert_eq!(w.outstanding(), OPENING + 71 * ONE_AEY);
}

#[test]
fn c10_destruction_cannot_exceed_the_outstanding() {
    let mut w = world();
    let too_much = w.ready(DESTROY, OPENING + 1, RESERVE);
    let r = w.call(EXECUTOR, "executeOrder", too_much.to_vec());
    w.refused(&r, "DestructionExceedsSupply");
    // Executed issuance that has not settled does not count.
    let issued = w.executed(ISSUE, 500 * ONE_AEY, TREASURY);
    let r = w.call(EXECUTOR, "executeOrder", too_much.to_vec());
    w.refused(&r, "DestructionExceedsSupply");
    World::ok(&w.settle(&issued, [3; 32]));
    World::ok(&w.call(EXECUTOR, "executeOrder", too_much.to_vec()));
    // Executed destruction counts at once.
    let more = w.ready(DESTROY, 500 * ONE_AEY, RESERVE);
    let r = w.call(EXECUTOR, "executeOrder", more.to_vec());
    w.refused(&r, "DestructionExceedsSupply");
}

#[test]
fn c11_governors_set_policy_accounts_and_infrastructure_and_hold_no_order_power() {
    let mut w = world();
    // A contract with the executor role must be listed as monetary infrastructure.
    let id = w.ready(ISSUE, ONE_AEY, TREASURY);
    let desk = w.desk;
    let register = w.register.to_bytes();
    let run = cat(&[&register, &id]);
    let r = support::call(&mut w.net, OUTSIDER, desk, "run", run.clone());
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
    let refusal = Refusal::decode(&r.return_data).unwrap();
    assert_eq!(
        refusal.error(&w.package).unwrap().name,
        "InfrastructureNotListed"
    );
    let r = w.governed(
        "abs002.setInfrastructure",
        "setInfrastructure",
        &list_change(&w.addr(OUTSIDER), true),
    );
    w.refused(&r, "InvalidInput");
    World::ok(&w.governed(
        "abs002.setInfrastructure",
        "setInfrastructure",
        &list_change(&desk.to_bytes(), true),
    ));
    World::ok(&support::call(&mut w.net, OUTSIDER, desk, "run", run));
    assert_eq!(w.order(&id).status, EXECUTED);
    World::ok(&w.governed(
        "abs002.setInfrastructure",
        "setInfrastructure",
        &list_change(&desk.to_bytes(), false),
    ));

    // Delisting an account stops its orders.
    let id = w.ready(ISSUE, ONE_AEY, RESERVE);
    let reserve = w.addr(RESERVE);
    World::ok(&w.governed(
        "abs002.setAccount",
        "setAccount",
        &list_change(&reserve, false),
    ));
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    w.refused(&r, "RecipientNotListed");
    let treasury = w.addr(TREASURY);
    let r = w.governed(
        "abs002.setAccount",
        "setAccount",
        &list_change(&treasury, false),
    );
    w.refused(&r, "InvalidInput");
    let r = w.governed(
        "abs002.setAccount",
        "setAccount",
        &list_change(&treasury, true),
    );
    w.refused(&r, "AlreadyExists");

    // A new policy applies to new orders.
    let pending = w.create(ISSUE, ONE_AEY, TREASURY);
    let mut p = Policy::standard();
    p.approvals = 3;
    p.timelock = 2 * DAY_MS;
    World::ok(&w.governed("abs002.setPolicy", "setPolicy", &p.encode()));
    assert_eq!(w.order(&pending).needed, 2);
    let newer = w.create(ISSUE, ONE_AEY, TREASURY);
    assert_eq!(
        (w.order(&newer).needed, w.order(&newer).timelock),
        (3, 2 * DAY_MS)
    );
    p.approvals = 1;
    let r = w.governed("abs002.setPolicy", "setPolicy", &p.encode());
    w.refused(&r, "InvalidInput");

    // Role holders cannot govern; governors cannot order.
    let params = list_change(&treasury, false);
    let reference = w.next_reference();
    let action = w.action("abs002.setAccount", &params, &reference);
    let r = w.call(APPROVER_A, "approve", action.to_vec());
    w.refused(&r, "Unauthorized");
    let r = w.call(PROPOSER, "setAccount", cat(&[&params, &reference]));
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(G1, "approve", action.to_vec()));
    let r = w.call(G2, "setAccount", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");

    // Governor approvals run once and die with their set.
    let mut change = Encoder::new();
    addresses_into(&mut change, &[w.addr(G1), w.addr(G2), w.addr(G3)]);
    change.u8(3);
    cite(&mut change, 66);
    let change = change.finish();
    World::ok(&w.governed("abs002.replaceGovernors", "replaceGovernors", &change));
    assert_eq!(w.view("governorThreshold", Vec::new()), vec![3]);
    World::ok(&w.call(G2, "approve", action.to_vec()));
    let r = w.call(G3, "setAccount", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
}

#[test]
fn c12_random_order_sequences_keep_the_monetary_totals() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};

    let mut runner = TestRunner::new(Config {
        cases: 4,
        rng_seed: RngSeed::Fixed(2_002),
        failure_persistence: None,
        ..Config::default()
    });
    // (kind: issue or destroy, amount in AEY 1..400, then: 0 cancel, 1 execute, 2 settle)
    let op = (0u16..2, 1u128..400, 0u8..3);
    runner
        .run(&proptest::collection::vec(op, 4..9), |ops| {
            let mut w = world();
            let mut model = Totals {
                opening: OPENING,
                ..Totals::default()
            };
            let mut ids: BTreeMap<[u8; 32], u16> = BTreeMap::new();
            for (n, (kind, aey, fate)) in ops.into_iter().enumerate() {
                let amount = aey * ONE_AEY;
                let id = w.ready(kind, amount, TREASURY);
                if fate == 0 {
                    World::ok(&w.call(APPROVER_C, "cancelOrder", id.to_vec()));
                    ids.insert(id, CANCELLED);
                } else {
                    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
                    let room = model.opening + model.settled_issued - model.executed_destroyed;
                    let over_ceiling = model.period_issued + amount > CEILING;
                    let refused = if kind == ISSUE {
                        over_ceiling
                    } else {
                        amount > room
                    };
                    if refused {
                        w.refused(
                            &r,
                            if kind == ISSUE {
                                "CeilingExceeded"
                            } else {
                                "DestructionExceedsSupply"
                            },
                        );
                        ids.insert(id, APPROVED);
                    } else {
                        World::ok(&r);
                        if kind == ISSUE {
                            if model.period_start == 0 {
                                model.period_start = w.order(&id).executed_at;
                            }
                            model.executed_issued += amount;
                            model.period_issued += amount;
                        } else {
                            model.executed_destroyed += amount;
                        }
                        ids.insert(id, EXECUTED);
                        if fate == 2 {
                            let native = [u8::try_from(n).unwrap() + 1; 32];
                            World::ok(&w.settle(&id, native));
                            if kind == ISSUE {
                                model.settled_issued += amount;
                            } else {
                                model.settled_destroyed += amount;
                            }
                            ids.insert(id, SETTLED);
                        }
                    }
                }
                // INV-02 and INV-03: the totals are the sums of executed and settled
                // orders, and each order's status is the model's.
                let t = w.totals();
                prop_assert_eq!(t.executed_issued, model.executed_issued);
                prop_assert_eq!(t.executed_destroyed, model.executed_destroyed);
                prop_assert_eq!(t.settled_issued, model.settled_issued);
                prop_assert_eq!(t.settled_destroyed, model.settled_destroyed);
                prop_assert!(t.period_issued <= CEILING);
                prop_assert_eq!(
                    w.outstanding(),
                    OPENING + model.settled_issued - model.settled_destroyed
                );
                for (id, status) in &ids {
                    prop_assert_eq!(w.order(id).status, *status);
                }
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c13_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    World::ok(&w.governed(
        "abs002.setReserve",
        "setReserve",
        &reserve_change(Some((reserve_topic(), 10_000))),
    ));
    let treasury = w.addr(TREASURY);
    let expires = w.now() + 5 * DAY_MS;
    let id = w.next_id();
    let r = w.call(
        PROPOSER,
        "createOrder",
        request(ISSUE, 100 * ONE_AEY, &treasury, expires),
    );
    World::ok(&r);
    let create = r.eu_used;
    World::ok(&w.call(APPROVER_A, "approve", id.to_vec()));
    let r = w.call(APPROVER_B, "approve", id.to_vec());
    World::ok(&r);
    let approve = r.eu_used;
    w.skip(TIMELOCK);
    w.attest_reserves(OPENING * 2);
    let r = w.call(EXECUTOR, "executeOrder", id.to_vec());
    World::ok(&r);
    let execute = r.eu_used;
    let r = w.settle(&id, [7; 32]);
    World::ok(&r);
    let reconcile = r.eu_used;
    assert!(create <= 78_000, "createOrder: {create}");
    assert!(
        approve <= 75_000,
        "approve, the approval that reaches the threshold: {approve}"
    );
    assert!(
        execute <= 136_000,
        "executeOrder with the reserve check: {execute}"
    );
    assert!(reconcile <= 93_000, "reconcile: {reconcile}");
}
