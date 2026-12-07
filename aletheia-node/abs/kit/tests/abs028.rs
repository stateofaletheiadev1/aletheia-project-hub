//! ABS-028 Contract Upgrade, end to end: `Abs028ContractUpgrade.arno` compiled by the real
//! compiler and driven by signed transactions on a devnet running protocol version 4.
//! Services are fixture contracts whose standard, version, layout and migration state the
//! tests set. Test names map to the conformance requirements in
//! docs/abs/standards/ABS-028.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::{AceReader, Address};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const C1: usize = 1;
const C2: usize = 2;
const C3: usize = 3;
const P1: usize = 4;
const P2: usize = 5;
const P3: usize = 6;
const OUTSIDER: usize = 7;
const ACCOUNTS: usize = 8;
const WINDOW: u64 = 20;

const FINANCIAL: u16 = 0;
const GOVERNMENT: u16 = 1;
const INFRASTRUCTURE: u16 = 2;

const PENDING: u16 = 0;
const QUEUED: u16 = 1;
const EXECUTED: u16 = 2;
const CANCELLED: u16 = 3;

const DAY_MS: u64 = 86_400_000;
const FINANCIAL_DELAY: u64 = 7 * DAY_MS;
const EXECUTION_WINDOW: u64 = 14 * DAY_MS;
const V1: u64 = 1 << 32;
const V1_1: u64 = (1 << 32) | (1 << 16);
const V2: u64 = 2 << 32;
const SERVED: u16 = 16;

const REGISTER_SOURCE: &str =
    "contracts/standards/abs-028-contract-upgrade/Abs028ContractUpgrade.arno";

/// A service implementation whose ABS identity, layout and migration state are set by the
/// tests. NON-PRODUCTION: test fixture.
const VERSIONED: &str = r#"
contract Versioned {
    version 0.2;
    uses Auth;

    record AbsInfo {
        UInt16 standard;
        UInt64 specVersion;
        UInt64 implVersion;
        List of Hash max 4 interfaces;
    }

    private UInt16 standardNo;
    private UInt64 spec;
    private UInt64 impl;
    private UInt64 layout;
    private Address migratedFrom;

    constructor(Signer caller, UInt16 s, UInt64 sv, UInt64 iv, UInt64 lv) changes storage {
        standardNo = s;
        spec = sv;
        impl = iv;
        layout = lv;
    }

    public view function absInfo() returns AbsInfo {
        AbsInfo info;
        info.standard = standardNo;
        info.specVersion = spec;
        info.implVersion = impl;
        return info;
    }

    public view function storageLayout() returns UInt64 {
        return layout;
    }

    public view function migrationComplete(Address predecessor) returns Boolean {
        return migratedFrom is predecessor;
    }

    public function finishMigration(Signer caller, Address predecessor) changes storage {
        migratedFrom = predecessor;
    }
}
"#;

/// An ABS contract of version 1 that knows nothing of successors. NON-PRODUCTION: test fixture.
const PLAIN: &str = r#"
contract Plain {
    version 0.2;
    uses Auth;

    record AbsInfo {
        UInt16 standard;
        UInt64 specVersion;
        UInt64 implVersion;
        List of Hash max 4 interfaces;
    }

    private UInt16 standardNo;

    constructor(Signer caller, UInt16 s) changes storage {
        standardNo = s;
    }

    public view function absInfo() returns AbsInfo {
        AbsInfo info;
        info.standard = standardNo;
        info.specVersion = 4294967296;
        info.implVersion = 4294967296;
        return info;
    }
}
"#;

/// A contract that is not an ABS contract. NON-PRODUCTION: test fixture.
const BARE: &str = r#"
contract Bare {
    version 0.2;
    uses Auth;

    private UInt64 n;

    constructor(Signer caller) changes storage {
        n = 0;
    }

    public function poke(Signer caller) changes storage {
        n = n + 1;
    }
}
"#;

fn reference(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://law.example/{n}"))
        .text("abs.source/v1");
}

fn member_args(set: &[[u8; 20]], threshold: u8) -> Encoder {
    let mut e = Encoder::new();
    e.count(set.len());
    for m in set {
        e.address(m);
    }
    e.u8(threshold);
    e
}

fn constructor_args(
    council: &[[u8; 20]],
    ct: u8,
    pausers: &[[u8; 20]],
    pt: u8,
    window: u64,
) -> Vec<u8> {
    let mut e = member_args(council, ct);
    let rest = member_args(pausers, pt).finish();
    e.raw(&rest).u64(window);
    e.finish()
}

fn optional_u64(r: &mut AceReader<'_>) -> Option<u64> {
    match r.u8().unwrap() {
        0 => None,
        _ => Some(r.u64().unwrap()),
    }
}

#[derive(Debug, PartialEq, Eq, Clone)]
struct ServiceView {
    id: [u8; 32],
    name: String,
    standard: u16,
    class: u16,
    immutable: bool,
    delay: u64,
    current: [u8; 20],
    code: [u8; 32],
    spec: u64,
    layout: u64,
    revision: u32,
}

fn decode_service(bytes: &[u8]) -> ServiceView {
    let mut r = AceReader::new(bytes);
    let s = ServiceView {
        id: r.array().unwrap(),
        name: String::from_utf8(r.bytes(64).unwrap().to_vec()).unwrap(),
        standard: r.u16().unwrap(),
        class: r.u16().unwrap(),
        immutable: r.bool().unwrap(),
        delay: r.u64().unwrap(),
        current: r.array().unwrap(),
        code: r.array().unwrap(),
        spec: r.u64().unwrap(),
        layout: r.u64().unwrap(),
        revision: r.u32().unwrap(),
    };
    r.finish().unwrap();
    s
}

