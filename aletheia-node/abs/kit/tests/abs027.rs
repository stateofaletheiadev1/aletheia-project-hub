//! ABS-027 Interface Registry, end to end: `Abs027InterfaceRegistry.arno` registering real
//! ABS contracts and fixtures, compiled by the real compiler and driven by signed transactions on
//! a devnet running protocol version 4. Test names map to the conformance requirements in
//! docs/abs/standards/ABS-027.md.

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
use aletheia_core::Address;
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::Devnet;
use aletheia_vm::Package;
use support::{CHAIN_ID, cat};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const PUBLISHER: usize = 4;
const OUTSIDER: usize = 5;
const ACCOUNTS: usize = 6;
const WINDOW: u64 = 20;

const ACTIVE: u16 = 0;
const INVALID: u16 = 1;
const DEPRECATED: u16 = 2;
const ONE: u64 = 1 << 32;

const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-027-interface-registry/Abs027InterfaceRegistry.arno";
const ABS014_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";

/// An ABS-shaped contract whose answers can be switched: it lists the core interface and three
/// of its own, answers for them only while honest, and reports the implementation version it is
/// told. NON-PRODUCTION: test fixture.
const CHAMELEON: &str = r#"
contract Chameleon {
    version 0.2;
    uses Auth, Crypto;

    record AbsInfo {
        UInt16 standard;
        UInt64 specVersion;
        UInt64 implVersion;
        List of Hash max 4 interfaces;
    }

    record InterfaceDescription {
        Text max 32 tag;
        UInt16 standard;
        UInt16 major;
        List of Text max 160 max 64 routines;
    }

    private Boolean honest;
    private UInt64 reportedImpl;
    private List of Hash max 4 ids;

    constructor(Signer caller) changes storage {
        honest = true;
        reportedImpl = 4294967296;
        List of Text max 160 max 64 routines;
        routines.add("absInfo()->AbsInfo");
        routines.add("supportsInterface(Hash)->Boolean");
        InterfaceDescription d;
        d.tag = "abs.interface/v1";
        d.standard = 27;
        d.major = 1;
        d.routines = routines;
        ids.add(hashOf(d));
        ids.add(blake3("chameleon.one"));
        ids.add(blake3("chameleon.two"));
        ids.add(blake3("chameleon.three"));
    }

    public view function absInfo() returns AbsInfo {
        AbsInfo info;
        info.standard = 900;
        info.specVersion = 4294967296;
        info.implVersion = reportedImpl;
        info.interfaces = ids;
        return info;
    }

    public view function supportsInterface(Hash id) returns Boolean {
        if not honest {
            return false;
        }
        for each known in ids {
            if known is id {
                return true;
            }
        }
        return false;
    }

    public function setHonest(Signer caller, Boolean value) changes storage {
        honest = value;
    }

    public function setImpl(Signer caller, UInt64 value) changes storage {
        reportedImpl = value;
    }
}
"#;

/// A contract with no ABS discovery at all. NON-PRODUCTION: test fixture.
const PLAIN: &str = r#"
contract Plain {
    version 0.2;
    uses Auth;

    private UInt64 count;

    public function bump(Signer caller) changes storage {
        count = count + 1;
    }
}
"#;

fn one() -> [u8; 32] {
    blake3_text("chameleon.one")
}

fn chameleon_ids() -> Vec<[u8; 32]> {
    vec![
        interface::core_id(),
        one(),
        blake3_text("chameleon.two"),
        blake3_text("chameleon.three"),
    ]
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://source.example/{n}"))
        .text("abs.source/v1");
}

fn constructor_args(
    governors: &[[u8; 20]],
    threshold: u8,
    window: u64,
    publishers: &[[u8; 20]],
) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(governors.len());
    for g in governors {
        e.address(g);
    }
    e.u8(threshold).u64(window).count(publishers.len());
    for p in publishers {
        e.address(p);
    }
    e.finish()
}

fn registration(
    target: &Address,
    ids: &[[u8; 32]],
    code: &[u8; 32],
    spec: u64,
    uri: &str,
) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(&target.to_bytes()).count(ids.len());
    for id in ids {
        e.hash(id);
    }
    e.hash(code)
        .u64(spec)
        .hash(&[3; 32])
        .text(uri)
        .text("abs.build/v1");
    e.finish()
}

