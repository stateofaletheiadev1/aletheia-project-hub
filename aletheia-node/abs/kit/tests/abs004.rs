//! ABS-004 Multi-Asset, end to end: `Abs004MultiAsset.arno`, compiled by the real compiler and
//! driven by signed transactions on a devnet running protocol version 4, with receiver contracts
//! that accept, decline or send units straight back, and a second deployment as successor.
//! Owners, classes and amounts are synthetic. Test names map to the conformance requirements in
//! docs/abs/standards/ABS-004.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use std::collections::{BTreeMap, BTreeSet};

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::{Address, ErrorCode};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::SLOT_MS;
use aletheia_vm::Package;
use support::{CHAIN_ID, cat};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const I1: usize = 4;
const I2: usize = 5;
const I3: usize = 6;
const OWNER_A: usize = 7;
const OWNER_B: usize = 8;
const OWNER_C: usize = 9;
const OPERATOR: usize = 10;
const OUTSIDER: usize = 11;
const ACCOUNTS: usize = 12;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const DELAY_MS: u64 = 7 * DAY_MS;
const UNIT: u128 = 1_000_000;

const GOVERNORS: u8 = 1;
const ISSUERS: u8 = 2;

const FUNGIBLE: u16 = 0;
const UNIQUE: u16 = 1;

/// A fungible class with 6 decimals and a cap of 10,000 units.
const GOLD: u8 = 0x41;
const GOLD_CAP: u128 = 10_000 * UNIT;
/// A unique class.
const SEAT: u8 = 0x42;
/// A fungible class with no decimals and no cap.
const FREE: u8 = 0x43;

/// Receiver behaviours of the vault fixture.
const ACCEPT: u8 = 0;
const DECLINE: u8 = 1;
const SEND_BACK: u8 = 2;

const REGISTRY_SOURCE: &str = "contracts/standards/abs-004-multi-asset/Abs004MultiAsset.arno";

/// A contract that holds units: it declares the interface it is given, accepts, declines or
/// tries to send what it receives straight back, and can pass units on.
const VAULT: &str = r#"
contract Vault {
    version 0.2;
    uses Auth, Contracts;

    interface Registry {
        function transferTo(Signer caller, Address recipient, Hash classId, UInt128 amount,
            Bytes max 256 data);
    }

    record Delivery {
        Address registry;
        Address operator;
        Address from;
        List of Hash max 16 classIds;
        List of UInt128 max 16 amounts;
        Bytes max 256 data;
        Boolean batch;
        UInt64 count;
    }

    error Declined "The vault declines these units.";

    private Hash declared;
    private UInt8 behaviour;
    private Delivery last;

    constructor(Signer caller, Hash receiverInterface, UInt8 mode) changes storage {
        declared = receiverInterface;
        behaviour = mode;
    }

    public view function supportsInterface(Hash id) returns Boolean {
        return id is declared;
    }

    public function onAbs004Received(Signer caller, Address operator, Address from,
        Hash classId, UInt128 amount, Bytes max 256 data) changes storage, calls contracts
    {
        require behaviour is not 1 otherwise Declined;
        if behaviour is 2 {
            Registry(caller.address).transferTo(from, classId, amount, data);
        }
        List of Hash max 16 ids;
        ids.add(classId);
        List of UInt128 max 16 amounts;
        amounts.add(amount);
        keep(caller.address, operator, from, ids, amounts, data, false);
    }

    public function onAbs004BatchReceived(Signer caller, Address operator, Address from,
        List of Hash max 16 classIds, List of UInt128 max 16 amounts, Bytes max 256 data)
        changes storage
    {
        require behaviour is not 1 otherwise Declined;
        keep(caller.address, operator, from, classIds, amounts, data, true);
    }

    public function forward(Signer caller, Address registry, Address recipient, Hash classId,
        UInt128 amount) calls contracts
    {
        Bytes max 256 none;
        Registry(registry).transferTo(recipient, classId, amount, none);
    }

    public view function lastDelivery() returns Delivery {
        return last;
    }

    private function keep(Address registry, Address operator, Address from,
        List of Hash max 16 classIds, List of UInt128 max 16 amounts, Bytes max 256 data,
        Boolean batch) changes storage
    {
        Delivery d;
        d.registry = registry;
        d.operator = operator;
        d.from = from;
        d.classIds = classIds;
        d.amounts = amounts;
        d.data = data;
        d.batch = batch;
        d.count = last.count + 1;
        last = d;
    }
}
"#;

/// A contract with neither receiver routines nor ABS-004 discovery; as a successor it claims to
/// be another standard.
const IMPOSTOR: &str = r"
contract Impostor {
    version 0.2;
    uses Auth;

    record AbsInfo {
        UInt16 standard;
        UInt64 specVersion;
        UInt64 implVersion;
        List of Hash max 4 interfaces;
    }

    private Address claimed;

    constructor(Signer caller, Address predecessorRegistry) changes storage {
        claimed = predecessorRegistry;
    }

    public view function absInfo() returns AbsInfo {
        AbsInfo info;
        info.standard = 3;
        info.specVersion = 4294967296;
        info.implVersion = 4294967296;
        return info;
    }

    public view function predecessorOf() returns Optional of Address {
        return some(claimed);
    }
}
";

// ---------------------------------------------------------------- encodings

#[derive(Clone)]
struct Config {
    name: &'static str,
    holder_destroy: bool,
    authority_destroy: bool,
    compliance: Option<[u8; 20]>,
    governors: Vec<[u8; 20]>,
    governor_threshold: u8,
    issuers: Vec<[u8; 20]>,
    issuer_threshold: u8,
    window: u64,
    delay: u64,
    predecessor: Option<[u8; 20]>,
}

impl Config {
    fn settings(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.text(self.name)
            .boolean(self.holder_destroy)
            .boolean(self.authority_destroy);
        match self.compliance {
            Some(c) => e.some().address(&c),
            None => e.nothing(),
        };
        e.finish()
    }

    fn args(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.raw(&self.settings());
        members(&mut e, &self.governors);
        e.u8(self.governor_threshold);
        members(&mut e, &self.issuers);
        e.u8(self.issuer_threshold).u64(self.window).u64(self.delay);
        match self.predecessor {
            Some(p) => e.some().address(&p),
            None => e.nothing(),
        };
        e.finish()
    }
}

fn members(e: &mut Encoder, set: &[[u8; 20]]) {
    e.count(set.len());
    for m in set {
        e.address(m);
    }
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://law.example/{n}"))
        .text("abs.source/v1");
}

fn class(n: u8) -> [u8; 32] {
    [n; 32]
}

fn digest(n: u8) -> [u8; 32] {
    blake3_text(&format!("class/{n}"))
}

fn reference(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(&digest(n))
        .text(&format!("https://assets.example/{n}.json"))
        .text("abs.class-metadata/v1");
    e.finish()
}

fn optional(v: Option<u128>) -> Vec<u8> {
    let mut e = Encoder::new();
    match v {
        Some(x) => e.some().u128(x),
        None => e.nothing(),
    };
    e.finish()
}

fn new_class(n: u8, kind: u16, decimals: u8, max: Option<u128>) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(&class(n))
        .variant(kind)
        .u8(decimals)
        .raw(&optional(max))
        .raw(&reference(n));
    cite(&mut e, 91);
    e.finish()
}

