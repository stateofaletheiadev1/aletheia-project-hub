//! ABS-001 Fungible Asset, end to end: `Abs001FungibleAsset.arno`, compiled by the real
//! compiler and driven by signed transactions on a devnet running protocol version 4, with a
//! second deployment as its successor. Holders, amounts and references are synthetic. Test
//! names map to the conformance requirements in docs/abs/standards/ABS-001.md.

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

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::Address;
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
const HOLDER_A: usize = 7;
const HOLDER_B: usize = 8;
const HOLDER_C: usize = 9;
const SPENDER: usize = 10;
const OUTSIDER: usize = 11;
const ACCOUNTS: usize = 12;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const DELAY_MS: u64 = 7 * DAY_MS;
const UNIT: u128 = 1_000_000;
const CAP: u128 = 1_000_000 * UNIT;
const UNLIMITED: u128 = u128::MAX;

const GOVERNORS: u8 = 1;
const ISSUERS: u8 = 2;

const ASSET_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";

/// A contract that answers like a successor but is not an ABS-001 asset.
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

    constructor(Signer caller, Address predecessorAsset) changes storage {
        claimed = predecessorAsset;
    }

    public view function absInfo() returns AbsInfo {
        AbsInfo info;
        info.standard = 2;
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
    symbol: &'static str,
    decimals: u8,
    cap: Option<u128>,
    reject_self: bool,
    unlimited: bool,
    holder_destroy: bool,
    authority_destroy: bool,
    compliance: Option<[u8; 20]>,
    governors: Vec<[u8; 20]>,
    governor_threshold: u8,
    issuers: Vec<[u8; 20]>,
    issuer_threshold: u8,
    window: u64,
    delay: u64,
    initial: Vec<([u8; 20], u128)>,
    predecessor: Option<[u8; 20]>,
}

impl Config {
    fn settings(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.text(self.name).text(self.symbol).u8(self.decimals);
        match self.cap {
            Some(c) => e.some().u128(c),
            None => e.nothing(),
        };
        e.boolean(self.reject_self)
            .boolean(self.unlimited)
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
        e.count(self.initial.len());
        for (holder, amount) in &self.initial {
            e.address(holder).u128(*amount);
        }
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

fn transfer(to: &[u8; 20], amount: u128, reference: [u8; 32]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(to).u128(amount).hash(&reference);
    e.finish()
}

fn transfer_from(holder: &[u8; 20], to: &[u8; 20], amount: u128) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(holder).address(to).u128(amount).hash(&[0; 32]);
    e.finish()
}

fn allow(spender: &[u8; 20], current: u128, amount: u128) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(spender).u128(current).u128(amount);
    e.finish()
}

fn issuance(to: &[u8; 20], amount: u128, reference: [u8; 32]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(to).u128(amount).hash(&reference);
    cite(&mut e, 71);
    e.finish()
}

fn member_change(set: &[[u8; 20]], threshold: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, set);
    e.u8(threshold);
    cite(&mut e, 72);
    e.finish()
}

fn retirement(successor: &Address, code: &[u8; 32]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(&successor.to_bytes()).hash(code);
    cite(&mut e, 73);
    e.finish()
}

fn addresses(list: &[[u8; 20]]) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, list);
    e.finish()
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

// ---------------------------------------------------------------- the world

struct World {
    net: aletheia_test_harness::Devnet,
    asset: Address,
    package: Package,
    config: Config,
    reference: u8,
}