/// A deployed contract and its code hash.
#[derive(Clone, Copy)]
struct Deployed {
    at: Address,
    code: [u8; 32],
}

fn deploy(net: &mut Devnet, source: &str, args: Vec<u8>) -> (Deployed, Package) {
    let (at, package) = support::deploy(net, source, args).unwrap();
    let code = *package.code_hash().as_bytes();
    (Deployed { at, code }, package)
}

struct World {
    net: Devnet,
    registry: Address,
    package: Package,
    abs014: Deployed,
    abs014_package: Package,
    reference: u8,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors: Vec<[u8; 20]> = [G1, G2, G3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();
    let publisher = net.address(PUBLISHER).to_bytes();
    let (registry, package) = deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        constructor_args(&governors, 2, WINDOW, &[publisher]),
    );
    let mut registrars = Encoder::new();
    registrars.count(3);
    for g in &governors {
        registrars.address(g);
    }
    registrars.u8(2).u64(WINDOW).u64(12);
    let (abs014, abs014_package) = deploy(
        &mut net,
        &support::source(ABS014_SOURCE),
        registrars.finish(),
    );
    World {
        net,
        registry: registry.at,
        package,
        abs014,
        abs014_package,
        reference: 0,
    }
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let registry = self.registry;
        support::call(&mut self.net, from, registry, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.registry, routine, args)
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.registry), r),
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

    fn action(&self, kind: &str, params: &[u8], reference: &[u8; 32]) -> [u8; 32] {
        let epoch = u64::from_le_bytes(self.view("governorEpoch", Vec::new()).try_into().unwrap());
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&self.registry.to_bytes())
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

    fn abs014_ids(&self) -> Vec<[u8; 32]> {
        vec![
            interface::core_id(),
            interface::standard_id(&self.abs014_package, 14, 1).unwrap(),
        ]
    }

    fn register(&mut self, target: &Deployed, ids: &[[u8; 32]]) -> Receipt {
        self.call(
            PUBLISHER,
            "register",
            registration(
                &target.at,
                ids,
                &target.code,
                ONE,
                "https://source.example/build",
            ),
        )
    }

    fn chameleon(&mut self) -> Deployed {
        deploy(&mut self.net, CHAMELEON, Vec::new()).0
    }

    fn registered_chameleon(&mut self) -> Deployed {
        let c = self.chameleon();
        World::ok(&self.register(&c, &chameleon_ids()));
        c
    }

    fn set(&mut self, target: &Deployed, routine: &str, args: Vec<u8>) {
        World::ok(&support::call(
            &mut self.net,
            OUTSIDER,
            target.at,
            routine,
            args,
        ));
    }

    fn validate(&mut self, target: &Deployed) -> Receipt {
        self.call(OUTSIDER, "validate", target.at.to_bytes().to_vec())
    }

    fn deprecate(&mut self, target: &Deployed) -> Receipt {
        let mut e = Encoder::new();
        e.address(&target.at.to_bytes());
        cite(&mut e, 70);
        let params = e.finish();
        self.governed("abs027.deprecate", "deprecate", &params)
    }

    fn lookup(&self, target: &Deployed) -> Vec<u8> {
        self.view("lookup", target.at.to_bytes().to_vec())
    }

    /// The entry's status and last validated height, read from the end of the record.
    fn status(&self, target: &Deployed) -> (u16, u64) {
        let out = self.lookup(target);
        let n = out.len();
        let status = u16::from_le_bytes([out[n - 42], out[n - 41]]);
        let height = u64::from_le_bytes(out[n - 40..n - 32].try_into().unwrap());
        (status, height)
    }

    fn find(&self, id: &[u8; 32], cursor: u64) -> Vec<u8> {
        self.view("find", cat(&[id, &cursor.to_le_bytes()]))
    }
}

fn page(contracts: &[Address], next: Option<u64>) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(contracts.len());
    for c in contracts {
        e.address(&c.to_bytes());
    }
    match next {
        Some(n) => e.some().u64(n),
        None => e.nothing(),
    };
    e.finish()
}