fn issuance(n: u8, to: &[u8; 20], amount: u128, data: &str) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(&class(n)).address(to).u128(amount).text(data);
    cite(&mut e, 92);
    e.finish()
}

fn destruction(owner: &[u8; 20], n: u8, amount: u128) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(owner).hash(&class(n)).u128(amount);
    cite(&mut e, 93);
    e.finish()
}

fn member_change(set: &[[u8; 20]], threshold: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, set);
    e.u8(threshold);
    cite(&mut e, 94);
    e.finish()
}

fn retirement(successor: &Address, code: &[u8; 32]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(&successor.to_bytes()).hash(code);
    cite(&mut e, 95);
    e.finish()
}

fn send(to: &[u8; 20], n: u8, amount: u128, data: &str) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(to).hash(&class(n)).u128(amount).text(data);
    e.finish()
}

fn send_from(from: &[u8; 20], to: &[u8; 20], n: u8, amount: u128) -> Vec<u8> {
    cat(&[from, &send(to, n, amount, "")])
}

fn lists(items: &[(u8, u128)]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(items.len());
    for (n, _) in items {
        e.hash(&class(*n));
    }
    e.count(items.len());
    for (_, a) in items {
        e.u128(*a);
    }
    e.finish()
}

fn batch(to: &[u8; 20], items: &[(u8, u128)], data: &str) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(to).raw(&lists(items)).text(data);
    e.finish()
}

fn batch_from(from: &[u8; 20], to: &[u8; 20], items: &[(u8, u128)]) -> Vec<u8> {
    cat(&[from, &batch(to, items, "")])
}

fn operator(who: &[u8; 20], approved: bool) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(who).boolean(approved);
    e.finish()
}

fn holdings(list: &[([u8; 20], u8)]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(list.len());
    for (owner, n) in list {
        e.address(owner).hash(&class(*n));
    }
    e.finish()
}

fn u64_of(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes.try_into().unwrap())
}

fn u128_of(bytes: &[u8]) -> u128 {
    u128::from_le_bytes(bytes.try_into().unwrap())
}

fn event_named<'a>(r: &'a Receipt, name: &str) -> Vec<&'a [u8]> {
    let wanted = blake3_text(&format!("arno.{name}"));
    r.events
        .iter()
        .filter(|e| e.event_type.as_bytes() == &wanted)
        .map(|e| e.data.as_slice())
        .collect()
}

fn receiver_interface() -> [u8; 32] {
    interface::interface_id(
        4,
        1,
        &[
            "onAbs004BatchReceived(Signer,Address,Address,List of Hash max 16,List of UInt128 max 16,Bytes max 256)".to_owned(),
            "onAbs004Received(Signer,Address,Address,Hash,UInt128,Bytes max 256)".to_owned(),
        ],
    )
}

/// `ClassInfo` as the contract encodes it.
fn class_info(
    kind: u16,
    decimals: u8,
    supply: u128,
    max: Option<u128>,
    n: u8,
    issued: u128,
) -> Vec<u8> {
    let mut e = Encoder::new();
    e.variant(kind)
        .u8(decimals)
        .u128(supply)
        .raw(&optional(max))
        .raw(&reference(n))
        .u128(issued);
    e.finish()
}

// ---------------------------------------------------------------- the world

struct World {
    net: aletheia_test_harness::Devnet,
    registry: Address,
    package: Package,
    config: Config,
    reference: u8,
}

fn base_config(net: &aletheia_test_harness::Devnet) -> Config {
    let a = |i: usize| net.address(i).to_bytes();
    Config {
        name: "Aletheia Cultural Assets",
        holder_destroy: true,
        authority_destroy: true,
        compliance: None,
        governors: vec![a(G1), a(G2), a(G3)],
        governor_threshold: 2,
        issuers: vec![a(I1), a(I2), a(I3)],
        issuer_threshold: 2,
        window: WINDOW,
        delay: DELAY_MS,
        predecessor: None,
    }
}

/// GOLD: 1,000 units to A and 500 to B; SEAT to A; FREE created, nothing issued.
fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let config = base_config(&net);
    let (registry, package) =
        support::deploy(&mut net, &support::source(REGISTRY_SOURCE), config.args()).unwrap();
    let mut w = World {
        net,
        registry,
        package,
        config,
        reference: 0,
    };
    w.create(&new_class(GOLD, FUNGIBLE, 6, Some(GOLD_CAP)));
    w.create(&new_class(SEAT, UNIQUE, 0, Some(1)));
    w.create(&new_class(FREE, FUNGIBLE, 0, None));
    let (a, b) = (w.addr(OWNER_A), w.addr(OWNER_B));
    World::ok(&w.issued(&issuance(GOLD, &a, 1_000 * UNIT, "")));
    World::ok(&w.issued(&issuance(GOLD, &b, 500 * UNIT, "")));
    World::ok(&w.issued(&issuance(SEAT, &a, 1, "")));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let registry = self.registry;
        support::call(&mut self.net, from, registry, routine, args)
    }

    fn call_at(&mut self, at: Address, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view_at(&self, at: Address, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        self.view_at(self.registry, routine, args)
    }

    fn flag_at(&self, at: Address, routine: &str, args: Vec<u8>) -> bool {
        match self.view_at(at, routine, args).as_slice() {
            [0] => false,
            [1] => true,
            other => panic!("not a Boolean: {other:?}"),
        }
    }

    fn held_at(&self, at: Address, who: &[u8; 20], n: u8) -> u128 {
        u128_of(&self.view_at(at, "balanceOf", cat(&[who, &class(n)])))
    }

    fn held(&self, i: usize, n: u8) -> u128 {
        self.held_at(self.registry, &self.addr(i), n)
    }

    /// The class's supply, from `classInfo` (the third field).
    fn supply_at(&self, at: Address, n: u8) -> u128 {
        let info = self.view_at(at, "classInfo", class(n).to_vec());
        u128_of(&info[3..19])
    }

    fn supply(&self, n: u8) -> u128 {
        self.supply_at(self.registry, n)
    }

    fn refused(&self, r: &Receipt, error: &str) {
        self.refused_by(&self.package, self.registry, r, error);
    }

    fn refused_by(&self, package: &Package, at: Address, r: &Receipt, error: &str) {
        assert_eq!(support::error_name(package, Some(&at), r), error, "{r:?}");
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        [self.reference; 32]
    }

    fn action(&self, kind: &str, set: u8, params: &[u8], reference: &[u8; 32]) -> [u8; 32] {
        let epoch = u64_of(&self.view("setEpochOf", vec![set]));
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&self.registry.to_bytes())
            .u8(set)
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(reference);
        hash_of(&e.finish())
    }

    /// Two members of `set` approve; the third carries it out.
    fn by_set(&mut self, set: u8, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let reference = self.next_reference();
        let action = self.action(kind, set, params, &reference);
        let [a, b, c] = if set == GOVERNORS {
            [G1, G2, G3]
        } else {
            [I1, I2, I3]
        };
        for who in [a, b] {
            World::ok(&self.call(who, "approve", action.to_vec()));
        }
        self.call(c, routine, cat(&[params, &reference]))
    }

    fn governed(&mut self, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        self.by_set(GOVERNORS, kind, routine, params)
    }

    fn issued(&mut self, params: &[u8]) -> Receipt {
        self.by_set(ISSUERS, "abs004.issue", "issue", params)
    }

    fn created(&mut self, params: &[u8]) -> Receipt {
        self.by_set(ISSUERS, "abs004.createClass", "createClass", params)
    }

    fn create(&mut self, params: &[u8]) {
        World::ok(&self.created(params));
    }

    fn deploy(&mut self, config: &Config) -> Result<(Address, Package), Box<Receipt>> {
        support::deploy(
            &mut self.net,
            &support::source(REGISTRY_SOURCE),
            config.args(),
        )
    }

    /// A successor of this contract, run by the same sets.
    fn successor(&mut self) -> (Address, Package) {
        let mut c = self.config.clone();
        c.predecessor = Some(self.registry.to_bytes());
        self.deploy(&c).unwrap()
    }

    fn vault(&mut self, declared: [u8; 32], mode: u8) -> (Address, Package) {
        let mut e = Encoder::new();
        e.hash(&declared).u8(mode);
        support::deploy(&mut self.net, VAULT, e.finish()).unwrap()
    }

    /// Runs `f` with the world pointed at another deployment, then points it back.
    fn at<T>(&mut self, at: Address, package: &Package, f: impl FnOnce(&mut World) -> T) -> T {
        let saved = (self.registry, self.package.clone());
        self.registry = at;
        self.package = package.clone();
        let out = f(self);
        (self.registry, self.package) = saved;
        out
    }
}

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 4, &Codes::load().unwrap()).is_empty());
    let mut name = Encoder::new();
    name.text(w.config.name);
    assert_eq!(w.view("name", Vec::new()), name.finish());
    assert_eq!(w.view("contractSettings", Vec::new()), w.config.settings());
    assert_eq!(w.view("batchLimit", Vec::new()), 16u64.to_le_bytes());
    assert_eq!(w.view("classCountOf", Vec::new()), 3u64.to_le_bytes());
    assert_eq!(w.view("setThresholdOf", vec![GOVERNORS]), vec![2]);
    assert_eq!(w.view("setThresholdOf", vec![ISSUERS]), vec![2]);
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    assert_eq!(w.view("retiredTo", Vec::new()), vec![0]);
    assert_eq!(w.view("predecessorOf", Vec::new()), vec![0]);
    assert_eq!(
        w.view("receiverInterface", Vec::new()),
        receiver_interface()
    );
    assert_eq!(
        w.view("classInfo", class(GOLD).to_vec()),
        class_info(
            FUNGIBLE,
            6,
            1_500 * UNIT,
            Some(GOLD_CAP),
            GOLD,
            1_500 * UNIT
        )
    );
    assert_eq!(
        w.view("classInfo", class(SEAT).to_vec()),
        class_info(UNIQUE, 0, 1, Some(1), SEAT, 1)
    );
    assert_eq!(
        w.view("classInfo", class(FREE).to_vec()),
        class_info(FUNGIBLE, 0, 0, None, FREE, 0)
    );
    let mut info = Encoder::new();
    info.u16(4)
        .u64((1 << 32) | (1 << 16))
        .u64((1 << 32) | (1 << 16))
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 4, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert!(w.flag_at(
        w.registry,
        "supportsInterface",
        interface::core_id().to_vec()
    ));
    assert!(!w.flag_at(
        w.registry,
        "supportsInterface",
        receiver_interface().to_vec()
    ));
}