fn base_config(net: &aletheia_test_harness::Devnet) -> Config {
    let a = |i: usize| net.address(i).to_bytes();
    Config {
        name: "Aletheia Settlement Unit",
        symbol: "ASU",
        decimals: 6,
        cap: Some(CAP),
        reject_self: true,
        unlimited: true,
        holder_destroy: true,
        authority_destroy: true,
        compliance: None,
        governors: vec![a(G1), a(G2), a(G3)],
        governor_threshold: 2,
        issuers: vec![a(I1), a(I2), a(I3)],
        issuer_threshold: 2,
        window: WINDOW,
        delay: DELAY_MS,
        initial: vec![(a(HOLDER_A), 1_000 * UNIT), (a(HOLDER_B), 500 * UNIT)],
        predecessor: None,
    }
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let config = base_config(&net);
    let (asset, package) =
        support::deploy(&mut net, &support::source(ASSET_SOURCE), config.args()).unwrap();
    World {
        net,
        asset,
        package,
        config,
        reference: 0,
    }
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let asset = self.asset;
        support::call(&mut self.net, from, asset, routine, args)
    }

    fn call_at(&mut self, at: Address, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.asset, routine, args)
    }

    fn view_bool_at(&self, at: Address, routine: &str, args: Vec<u8>) -> bool {
        match support::view(&self.net, at, routine, args).as_slice() {
            [0] => false,
            [1] => true,
            other => panic!("not a Boolean: {other:?}"),
        }
    }

    fn balance_at(&self, at: Address, i: usize) -> u128 {
        u128_of(&support::view(
            &self.net,
            at,
            "balanceOf",
            self.addr(i).to_vec(),
        ))
    }

    fn balance(&self, i: usize) -> u128 {
        self.balance_at(self.asset, i)
    }

    fn supply_at(&self, at: Address) -> u128 {
        u128_of(&support::view(&self.net, at, "totalSupply", Vec::new()))
    }

    fn supply(&self) -> u128 {
        self.supply_at(self.asset)
    }

    fn allowance(&self, holder: usize, spender: usize) -> u128 {
        u128_of(&self.view("allowance", cat(&[&self.addr(holder), &self.addr(spender)])))
    }

    fn refused(&self, r: &Receipt, error: &str) {
        self.refused_by(&self.package, self.asset, r, error);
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
        let epoch = u64::from_le_bytes(self.view("setEpochOf", vec![set]).try_into().unwrap());
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&self.asset.to_bytes())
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

    fn issued(&mut self, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        self.by_set(ISSUERS, kind, routine, params)
    }

    /// Deploys another asset with `config`; its address and package.
    fn deploy(&mut self, config: &Config) -> Result<(Address, Package), Box<Receipt>> {
        support::deploy(&mut self.net, &support::source(ASSET_SOURCE), config.args())
    }

    /// A successor of this asset, run by the same sets, with no initial holders.
    fn successor(&mut self) -> (Address, Package) {
        let mut c = self.config.clone();
        c.initial = Vec::new();
        c.predecessor = Some(self.asset.to_bytes());
        self.deploy(&c).unwrap()
    }
}

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 1, &Codes::load().unwrap()).is_empty());
    let mut name = Encoder::new();
    name.text(w.config.name);
    assert_eq!(w.view("name", Vec::new()), name.finish());
    let mut symbol = Encoder::new();
    symbol.text(w.config.symbol);
    assert_eq!(w.view("symbol", Vec::new()), symbol.finish());
    assert_eq!(w.view("decimals", Vec::new()), vec![6]);
    let mut cap = Encoder::new();
    cap.some().u128(CAP);
    assert_eq!(w.view("maxSupply", Vec::new()), cap.finish());
    assert_eq!(w.view("assetSettings", Vec::new()), w.config.settings());
    assert_eq!(w.balance(HOLDER_A), 1_000 * UNIT);
    assert_eq!(w.balance(HOLDER_B), 500 * UNIT);
    assert_eq!(w.balance(OUTSIDER), 0);
    assert_eq!(w.supply(), 1_500 * UNIT);
    assert_eq!(w.view("setThresholdOf", vec![GOVERNORS]), vec![2]);
    assert_eq!(w.view("setThresholdOf", vec![ISSUERS]), vec![2]);
    assert_eq!(
        w.view("storageLayout", Vec::new()),
        1u64.to_le_bytes().to_vec()
    );
    assert_eq!(w.view("retiredTo", Vec::new()), vec![0]);
    assert_eq!(w.view("predecessorOf", Vec::new()), vec![0]);
    let mut info = Encoder::new();
    info.u16(1)
        .u64((1 << 32) | (1 << 16))
        .u64((1 << 32) | (1 << 16))
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 1, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
}

#[test]
fn c02_the_constructor_refuses_bad_settings_sets_and_allocations() {
    let mut w = world();
    let base = w.config.clone();
    let g = base.governors.clone();
    let i = base.issuers.clone();
    let holder = w.addr(HOLDER_A);
    let edit = |f: &dyn Fn(&mut Config)| {
        let mut c = base.clone();
        f(&mut c);
        c
    };
    let cases: Vec<(Config, &str)> = vec![
        (edit(&|c| c.name = ""), "InvalidInput"),
        (edit(&|c| c.symbol = ""), "InvalidInput"),
        (edit(&|c| c.decimals = 19), "InvalidInput"),
        (edit(&|c| c.cap = Some(0)), "InvalidInput"),
        (edit(&|c| c.governor_threshold = 0), "InvalidInput"),
        (edit(&|c| c.governor_threshold = 4), "InvalidInput"),
        (edit(&|c| c.governors = vec![g[0], g[0]]), "AlreadyExists"),
        (edit(&|c| c.governors = vec![g[0], [0; 20]]), "ZeroAddress"),
        (
            edit(&|c| {
                c.governors = Vec::new();
                c.governor_threshold = 1;
            }),
            "InvalidInput",
        ),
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
        (edit(&|c| c.initial = vec![(holder, 0)]), "ZeroAmount"),
        (edit(&|c| c.initial = vec![([0; 20], 1)]), "ZeroAddress"),
        (
            edit(&|c| c.initial = vec![(holder, CAP + 1)]),
            "SupplyCapExceeded",
        ),
        (edit(&|c| c.predecessor = Some([0; 20])), "ZeroAddress"),
    ];
    let source = support::source(ASSET_SOURCE);
    for (config, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, config.args()).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
    // Issuer-free assets are fixed-supply; authority destruction then has no one to act.
    let fixed = edit(&|c| {
        c.issuers = Vec::new();
        c.issuer_threshold = 0;
        c.authority_destroy = false;
    });
    assert!(w.deploy(&fixed).is_ok());
}