#[derive(Debug, PartialEq, Eq, Clone)]
struct ProposalView {
    id: [u8; 32],
    service: [u8; 32],
    successor: [u8; 20],
    code: [u8; 32],
    layout: u64,
    from_revision: u32,
    epoch: u64,
    proposer: [u8; 20],
    approvals: u8,
    proposed_at: u64,
    ready_at: Option<u64>,
    status: u16,
}

fn decode_proposal(bytes: &[u8]) -> ProposalView {
    let mut r = AceReader::new(bytes);
    let id = r.array().unwrap();
    let service = r.array().unwrap();
    let successor = r.array().unwrap();
    let code = r.array().unwrap();
    let layout = r.u64().unwrap();
    let _: [u8; 32] = r.array().unwrap();
    r.bytes(200).unwrap();
    r.bytes(64).unwrap();
    let p = ProposalView {
        id,
        service,
        successor,
        code,
        layout,
        from_revision: r.u32().unwrap(),
        epoch: r.u64().unwrap(),
        proposer: r.array().unwrap(),
        approvals: r.u8().unwrap(),
        proposed_at: r.u64().unwrap(),
        ready_at: optional_u64(&mut r),
        status: r.u16().unwrap(),
    };
    r.finish().unwrap();
    p
}

#[derive(Debug, PartialEq, Eq, Clone)]
struct RevisionView {
    revision: u32,
    target: [u8; 20],
    code: [u8; 32],
    spec: u64,
    implementation: u64,
    layout: u64,
    activated: u64,
    proposal: [u8; 32],
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    register: Address,
    package: Package,
    reference: u8,
}

/// A deployed service implementation: its address and code hash.
#[derive(Clone, Copy)]
struct Impl {
    at: Address,
    code: [u8; 32],
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let council: Vec<[u8; 20]> = [C1, C2, C3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();
    let pausers: Vec<[u8; 20]> = [P1, P2, P3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();
    let (register, package) = support::deploy(
        &mut net,
        &support::source(REGISTER_SOURCE),
        constructor_args(&council, 2, &pausers, 2, WINDOW),
    )
    .unwrap();
    World {
        net,
        register,
        package,
        reference: 0,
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

    fn view_bool(&self, routine: &str, args: Vec<u8>) -> bool {
        match self.view(routine, args).as_slice() {
            [0] => false,
            [1] => true,
            other => panic!("not a Boolean: {other:?}"),
        }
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

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        [self.reference; 32]
    }

    fn action(&self, kind: &str, set: u8, params: &[u8], reference: &[u8; 32]) -> [u8; 32] {
        let epoch = u64::from_le_bytes(self.view("setEpochOf", vec![set]).try_into().unwrap());
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&self.register.to_bytes())
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(reference);
        hash_of(&e.finish())
    }

    /// Two members of `set` approve; a third carries it out.
    fn governed(&mut self, set: u8, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let reference = self.next_reference();
        let action = self.action(kind, set, params, &reference);
        let (approve, members) = if set == 1 {
            ("approve", [C1, C2, C3])
        } else {
            ("approvePause", [P1, P2, P3])
        };
        for who in &members[..2] {
            World::ok(&self.call(*who, approve, action.to_vec()));
        }
        self.call(members[2], routine, cat(&[params, &reference]))
    }

    fn deploy_impl(&mut self, standard: u16, spec: u64, implementation: u64, layout: u64) -> Impl {
        let mut e = Encoder::new();
        e.u16(standard).u64(spec).u64(implementation).u64(layout);
        let (at, package) = support::deploy(&mut self.net, VERSIONED, e.finish()).unwrap();
        Impl {
            at,
            code: *package.code_hash().as_bytes(),
        }
    }

    fn deploy_plain(&mut self, standard: u16) -> Impl {
        let (at, package) =
            support::deploy(&mut self.net, PLAIN, standard.to_le_bytes().to_vec()).unwrap();
        Impl {
            at,
            code: *package.code_hash().as_bytes(),
        }
    }

    fn registration(
        name: &str,
        standard: u16,
        class: u16,
        immutable: bool,
        delay: u64,
        target: &Impl,
        layout: u64,
    ) -> Vec<u8> {
        let mut e = Encoder::new();
        e.text(name)
            .u16(standard)
            .variant(class)
            .boolean(immutable)
            .u64(delay)
            .address(&target.at.to_bytes())
            .hash(&target.code)
            .u64(layout);
        reference(&mut e, 70);
        e.finish()
    }

    fn register_service(&mut self, params: &[u8]) -> Receipt {
        self.governed(1, "abs028.register", "registerService", params)
    }

    /// A financial service "abs.service.documents" of standard 16 at a fresh implementation,
    /// layout 1; its id and the implementation.
    fn financial_service(&mut self) -> ([u8; 32], Impl) {
        let v1 = self.deploy_impl(SERVED, V1, V1, 1);
        let params = World::registration(
            "abs.service.documents",
            SERVED,
            FINANCIAL,
            false,
            FINANCIAL_DELAY,
            &v1,
            1,
        );
        World::ok(&self.register_service(&params));
        (blake3_text("abs.service.documents"), v1)
    }

    fn request(service: &[u8; 32], successor: &Impl, layout: u64, migration: bool) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(service)
            .address(&successor.at.to_bytes())
            .hash(&successor.code)
            .u64(layout);
        if migration {
            e.hash(&[71; 32])
                .text("https://ops.example/migration/1")
                .text("abs.migration/v1");
        } else {
            e.hash(&[0; 32]).text("").text("");
        }
        e.finish()
    }

    /// Proposes as `who`; the proposal id, from the `UpgradeProposed` event.
    fn propose(&mut self, who: usize, request: &[u8]) -> Result<[u8; 32], Box<Receipt>> {
        let r = self.call(who, "proposeUpgrade", request.to_vec());
        if r.status != ReceiptStatus::Success {
            return Err(Box::new(r));
        }
        Ok(r.events[0].data[10..42].try_into().unwrap())
    }

    fn finish_migration(&mut self, successor: &Impl, predecessor: &Impl) {
        World::ok(&support::call(
            &mut self.net,
            OUTSIDER,
            successor.at,
            "finishMigration",
            predecessor.at.to_bytes().to_vec(),
        ));
    }

    fn service(&self, id: &[u8; 32]) -> ServiceView {
        decode_service(&self.view("service", id.to_vec()))
    }

    fn proposal(&self, id: &[u8; 32]) -> ProposalView {
        decode_proposal(&self.view("proposal", id.to_vec()))
    }

    fn history(&self, id: &[u8; 32], from: u32) -> (Vec<RevisionView>, Option<u32>) {
        let bytes = self.view("history", cat(&[id, &from.to_le_bytes()]));
        let mut r = AceReader::new(&bytes);
        let n = r.u32().unwrap();
        let revisions = (0..n)
            .map(|_| RevisionView {
                revision: r.u32().unwrap(),
                target: r.array().unwrap(),
                code: r.array().unwrap(),
                spec: r.u64().unwrap(),
                implementation: r.u64().unwrap(),
                layout: r.u64().unwrap(),
                activated: r.u64().unwrap(),
                proposal: r.array().unwrap(),
            })
            .collect();
        let next = match r.u8().unwrap() {
            0 => None,
            _ => Some(r.u32().unwrap()),
        };
        r.finish().unwrap();
        (revisions, next)
    }

    fn skip_ms(&mut self, ms: u64) {
        self.net.skip_slots(ms / SLOT_MS);
    }

    /// A successor of the same standard, queued by C1 and C2; its proposal id.
    fn queued(&mut self, service: &[u8; 32], successor: &Impl, layout: u64) -> [u8; 32] {
        let id = self
            .propose(C1, &World::request(service, successor, layout, true))
            .unwrap();
        World::ok(&self.call(C2, "approveUpgrade", id.to_vec()));
        id
    }

    fn pause_order(service: &[u8; 32], reason: u16, duration: u64) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(service).u16(reason).u64(duration);
        reference(&mut e, 72);
        e.finish()
    }