#[test]
fn c02_the_constructor_refuses_bad_settings_and_sets() {
    let mut w = world();
    let base = w.config.clone();
    let g = base.governors.clone();
    let i = base.issuers.clone();
    let edit = |f: &dyn Fn(&mut Config)| {
        let mut c = base.clone();
        f(&mut c);
        c
    };
    let cases: Vec<(Config, &str)> = vec![
        (edit(&|c| c.name = ""), "InvalidInput"),
        (edit(&|c| c.governor_threshold = 0), "InvalidInput"),
        (edit(&|c| c.governor_threshold = 4), "InvalidInput"),
        (edit(&|c| c.governors = vec![g[0], g[0]]), "AlreadyExists"),
        (edit(&|c| c.governors = vec![g[0], [0; 20]]), "ZeroAddress"),
        (edit(&|c| c.issuers = vec![i[0], g[1]]), "InvalidInput"),
        (
            edit(&|c| {
                c.issuers = Vec::new();
                c.issuer_threshold = 0;
            }),
            "InvalidInput",
        ),
        (edit(&|c| c.window = 9), "InvalidInput"),
        (edit(&|c| c.delay = DELAY_MS - 1), "InvalidInput"),
        (edit(&|c| c.delay = 30 * DAY_MS + 1), "InvalidInput"),
        (edit(&|c| c.predecessor = Some([0; 20])), "ZeroAddress"),
    ];
    let source = support::source(REGISTRY_SOURCE);
    for (config, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, config.args()).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
    // Without issuers nothing is ever created.
    let closed = edit(&|c| {
        c.issuers = Vec::new();
        c.issuer_threshold = 0;
        c.authority_destroy = false;
    });
    let (at, package) = w.deploy(&closed).unwrap();
    let r = w.call_at(
        at,
        G1,
        "createClass",
        cat(&[&new_class(1, FUNGIBLE, 0, None), &[1; 32]]),
    );
    w.refused_by(&package, at, &r, "NoIssuers");
}