#[test]
fn c03_transfers_move_exact_amounts_once_per_reference() {
    let mut w = world();
    let b = w.addr(HOLDER_B);
    let r = w.call(HOLDER_A, "transferTo", transfer(&b, 40 * UNIT, [7; 32]));
    World::ok(&r);
    assert_eq!(w.balance(HOLDER_A), 960 * UNIT);
    assert_eq!(w.balance(HOLDER_B), 540 * UNIT);
    assert_eq!(w.supply(), 1_500 * UNIT);
    let moved = event_named(&r, "Transferred")[0];
    assert_eq!(&moved[10..42], &[7; 32], "the reference is the subject");
    assert_eq!(&moved[70..90], &w.addr(HOLDER_A));
    assert_eq!(&moved[90..110], &b);
    assert_eq!(u128_of(&moved[110..126]), 40 * UNIT);
    assert!(w.view_bool_at(w.asset, "isRefUsed", cat(&[&w.addr(HOLDER_A), &[7; 32]])));

    // The same reference again is refused; another actor may use it.
    let r = w.call(HOLDER_A, "transferTo", transfer(&b, UNIT, [7; 32]));
    w.refused(&r, "Replay");
    World::ok(&w.call(
        HOLDER_B,
        "transferTo",
        transfer(&w.addr(HOLDER_C), UNIT, [7; 32]),
    ));
    // A zero reference is never recorded.
    World::ok(&w.call(HOLDER_A, "transferTo", transfer(&b, UNIT, [0; 32])));
    World::ok(&w.call(HOLDER_A, "transferTo", transfer(&b, UNIT, [0; 32])));

    let before = (w.balance(HOLDER_A), w.balance(HOLDER_B), w.supply());
    let asset = w.asset.to_bytes();
    let a = w.addr(HOLDER_A);
    for (args, wanted) in [
        (transfer(&[0; 20], UNIT, [0; 32]), "ZeroAddress"),
        (transfer(&asset, UNIT, [0; 32]), "InvalidInput"),
        (transfer(&b, 0, [0; 32]), "ZeroAmount"),
        (transfer(&a, UNIT, [0; 32]), "SelfTransfer"),
        (transfer(&b, before.0 + 1, [0; 32]), "InsufficientBalance"),
        (transfer(&b, before.0 + 1, [8; 32]), "InsufficientBalance"),
    ] {
        let r = w.call(HOLDER_A, "transferTo", args);
        w.refused(&r, wanted);
        assert!(r.events.is_empty());
    }
    assert_eq!(
        (w.balance(HOLDER_A), w.balance(HOLDER_B), w.supply()),
        before
    );
    // A refused transfer does not use its reference.
    World::ok(&w.call(HOLDER_A, "transferTo", transfer(&b, UNIT, [8; 32])));

    // An asset that allows self-transfers.
    let mut c = w.config.clone();
    c.reject_self = false;
    let (other, package) = w.deploy(&c).unwrap();
    let r = w.call_at(other, HOLDER_A, "transferTo", transfer(&a, UNIT, [0; 32]));
    World::ok(&r);
    assert_eq!(w.balance_at(other, HOLDER_A), 1_000 * UNIT);
    let r = w.call_at(other, OUTSIDER, "transferTo", transfer(&a, UNIT, [0; 32]));
    w.refused_by(&package, other, &r, "InsufficientBalance");
}

#[test]
fn c04_allowances_change_by_compare_and_set_and_are_spent_exactly() {
    let mut w = world();
    let spender = w.addr(SPENDER);
    let c = w.addr(HOLDER_C);
    let a = w.addr(HOLDER_A);
    let r = w.call(HOLDER_A, "approveSpender", allow(&spender, 0, 30 * UNIT));
    World::ok(&r);
    let approved = event_named(&r, "Approved")[0];
    assert_eq!(u128_of(&approved[110..126]), 0);
    assert_eq!(u128_of(&approved[126..142]), 30 * UNIT);
    // The allowance moved on: a stale `current` is refused (the approval race).
    let r = w.call(HOLDER_A, "approveSpender", allow(&spender, 0, 50 * UNIT));
    w.refused(&r, "AllowanceChanged");

    World::ok(&w.call(SPENDER, "transferFrom", transfer_from(&a, &c, 10 * UNIT)));
    assert_eq!(w.allowance(HOLDER_A, SPENDER), 20 * UNIT);
    assert_eq!(w.balance(HOLDER_C), 10 * UNIT);
    let r = w.call(
        SPENDER,
        "transferFrom",
        transfer_from(&a, &c, 20 * UNIT + 1),
    );
    w.refused(&r, "InsufficientAllowance");
    World::ok(&w.call(SPENDER, "transferFrom", transfer_from(&a, &c, 20 * UNIT)));
    assert_eq!(w.allowance(HOLDER_A, SPENDER), 0);
    let r = w.call(SPENDER, "transferFrom", transfer_from(&a, &c, 1));
    w.refused(&r, "InsufficientAllowance");
    // Someone else's allowance is not the caller's.
    World::ok(&w.call(HOLDER_A, "approveSpender", allow(&spender, 0, 5 * UNIT)));
    let r = w.call(OUTSIDER, "transferFrom", transfer_from(&a, &c, 1));
    w.refused(&r, "InsufficientAllowance");
    // An allowance larger than the balance does not create units.
    World::ok(&w.call(
        HOLDER_A,
        "approveSpender",
        allow(&spender, 5 * UNIT, 2_000 * UNIT),
    ));
    let r = w.call(SPENDER, "transferFrom", transfer_from(&a, &c, 1_000 * UNIT));
    w.refused(&r, "InsufficientBalance");
    assert_eq!(w.allowance(HOLDER_A, SPENDER), 2_000 * UNIT);

    // Unlimited allowances are not spent down, where the deployment allows them.
    World::ok(&w.call(
        HOLDER_A,
        "approveSpender",
        allow(&spender, 2_000 * UNIT, UNLIMITED),
    ));
    World::ok(&w.call(SPENDER, "transferFrom", transfer_from(&a, &c, UNIT)));
    assert_eq!(w.allowance(HOLDER_A, SPENDER), UNLIMITED);
    World::ok(&w.call(HOLDER_A, "approveSpender", allow(&spender, UNLIMITED, 0)));
    assert_eq!(w.allowance(HOLDER_A, SPENDER), 0);

    let mut cfg = w.config.clone();
    cfg.unlimited = false;
    let (strict, package) = w.deploy(&cfg).unwrap();
    let r = w.call_at(
        strict,
        HOLDER_A,
        "approveSpender",
        allow(&spender, 0, UNLIMITED),
    );
    w.refused_by(&package, strict, &r, "InvalidInput");
    World::ok(&w.call_at(
        strict,
        HOLDER_A,
        "approveSpender",
        allow(&spender, 0, UNLIMITED - 1),
    ));
    World::ok(&w.call_at(strict, SPENDER, "transferFrom", transfer_from(&a, &c, UNIT)));
    let left = u128_of(&support::view(
        &w.net,
        strict,
        "allowance",
        cat(&[&a, &spender]),
    ));
    assert_eq!(left, UNLIMITED - 1 - UNIT);

    for (args, wanted) in [
        (allow(&[0; 20], 0, 1), "ZeroAddress"),
        (allow(&a, 0, 1), "InvalidInput"),
    ] {
        let r = w.call(HOLDER_A, "approveSpender", args);
        w.refused(&r, wanted);
    }
}