// ---------------------------------------------------------------- deployment

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 27, &Codes::load().unwrap()).is_empty());
    assert_eq!(
        w.view("coreInterfaceId", Vec::new()),
        interface::core_id().to_vec()
    );
    let mut publishers = Encoder::new();
    publishers.count(1).address(&w.addr(PUBLISHER));
    assert_eq!(w.view("publisherSet", Vec::new()), publishers.finish());
    let mut info = Encoder::new();
    info.u16(27)
        .u64(ONE)
        .u64(ONE)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 27, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
}

#[test]
fn c02_the_constructor_refuses_bad_governors_publishers_and_settings() {
    let mut w = world();
    let a = w.addr(G1);
    let b = w.addr(G2);
    let p = w.addr(PUBLISHER);
    let source = support::source(REGISTRY_SOURCE);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (constructor_args(&[], 1, WINDOW, &[p]), "InvalidInput"),
        (constructor_args(&[a, b], 0, WINDOW, &[p]), "InvalidInput"),
        (constructor_args(&[a, b], 3, WINDOW, &[p]), "InvalidInput"),
        (constructor_args(&[a, a], 1, WINDOW, &[p]), "AlreadyExists"),
        (
            constructor_args(&[a, [0; 20]], 1, WINDOW, &[p]),
            "ZeroAddress",
        ),
        (constructor_args(&[a, b], 1, 9, &[p]), "InvalidInput"),
        (
            constructor_args(&[a, b], 1, WINDOW, &[p, [0; 20]]),
            "ZeroAddress",
        ),
        (
            constructor_args(&[a, b], 1, WINDOW, &[p, p]),
            "AlreadyExists",
        ),
    ];
    for (args, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
    // No publishers at genesis is allowed: the governors appoint them later.
    support::deploy(
        &mut w.net,
        &source,
        constructor_args(&[a, b], 1, WINDOW, &[]),
    )
    .unwrap();
}

// ---------------------------------------------------------------- registration

#[test]
fn c03_a_registration_is_checked_against_the_chain_and_recorded() {
    let mut w = world();
    let target = w.abs014;
    let ids = w.abs014_ids();
    let r = w.register(&target, &ids);
    World::ok(&r);
    let mut entry = Encoder::new();
    entry
        .address(&target.at.to_bytes())
        .hash(&target.code)
        .u16(14)
        .u64(ONE)
        .u64(ONE)
        .count(2)
        .hash(&ids[0])
        .hash(&ids[1])
        .hash(&[3; 32])
        .text("https://source.example/build")
        .text("abs.build/v1")
        .address(&w.addr(PUBLISHER))
        .u64(r.height)
        .variant(ACTIVE)
        .u64(r.height)
        .hash(&[0; 32]);
    assert_eq!(w.lookup(&target), entry.finish());
    assert_eq!(
        w.view("isRegistered", target.at.to_bytes().to_vec()),
        vec![1]
    );

    let event = r.events.last().unwrap();
    let mut data = Encoder::new();
    data.u16(27)
        .u64(ONE)
        .hash(&[0; 32])
        .address(&w.addr(PUBLISHER))
        .u64(u64::from_le_bytes(event.data[62..70].try_into().unwrap()))
        .address(&target.at.to_bytes())
        .u16(14)
        .u64(ONE)
        .hash(&target.code);
    assert_eq!(event.data, data.finish());

    for id in &ids {
        assert_eq!(w.find(id, 1), page(&[target.at], None));
        assert_eq!(
            w.view("indexSize", id.to_vec()),
            1u64.to_le_bytes().to_vec()
        );
    }
    assert_eq!(w.find(&[9; 32], 1), page(&[], None));
    let r = support::simulate(
        &w.net,
        w.registry,
        "find",
        cat(&[&ids[0], &0u64.to_le_bytes()]),
    );
    w.refused(&r, "InvalidInput");
}