#[test]
fn c03_classes_are_created_by_the_issuers_once_each_with_consistent_kinds() {
    let mut w = world();
    let r = w.created(&new_class(0x50, UNIQUE, 0, Some(1)));
    World::ok(&r);
    let created = event_named(&r, "ClassCreated")[0];
    assert_eq!(&created[10..42], &class(0x50));
    assert_eq!(&created[70..72], &UNIQUE.to_le_bytes());
    assert!(w.flag_at(w.registry, "classExists", class(0x50).to_vec()));
    assert!(!w.flag_at(w.registry, "classExists", class(0x51).to_vec()));
    assert_eq!(w.view("classCountOf", Vec::new()), 4u64.to_le_bytes());

    for (params, wanted) in [
        (new_class(GOLD, FUNGIBLE, 6, None), "ClassIdUsed"),
        (new_class(0, FUNGIBLE, 6, None), "InvalidInput"),
        (new_class(0x51, FUNGIBLE, 19, None), "InvalidInput"),
        (new_class(0x51, FUNGIBLE, 6, Some(0)), "InvalidInput"),
        (new_class(0x51, UNIQUE, 1, Some(1)), "InvalidInput"),
        (new_class(0x51, UNIQUE, 0, None), "InvalidInput"),
        (new_class(0x51, UNIQUE, 0, Some(2)), "InvalidInput"),
    ] {
        let r = w.created(&params);
        w.refused(&r, wanted);
        assert!(r.events.is_empty());
    }
    let mut no_digest = Encoder::new();
    no_digest
        .hash(&class(0x51))
        .variant(FUNGIBLE)
        .u8(0)
        .nothing()
        .hash(&[0; 32])
        .text("u")
        .text("s");
    cite(&mut no_digest, 91);
    let r = w.created(&no_digest.finish());
    w.refused(&r, "InvalidInput");
    let mut no_basis = Encoder::new();
    no_basis
        .hash(&class(0x51))
        .variant(FUNGIBLE)
        .u8(0)
        .nothing()
        .raw(&reference(0x51))
        .hash(&[1; 32])
        .text("")
        .text("");
    let r = w.created(&no_basis.finish());
    w.refused(&r, "InvalidInput");

    // Issuers only, by their threshold; governors' approvals do not count.
    let params = new_class(0x52, FUNGIBLE, 2, None);
    let tag = w.next_reference();
    let action = w.action("abs004.createClass", ISSUERS, &params, &tag);
    World::ok(&w.call(I1, "approve", action.to_vec()));
    World::ok(&w.call(G1, "approve", action.to_vec()));
    World::ok(&w.call(G2, "approve", action.to_vec()));
    let r = w.call(I1, "createClass", cat(&[&params, &tag]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(G1, "createClass", cat(&[&params, &tag]));
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(I2, "approve", action.to_vec()));
    World::ok(&w.call(I3, "createClass", cat(&[&params, &tag])));
    let r = w.call(I3, "createClass", cat(&[&params, &tag]));
    w.refused(&r, "Replay");
}

#[test]
fn c04_issuance_respects_each_classs_kind_and_cap() {
    let mut w = world();
    let (a, c) = (w.addr(OWNER_A), w.addr(OWNER_C));
    let r = w.issued(&issuance(GOLD, &c, 7 * UNIT, ""));
    World::ok(&r);
    let issued = event_named(&r, "Issued")[0];
    assert_eq!(&issued[10..42], &class(GOLD));
    assert_eq!(&issued[70..90], &c);
    assert_eq!(u128_of(&issued[90..106]), 7 * UNIT);
    assert_eq!(&issued[106..138], &[92; 32]);
    assert_eq!(w.held(OWNER_C, GOLD), 7 * UNIT);
    assert_eq!(w.supply(GOLD), 1_507 * UNIT);

    // A fungible cap bounds the supply held: units destroyed make room again.
    let room = GOLD_CAP - w.supply(GOLD);
    let r = w.issued(&issuance(GOLD, &c, room + 1, ""));
    w.refused(&r, "ClassSupplyExceeded");
    World::ok(&w.issued(&issuance(GOLD, &c, room, "")));
    assert_eq!(w.supply(GOLD), GOLD_CAP);
    World::ok(&w.call(
        OWNER_C,
        "destroy",
        cat(&[&class(GOLD), &UNIT.to_le_bytes()]),
    ));
    World::ok(&w.issued(&issuance(GOLD, &c, UNIT, "")));

    // A unique class has one unit, ever: not again after it is destroyed.
    let r = w.issued(&issuance(SEAT, &c, 1, ""));
    w.refused(&r, "ClassSupplyExceeded");
    World::ok(&w.call(
        OWNER_A,
        "destroy",
        cat(&[&class(SEAT), &1u128.to_le_bytes()]),
    ));
    assert_eq!(w.supply(SEAT), 0);
    let r = w.issued(&issuance(SEAT, &a, 1, ""));
    w.refused(&r, "ClassSupplyExceeded");
    World::ok(&w.created(&new_class(0x60, UNIQUE, 0, Some(1))));
    let r = w.issued(&issuance(0x60, &a, 2, ""));
    w.refused(&r, "ClassSupplyExceeded");

    // An uncapped class stops at 2^128 - 1.
    World::ok(&w.issued(&issuance(FREE, &c, u128::MAX - 1, "")));
    let r = w.issued(&issuance(FREE, &a, 2, ""));
    w.refused(&r, "Overflow");
    World::ok(&w.issued(&issuance(FREE, &a, 1, "")));
    assert_eq!(w.supply(FREE), u128::MAX);

    for (params, wanted) in [
        (issuance(0x77, &c, 1, ""), "NotFound"),
        (issuance(GOLD, &c, 0, ""), "ZeroAmount"),
        (issuance(GOLD, &[0; 20], 1, ""), "ZeroAddress"),
        (
            issuance(GOLD, &w.registry.to_bytes(), 1, ""),
            "InvalidInput",
        ),
    ] {
        let r = w.issued(&params);
        w.refused(&r, wanted);
    }

    // To a contract: it must accept, as for transfers.
    let (vault, _) = w.vault(receiver_interface(), ACCEPT);
    World::ok(&w.issued(&issuance(0x60, &vault.to_bytes(), 1, "minted")));
    let mut delivery = Encoder::new();
    delivery
        .address(&w.registry.to_bytes())
        .address(&w.addr(I3))
        .address(&[0; 20])
        .count(1)
        .hash(&class(0x60))
        .count(1)
        .u128(1)
        .text("minted")
        .boolean(false)
        .u64(1);
    assert_eq!(
        w.view_at(vault, "lastDelivery", Vec::new()),
        delivery.finish()
    );
    let (other, _) = w.vault(blake3_text("another interface"), ACCEPT);
    w.create(&new_class(0x61, FUNGIBLE, 0, None));
    let r = w.issued(&issuance(0x61, &other.to_bytes(), 1, ""));
    w.refused(&r, "ReceiverRejected");
}

#[test]
fn c05_transfers_and_batches_move_exact_amounts_all_or_nothing() {
    let mut w = world();
    let (a, b, c) = (w.addr(OWNER_A), w.addr(OWNER_B), w.addr(OWNER_C));
    let r = w.call(OWNER_A, "transferTo", send(&c, GOLD, 40 * UNIT, ""));
    World::ok(&r);
    let moved = event_named(&r, "Transferred")[0];
    assert_eq!(&moved[10..42], &class(GOLD));
    assert_eq!(&moved[70..90], &a);
    assert_eq!(&moved[90..110], &c);
    assert_eq!(u128_of(&moved[110..126]), 40 * UNIT);
    assert_eq!(
        (w.held(OWNER_A, GOLD), w.held(OWNER_C, GOLD)),
        (960 * UNIT, 40 * UNIT)
    );
    assert_eq!(w.supply(GOLD), 1_500 * UNIT);

    let registry = w.registry.to_bytes();
    for (args, wanted) in [
        (send(&c, GOLD, 0, ""), "ZeroAmount"),
        (send(&c, GOLD, 961 * UNIT, ""), "InsufficientBalance"),
        (send(&c, 0x77, 1, ""), "NotFound"),
        (send(&[0; 20], GOLD, 1, ""), "ZeroAddress"),
        (send(&registry, GOLD, 1, ""), "InvalidInput"),
        (send(&a, GOLD, 1, ""), "InvalidInput"),
    ] {
        let r = w.call(OWNER_A, "transferTo", args);
        w.refused(&r, wanted);
        assert!(r.events.is_empty());
    }

    // A batch moves every item or none.
    let r = w.call(
        OWNER_A,
        "transferBatch",
        batch(&b, &[(GOLD, 10 * UNIT), (SEAT, 1), (GOLD, 5 * UNIT)], ""),
    );
    World::ok(&r);
    assert_eq!(event_named(&r, "Transferred").len(), 3);
    assert_eq!(w.held(OWNER_A, GOLD), 945 * UNIT);
    assert_eq!(w.held(OWNER_B, GOLD), 515 * UNIT);
    assert_eq!((w.held(OWNER_A, SEAT), w.held(OWNER_B, SEAT)), (0, 1));
    let before = (
        w.held(OWNER_B, GOLD),
        w.held(OWNER_B, SEAT),
        w.held(OWNER_C, GOLD),
    );
    for (items, wanted) in [
        (vec![(GOLD, UNIT), (SEAT, 2)], "InsufficientBalance"),
        (vec![(SEAT, 1), (SEAT, 1)], "InsufficientBalance"),
        (vec![(GOLD, UNIT), (FREE, 0)], "ZeroAmount"),
        (vec![], "BatchMismatch"),
    ] {
        let r = w.call(OWNER_B, "transferBatch", batch(&c, &items, ""));
        w.refused(&r, wanted);
        assert!(r.events.is_empty());
    }
    let mut uneven = Encoder::new();
    uneven
        .address(&c)
        .count(2)
        .hash(&class(GOLD))
        .hash(&class(GOLD))
        .count(1)
        .u128(1)
        .text("");
    let r = w.call(OWNER_B, "transferBatch", uneven.finish());
    w.refused(&r, "BatchMismatch");
    assert_eq!(
        (
            w.held(OWNER_B, GOLD),
            w.held(OWNER_B, SEAT),
            w.held(OWNER_C, GOLD)
        ),
        before
    );

    // Batched reads.
    let mut query = Encoder::new();
    query
        .count(3)
        .address(&a)
        .address(&b)
        .address(&c)
        .count(3)
        .hash(&class(GOLD))
        .hash(&class(SEAT))
        .hash(&class(FREE));
    let mut answer = Encoder::new();
    answer.count(3).u128(945 * UNIT).u128(1).u128(0);
    assert_eq!(w.view("balanceOfBatch", query.finish()), answer.finish());
    let mut uneven = Encoder::new();
    uneven.count(1).address(&a).count(0);
    let r = support::simulate(&w.net, w.registry, "balanceOfBatch", uneven.finish());
    w.refused(&r, "BatchMismatch");
}

#[test]
fn c06_operators_act_for_all_of_an_owners_classes() {
    let mut w = world();
    let (a, c) = (w.addr(OWNER_A), w.addr(OWNER_C));
    let op = w.addr(OPERATOR);
    let r = w.call(OPERATOR, "transferFrom", send_from(&a, &c, GOLD, UNIT));
    w.refused(&r, "Unauthorized");
    let r = w.call(OWNER_A, "setOperator", operator(&op, true));
    World::ok(&r);
    let set = event_named(&r, "OperatorSet")[0];
    assert_eq!(&set[70..90], &op);
    assert_eq!(set[90], 1);
    assert!(w.flag_at(w.registry, "isOperator", cat(&[&a, &op])));
    World::ok(&w.call(OPERATOR, "transferFrom", send_from(&a, &c, GOLD, UNIT)));
    World::ok(&w.call(
        OPERATOR,
        "transferBatchFrom",
        batch_from(&a, &c, &[(GOLD, UNIT), (SEAT, 1)]),
    ));
    assert_eq!(
        (w.held(OWNER_C, GOLD), w.held(OWNER_C, SEAT)),
        (2 * UNIT, 1)
    );
    // Not for another owner; and withdrawn.
    let b = w.addr(OWNER_B);
    let r = w.call(OPERATOR, "transferFrom", send_from(&b, &c, GOLD, 1));
    w.refused(&r, "Unauthorized");
    let r = w.call(
        OPERATOR,
        "transferBatchFrom",
        batch_from(&b, &c, &[(GOLD, 1)]),
    );
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(OWNER_A, "setOperator", operator(&op, false)));
    let r = w.call(OPERATOR, "transferFrom", send_from(&a, &c, GOLD, 1));
    w.refused(&r, "Unauthorized");
    // The owner may name itself as `from`.
    World::ok(&w.call(OWNER_A, "transferFrom", send_from(&a, &c, GOLD, 1)));
    for (args, wanted) in [
        (operator(&[0; 20], true), "ZeroAddress"),
        (operator(&a, true), "InvalidInput"),
    ] {
        let r = w.call(OWNER_A, "setOperator", args);
        w.refused(&r, wanted);
    }
}