#[test]
fn c05_issuance_needs_the_issuers_threshold_a_basis_and_the_cap() {
    let mut w = world();
    let c = w.addr(HOLDER_C);
    let params = issuance(&c, 100 * UNIT, [9; 32]);
    let r = w.issued("abs001.issue", "issue", &params);
    World::ok(&r);
    assert_eq!(w.balance(HOLDER_C), 100 * UNIT);
    assert_eq!(w.supply(), 1_600 * UNIT);
    let issued = event_named(&r, "Issued")[0];
    assert_eq!(&issued[10..42], &[9; 32]);
    assert_eq!(&issued[106..138], &[71; 32], "the basis digest");

    // One issuer is not enough; governors cannot issue, nor do their approvals count.
    let reference = w.next_reference();
    let action = w.action("abs001.issue", ISSUERS, &params, &reference);
    World::ok(&w.call(I1, "approve", action.to_vec()));
    let r = w.call(I1, "issue", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
    World::ok(&w.call(G1, "approve", action.to_vec()));
    World::ok(&w.call(G2, "approve", action.to_vec()));
    let r = w.call(I1, "issue", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(G1, "issue", cat(&[&params, &reference]));
    w.refused(&r, "Unauthorized");
    let r = w.call(OUTSIDER, "approve", action.to_vec());
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(I2, "approve", action.to_vec()));
    World::ok(&w.call(I3, "issue", cat(&[&params, &reference])));
    // Once only.
    let r = w.call(I3, "issue", cat(&[&params, &reference]));
    w.refused(&r, "Replay");
    let r = w.call(I2, "approve", action.to_vec());
    w.refused(&r, "Replay");
    assert_eq!(w.supply(), 1_700 * UNIT);

    // The cap, to the unit.
    let room = CAP - w.supply();
    let r = w.issued("abs001.issue", "issue", &issuance(&c, room + 1, [0; 32]));
    w.refused(&r, "SupplyCapExceeded");
    World::ok(&w.issued("abs001.issue", "issue", &issuance(&c, room, [0; 32])));
    assert_eq!(w.supply(), CAP);

    for (params, wanted) in [
        (issuance(&c, 0, [0; 32]), "ZeroAmount"),
        (issuance(&[0; 20], 1, [0; 32]), "ZeroAddress"),
    ] {
        let r = w.issued("abs001.issue", "issue", &params);
        w.refused(&r, wanted);
    }
    let mut no_basis = Encoder::new();
    no_basis
        .address(&c)
        .u128(1)
        .hash(&[0; 32])
        .hash(&[1; 32])
        .text("")
        .text("");
    let r = w.issued("abs001.issue", "issue", &no_basis.finish());
    w.refused(&r, "InvalidInput");

    // Without a cap, the supply stops at 2^128 - 1.
    let mut cfg = w.config.clone();
    cfg.cap = None;
    cfg.initial = vec![(c, UNLIMITED - 1)];
    let (open, package) = w.deploy(&cfg).unwrap();
    let saved = w.asset;
    w.asset = open;
    let r = w.issued("abs001.issue", "issue", &issuance(&c, 2, [0; 32]));
    w.refused_by(&package, open, &r, "Overflow");
    World::ok(&w.issued("abs001.issue", "issue", &issuance(&c, 1, [0; 32])));
    assert_eq!(w.supply(), UNLIMITED);
    w.asset = saved;
}

#[test]
fn c06_destruction_follows_the_deployments_settings() {
    let mut w = world();
    let r = w.call(
        HOLDER_A,
        "destroy",
        cat(&[&(10 * UNIT).to_le_bytes(), &[5; 32]]),
    );
    World::ok(&r);
    assert_eq!(w.balance(HOLDER_A), 990 * UNIT);
    assert_eq!(w.supply(), 1_490 * UNIT);
    let r = w.call(HOLDER_A, "destroy", cat(&[&UNIT.to_le_bytes(), &[5; 32]]));
    w.refused(&r, "Replay");
    let r = w.call(OUTSIDER, "destroy", cat(&[&UNIT.to_le_bytes(), &[0; 32]]));
    w.refused(&r, "InsufficientBalance");
    let r = w.call(HOLDER_A, "destroy", cat(&[&0u128.to_le_bytes(), &[0; 32]]));
    w.refused(&r, "ZeroAmount");

    // By the issuers, with a basis.
    let b = w.addr(HOLDER_B);
    let mut d = Encoder::new();
    d.address(&b).u128(100 * UNIT).hash(&[6; 32]);
    cite(&mut d, 74);
    let destruction = d.finish();
    let r = w.issued("abs001.destroy", "destroyByAuthority", &destruction);
    World::ok(&r);
    let destroyed = event_named(&r, "Destroyed")[0];
    assert_eq!(destroyed[106], 1, "by authority");
    assert_eq!(w.balance(HOLDER_B), 400 * UNIT);
    assert_eq!(w.supply(), 1_390 * UNIT);

    // Neither kind where the deployment does not allow it.
    let mut cfg = w.config.clone();
    cfg.holder_destroy = false;
    cfg.authority_destroy = false;
    let (strict, package) = w.deploy(&cfg).unwrap();
    let r = w.call_at(
        strict,
        HOLDER_A,
        "destroy",
        cat(&[&UNIT.to_le_bytes(), &[0; 32]]),
    );
    w.refused_by(&package, strict, &r, "DestructionDisabled");
    let saved = w.asset;
    w.asset = strict;
    let r = w.issued("abs001.destroy", "destroyByAuthority", &destruction);
    w.refused_by(&package, strict, &r, "DestructionDisabled");
    w.asset = saved;
}

#[test]
fn c07_governors_replace_the_sets_and_can_renounce_issuance_for_good() {
    let mut w = world();
    let (g1, g2, g3) = (w.addr(G1), w.addr(G2), w.addr(G3));
    let (i1, i2, i3) = (w.addr(I1), w.addr(I2), w.addr(I3));
    // Issuers cannot administer.
    let change = member_change(&[i1, i2], 2);
    let reference = w.next_reference();
    let action = w.action("abs001.replaceIssuers", GOVERNORS, &change, &reference);
    World::ok(&w.call(I1, "approve", action.to_vec()));
    World::ok(&w.call(I2, "approve", action.to_vec()));
    let r = w.call(I3, "replaceIssuers", cat(&[&change, &reference]));
    w.refused(&r, "Unauthorized");

    // An issuer approval pending under the old issuer set dies with it.
    let c = w.addr(HOLDER_C);
    let pending = issuance(&c, UNIT, [0; 32]);
    let old_ref = w.next_reference();
    let old = w.action("abs001.issue", ISSUERS, &pending, &old_ref);
    World::ok(&w.call(I1, "approve", old.to_vec()));
    World::ok(&w.call(I2, "approve", old.to_vec()));
    let r = w.governed("abs001.replaceIssuers", "replaceIssuers", &change);
    World::ok(&r);
    assert_eq!(w.view("issuerSet", Vec::new()), addresses(&[i1, i2]));
    assert_eq!(
        w.view("setEpochOf", vec![ISSUERS]),
        2u64.to_le_bytes().to_vec()
    );
    let r = w.call(I1, "issue", cat(&[&pending, &old_ref]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(I3, "approve", [1; 32].to_vec());
    w.refused(&r, "Unauthorized");

    // The sets stay disjoint.
    let r = w.governed(
        "abs001.replaceIssuers",
        "replaceIssuers",
        &member_change(&[i1, g1], 1),
    );
    w.refused(&r, "InvalidInput");
    let r = w.governed(
        "abs001.replaceGovernors",
        "replaceGovernors",
        &member_change(&[g1, g2, i2], 2),
    );
    w.refused(&r, "InvalidInput");
    let r = w.governed(
        "abs001.replaceGovernors",
        "replaceGovernors",
        &member_change(&[], 0),
    );
    w.refused(&r, "InvalidInput");
    let r = w.governed(
        "abs001.replaceGovernors",
        "replaceGovernors",
        &member_change(&[g1, g2, g3, i3], 3),
    );
    World::ok(&r);
    assert_eq!(w.view("setThresholdOf", vec![GOVERNORS]), vec![3]);

    // Renunciation fixes the supply.
    let mut n = Encoder::new();
    cite(&mut n, 75);
    let renunciation = n.finish();
    let reference = w.next_reference();
    let action = w.action(
        "abs001.renounceIssuance",
        GOVERNORS,
        &renunciation,
        &reference,
    );
    for who in [G1, G2, G3] {
        World::ok(&w.call(who, "approve", action.to_vec()));
    }
    let r = w.call(I3, "renounceIssuance", cat(&[&renunciation, &reference]));
    World::ok(&r);
    assert_eq!(w.view("issuerSet", Vec::new()), addresses(&[]));
    let r = w.call(I1, "approve", [2; 32].to_vec());
    w.refused(&r, "Unauthorized");
    let r = w.call(I1, "issue", cat(&[&pending, &[3; 32]]));
    w.refused(&r, "IssuanceDisabled");
    let reference = w.next_reference();
    let again = member_change(&[i1, i2], 2);
    let action = w.action("abs001.replaceIssuers", GOVERNORS, &again, &reference);
    for who in [G1, G2, G3] {
        World::ok(&w.call(who, "approve", action.to_vec()));
    }
    let r = w.call(G1, "replaceIssuers", cat(&[&again, &reference]));
    w.refused(&r, "IssuanceDisabled");
}

#[test]
fn c08_approvals_expire_revoke_and_run_once() {
    let mut w = world();
    let c = w.addr(HOLDER_C);
    let params = issuance(&c, UNIT, [0; 32]);
    let reference = w.next_reference();
    let action = w.action("abs001.issue", ISSUERS, &params, &reference);
    World::ok(&w.call(I1, "approve", action.to_vec()));
    let r = w.call(I1, "approve", action.to_vec());
    w.refused(&r, "AlreadyExists");
    World::ok(&w.call(I2, "approve", action.to_vec()));
    World::ok(&w.call(I2, "revokeApproval", action.to_vec()));
    let r = w.call(I2, "revokeApproval", action.to_vec());
    w.refused(&r, "NotFound");
    let r = w.call(I3, "issue", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
    // The window runs from the first approval, in blocks.
    for _ in 0..WINDOW {
        let r = w.call(OUTSIDER, "transferTo", transfer(&c, 0, [0; 32]));
        w.refused(&r, "ZeroAmount");
    }
    let r = w.call(I2, "approve", action.to_vec());
    w.refused(&r, "Expired");
}

#[test]
fn c09_retirement_waits_its_delay_and_holders_move_to_the_successor() {
    let mut w = world();
    let (successor, successor_package) = w.successor();
    let code = *successor_package.code_hash().as_bytes();
    let before = w.supply();

    // The successor must be what the governors name.
    let r = w.governed(
        "abs001.retire",
        "scheduleRetirement",
        &retirement(&successor, &[1; 32]),
    );
    w.refused(&r, "SuccessorUnverified");
    let asset = w.asset;
    let r = w.governed(
        "abs001.retire",
        "scheduleRetirement",
        &retirement(&asset, w.package.code_hash().as_bytes()),
    );
    w.refused(&r, "SuccessorUnverified");
    // An ABS-001 asset that succeeds a different asset.
    let mut cfg = w.config.clone();
    cfg.initial = Vec::new();
    cfg.predecessor = Some([9; 20]);
    let (stranger, _) = w.deploy(&cfg).unwrap();
    let r = w.governed(
        "abs001.retire",
        "scheduleRetirement",
        &retirement(&stranger, &code),
    );
    w.refused(&r, "SuccessorUnverified");
    // An ABS-001 successor without room under its cap for every unit held here.
    let mut cfg = w.config.clone();
    cfg.initial = Vec::new();
    cfg.predecessor = Some(asset.to_bytes());
    cfg.cap = Some(before - 1);
    let (narrow, _) = w.deploy(&cfg).unwrap();
    let r = w.governed(
        "abs001.retire",
        "scheduleRetirement",
        &retirement(&narrow, &code),
    );
    w.refused(&r, "SuccessorUnverified");
    // Not an ABS-001 asset at all.
    let mut e = Encoder::new();
    e.address(&asset.to_bytes());
    let (impostor, impostor_package) = support::deploy(&mut w.net, IMPOSTOR, e.finish()).unwrap();
    let r = w.governed(
        "abs001.retire",
        "scheduleRetirement",
        &retirement(&impostor, impostor_package.code_hash().as_bytes()),
    );
    w.refused(&r, "SuccessorUnverified");

    // Scheduled; any one governor stops it; issuers cannot.
    let params = retirement(&successor, &code);
    World::ok(&w.governed("abs001.retire", "scheduleRetirement", &params));
    let r = w.governed("abs001.retire", "scheduleRetirement", &params);
    w.refused(&r, "InvalidState");
    let r = w.call(I1, "cancelRetirement", Vec::new());
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(G3, "cancelRetirement", Vec::new()));
    assert_eq!(w.view("pendingRetirementOf", Vec::new()), vec![0]);
    let r = w.call(OUTSIDER, "completeRetirement", Vec::new());
    w.refused(&r, "NotFound");

    let r = w.governed("abs001.retire", "scheduleRetirement", &params);
    World::ok(&r);
    let scheduled = event_named(&r, "RetirementScheduled")[0];
    let ready = u64::from_le_bytes(scheduled[122..130].try_into().unwrap());
    let r = w.call(OUTSIDER, "completeRetirement", Vec::new());
    w.refused(&r, "TimelockActive");
    // Holders can still move during the delay.
    let c = w.addr(HOLDER_C);
    World::ok(&w.call(HOLDER_B, "transferTo", transfer(&c, 50 * UNIT, [0; 32])));
    let now = support::next_block_ms(&w.net);
    w.net.skip_slots((ready - now) / SLOT_MS);
    World::ok(&w.call(OUTSIDER, "completeRetirement", Vec::new()));
    let mut retired = Encoder::new();
    retired.some().address(&successor.to_bytes());
    assert_eq!(w.view("retiredTo", Vec::new()), retired.finish());

    // The retired asset accepts no changes.
    let a = w.addr(HOLDER_A);
    let spender = w.addr(SPENDER);
    let refusals: Vec<(usize, &str, Vec<u8>)> = vec![
        (HOLDER_A, "transferTo", transfer(&c, 1, [0; 32])),
        (SPENDER, "transferFrom", transfer_from(&a, &c, 1)),
        (HOLDER_A, "approveSpender", allow(&spender, 0, 1)),
        (HOLDER_A, "destroy", cat(&[&1u128.to_le_bytes(), &[0; 32]])),
        (OUTSIDER, "completeRetirement", Vec::new()),
    ];
    for (who, routine, args) in refusals {
        let r = w.call(who, routine, args);
        w.refused(&r, "AssetRetired");
    }
    let r = w.issued("abs001.issue", "issue", &issuance(&c, 1, [0; 32]));
    w.refused(&r, "AssetRetired");
    // Only the successor releases balances.
    let release = cat(&[&a, &(1_000 * UNIT).to_le_bytes()]);
    let r = w.call(OUTSIDER, "release", release.clone());
    w.refused(&r, "Unauthorized");

    // The successor's side.
    assert!(!w.view_bool_at(successor, "migrationComplete", asset.to_bytes().to_vec()));
    World::ok(&w.call_at(successor, OUTSIDER, "confirmPredecessorRetired", Vec::new()));
    let r = w.call_at(successor, OUTSIDER, "confirmPredecessorRetired", Vec::new());
    w.refused_by(&successor_package, successor, &r, "AlreadyExists");
    assert!(w.view_bool_at(successor, "migrationComplete", asset.to_bytes().to_vec()));
    assert!(!w.view_bool_at(successor, "migrationComplete", [9; 20].to_vec()));

    let holders = [w.addr(HOLDER_A), w.addr(HOLDER_B), c, w.addr(OUTSIDER)];
    let expected: Vec<u128> = [HOLDER_A, HOLDER_B, HOLDER_C]
        .iter()
        .map(|h| w.balance(*h))
        .collect();
    let r = w.call_at(successor, OUTSIDER, "claim", addresses(&holders));
    World::ok(&r);
    assert_eq!(
        event_named(&r, "Migrated").len(),
        3,
        "nothing for an empty holder"
    );
    assert_eq!(event_named(&r, "Released").len(), 3);
    for (h, amount) in [HOLDER_A, HOLDER_B, HOLDER_C].iter().zip(&expected) {
        assert_eq!(w.balance_at(successor, *h), *amount);
        assert_eq!(w.balance(*h), 0);
    }
    assert_eq!(w.supply(), 0);
    assert_eq!(w.supply_at(successor), before);
    // Claiming twice moves nothing more.
    let r = w.call_at(successor, OUTSIDER, "claim", addresses(&holders));
    World::ok(&r);
    assert!(event_named(&r, "Migrated").is_empty());
    assert_eq!(w.supply_at(successor), before);
    // And the successor is a live asset.
    World::ok(&w.call_at(
        successor,
        HOLDER_A,
        "transferTo",
        transfer(&c, UNIT, [0; 32]),
    ));
    // An asset with no predecessor has nothing to claim.
    let r = w.call(OUTSIDER, "confirmPredecessorRetired", Vec::new());
    w.refused(&r, "InvalidState");
}

#[test]
fn c10_a_successor_cannot_claim_before_its_predecessor_retires_to_it() {
    let mut w = world();
    let (successor, package) = w.successor();
    let holders = addresses(&[w.addr(HOLDER_A)]);
    let r = w.call_at(successor, OUTSIDER, "claim", holders);
    assert_eq!(r.error(), Some(aletheia_core::ErrorCode::VmCallFailed));
    let refusal = aletheia_abs::calls::Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, w.asset.to_bytes());
    assert_eq!(refusal.error(&w.package).unwrap().name, "InvalidState");
    let r = w.call_at(successor, OUTSIDER, "confirmPredecessorRetired", Vec::new());
    w.refused_by(&package, successor, &r, "InvalidState");
    assert_eq!(w.balance(HOLDER_A), 1_000 * UNIT);
    assert_eq!(w.supply_at(successor), 0);
}

#[test]
fn c11_random_operation_sequences_keep_the_supply_the_sum_of_balances() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 5,
        rng_seed: RngSeed::Fixed(1_001),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // (operation, from holder, to holder, amount in units 1..700)
    let op = (0u8..4, 0usize..3, 0usize..3, 1u128..700);
    runner
        .run(&proptest::collection::vec(op, 6..16), |ops| {
            let mut w = world();
            let holders = [HOLDER_A, HOLDER_B, HOLDER_C];
            let mut model: BTreeMap<usize, u128> =
                holders.iter().map(|h| (*h, w.balance(*h))).collect();
            let mut allowance: BTreeMap<usize, u128> = BTreeMap::new();
            let mut supply = w.supply();
            for (kind, from, to, units) in ops {
                let (from, to) = (holders[from], holders[to]);
                let amount = units * UNIT;
                let held = model[&from];
                let to_addr = w.addr(to);
                match kind {
                    0 => {
                        let r = w.call(from, "transferTo", transfer(&to_addr, amount, [0; 32]));
                        if from == to {
                            w.refused(&r, "SelfTransfer");
                        } else if amount > held {
                            w.refused(&r, "InsufficientBalance");
                        } else {
                            World::ok(&r);
                            *model.get_mut(&from).unwrap() -= amount;
                            *model.get_mut(&to).unwrap() += amount;
                        }
                    }
                    1 => {
                        let current = allowance.get(&from).copied().unwrap_or(0);
                        let spender = w.addr(SPENDER);
                        World::ok(&w.call(
                            from,
                            "approveSpender",
                            allow(&spender, current, amount),
                        ));
                        allowance.insert(from, amount);
                    }
                    2 => {
                        let current = allowance.get(&from).copied().unwrap_or(0);
                        let from_addr = w.addr(from);
                        let r = w.call(
                            SPENDER,
                            "transferFrom",
                            transfer_from(&from_addr, &to_addr, amount),
                        );
                        if amount > current {
                            w.refused(&r, "InsufficientAllowance");
                        } else if from == to {
                            w.refused(&r, "SelfTransfer");
                        } else if amount > held {
                            w.refused(&r, "InsufficientBalance");
                        } else {
                            World::ok(&r);
                            allowance.insert(from, current - amount);
                            *model.get_mut(&from).unwrap() -= amount;
                            *model.get_mut(&to).unwrap() += amount;
                        }
                    }
                    _ => {
                        let r = w.call(from, "destroy", cat(&[&amount.to_le_bytes(), &[0; 32]]));
                        if amount > held {
                            w.refused(&r, "InsufficientBalance");
                        } else {
                            World::ok(&r);
                            *model.get_mut(&from).unwrap() -= amount;
                            supply -= amount;
                        }
                    }
                }
                // INV-01: the supply is the sum of the balances, and each balance is the
                // model's.
                let sum: u128 = holders.iter().map(|h| w.balance(*h)).sum();
                prop_assert_eq!(w.supply(), supply);
                prop_assert_eq!(sum, supply);
                for h in holders {
                    prop_assert_eq!(w.balance(h), model[&h]);
                    prop_assert_eq!(
                        w.allowance(h, SPENDER),
                        allowance.get(&h).copied().unwrap_or(0)
                    );
                }
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c12_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let c = w.addr(HOLDER_C);
    let a = w.addr(HOLDER_A);
    let spender = w.addr(SPENDER);
    let r = w.call(HOLDER_A, "transferTo", transfer(&c, UNIT, [1; 32]));
    World::ok(&r);
    let transfer_cost = r.eu_used;
    World::ok(&w.call(HOLDER_A, "approveSpender", allow(&spender, 0, 50 * UNIT)));
    let r = w.call(
        SPENDER,
        "transferFrom",
        cat(&[&a, &c, &UNIT.to_le_bytes(), &[2; 32]]),
    );
    World::ok(&r);
    let transfer_from_cost = r.eu_used;
    let r = w.call(
        HOLDER_A,
        "approveSpender",
        allow(&spender, 49 * UNIT, 10 * UNIT),
    );
    World::ok(&r);
    let approve_cost = r.eu_used;
    let r = w.issued("abs001.issue", "issue", &issuance(&c, UNIT, [3; 32]));
    World::ok(&r);
    let issue_cost = r.eu_used;

    // Sixteen holders with balances, then the heaviest claim.
    let (successor, successor_package) = w.successor();
    let mut holders = Vec::new();
    for n in 0..16u8 {
        let h = [n + 100; 20];
        World::ok(&w.call(HOLDER_A, "transferTo", transfer(&h, UNIT, [0; 32])));
        holders.push(h);
    }
    let params = retirement(&successor, successor_package.code_hash().as_bytes());
    let r = w.governed("abs001.retire", "scheduleRetirement", &params);
    World::ok(&r);
    let schedule_cost = r.eu_used;
    w.net.skip_slots(DELAY_MS / SLOT_MS + 1);
    World::ok(&w.call(OUTSIDER, "completeRetirement", Vec::new()));
    let r = w.call_at(successor, OUTSIDER, "claim", addresses(&holders));
    World::ok(&r);
    let claim_cost = r.eu_used;
    assert!(
        transfer_cost <= 53_000,
        "transferTo with a reference: {transfer_cost}"
    );
    assert!(
        transfer_from_cost <= 55_000,
        "transferFrom: {transfer_from_cost}"
    );
    assert!(approve_cost <= 37_000, "approveSpender: {approve_cost}");
    assert!(issue_cost <= 55_000, "issue: {issue_cost}");
    assert!(
        schedule_cost <= 159_000,
        "scheduleRetirement: {schedule_cost}"
    );
    assert!(claim_cost <= 1_351_000, "claim, 16 holders: {claim_cost}");
}