#[test]
fn c04_false_or_malformed_registrations_are_refused() {
    let mut w = world();
    let target = w.abs014;
    let ids = w.abs014_ids();
    let (plain, _) = deploy(&mut w.net, PLAIN, Vec::new());
    let person = Address::from_bytes(w.addr(OUTSIDER));
    let at = target.at;
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (
            registration(&Address::from_bytes([0; 20]), &ids, &target.code, ONE, "u"),
            "ZeroAddress",
        ),
        (
            registration(&at, &ids, &[1; 32], ONE, "u"),
            "CodeHashMismatch",
        ),
        (
            registration(&person, &ids, &[0; 32], ONE, "u"),
            "CodeHashMismatch",
        ),
        (
            registration(&plain.at, &[interface::core_id()], &plain.code, ONE, "u"),
            "InterfaceNotSupported",
        ),
        (
            registration(&at, &[ids[0], [5; 32]], &target.code, ONE, "u"),
            "InterfaceNotSupported",
        ),
        (
            registration(&at, &[], &target.code, ONE, "u"),
            "InvalidInput",
        ),
        (
            registration(&at, &[ids[1]], &target.code, ONE, "u"),
            "InvalidInput",
        ),
        (
            registration(&at, &[ids[0], ids[0]], &target.code, ONE, "u"),
            "AlreadyExists",
        ),
        (
            registration(&at, &ids, &target.code, ONE + 1, "u"),
            "InvalidInput",
        ),
        (
            registration(&at, &ids, &target.code, ONE, ""),
            "InvalidInput",
        ),
    ];
    for (args, wanted) in cases {
        let r = w.call(PUBLISHER, "register", args);
        w.refused(&r, wanted);
    }
    let r = w.call(
        OUTSIDER,
        "register",
        registration(&at, &ids, &target.code, ONE, "u"),
    );
    w.refused(&r, "Unauthorized");
    // The registry cannot enter itself: calling back into it is refused, so it does not
    // answer for itself during its own registration.
    let me = w.registry;
    let own_code = *w.package.code_hash().as_bytes();
    let r = w.call(
        PUBLISHER,
        "register",
        registration(&me, &[interface::core_id()], &own_code, ONE, "u"),
    );
    w.refused(&r, "InterfaceNotSupported");

    World::ok(&w.register(&target, &ids));
    let r = w.register(&target, &ids);
    w.refused(&r, "AlreadyExists");
    assert_eq!(
        w.view("indexSize", ids[0].to_vec()),
        1u64.to_le_bytes().to_vec()
    );
}

#[test]
fn c05_a_contract_that_lists_an_interface_but_denies_it_is_refused() {
    let mut w = world();
    let c = w.chameleon();
    w.set(&c, "setHonest", vec![0]);
    let r = w.register(&c, &chameleon_ids());
    w.refused(&r, "InterfaceNotSupported");
    w.set(&c, "setHonest", vec![1]);
    World::ok(&w.register(&c, &chameleon_ids()));
    assert_eq!(w.find(&one(), 1), page(&[c.at], None));
}

// ---------------------------------------------------------------- validation and deprecation

#[test]
fn c06_anyone_can_revalidate_and_failing_entries_leave_discovery_until_they_pass() {
    let mut w = world();
    let c = w.registered_chameleon();
    let r = w.validate(&c);
    World::ok(&r);
    assert_eq!(w.status(&c), (ACTIVE, r.height));
    let passed = r.events.last().unwrap().data.last().copied();
    assert_eq!(passed, Some(1));

    w.set(&c, "setHonest", vec![0]);
    let r = w.validate(&c);
    World::ok(&r);
    assert_eq!(r.events.last().unwrap().data.last().copied(), Some(0));
    let (status, last) = w.status(&c);
    assert_eq!(status, INVALID);
    assert!(
        last < r.height,
        "a failed check does not count as validated"
    );
    assert_eq!(w.find(&one(), 1), page(&[], None));

    w.set(&c, "setHonest", vec![1]);
    World::ok(&w.validate(&c));
    assert_eq!(w.status(&c).0, ACTIVE);
    assert_eq!(w.find(&one(), 1), page(&[c.at], None));

    // A different reported implementation version is a different contract than the one
    // registered.
    w.set(&c, "setImpl", (ONE + 1).to_le_bytes().to_vec());
    World::ok(&w.validate(&c));
    assert_eq!(w.status(&c).0, INVALID);

    let r = w.call(OUTSIDER, "validate", w.addr(G1).to_vec());
    w.refused(&r, "NotFound");
}