#[test]
fn c07_contract_recipients_must_declare_and_accept() {
    let mut w = world();
    let a = w.addr(OWNER_A);
    let (vault, _) = w.vault(receiver_interface(), ACCEPT);
    let v = vault.to_bytes();
    World::ok(&w.call(
        OWNER_A,
        "transferTo",
        send(&v, GOLD, 3 * UNIT, "invoice 12"),
    ));
    let mut single = Encoder::new();
    single
        .address(&w.registry.to_bytes())
        .address(&a)
        .address(&a)
        .count(1)
        .hash(&class(GOLD))
        .count(1)
        .u128(3 * UNIT)
        .text("invoice 12")
        .boolean(false)
        .u64(1);
    assert_eq!(
        w.view_at(vault, "lastDelivery", Vec::new()),
        single.finish()
    );
    World::ok(&w.call(
        OWNER_A,
        "transferBatch",
        batch(&v, &[(GOLD, UNIT), (SEAT, 1)], "lot"),
    ));
    let mut many = Encoder::new();
    many.address(&w.registry.to_bytes())
        .address(&a)
        .address(&a)
        .raw(&lists(&[(GOLD, UNIT), (SEAT, 1)]))
        .text("lot")
        .boolean(true)
        .u64(2);
    assert_eq!(w.view_at(vault, "lastDelivery", Vec::new()), many.finish());
    assert_eq!(w.held_at(w.registry, &v, GOLD), 4 * UNIT);
    // The vault holds and can pass units on.
    World::ok(&w.call_at(
        vault,
        OUTSIDER,
        "forward",
        cat(&[
            &w.registry.to_bytes(),
            &a,
            &class(SEAT),
            &1u128.to_le_bytes(),
        ]),
    ));
    assert_eq!(w.held(OWNER_A, SEAT), 1);

    // A declining vault undoes everything, with its own typed refusal.
    let (declining, declining_package) = w.vault(receiver_interface(), DECLINE);
    let d = declining.to_bytes();
    for (routine, args) in [
        ("transferTo", send(&d, GOLD, UNIT, "")),
        ("transferBatch", batch(&d, &[(GOLD, UNIT)], "")),
    ] {
        let r = w.call(OWNER_A, routine, args);
        assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
        let refusal = aletheia_abs::calls::Refusal::decode(&r.return_data).unwrap();
        assert_eq!(refusal.contract, d);
        assert_eq!(refusal.error(&declining_package).unwrap().name, "Declined");
        assert!(r.events.is_empty());
    }
    assert_eq!(w.held(OWNER_A, GOLD), 996 * UNIT);
    assert_eq!(w.held_at(w.registry, &d, GOLD), 0);

    // Sending straight back re-enters the contract: refused, nothing moves.
    let (bouncing, _) = w.vault(receiver_interface(), SEND_BACK);
    let r = w.call(
        OWNER_A,
        "transferTo",
        send(&bouncing.to_bytes(), GOLD, UNIT, ""),
    );
    assert_ne!(r.status, ReceiptStatus::Success);
    assert_eq!(w.held(OWNER_A, GOLD), 996 * UNIT);

    // Contracts that do not declare the receiver interface.
    let (other, _) = w.vault(blake3_text("another interface"), ACCEPT);
    let mut e = Encoder::new();
    e.address(&[0; 20]);
    let (impostor, _) = support::deploy(&mut w.net, IMPOSTOR, e.finish()).unwrap();
    for target in [other, impostor] {
        let t = target.to_bytes();
        let r = w.call(OWNER_A, "transferTo", send(&t, GOLD, UNIT, ""));
        w.refused(&r, "ReceiverRejected");
        let r = w.call(OWNER_A, "transferBatch", batch(&t, &[(GOLD, UNIT)], ""));
        w.refused(&r, "ReceiverRejected");
    }
    assert_eq!(w.held(OWNER_A, GOLD), 996 * UNIT);
}