    fn paused(&self, service: &[u8; 32]) -> bool {
        self.view_bool("isPaused", service.to_vec())
    }
}

// ---------------------------------------------------------------- deployment

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 28, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("councilThresholdOf", Vec::new()), vec![2]);
    assert_eq!(w.view("pauserThresholdOf", Vec::new()), vec![2]);
    for (class, days) in [(FINANCIAL, 7u64), (GOVERNMENT, 3), (INFRASTRUCTURE, 2)] {
        assert_eq!(
            w.view("minimumDelayMs", class.to_le_bytes().to_vec()),
            (days * DAY_MS).to_le_bytes().to_vec()
        );
    }
    let mut info = Encoder::new();
    info.u16(28)
        .u64(V1)
        .u64(V1)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 28, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert!(w.view_bool("supportsInterface", interface::core_id().to_vec()));
}

#[test]
fn c02_the_constructor_refuses_single_key_sets_and_bad_settings() {
    let mut w = world();
    let (a, b, c) = (w.addr(C1), w.addr(C2), w.addr(P1));
    let source = support::source(REGISTER_SOURCE);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (
            constructor_args(&[a, b], 1, &[c, b], 2, WINDOW),
            "InvalidInput",
        ),
        (
            constructor_args(&[a, b], 2, &[c, b], 1, WINDOW),
            "InvalidInput",
        ),
        (
            constructor_args(&[a], 1, &[c, b], 2, WINDOW),
            "InvalidInput",
        ),
        (
            constructor_args(&[a, b], 3, &[c, b], 2, WINDOW),
            "InvalidInput",
        ),
        (
            constructor_args(&[a, a], 2, &[c, b], 2, WINDOW),
            "AlreadyExists",
        ),
        (
            constructor_args(&[a, [0; 20]], 2, &[c, b], 2, WINDOW),
            "ZeroAddress",
        ),
        (constructor_args(&[a, b], 2, &[c, b], 2, 9), "InvalidInput"),
    ];
    for (args, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

// ---------------------------------------------------------------- services

#[test]
fn c03_services_are_registered_by_the_council_against_the_real_code() {
    let mut w = world();
    let at = next_block_ms(&w.net);
    let (id, v1) = w.financial_service();
    assert_eq!(
        w.view(
            "serviceId",
            Encoder::new().text("abs.service.documents").finish()
        ),
        id.to_vec()
    );
    assert_eq!(
        w.service(&id),
        ServiceView {
            id,
            name: "abs.service.documents".into(),
            standard: SERVED,
            class: FINANCIAL,
            immutable: false,
            delay: FINANCIAL_DELAY,
            current: v1.at.to_bytes(),
            code: v1.code,
            spec: V1,
            layout: 1,
            revision: 1,
        }
    );
    assert_eq!(w.view("current", id.to_vec()), v1.at.to_bytes().to_vec());
    let (h, next) = w.history(&id, 1);
    assert_eq!(next, None);
    assert_eq!(h.len(), 1);
    assert!(h[0].activated >= at);
    assert_eq!(
        (h[0].revision, h[0].target, h[0].proposal),
        (1, v1.at.to_bytes(), [0; 32])
    );

    let other = w.deploy_impl(SERVED, V1, V1, 1);
    let plain = w.deploy_plain(SERVED);
    let (bare, bare_package) = support::deploy(&mut w.net, BARE, Vec::new()).unwrap();
    let bare = Impl {
        at: bare,
        code: *bare_package.code_hash().as_bytes(),
    };
    let account = Impl {
        at: w.net.address(OUTSIDER),
        code: [1; 32],
    };
    let wrong_code = Impl {
        at: other.at,
        code: plain.code,
    };
    let reg = |name: &str, standard: u16, class: u16, delay: u64, target: &Impl| {
        World::registration(name, standard, class, false, delay, target, 1)
    };
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (
            reg("", SERVED, FINANCIAL, FINANCIAL_DELAY, &other),
            "InvalidInput",
        ),
        (
            reg("s.x", SERVED, FINANCIAL, FINANCIAL_DELAY - 1, &other),
            "InvalidInput",
        ),
        (
            reg("s.x", SERVED, GOVERNMENT, 3 * DAY_MS - 1, &other),
            "InvalidInput",
        ),
        (
            reg("s.x", SERVED, INFRASTRUCTURE, 2 * DAY_MS - 1, &other),
            "InvalidInput",
        ),
        (
            reg("s.x", SERVED, INFRASTRUCTURE, 30 * DAY_MS + 1, &other),
            "InvalidInput",
        ),
        (
            reg(
                "abs.service.documents",
                SERVED,
                FINANCIAL,
                FINANCIAL_DELAY,
                &other,
            ),
            "AlreadyExists",
        ),
        (
            reg("s.x", SERVED, FINANCIAL, FINANCIAL_DELAY, &wrong_code),
            "SuccessorCodeMismatch",
        ),
        (
            reg("s.x", SERVED, FINANCIAL, FINANCIAL_DELAY, &account),
            "Unsupported",
        ),
        (
            reg("s.x", SERVED, FINANCIAL, FINANCIAL_DELAY, &bare),
            "Unsupported",
        ),
        (
            reg("s.x", 17, FINANCIAL, FINANCIAL_DELAY, &other),
            "StandardMismatch",
        ),
    ];
    for (params, wanted) in cases {
        let r = w.register_service(&params);
        w.refused(&r, wanted);
    }
    // A plain ABS contract can be registered; the minimum delays are inclusive.
    World::ok(&w.register_service(&reg("s.plain", SERVED, INFRASTRUCTURE, 2 * DAY_MS, &plain)));
    let r = w.call(
        OUTSIDER,
        "registerService",
        cat(&[
            &reg("s.y", SERVED, FINANCIAL, FINANCIAL_DELAY, &other),
            &[9; 32],
        ]),
    );
    w.refused(&r, "Unauthorized");
}