#[test]
fn c07_deprecation_is_by_the_governors_with_a_basis_and_final() {
    let mut w = world();
    let c = w.registered_chameleon();
    let mut bare = Encoder::new();
    bare.address(&c.at.to_bytes())
        .hash(&[1; 32])
        .text("")
        .text("");
    let r = w.governed("abs027.deprecate", "deprecate", &bare.finish());
    w.refused(&r, "InvalidInput");
    let r = w.deprecate(&c);
    World::ok(&r);
    let out = w.lookup(&c);
    assert_eq!(&out[out.len() - 32..], &[70; 32], "the basis is recorded");
    assert_eq!(w.status(&c).0, DEPRECATED);
    assert_eq!(w.find(&one(), 1), page(&[], None));
    let r = w.deprecate(&c);
    w.refused(&r, "InvalidState");
    let r = w.validate(&c);
    w.refused(&r, "InvalidState");
    let r = w.register(&c, &chameleon_ids());
    w.refused(&r, "AlreadyExists");
    let unknown = Deployed {
        at: Address::from_bytes(w.addr(OUTSIDER)),
        code: [0; 32],
    };
    let r = w.deprecate(&unknown);
    w.refused(&r, "NotFound");
}

// ---------------------------------------------------------------- discovery

#[test]
fn c08_find_pages_through_active_entries_in_bounded_steps() {
    let mut w = world();
    let all: Vec<Deployed> = (0..34).map(|_| w.registered_chameleon()).collect();
    let at: Vec<Address> = all.iter().map(|d| d.at).collect();
    assert_eq!(w.find(&one(), 1), page(&at[..16], Some(17)));
    assert_eq!(w.find(&one(), 17), page(&at[16..32], Some(33)));
    assert_eq!(w.find(&one(), 33), page(&at[32..], None));
    assert_eq!(w.find(&one(), 35), page(&[], None));

    // Deprecated entries are skipped; a page looks at no more than 32 positions.
    for d in &all[..30] {
        World::ok(&w.deprecate(d));
    }
    assert_eq!(w.find(&one(), 1), page(&at[30..32], Some(33)));
    assert_eq!(w.find(&one(), 33), page(&at[32..], None));
}

// ---------------------------------------------------------------- governance

#[test]
fn c09_publishers_are_appointed_and_removed_by_the_governors() {
    let mut w = world();
    let change = |account: [u8; 20], allowed: bool| {
        let mut e = Encoder::new();
        e.address(&account).boolean(allowed);
        cite(&mut e, 71);
        e.finish()
    };
    let outsider = w.addr(OUTSIDER);
    let publisher = w.addr(PUBLISHER);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (change(publisher, true), "AlreadyExists"),
        (change(outsider, false), "NotFound"),
        (change([0; 20], true), "ZeroAddress"),
    ];
    for (params, wanted) in cases {
        let r = w.governed("abs027.setPublisher", "setPublisher", &params);
        w.refused(&r, wanted);
    }
    World::ok(&w.governed(
        "abs027.setPublisher",
        "setPublisher",
        &change(outsider, true),
    ));
    let c = w.chameleon();
    let r = w.call(
        OUTSIDER,
        "register",
        registration(&c.at, &chameleon_ids(), &c.code, ONE, "u"),
    );
    World::ok(&r);
    World::ok(&w.governed(
        "abs027.setPublisher",
        "setPublisher",
        &change(publisher, false),
    ));
    assert_eq!(w.view("isPublisher", publisher.to_vec()), vec![0]);
    let d = w.chameleon();
    let r = w.register(&d, &chameleon_ids());
    w.refused(&r, "Unauthorized");
}

#[test]
fn c10_governor_routines_refuse_everyone_else_and_change_nothing() {
    let mut w = world();
    let c = w.registered_chameleon();
    let before = w.lookup(&c);
    let mut deprecation = Encoder::new();
    deprecation.address(&c.at.to_bytes());
    cite(&mut deprecation, 72);
    let mut publisher = Encoder::new();
    publisher.address(&w.addr(OUTSIDER)).boolean(true);
    cite(&mut publisher, 73);
    let mut governors = Encoder::new();
    governors.count(1).address(&w.addr(OUTSIDER)).u8(1);
    cite(&mut governors, 74);
    let routines: Vec<(&str, Vec<u8>)> = vec![
        ("deprecate", deprecation.finish()),
        ("setPublisher", publisher.finish()),
        ("replaceGovernors", governors.finish()),
    ];
    for (routine, params) in routines {
        for who in [PUBLISHER, OUTSIDER] {
            let r = w.call(who, routine, cat(&[&params, &[9; 32]]));
            w.refused(&r, "Unauthorized");
        }
    }
    for routine in ["approve", "revokeApproval"] {
        let r = w.call(PUBLISHER, routine, [1; 32].to_vec());
        w.refused(&r, "Unauthorized");
    }
    assert_eq!(w.lookup(&c), before);
    assert_eq!(w.view("isPublisher", w.addr(OUTSIDER).to_vec()), vec![0]);
}