#[test]
fn c08_destruction_follows_the_deployments_settings() {
    let mut w = world();
    let b = w.addr(OWNER_B);
    let r = w.call(
        OWNER_A,
        "destroy",
        cat(&[&class(GOLD), &(10 * UNIT).to_le_bytes()]),
    );
    World::ok(&r);
    let destroyed = event_named(&r, "Destroyed")[0];
    assert_eq!(destroyed[106], 0, "by the owner");
    assert_eq!(w.held(OWNER_A, GOLD), 990 * UNIT);
    assert_eq!(w.supply(GOLD), 1_490 * UNIT);
    for (args, wanted) in [
        (cat(&[&class(GOLD), &0u128.to_le_bytes()]), "ZeroAmount"),
        (
            cat(&[&class(FREE), &1u128.to_le_bytes()]),
            "InsufficientBalance",
        ),
        (cat(&[&class(0x77), &1u128.to_le_bytes()]), "NotFound"),
    ] {
        let r = w.call(OWNER_A, "destroy", args);
        w.refused(&r, wanted);
    }

    let r = w.by_set(
        ISSUERS,
        "abs004.destroy",
        "destroyByAuthority",
        &destruction(&b, GOLD, 100 * UNIT),
    );
    World::ok(&r);
    let destroyed = event_named(&r, "Destroyed")[0];
    assert_eq!(&destroyed[70..90], &b);
    assert_eq!(destroyed[106], 1, "by authority");
    assert_eq!(&destroyed[107..139], &[93; 32]);
    assert_eq!(w.held(OWNER_B, GOLD), 400 * UNIT);
    assert_eq!(w.supply(GOLD), 1_390 * UNIT);

    let mut cfg = w.config.clone();
    cfg.holder_destroy = false;
    cfg.authority_destroy = false;
    let (strict, package) = w.deploy(&cfg).unwrap();
    w.at(strict, &package, |w| {
        let a = w.addr(OWNER_A);
        w.create(&new_class(GOLD, FUNGIBLE, 6, None));
        World::ok(&w.issued(&issuance(GOLD, &a, UNIT, "")));
        let r = w.call(
            OWNER_A,
            "destroy",
            cat(&[&class(GOLD), &1u128.to_le_bytes()]),
        );
        w.refused(&r, "DestructionNotAllowed");
        let r = w.by_set(
            ISSUERS,
            "abs004.destroy",
            "destroyByAuthority",
            &destruction(&a, GOLD, 1),
        );
        w.refused(&r, "DestructionNotAllowed");
        assert_eq!(w.held(OWNER_A, GOLD), UNIT);
    });
}

#[test]
fn c09_governors_replace_the_sets_and_can_renounce_issuance_for_good() {
    let mut w = world();
    let (g1, g2, g3) = (w.addr(G1), w.addr(G2), w.addr(G3));
    let (i1, i2, i3) = (w.addr(I1), w.addr(I2), w.addr(I3));
    let c = w.addr(OWNER_C);
    let change = member_change(&[i1, i2], 2);
    let tag = w.next_reference();
    let action = w.action("abs004.replaceIssuers", GOVERNORS, &change, &tag);
    World::ok(&w.call(I1, "approve", action.to_vec()));
    World::ok(&w.call(I2, "approve", action.to_vec()));
    let r = w.call(I3, "replaceIssuers", cat(&[&change, &tag]));
    w.refused(&r, "Unauthorized");

    // An issuance pending under the old set dies with it.
    let pending = issuance(GOLD, &c, UNIT, "");
    let old_tag = w.next_reference();
    let old = w.action("abs004.issue", ISSUERS, &pending, &old_tag);
    World::ok(&w.call(I1, "approve", old.to_vec()));
    World::ok(&w.call(I2, "approve", old.to_vec()));
    World::ok(&w.governed("abs004.replaceIssuers", "replaceIssuers", &change));
    let mut list = Encoder::new();
    members(&mut list, &[i1, i2]);
    assert_eq!(w.view("issuerSet", Vec::new()), list.finish());
    let r = w.call(I1, "issue", cat(&[&pending, &old_tag]));
    w.refused(&r, "ThresholdNotMet");

    let r = w.governed(
        "abs004.replaceIssuers",
        "replaceIssuers",
        &member_change(&[i1, g1], 1),
    );
    w.refused(&r, "InvalidInput");
    let r = w.governed(
        "abs004.replaceGovernors",
        "replaceGovernors",
        &member_change(&[g1, g2, i2], 2),
    );
    w.refused(&r, "InvalidInput");
    World::ok(&w.governed(
        "abs004.replaceGovernors",
        "replaceGovernors",
        &member_change(&[g1, g2, g3, i3], 2),
    ));

    let mut n = Encoder::new();
    cite(&mut n, 96);
    let r = w.governed("abs004.renounceIssuance", "renounceIssuance", &n.finish());
    World::ok(&r);
    assert_eq!(event_named(&r, "IssuanceRenounced").len(), 1);
    assert_eq!(w.view("issuerSet", Vec::new()), vec![0, 0, 0, 0]);
    let r = w.call(I1, "issue", cat(&[&pending, &[3; 32]]));
    w.refused(&r, "NoIssuers");
    let r = w.call(
        I1,
        "createClass",
        cat(&[&new_class(0x70, FUNGIBLE, 0, None), &[3; 32]]),
    );
    w.refused(&r, "NoIssuers");
    let r = w.governed(
        "abs004.replaceIssuers",
        "replaceIssuers",
        &member_change(&[i1, i2], 2),
    );
    w.refused(&r, "NoIssuers");
    World::ok(&w.call(OWNER_A, "transferTo", send(&c, GOLD, UNIT, "")));
}

#[test]
fn c10_approvals_expire_revoke_and_run_once() {
    let mut w = world();
    let c = w.addr(OWNER_C);
    let params = issuance(GOLD, &c, UNIT, "");
    let tag = w.next_reference();
    let action = w.action("abs004.issue", ISSUERS, &params, &tag);
    World::ok(&w.call(I1, "approve", action.to_vec()));
    let r = w.call(I1, "approve", action.to_vec());
    w.refused(&r, "AlreadyExists");
    World::ok(&w.call(I2, "approve", action.to_vec()));
    World::ok(&w.call(I2, "revokeApproval", action.to_vec()));
    let r = w.call(I2, "revokeApproval", action.to_vec());
    w.refused(&r, "NotFound");
    let r = w.call(I3, "issue", cat(&[&params, &tag]));
    w.refused(&r, "ThresholdNotMet");
    for _ in 0..WINDOW {
        let r = w.call(
            OUTSIDER,
            "destroy",
            cat(&[&class(GOLD), &1u128.to_le_bytes()]),
        );
        w.refused(&r, "InsufficientBalance");
    }
    let r = w.call(I2, "approve", action.to_vec());
    w.refused(&r, "Expired");
}