// ---------------------------------------------------------------- upgrades

#[test]
fn c04_an_upgrade_runs_proposal_approval_timelock_migration_and_switch() {
    let mut w = world();
    let (id, v1) = w.financial_service();
    let v2 = w.deploy_impl(SERVED, V1_1, V1_1, 2);
    let proposed_at = next_block_ms(&w.net);
    let p = w.propose(C1, &World::request(&id, &v2, 2, true)).unwrap();
    let pending = w.proposal(&p);
    assert_eq!(
        (
            pending.status,
            pending.approvals,
            pending.ready_at,
            pending.proposer
        ),
        (PENDING, 1, None, w.addr(C1)),
        "the proposer's approval counts; one is not enough"
    );
    assert_eq!(
        (pending.from_revision, pending.epoch, pending.proposed_at),
        (1, 1, proposed_at)
    );
    let r = w.call(C1, "approveUpgrade", p.to_vec());
    w.refused(&r, "AlreadyExists");
    let r = w.call(C1, "executeUpgrade", p.to_vec());
    w.refused(&r, "InvalidState");

    let queued_at = next_block_ms(&w.net);
    World::ok(&w.call(C2, "approveUpgrade", p.to_vec()));
    let queued = w.proposal(&p);
    assert_eq!(
        (queued.status, queued.approvals, queued.ready_at),
        (QUEUED, 2, Some(queued_at + FINANCIAL_DELAY))
    );
    let r = w.call(C3, "approveUpgrade", p.to_vec());
    w.refused(&r, "InvalidState");

    // Before the timelock, nothing moves, migrated or not.
    let r = w.call(C3, "executeUpgrade", p.to_vec());
    w.refused(&r, "TimelockActive");
    w.skip_ms(FINANCIAL_DELAY);
    let r = w.call(C3, "executeUpgrade", p.to_vec());
    w.refused(&r, "MigrationIncomplete");
    w.finish_migration(&v2, &v1);
    let r = w.call(OUTSIDER, "executeUpgrade", p.to_vec());
    w.refused(&r, "Unauthorized");
    let at = next_block_ms(&w.net);
    let r = w.call(C3, "executeUpgrade", p.to_vec());
    World::ok(&r);

    let event = r.events.last().unwrap();
    let mut tail = Encoder::new();
    tail.hash(&p)
        .u32(2)
        .address(&v1.at.to_bytes())
        .address(&v2.at.to_bytes())
        .hash(&v1.code)
        .hash(&v2.code);
    assert!(event.data.ends_with(&tail.finish()));
    assert_eq!(&event.data[10..42], &id);

    let s = w.service(&id);
    assert_eq!(
        (s.current, s.code, s.spec, s.layout, s.revision),
        (v2.at.to_bytes(), v2.code, V1_1, 2, 2)
    );
    assert_eq!(w.view("current", id.to_vec()), v2.at.to_bytes().to_vec());
    assert_eq!(w.proposal(&p).status, EXECUTED);
    let (h, _) = w.history(&id, 1);
    assert_eq!(h.len(), 2);
    assert_eq!(
        h[0].target,
        v1.at.to_bytes(),
        "history keeps every revision"
    );
    assert_eq!(
        h[1],
        RevisionView {
            revision: 2,
            target: v2.at.to_bytes(),
            code: v2.code,
            spec: V1_1,
            implementation: V1_1,
            layout: 2,
            activated: at,
            proposal: p,
        }
    );
    let r = w.call(C3, "executeUpgrade", p.to_vec());
    w.refused(&r, "InvalidState");
}