// ---------------------------------------------------------------- invariants

#[test]
fn c11_discovery_matches_a_reference_model_over_random_sequences() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};

    let mut runner = TestRunner::new(Config {
        cases: 5,
        rng_seed: RngSeed::Fixed(27_027),
        failure_persistence: None,
        ..Config::default()
    });
    // (operation, contract 0..6)
    let op = (0u8..5, 0usize..6);
    runner
        .run(&proptest::collection::vec(op, 8..20), |ops| {
            let mut w = world();
            let pool: Vec<Deployed> = (0..6).map(|_| w.chameleon()).collect();
            // Model: registration order, and per contract (registered, honest, status).
            let mut order: Vec<usize> = Vec::new();
            let mut honest = [true; 6];
            let mut status: [Option<u16>; 6] = [None; 6];
            for (kind, i) in ops {
                let c = pool[i];
                match kind {
                    0 => {
                        let r = w.register(&c, &chameleon_ids());
                        let fine = status[i].is_none() && honest[i];
                        prop_assert_eq!(r.status == ReceiptStatus::Success, fine);
                        if fine {
                            status[i] = Some(ACTIVE);
                            order.push(i);
                        }
                    }
                    1 => {
                        honest[i] = !honest[i];
                        w.set(&c, "setHonest", vec![u8::from(honest[i])]);
                    }
                    2 => {
                        let r = w.validate(&c);
                        match status[i] {
                            Some(DEPRECATED) | None => {
                                prop_assert!(r.status != ReceiptStatus::Success)
                            }
                            Some(_) => {
                                prop_assert_eq!(r.status, ReceiptStatus::Success);
                                status[i] = Some(if honest[i] { ACTIVE } else { INVALID });
                            }
                        }
                    }
                    3 => {
                        let r = w.deprecate(&c);
                        match status[i] {
                            Some(DEPRECATED) | None => {
                                prop_assert!(r.status != ReceiptStatus::Success)
                            }
                            Some(_) => {
                                prop_assert_eq!(r.status, ReceiptStatus::Success);
                                status[i] = Some(DEPRECATED);
                            }
                        }
                    }
                    _ => {}
                }
                let expected: Vec<Address> = order
                    .iter()
                    .filter(|j| status[**j] == Some(ACTIVE))
                    .map(|j| pool[*j].at)
                    .collect();
                for id in chameleon_ids() {
                    prop_assert_eq!(w.find(&id, 1), page(&expected, None));
                }
            }
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------- resources

#[test]
fn c12_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    // Four interfaces, each checked by a contract call.
    let all: Vec<Deployed> = (0..32).map(|_| w.chameleon()).collect();
    let mut register = 0;
    for c in &all {
        let r = w.register(c, &chameleon_ids());
        World::ok(&r);
        register = register.max(r.eu_used);
    }
    let r = w.validate(&all[0]);
    World::ok(&r);
    let validate = r.eu_used;
    // Every other entry deprecated: a page looks at all 32 positions and returns 16.
    for c in all.iter().step_by(2) {
        World::ok(&w.deprecate(c));
    }
    let r = support::simulate(
        &w.net,
        w.registry,
        "find",
        cat(&[&one(), &1u64.to_le_bytes()]),
    );
    World::ok(&r);
    let expected: Vec<Address> = all.iter().skip(1).step_by(2).map(|d| d.at).collect();
    assert_eq!(r.return_data, page(&expected, None));
    let find = r.eu_used;
    assert!(register <= 135_000, "register, four interfaces: {register}");
    assert!(validate <= 64_000, "validate, four interfaces: {validate}");
    assert!(find <= 60_000, "find, a full page: {find}");
}