#[test]
fn c11_retirement_moves_holdings_and_classes_to_the_successor_with_their_caps() {
    let mut w = world();
    let (a, b, c) = (w.addr(OWNER_A), w.addr(OWNER_B), w.addr(OWNER_C));
    let (successor, successor_package) = w.successor();
    let code = *successor_package.code_hash().as_bytes();
    let registry = w.registry;

    let mut cfg = w.config.clone();
    cfg.predecessor = Some([9; 20]);
    let (stranger, _) = w.deploy(&cfg).unwrap();
    let mut e = Encoder::new();
    e.address(&registry.to_bytes());
    let (impostor, impostor_package) = support::deploy(&mut w.net, IMPOSTOR, e.finish()).unwrap();
    for (target, hash) in [
        (successor, [1; 32]),
        (registry, *w.package.code_hash().as_bytes()),
        (stranger, code),
        (impostor, *impostor_package.code_hash().as_bytes()),
    ] {
        let r = w.governed(
            "abs004.retire",
            "scheduleRetirement",
            &retirement(&target, &hash),
        );
        w.refused(&r, "SuccessorRejected");
    }

    // The successor creates and issues nothing until its predecessor has retired to it.
    w.at(successor, &successor_package, |w| {
        let r = w.created(&new_class(0x70, FUNGIBLE, 0, None));
        w.refused(&r, "InvalidState");
    });

    let params = retirement(&successor, &code);
    World::ok(&w.governed("abs004.retire", "scheduleRetirement", &params));
    let r = w.call(I1, "cancelRetirement", Vec::new());
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(G3, "cancelRetirement", Vec::new()));
    let r = w.call(OUTSIDER, "completeRetirement", Vec::new());
    w.refused(&r, "NotFound");
    let r = w.governed("abs004.retire", "scheduleRetirement", &params);
    World::ok(&r);
    let ready = u64_of(&event_named(&r, "RetirementScheduled")[0][122..130]);
    let r = w.call(OUTSIDER, "completeRetirement", Vec::new());
    w.refused(&r, "TimelockActive");
    World::ok(&w.call(OWNER_B, "transferTo", send(&c, GOLD, 100 * UNIT, "")));
    let now = support::next_block_ms(&w.net);
    w.net.skip_slots((ready - now) / SLOT_MS);
    let r = w.call(OUTSIDER, "completeRetirement", Vec::new());
    World::ok(&r);
    assert_eq!(u64_of(&event_named(&r, "Retired")[0][90..98]), 3);

    let refusals: Vec<(usize, &str, Vec<u8>)> = vec![
        (OWNER_A, "transferTo", send(&b, GOLD, 1, "")),
        (OWNER_A, "transferBatch", batch(&b, &[(GOLD, 1)], "")),
        (OWNER_A, "setOperator", operator(&b, true)),
        (
            OWNER_A,
            "destroy",
            cat(&[&class(GOLD), &1u128.to_le_bytes()]),
        ),
        (OUTSIDER, "completeRetirement", Vec::new()),
    ];
    for (who, routine, args) in refusals {
        let r = w.call(who, routine, args);
        w.refused(&r, "RegistryRetired");
    }
    let r = w.issued(&issuance(GOLD, &c, 1, ""));
    w.refused(&r, "RegistryRetired");
    let r = w.call(
        OUTSIDER,
        "release",
        cat(&[&a, &class(GOLD), &(1_000 * UNIT).to_le_bytes()]),
    );
    w.refused(&r, "Unauthorized");

    // Claims copy each class once, reserving the units still held at the predecessor.
    World::ok(&w.call_at(successor, OUTSIDER, "confirmPredecessorRetired", Vec::new()));
    assert!(w.flag_at(successor, "migrationComplete", registry.to_bytes().to_vec()));
    let r = w.call_at(
        successor,
        OUTSIDER,
        "claim",
        holdings(&[(a, GOLD), (a, SEAT)]),
    );
    World::ok(&r);
    let copied = event_named(&r, "ClassCopied");
    assert_eq!(copied.len(), 2);
    assert_eq!(&copied[0][70..90], &registry.to_bytes());
    assert_eq!(u128_of(&copied[0][90..106]), 1_500 * UNIT);
    assert_eq!(event_named(&r, "Migrated").len(), 2);
    assert_eq!(w.held_at(successor, &a, GOLD), 1_000 * UNIT);
    assert_eq!(w.held_at(successor, &a, SEAT), 1);
    assert_eq!(
        u128_of(&w.view_at(successor, "unclaimedOf", class(GOLD).to_vec())),
        500 * UNIT
    );
    assert_eq!(
        w.view_at(successor, "classInfo", class(SEAT).to_vec()),
        class_info(UNIQUE, 0, 1, Some(1), SEAT, 1)
    );
    // Room under GOLD's cap stays reserved for B and C; the unique SEAT never returns.
    w.at(successor, &successor_package, |w| {
        let room = GOLD_CAP - 1_500 * UNIT;
        let r = w.issued(&issuance(GOLD, &a, room + 1, ""));
        w.refused(&r, "ClassSupplyExceeded");
        World::ok(&w.issued(&issuance(GOLD, &a, room, "")));
        let r = w.issued(&issuance(SEAT, &a, 1, ""));
        w.refused(&r, "ClassSupplyExceeded");
        // Class ids used at the predecessor stay used, even ones nobody has claimed.
        let r = w.created(&new_class(FREE, FUNGIBLE, 0, None));
        w.refused(&r, "ClassIdUsed");
        w.create(&new_class(0x70, FUNGIBLE, 0, None));
    });
    let r = w.call_at(
        successor,
        OUTSIDER,
        "claim",
        holdings(&[(b, GOLD), (c, GOLD), (c, FREE), (a, GOLD)]),
    );
    World::ok(&r);
    assert_eq!(
        event_named(&r, "Migrated").len(),
        2,
        "nothing for empty holdings"
    );
    assert_eq!(event_named(&r, "ClassCopied").len(), 1, "FREE");
    assert_eq!(w.held_at(successor, &b, GOLD), 400 * UNIT);
    assert_eq!(w.held_at(successor, &c, GOLD), 100 * UNIT);
    assert_eq!(w.supply_at(successor, GOLD), GOLD_CAP);
    assert_eq!(w.supply(GOLD), 0);
    assert_eq!(
        u128_of(&w.view_at(successor, "unclaimedOf", class(GOLD).to_vec())),
        0
    );
    // A class the predecessor never had cannot be claimed.
    let r = w.call_at(successor, OUTSIDER, "claim", holdings(&[(a, 0x77)]));
    let refusal = aletheia_abs::calls::Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, registry.to_bytes());
    assert_eq!(refusal.error(&w.package).unwrap().name, "NotFound");
    World::ok(&w.call_at(successor, OWNER_A, "transferTo", send(&b, SEAT, 1, "")));
}