#[test]
fn c05_proposals_are_checked_against_the_service_and_the_successors_code() {
    let mut w = world();
    let (id, _) = w.financial_service();
    let good = w.deploy_impl(SERVED, V1_1, V1_1, 1);
    let current = Impl {
        at: Address::from_bytes(w.service(&id).current),
        code: w.service(&id).code,
    };
    let other_standard = w.deploy_impl(17, V1, V1, 1);
    let next_major = w.deploy_impl(SERVED, V2, V2, 1);
    let wrong_code = Impl {
        at: good.at,
        code: [5; 32],
    };
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (World::request(&id, &current, 1, false), "InvalidInput"),
        (World::request(&id, &good, 0, false), "LayoutIncompatible"),
        (World::request(&id, &good, 2, false), "LayoutIncompatible"),
        (
            World::request(&id, &wrong_code, 1, false),
            "SuccessorCodeMismatch",
        ),
        (
            World::request(&id, &other_standard, 1, false),
            "StandardMismatch",
        ),
        (
            World::request(&id, &next_major, 1, false),
            "StandardMismatch",
        ),
        (World::request(&[4; 32], &good, 1, false), "NotFound"),
    ];
    for (request, wanted) in cases {
        let r = w.propose(C1, &request).unwrap_err();
        w.refused(&r, wanted);
    }
    let r = w
        .propose(OUTSIDER, &World::request(&id, &good, 1, false))
        .unwrap_err();
    w.refused(&r, "Unauthorized");
    let r = w
        .propose(P1, &World::request(&id, &good, 1, false))
        .unwrap_err();
    w.refused(&r, "Unauthorized");
    // Same layout needs no migration reference; a newer one does.
    w.propose(C1, &World::request(&id, &good, 1, false))
        .unwrap();
    w.propose(C1, &World::request(&id, &good, 3, true)).unwrap();

    // An immutable service never takes a proposal.
    let fixed = w.deploy_impl(SERVED, V1, V1, 1);
    World::ok(&w.register_service(&World::registration(
        "abs.service.fixed",
        SERVED,
        GOVERNMENT,
        true,
        3 * DAY_MS,
        &fixed,
        1,
    )));
    let fixed_id = blake3_text("abs.service.fixed");
    assert!(w.service(&fixed_id).immutable);
    let r = w
        .propose(C1, &World::request(&fixed_id, &good, 1, false))
        .unwrap_err();
    w.refused(&r, "ServiceImmutable");
}

#[test]
fn c06_execution_rechecks_the_successor_the_window_and_staleness() {
    let mut w = world();
    let (id, v1) = w.financial_service();

    // A successor that cannot answer for its layout and migration is refused at execution.
    let plain = w.deploy_plain(SERVED);
    let p = w.queued(&id, &plain, 1);
    w.skip_ms(FINANCIAL_DELAY);
    let r = w.call(C3, "executeUpgrade", p.to_vec());
    w.refused(&r, "Unsupported");

    // A successor whose layout differs from the proposal.
    let odd = w.deploy_impl(SERVED, V1, V1, 5);
    w.finish_migration(&odd, &v1);
    let p = w.queued(&id, &odd, 4);
    w.skip_ms(FINANCIAL_DELAY);
    let r = w.call(C3, "executeUpgrade", p.to_vec());
    w.refused(&r, "LayoutIncompatible");

    // The execution window closes 14 days after the timelock.
    let late = w.deploy_impl(SERVED, V1, V1, 2);
    w.finish_migration(&late, &v1);
    let p = w.queued(&id, &late, 2);
    w.skip_ms(FINANCIAL_DELAY + EXECUTION_WINDOW);
    let r = w.call(C3, "executeUpgrade", p.to_vec());
    w.refused(&r, "Expired");

    // Two queued proposals for one revision: once one runs, the other is stale.
    let a = w.deploy_impl(SERVED, V1, V1, 2);
    let b = w.deploy_impl(SERVED, V1, V1, 2);
    w.finish_migration(&a, &v1);
    w.finish_migration(&b, &v1);
    let pa = w.queued(&id, &a, 2);
    let pb = w.queued(&id, &b, 2);
    w.skip_ms(FINANCIAL_DELAY);
    World::ok(&w.call(C3, "executeUpgrade", pa.to_vec()));
    let r = w.call(C3, "executeUpgrade", pb.to_vec());
    w.refused(&r, "ProposalStale");
    assert_eq!(w.service(&id).current, a.at.to_bytes());
}

#[test]
fn c07_no_single_member_upgrades_and_any_member_can_stop_a_proposal() {
    let mut w = world();
    let (id, v1) = w.financial_service();
    let v2 = w.deploy_impl(SERVED, V1, V1, 1);
    w.finish_migration(&v2, &v1);
    let p = w.propose(C1, &World::request(&id, &v2, 1, false)).unwrap();
    w.skip_ms(FINANCIAL_DELAY * 2);
    let r = w.call(C1, "executeUpgrade", p.to_vec());
    w.refused(&r, "InvalidState");
    assert_eq!(w.proposal(&p).status, PENDING, "one approval never queues");

    World::ok(&w.call(C3, "cancelUpgrade", p.to_vec()));
    assert_eq!(w.proposal(&p).status, CANCELLED);
    let r = w.call(C2, "approveUpgrade", p.to_vec());
    w.refused(&r, "InvalidState");
    let r = w.call(C2, "cancelUpgrade", p.to_vec());
    w.refused(&r, "InvalidState");

    let q = w.queued(&id, &v2, 1);
    let r = w.call(OUTSIDER, "cancelUpgrade", q.to_vec());
    w.refused(&r, "Unauthorized");
    let r = w.call(P1, "cancelUpgrade", q.to_vec());
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(C2, "cancelUpgrade", q.to_vec()));
    w.skip_ms(FINANCIAL_DELAY);
    let r = w.call(C3, "executeUpgrade", q.to_vec());
    w.refused(&r, "InvalidState");
    assert_eq!(w.service(&id).current, v1.at.to_bytes());
    let r = support::simulate(&w.net, w.register, "proposal", [3; 32].to_vec());
    w.refused(&r, "NotFound");
}

#[test]
fn c08_a_new_council_voids_the_old_councils_proposals() {
    let mut w = world();
    let (id, v1) = w.financial_service();
    let v2 = w.deploy_impl(SERVED, V1, V1, 1);
    w.finish_migration(&v2, &v1);
    let queued = w.queued(&id, &v2, 1);
    let pending = w.propose(C1, &World::request(&id, &v2, 1, false)).unwrap();
    let mut change = member_args(&[w.addr(C1), w.addr(C2), w.addr(OUTSIDER)], 2);
    reference(&mut change, 73);
    World::ok(&w.governed(
        1,
        "abs028.replaceCouncil",
        "replaceCouncil",
        &change.finish(),
    ));
    assert_eq!(w.view("setEpochOf", vec![1]), 2u64.to_le_bytes().to_vec());
    w.skip_ms(FINANCIAL_DELAY);
    let r = w.call(C1, "executeUpgrade", queued.to_vec());
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(OUTSIDER, "approveUpgrade", pending.to_vec());
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(C3, "approveUpgrade", pending.to_vec());
    w.refused(&r, "Unauthorized");
    assert_eq!(w.service(&id).current, v1.at.to_bytes());
}

// ---------------------------------------------------------------- emergency pause

#[test]
fn c09_pausers_pause_briefly_with_a_reason_and_the_pause_expires() {
    let mut w = world();
    let (id, _) = w.financial_service();
    assert!(!w.paused(&id));
    let max = 3 * DAY_MS;
    for (reason, duration) in [(0u16, DAY_MS), (7, DAY_MS), (1, 0), (1, max + 1)] {
        let r = w.governed(
            2,
            "abs028.pause",
            "emergencyPause",
            &World::pause_order(&id, reason, duration),
        );
        w.refused(&r, "InvalidInput");
    }
    let r = w.governed(
        2,
        "abs028.pause",
        "emergencyPause",
        &World::pause_order(&[4; 32], 1, DAY_MS),
    );
    w.refused(&r, "NotFound");
    // Two approval blocks run before the pause itself.
    let at = next_block_ms(&w.net) + 2 * SLOT_MS;
    let r = w.governed(
        2,
        "abs028.pause",
        "emergencyPause",
        &World::pause_order(&id, 2, DAY_MS),
    );
    World::ok(&r);
    assert!(w.paused(&id));
    let mut state = Encoder::new();
    state.u64(at + DAY_MS).u16(2).hash(&[72; 32]);
    assert_eq!(w.view("pauseOf", id.to_vec()), state.finish());
    let r = w.governed(
        2,
        "abs028.pause",
        "emergencyPause",
        &World::pause_order(&id, 2, DAY_MS),
    );
    w.refused(&r, "Paused");
    w.skip_ms(DAY_MS);
    assert!(!w.paused(&id), "a pause expires by itself");

    // Paused again, then lifted early.
    World::ok(&w.governed(
        2,
        "abs028.pause",
        "emergencyPause",
        &World::pause_order(&id, 3, max),
    ));
    let mut lift = Encoder::new();
    lift.hash(&id);
    reference(&mut lift, 74);
    let lift = lift.finish();
    World::ok(&w.governed(2, "abs028.lift", "liftPause", &lift));
    assert!(!w.paused(&id));
    let r = w.governed(2, "abs028.lift", "liftPause", &lift);
    w.refused(&r, "InvalidState");
}