#[test]
fn c12_a_successor_cannot_claim_before_its_predecessor_retires_to_it() {
    let mut w = world();
    let (successor, package) = w.successor();
    let a = w.addr(OWNER_A);
    let r = w.call_at(successor, OUTSIDER, "claim", holdings(&[(a, GOLD)]));
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
    let refusal = aletheia_abs::calls::Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, w.registry.to_bytes());
    assert_eq!(refusal.error(&w.package).unwrap().name, "InvalidState");
    let r = w.call_at(successor, OUTSIDER, "confirmPredecessorRetired", Vec::new());
    w.refused_by(&package, successor, &r, "InvalidState");
    assert_eq!(w.held(OWNER_A, GOLD), 1_000 * UNIT);
    assert!(!w.flag_at(successor, "classExists", class(GOLD).to_vec()));
}

#[test]
fn c13_random_operation_sequences_keep_each_class_supply_the_sum_of_balances() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 5,
        rng_seed: RngSeed::Fixed(4_004),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // (operation, actor, other owner, class, amount in units 1..700)
    let op = (0u8..5, 0usize..3, 0usize..3, 0usize..2, 1u128..700);
    runner
        .run(&proptest::collection::vec(op, 6..14), |ops| {
            let mut w = world();
            let people = [OWNER_A, OWNER_B, OWNER_C];
            let kinds = [GOLD, SEAT];
            let mut model: BTreeMap<(usize, u8), u128> = BTreeMap::new();
            for p in people {
                for k in kinds {
                    model.insert((p, k), w.held(p, k));
                }
            }
            let mut supply: BTreeMap<u8, u128> = kinds.iter().map(|k| (*k, w.supply(*k))).collect();
            let mut operators: BTreeSet<usize> = BTreeSet::new();
            for (kind, actor, other, k, units) in ops {
                let (actor, other, k) = (people[actor], people[other], kinds[k]);
                let amount = if k == SEAT { 1 } else { units * UNIT };
                let other_addr = w.addr(other);
                let held = model[&(actor, k)];
                match kind {
                    0 => {
                        let r = w.call(actor, "transferTo", send(&other_addr, k, amount, ""));
                        if actor == other {
                            w.refused(&r, "InvalidInput");
                        } else if amount > held {
                            w.refused(&r, "InsufficientBalance");
                        } else {
                            World::ok(&r);
                            *model.get_mut(&(actor, k)).unwrap() -= amount;
                            *model.get_mut(&(other, k)).unwrap() += amount;
                        }
                    }
                    1 => {
                        // Both classes in one batch: all or nothing.
                        let items = [(GOLD, amount.max(UNIT)), (SEAT, 1)];
                        let r = w.call(actor, "transferBatch", batch(&other_addr, &items, ""));
                        let enough = items.iter().all(|(c, n)| model[&(actor, *c)] >= *n);
                        if actor == other {
                            w.refused(&r, "InvalidInput");
                        } else if !enough {
                            w.refused(&r, "InsufficientBalance");
                        } else {
                            World::ok(&r);
                            for (c, n) in items {
                                *model.get_mut(&(actor, c)).unwrap() -= n;
                                *model.get_mut(&(other, c)).unwrap() += n;
                            }
                        }
                    }
                    2 => {
                        let from = w.addr(actor);
                        let r = w.call(
                            OPERATOR,
                            "transferFrom",
                            send_from(&from, &other_addr, k, amount),
                        );
                        if !operators.contains(&actor) {
                            w.refused(&r, "Unauthorized");
                        } else if actor == other {
                            w.refused(&r, "InvalidInput");
                        } else if amount > held {
                            w.refused(&r, "InsufficientBalance");
                        } else {
                            World::ok(&r);
                            *model.get_mut(&(actor, k)).unwrap() -= amount;
                            *model.get_mut(&(other, k)).unwrap() += amount;
                        }
                    }
                    3 => {
                        let on = !operators.contains(&actor);
                        let op = w.addr(OPERATOR);
                        World::ok(&w.call(actor, "setOperator", operator(&op, on)));
                        if on {
                            operators.insert(actor);
                        } else {
                            operators.remove(&actor);
                        }
                    }
                    _ => {
                        let r = w.call(actor, "destroy", cat(&[&class(k), &amount.to_le_bytes()]));
                        if amount > held {
                            w.refused(&r, "InsufficientBalance");
                        } else {
                            World::ok(&r);
                            *model.get_mut(&(actor, k)).unwrap() -= amount;
                            *supply.get_mut(&k).unwrap() -= amount;
                        }
                    }
                }
                // Per class: the supply is the sum of the balances, each the model's.
                for k in kinds {
                    let mut sum = 0;
                    for p in people {
                        let h = w.held(p, k);
                        prop_assert_eq!(h, model[&(p, k)]);
                        sum += h;
                    }
                    prop_assert_eq!(w.supply(k), supply[&k]);
                    prop_assert_eq!(sum, supply[&k]);
                }
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c14_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let (a, c) = (w.addr(OWNER_A), w.addr(OWNER_C));
    let r = w.call(OWNER_A, "transferTo", send(&c, GOLD, UNIT, ""));
    World::ok(&r);
    let transfer_cost = r.eu_used;
    let r = w.created(&new_class(0x70, FUNGIBLE, 6, Some(GOLD_CAP)));
    World::ok(&r);
    let create_cost = r.eu_used;
    let r = w.issued(&issuance(0x70, &a, 100 * UNIT, ""));
    World::ok(&r);
    let issue_cost = r.eu_used;
    // Sixteen classes held by A, then the heaviest batch, to an accepting contract.
    let mut items = Vec::new();
    for n in 0..16u8 {
        let id = 0x80 + n;
        w.create(&new_class(id, FUNGIBLE, 0, None));
        World::ok(&w.issued(&issuance(id, &a, 20, "")));
        items.push((id, 10u128));
    }
    let (vault, _) = w.vault(receiver_interface(), ACCEPT);
    let data = "x".repeat(256);
    let r = w.call(
        OWNER_A,
        "transferBatch",
        batch(&vault.to_bytes(), &items[..8], &data),
    );
    World::ok(&r);
    let batch_cost = r.eu_used;
    let r = w.call(OWNER_A, "transferBatch", batch(&c, &items, ""));
    World::ok(&r);
    let batch16_cost = r.eu_used;

    let (successor, successor_package) = w.successor();
    let params = retirement(&successor, successor_package.code_hash().as_bytes());
    let r = w.governed("abs004.retire", "scheduleRetirement", &params);
    World::ok(&r);
    let schedule_cost = r.eu_used;
    w.net.skip_slots(DELAY_MS / SLOT_MS + 1);
    World::ok(&w.call(OUTSIDER, "completeRetirement", Vec::new()));
    let claims: Vec<([u8; 20], u8)> = items.iter().map(|(id, _)| (c, *id)).collect();
    let r = w.call_at(successor, OUTSIDER, "claim", holdings(&claims));
    World::ok(&r);
    let claim_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    assert_eq!(successor_package.code_hash(), w.package.code_hash());
    assert!(transfer_cost <= 68_000, "transferTo: {transfer_cost}");
    assert!(create_cost <= 64_000, "createClass: {create_cost}");
    assert!(issue_cost <= 82_000, "issue: {issue_cost}");
    assert!(
        batch_cost <= 349_000,
        "transferBatch, 8 to a vault: {batch_cost}"
    );
    assert!(batch16_cost <= 592_000, "transferBatch, 16: {batch16_cost}");
    assert!(
        schedule_cost <= 120_000,
        "scheduleRetirement: {schedule_cost}"
    );
    assert!(claim_cost <= 2_697_000, "claim, 16 classes: {claim_cost}");
}