#[test]
fn c10_pausers_and_council_cannot_act_for_each_other() {
    let mut w = world();
    let (id, v1) = w.financial_service();
    let order = World::pause_order(&id, 1, DAY_MS);
    let reference_hash = w.next_reference();
    let action = w.action("abs028.pause", 2, &order, &reference_hash);
    // Council approvals do not count for a pause, and council members cannot approve one.
    for who in [C1, C2] {
        let r = w.call(who, "approvePause", action.to_vec());
        w.refused(&r, "Unauthorized");
        World::ok(&w.call(who, "approve", action.to_vec()));
    }
    let r = w.call(P1, "emergencyPause", cat(&[&order, &reference_hash]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(C3, "emergencyPause", cat(&[&order, &reference_hash]));
    w.refused(&r, "Unauthorized");
    // Pausers cannot propose, approve, cancel or execute upgrades, nor register services.
    let v2 = w.deploy_impl(SERVED, V1, V1, 1);
    w.finish_migration(&v2, &v1);
    let p = w.propose(C1, &World::request(&id, &v2, 1, false)).unwrap();
    for routine in ["approveUpgrade", "cancelUpgrade", "executeUpgrade"] {
        let r = w.call(P1, routine, p.to_vec());
        w.refused(&r, "Unauthorized");
    }
    // A pause neither blocks nor hastens an upgrade.
    World::ok(&w.governed(2, "abs028.pause", "emergencyPause", &order));
    World::ok(&w.call(C2, "approveUpgrade", p.to_vec()));
    let r = w.call(C3, "executeUpgrade", p.to_vec());
    w.refused(&r, "TimelockActive");
    w.skip_ms(FINANCIAL_DELAY);
    World::ok(&w.call(C3, "executeUpgrade", p.to_vec()));
}

// ---------------------------------------------------------------- approvals

#[test]
fn c11_member_approvals_expire_revoke_and_run_once() {
    let mut w = world();
    let v1 = w.deploy_impl(SERVED, V1, V1, 1);
    let params = World::registration(
        "abs.service.x",
        SERVED,
        INFRASTRUCTURE,
        false,
        2 * DAY_MS,
        &v1,
        1,
    );
    let reference_hash = w.next_reference();
    let action = w.action("abs028.register", 1, &params, &reference_hash);
    World::ok(&w.call(C1, "approve", action.to_vec()));
    let r = w.call(C1, "approve", action.to_vec());
    w.refused(&r, "AlreadyExists");
    let r = w.call(C3, "registerService", cat(&[&params, &reference_hash]));
    w.refused(&r, "ThresholdNotMet");
    World::ok(&w.call(C1, "revokeApproval", action.to_vec()));
    let r = w.call(C1, "revokeApproval", action.to_vec());
    w.refused(&r, "NotFound");
    World::ok(&w.call(C1, "approve", action.to_vec()));
    World::ok(&w.call(C2, "approve", action.to_vec()));
    World::ok(&w.call(C3, "registerService", cat(&[&params, &reference_hash])));
    assert!(w.view_bool("isExecuted", action.to_vec()));
    let r = w.call(C3, "registerService", cat(&[&params, &reference_hash]));
    w.refused(&r, "Replay");

    let reference_hash = w.next_reference();
    let late = w.action("abs028.register", 1, &params, &reference_hash);
    World::ok(&w.call(C1, "approve", late.to_vec()));
    for _ in 0..=WINDOW {
        w.net.produce(vec![]).unwrap();
    }
    let r = w.call(C2, "approve", late.to_vec());
    w.refused(&r, "Expired");

    // Pausers are replaced by the council, which also voids their standing approvals.
    let order = World::pause_order(&blake3_text("abs.service.x"), 1, DAY_MS);
    let reference_hash = w.next_reference();
    let pause = w.action("abs028.pause", 2, &order, &reference_hash);
    World::ok(&w.call(P1, "approvePause", pause.to_vec()));
    World::ok(&w.call(P2, "approvePause", pause.to_vec()));
    let mut change = member_args(&[w.addr(P1), w.addr(OUTSIDER)], 2);
    reference(&mut change, 75);
    World::ok(&w.governed(
        1,
        "abs028.replacePausers",
        "replacePausers",
        &change.finish(),
    ));
    let r = w.call(P1, "emergencyPause", cat(&[&order, &reference_hash]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(P3, "approvePause", [1; 32].to_vec());
    w.refused(&r, "Unauthorized");
}

#[test]
fn c12_council_routines_refuse_everyone_else() {
    let mut w = world();
    let v1 = w.deploy_impl(SERVED, V1, V1, 1);
    let mut change = member_args(&[w.addr(OUTSIDER), w.addr(P1)], 2);
    reference(&mut change, 76);
    let change = change.finish();
    let routines: Vec<(&str, Vec<u8>)> = vec![
        (
            "registerService",
            World::registration("s.z", SERVED, FINANCIAL, false, FINANCIAL_DELAY, &v1, 1),
        ),
        ("replaceCouncil", change.clone()),
        ("replacePausers", change),
    ];
    for (routine, params) in routines {
        for who in [OUTSIDER, P1] {
            let r = w.call(who, routine, cat(&[&params, &[9; 32]]));
            w.refused(&r, "Unauthorized");
        }
    }
    for routine in ["approve", "revokeApproval"] {
        let r = w.call(P1, routine, [1; 32].to_vec());
        w.refused(&r, "Unauthorized");
    }
    let r = support::simulate(&w.net, w.register, "service", [1; 32].to_vec());
    w.refused(&r, "NotFound");
}

// ---------------------------------------------------------------- invariants

/// Per slot: proposal id, its successor, the members that approved, status, ready time.
type Slots = Vec<Option<([u8; 32], Impl, Vec<usize>, u16, Option<u64>)>>;

#[test]
fn c13_random_proposal_sequences_match_the_model() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};

    let mut runner = TestRunner::new(Config {
        cases: 5,
        rng_seed: RngSeed::Fixed(28_028),
        failure_persistence: None,
        ..Config::default()
    });
    // (operation, proposal slot 0..3, council member 0..3)
    let op = (0u8..6, 0usize..3, 0usize..3);
    runner
        .run(&proptest::collection::vec(op, 6..16), |ops| {
            let mut w = world();
            let (id, v1) = w.financial_service();
            let members = [C1, C2, C3];
            let mut slots: Slots = vec![None; 3];
            let mut current = v1;
            let mut revision = 1u32;
            for (kind, i, m) in ops {
                let who = members[m];
                match (kind, slots[i].clone()) {
                    (0, None) => {
                        let next = w.deploy_impl(SERVED, V1, V1, 1);
                        w.finish_migration(&next, &current);
                        let p = w
                            .propose(who, &World::request(&id, &next, 1, false))
                            .unwrap();
                        slots[i] = Some((p, next, vec![who], PENDING, None));
                    }
                    (1, Some((p, next, mut by, status, ready))) => {
                        let r = w.call(who, "approveUpgrade", p.to_vec());
                        if status != PENDING {
                            w.refused(&r, "InvalidState");
                        } else if by.contains(&who) {
                            w.refused(&r, "AlreadyExists");
                        } else {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            let at = next_block_ms(&w.net) - SLOT_MS;
                            by.push(who);
                            slots[i] = Some((p, next, by, QUEUED, Some(at + FINANCIAL_DELAY)));
                            let _ = ready;
                        }
                    }
                    (2, Some((p, next, by, status, ready))) => {
                        let r = w.call(who, "cancelUpgrade", p.to_vec());
                        if status == PENDING || status == QUEUED {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            slots[i] = Some((p, next, by, CANCELLED, ready));
                        } else {
                            w.refused(&r, "InvalidState");
                        }
                    }
                    (3, Some((p, next, by, status, ready))) => {
                        let now = next_block_ms(&w.net);
                        let r = w.call(who, "executeUpgrade", p.to_vec());
                        let stale = w.proposal(&p).from_revision != revision;
                        match (status, ready) {
                            (QUEUED, Some(at)) if now < at => w.refused(&r, "TimelockActive"),
                            (QUEUED, Some(at)) if now >= at + EXECUTION_WINDOW => {
                                w.refused(&r, "Expired");
                            }
                            (QUEUED, Some(_)) if stale => w.refused(&r, "ProposalStale"),
                            (QUEUED, Some(_)) => {
                                prop_assert_eq!(r.status, ReceiptStatus::Success);
                                current = next;
                                revision += 1;
                                slots[i] = Some((p, next, by, EXECUTED, ready));
                            }
                            _ => w.refused(&r, "InvalidState"),
                        }
                    }
                    (4, _) => w.skip_ms(4 * DAY_MS),
                    (5, Some((_, _, _, status, _)))
                        if status == EXECUTED || status == CANCELLED =>
                    {
                        slots[i] = None;
                    }
                    _ => {}
                }
                // The model: the pointer moves only through executed proposals; every
                // proposal's status is as tracked; history has one entry per revision.
                let s = w.service(&id);
                prop_assert_eq!(s.current, current.at.to_bytes());
                prop_assert_eq!(s.revision, revision);
                prop_assert_eq!(
                    w.history(&id, 1).0.len(),
                    usize::try_from(revision).unwrap()
                );
                for (p, _, by, status, _) in slots.iter().flatten() {
                    let view = w.proposal(p);
                    prop_assert_eq!(view.status, *status);
                    prop_assert_eq!(usize::from(view.approvals), by.len());
                }
            }
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------- resources

#[test]
fn c14_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let v1 = w.deploy_impl(SERVED, V1, V1, 1);
    let params = World::registration(
        "abs.service.documents",
        SERVED,
        FINANCIAL,
        false,
        FINANCIAL_DELAY,
        &v1,
        1,
    );
    let r = w.register_service(&params);
    World::ok(&r);
    let register = r.eu_used;
    let id = blake3_text("abs.service.documents");
    let mut current = v1;
    for _ in 0..17 {
        let next = w.deploy_impl(SERVED, V1, V1, 1);
        w.finish_migration(&next, &current);
        let p = w.queued(&id, &next, 1);
        w.skip_ms(FINANCIAL_DELAY);
        World::ok(&w.call(C3, "executeUpgrade", p.to_vec()));
        current = next;
    }
    let next = w.deploy_impl(SERVED, V1, V1, 2);
    w.finish_migration(&next, &current);
    let r = w.call(C1, "proposeUpgrade", World::request(&id, &next, 2, true));
    World::ok(&r);
    let propose = r.eu_used;
    let p: [u8; 32] = r.events[0].data[10..42].try_into().unwrap();
    let r = w.call(C2, "approveUpgrade", p.to_vec());
    World::ok(&r);
    let approve = r.eu_used;
    w.skip_ms(FINANCIAL_DELAY);
    let r = w.call(C3, "executeUpgrade", p.to_vec());
    World::ok(&r);
    let execute = r.eu_used;
    let r = support::simulate(
        &w.net,
        w.register,
        "history",
        cat(&[&id, &1u32.to_le_bytes()]),
    );
    World::ok(&r);
    let history = r.eu_used;
    assert_eq!(w.history(&id, 1).1, Some(17));
    let r = w.governed(
        2,
        "abs028.pause",
        "emergencyPause",
        &World::pause_order(&id, 1, DAY_MS),
    );
    World::ok(&r);
    let pause = r.eu_used;
    assert!(register <= 70_000, "registerService: {register}");
    assert!(propose <= 65_000, "proposeUpgrade: {propose}");
    assert!(approve <= 45_000, "approveUpgrade: {approve}");
    assert!(execute <= 71_000, "executeUpgrade: {execute}");
    assert!(history <= 53_000, "history, a full page: {history}");
    assert!(pause <= 52_000, "emergencyPause: {pause}");
}
