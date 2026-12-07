//! ABS-005 Regulated Asset, end to end: `Abs005Compliance.arno` with an ABS-014 registry (a
//! listed court and an unlisted regulator) and one regulated asset of each kind (ABS-001,
//! ABS-003, ABS-004) naming it as their compliance controller, all compiled by the real
//! compiler and driven by signed transactions on a devnet running protocol version 4. Accounts,
//! institutions and orders are synthetic. Test names map to the conformance requirements in
//! docs/abs/standards/ABS-005.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use std::collections::BTreeSet;

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::{Address, ErrorCode};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const O1: usize = 4;
const O2: usize = 5;
const O3: usize = 6;
const R1: usize = 7;
const R2: usize = 8;
const R3: usize = 9;
const JUDGE: usize = 10;
const CLERK: usize = 11;
const A: usize = 12;
const B: usize = 13;
const C: usize = 14;
const SPENDER: usize = 15;
const OUTSIDER: usize = 16;
const I1: usize = 17;
const I2: usize = 18;
const I3: usize = 19;
const ACCOUNTS: usize = 20;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const RECOVERY_DELAY_MS: u64 = 2 * DAY_MS;
const VALIDITY_MS: u64 = 30 * DAY_MS;
const UNIT: u128 = 1_000_000;

const GOVERNORS: u8 = 1;
const OFFICERS: u8 = 2;
const AGENTS: u8 = 3;
/// The issuer (minter) set of the assets.
const ISSUERS: u8 = 2;

const ALLOWED: u16 = 0;
const NOT_REGISTERED: u16 = 1;
const SENDER_FROZEN: u16 = 2;
const SENDER_NOT_ELIGIBLE: u16 = 3;
const RECIPIENT_NOT_ELIGIBLE: u16 = 4;
const ABOVE_LIMIT: u16 = 5;

const KIND_FROZEN: u8 = 1;
const KIND_UNFROZEN: u8 = 2;
const KIND_ELIGIBLE: u8 = 3;
const KIND_RECOVERY_SCHEDULED: u8 = 5;
const KIND_RECOVERED_FROM: u8 = 6;
const KIND_RECOVERED_TO: u8 = 7;
const KIND_RECOVERY_CANCELLED: u8 = 8;

const SCHEDULED: u16 = 0;
const EXECUTED: u16 = 1;
const CANCELLED: u16 = 2;

const CONTROLLER_SOURCE: &str = "contracts/standards/abs-005-regulated-asset/Abs005Compliance.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const FUND_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";
const TITLES_SOURCE: &str =
    "contracts/standards/abs-003-non-fungible-asset/Abs003NonFungibleAsset.arno";
const SHARES_SOURCE: &str = "contracts/standards/abs-004-multi-asset/Abs004MultiAsset.arno";

/// A contract that is not an ABS asset at all.
const BYSTANDER: &str = r"
contract Bystander {
    version 0.2;
    uses Auth;

    constructor(Signer caller) {
    }

    public view function ping() returns Boolean {
        return true;
    }
}
";

// ---------------------------------------------------------------- encodings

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

fn basis(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    cite(&mut e, n);
    e.finish()
}

fn order_role() -> [u8; 32] {
    blake3_text("abs.role.compliance.order")
}

fn listing(asset: &Address, listed: bool) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(&asset.to_bytes()).boolean(listed);
    cite(&mut e, 51);
    e.finish()
}

fn restriction(asset: &Address, allow_list_only: bool, max: Option<u128>) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(&asset.to_bytes()).boolean(allow_list_only);
    match max {
        Some(m) => e.some().u128(m),
        None => e.nothing(),
    };
    cite(&mut e, 52);
    e.finish()
}

fn freezing(account: &[u8; 20], until: Option<u64>) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(account);
    match until {
        Some(t) => e.some().u64(t),
        None => e.nothing(),
    };
    cite(&mut e, 53);
    e.finish()
}

fn unfreezing(account: &[u8; 20]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(account);
    cite(&mut e, 54);
    e.finish()
}

fn eligibility(account: &[u8; 20], allowed: bool) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(account).boolean(allowed);
    cite(&mut e, 55);
    e.finish()
}

fn authorities(list: &[[u8; 32]]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(list.len());
    for h in list {
        e.hash(h);
    }
    e.finish()
}

fn set_change(set: u8, list: &[[u8; 20]], threshold: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.u8(set);
    members(&mut e, list);
    e.u8(threshold);
    cite(&mut e, 56);
    e.finish()
}

#[derive(Clone)]
struct Order {
    asset: Address,
    from: [u8; 20],
    recipient: [u8; 20],
    token: [u8; 32],
    amount: u128,
    authority: [u8; 32],
    digest: [u8; 32],
}

impl Order {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.asset.to_bytes())
            .address(&self.from)
            .address(&self.recipient)
            .hash(&self.token)
            .u128(self.amount)
            .hash(&self.authority)
            .hash(&self.digest)
            .text("https://court.example/orders/1")
            .text("abs.court-order/v1");
        cite(&mut e, 57);
        e.finish()
    }
}

fn fund_send(to: &[u8; 20], amount: u128) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(to).u128(amount).hash(&[0; 32]);
    e.finish()
}

fn fund_issuance(to: &[u8; 20], amount: u128) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(to).u128(amount).hash(&[0; 32]);
    cite(&mut e, 61);
    e.finish()
}

fn token(n: u8) -> [u8; 32] {
    [n; 32]
}

fn title_minting(n: u8, owner: &[u8; 20]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(1)
        .hash(&token(n))
        .address(owner)
        .hash(&blake3_text(&format!("title/{n}")))
        .text("https://titles.example/t.json")
        .text("abs.nft-metadata/v1");
    cite(&mut e, 62);
    e.finish()
}

fn share_class(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(&token(n))
        .variant(0)
        .u8(0)
        .nothing()
        .hash(&blake3_text(&format!("class/{n}")))
        .text("https://shares.example/c.json")
        .text("abs.class-metadata/v1");
    cite(&mut e, 63);
    e.finish()
}

fn share_issuance(n: u8, to: &[u8; 20], amount: u128) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(&token(n)).address(to).u128(amount).text("");
    cite(&mut e, 64);
    e.finish()
}

fn share_send(to: &[u8; 20], n: u8, amount: u128) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(to).hash(&token(n)).u128(amount).text("");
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

fn verdict(reason: u16) -> Vec<u8> {
    let mut e = Encoder::new();
    e.boolean(reason == ALLOWED).u16(reason);
    e.finish()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    controller: Address,
    package: Package,
    registry: Address,
    court: [u8; 32],
    regulator: [u8; 32],
    fund: Address,
    fund_package: Package,
    titles: Address,
    titles_package: Package,
    shares: Address,
    shares_package: Package,
    reference: u8,
}

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

/// An ABS registry change by G1, G2 and G3 at epoch 1, without sets (ABS-014).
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

fn register_institution(
    net: &mut Devnet,
    registry: Address,
    name: &str,
    code: &str,
    category: u16,
    representative: usize,
    n: u8,
) -> [u8; 32] {
    let mut e = Encoder::new();
    e.text(name).text(code).variant(category).nothing();
    cite(&mut e, 40 + n);
    e.count(1).fixed(&[30 + n; 32]).u8(1);
    let reps = [
        (addr(net, G1), blake3_text("abs.role.institution.keys")),
        (addr(net, representative), order_role()),
    ];
    e.count(reps.len());
    for (account, role) in &reps {
        e.address(account).hash(role).u64(0).nothing();
    }
    by_registrars(net, registry, "abs014.register", "register", &e.finish(), n);
    support::view(
        net,
        registry,
        "institutionId",
        Encoder::new().text(code).finish(),
    )
    .try_into()
    .unwrap()
}

#[derive(Clone)]
struct ControllerConfig {
    name: &'static str,
    institutions: [u8; 20],
    delay: u64,
    governors: Vec<[u8; 20]>,
    officers: Vec<[u8; 20]>,
    agents: Vec<[u8; 20]>,
    thresholds: [u8; 3],
    window: u64,
    authorities: Vec<[u8; 32]>,
}

impl ControllerConfig {
    fn settings(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.text(self.name)
            .address(&self.institutions)
            .u64(self.delay);
        e.finish()
    }

    fn args(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.raw(&self.settings());
        members(&mut e, &self.governors);
        e.u8(self.thresholds[0]);
        members(&mut e, &self.officers);
        e.u8(self.thresholds[1]);
        members(&mut e, &self.agents);
        e.u8(self.thresholds[2]).u64(self.window);
        e.raw(&authorities(&self.authorities));
        e.finish()
    }
}

fn asset_roles(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, &[addr(net, G1), addr(net, G2), addr(net, G3)]);
    e.u8(2);
    members(&mut e, &[addr(net, I1), addr(net, I2), addr(net, I3)]);
    e.u8(2).u64(WINDOW).u64(7 * DAY_MS);
    e.finish()
}

fn compliance(e: &mut Encoder, controller: Option<&Address>) {
    match controller {
        Some(c) => e.some().address(&c.to_bytes()),
        None => e.nothing(),
    };
}

/// An ABS-001 asset; A holds 1,000 units and B 500 from deployment.
fn fund_args(net: &Devnet, controller: Option<&Address>) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Bond 2031").text("AB31").u8(6).nothing();
    e.boolean(true).boolean(false).boolean(true).boolean(true);
    compliance(&mut e, controller);
    e.raw(&asset_roles(net));
    e.count(2)
        .address(&addr(net, A))
        .u128(1_000 * UNIT)
        .address(&addr(net, B))
        .u128(500 * UNIT);
    e.nothing();
    e.finish()
}

fn titles_args(net: &Devnet, controller: Option<&Address>) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Land Titles").text("ALT").nothing();
    e.boolean(true).boolean(true);
    compliance(&mut e, controller);
    e.raw(&asset_roles(net));
    e.nothing();
    e.finish()
}

fn shares_args(net: &Devnet, controller: Option<&Address>) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Company Shares")
        .boolean(true)
        .boolean(true);
    compliance(&mut e, controller);
    e.raw(&asset_roles(net));
    e.nothing();
    e.finish()
}

fn base_controller(net: &Devnet, registry: Address, court: [u8; 32]) -> ControllerConfig {
    ControllerConfig {
        name: "Aletheia Securities Compliance",
        institutions: registry.to_bytes(),
        delay: RECOVERY_DELAY_MS,
        governors: vec![addr(net, G1), addr(net, G2), addr(net, G3)],
        officers: vec![addr(net, O1), addr(net, O2), addr(net, O3)],
        agents: vec![addr(net, R1), addr(net, R2), addr(net, R3)],
        thresholds: [2, 2, 2],
        window: WINDOW,
        authorities: vec![court],
    }
}

/// The registry, court and regulator, the controller, and the three regulated assets, none of
/// them listed yet.
fn unlisted_world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let mut registrars = Encoder::new();
    members(
        &mut registrars,
        &[addr(&net, G1), addr(&net, G2), addr(&net, G3)],
    );
    registrars.u8(2).u64(WINDOW).u64(12);
    let (registry, _) = support::deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        registrars.finish(),
    )
    .unwrap();
    let court = register_institution(
        &mut net,
        registry,
        "Aletheia Commercial Court",
        "ACC",
        3,
        JUDGE,
        1,
    );
    let regulator = register_institution(
        &mut net,
        registry,
        "Aletheia Revenue Agency",
        "ARA",
        2,
        CLERK,
        2,
    );
    let config = base_controller(&net, registry, court);
    let (controller, package) =
        support::deploy(&mut net, &support::source(CONTROLLER_SOURCE), config.args()).unwrap();
    let args = fund_args(&net, Some(&controller));
    let (fund, fund_package) =
        support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    let args = titles_args(&net, Some(&controller));
    let (titles, titles_package) =
        support::deploy(&mut net, &support::source(TITLES_SOURCE), args).unwrap();
    let args = shares_args(&net, Some(&controller));
    let (shares, shares_package) =
        support::deploy(&mut net, &support::source(SHARES_SOURCE), args).unwrap();
    World {
        net,
        controller,
        package,
        registry,
        court,
        regulator,
        fund,
        fund_package,
        titles,
        titles_package,
        shares,
        shares_package,
        reference: 0,
    }
}

/// As `unlisted_world`, with the three assets listed, title 1 minted to A, and 100 shares of
/// class 1 issued to A.
fn world() -> World {
    let mut w = unlisted_world();
    for asset in [w.fund, w.titles, w.shares] {
        World::ok(&w.governed("abs005.listAsset", "listAsset", &listing(&asset, true)));
    }
    let a = w.addr(A);
    let titles = w.titles;
    World::ok(&w.asset_issued(titles, "abs003.mint", "mint", &title_minting(1, &a)));
    let shares = w.shares;
    World::ok(&w.asset_issued(shares, "abs004.createClass", "createClass", &share_class(1)));
    World::ok(&w.asset_issued(shares, "abs004.issue", "issue", &share_issuance(1, &a, 100)));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let controller = self.controller;
        support::call(&mut self.net, from, controller, routine, args)
    }

    fn call_at(&mut self, at: Address, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view_at(&self, at: Address, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        self.view_at(self.controller, routine, args)
    }

    fn fund_balance(&self, i: usize) -> u128 {
        u128_of(&self.view_at(self.fund, "balanceOf", self.addr(i).to_vec()))
    }

    fn title_owner(&self, n: u8) -> [u8; 20] {
        self.view_at(self.titles, "ownerOf", token(n).to_vec())
            .try_into()
            .unwrap()
    }

    fn shares_of(&self, i: usize, n: u8) -> u128 {
        u128_of(&self.view_at(self.shares, "balanceOf", cat(&[&self.addr(i), &token(n)])))
    }

    fn can_transfer(&self, from: &[u8; 20], to: &[u8; 20], asset: &Address, amount: u128) -> u16 {
        let v = self.view(
            "canTransfer",
            cat(&[from, to, &asset.to_bytes(), &amount.to_le_bytes()]),
        );
        u16::from_le_bytes(v[1..3].try_into().unwrap())
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.controller), r),
            error,
            "{r:?}"
        );
    }

    fn refused_by(&self, package: &Package, at: Address, r: &Receipt, error: &str) {
        assert_eq!(support::error_name(package, Some(&at), r), error, "{r:?}");
    }

    /// A call to an asset refused by the controller it consulted.
    fn screened_out(&self, r: &Receipt, error: &str) {
        assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
        let refusal = aletheia_abs::calls::Refusal::decode(&r.return_data).unwrap();
        assert_eq!(refusal.contract, self.controller.to_bytes());
        assert_eq!(refusal.error(&self.package).unwrap().name, error);
        assert!(r.events.is_empty());
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        [self.reference; 32]
    }

    fn action_at(
        &self,
        at: Address,
        kind: &str,
        set: u8,
        params: &[u8],
        reference: &[u8; 32],
    ) -> [u8; 32] {
        let epoch = u64_of(&self.view_at(at, "setEpochOf", vec![set]));
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .u8(set)
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(reference);
        hash_of(&e.finish())
    }

    /// Two of `who` approve at `at`; the third carries it out.
    fn by(
        &mut self,
        at: Address,
        who: [usize; 3],
        set: u8,
        kind: &str,
        routine: &str,
        params: &[u8],
    ) -> Receipt {
        let reference = self.next_reference();
        let action = self.action_at(at, kind, set, params, &reference);
        for m in [who[0], who[1]] {
            World::ok(&self.call_at(at, m, "approve", action.to_vec()));
        }
        self.call_at(at, who[2], routine, cat(&[params, &reference]))
    }

    fn governed(&mut self, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let at = self.controller;
        self.by(at, [G1, G2, G3], GOVERNORS, kind, routine, params)
    }

    fn by_officers(&mut self, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let at = self.controller;
        self.by(at, [O1, O2, O3], OFFICERS, kind, routine, params)
    }

    fn by_agents(&mut self, params: &[u8]) -> Receipt {
        let at = self.controller;
        self.by(
            at,
            [R1, R2, R3],
            AGENTS,
            "abs005.recover",
            "scheduleRecovery",
            params,
        )
    }

    fn asset_issued(&mut self, at: Address, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        self.by(at, [I1, I2, I3], ISSUERS, kind, routine, params)
    }

    fn freeze(&mut self, i: usize, until: Option<u64>) {
        let account = self.addr(i);
        World::ok(&self.by_officers("abs005.freeze", "freeze", &freezing(&account, until)));
    }

    fn allow(&mut self, i: usize, allowed: bool) {
        let account = self.addr(i);
        World::ok(&self.call(O1, "setEligibility", eligibility(&account, allowed)));
    }

    fn restrict(&mut self, asset: Address, allow_list_only: bool, max: Option<u128>) {
        World::ok(&self.governed(
            "abs005.setRestriction",
            "setRestriction",
            &restriction(&asset, allow_list_only, max),
        ));
    }

    fn fund_order(&self, from: usize, to: usize, amount: u128) -> Order {
        Order {
            asset: self.fund,
            from: self.addr(from),
            recipient: self.addr(to),
            token: [0; 32],
            amount,
            authority: self.court,
            digest: [0x77; 32],
        }
    }

    /// The id of the n-th recovery.
    fn recovery_id(&self, n: u64) -> [u8; 32] {
        self.view("recoveryIdAt", n.to_le_bytes().to_vec())
            .try_into()
            .unwrap()
    }

    fn recovery_status(&self, id: &[u8; 32]) -> u16 {
        let r = self.view("recoveryOf", id.to_vec());
        // RecoveryOrder: asset, from, recipient, token, amount, authority, then the order and
        // basis references (digest and two texts each); then standard, readyAtMs, expiresAtMs.
        let mut at = 20 * 3 + 32 + 16 + 32;
        for _ in 0..2 {
            at += 32;
            for _ in 0..2 {
                let len =
                    usize::try_from(u32::from_le_bytes(r[at..at + 4].try_into().unwrap())).unwrap();
                at += 4 + len;
            }
        }
        at += 2 + 8 + 8;
        u16::from_le_bytes(r[at..at + 2].try_into().unwrap())
    }

    /// Schedules a recovery and returns its id and readiness time.
    fn schedule(&mut self, order: &Order) -> ([u8; 32], u64) {
        let r = self.by_agents(&order.encode());
        World::ok(&r);
        let scheduled = event_named(&r, "RecoveryScheduled")[0];
        let mut id = [0u8; 32];
        id.copy_from_slice(&scheduled[10..42]);
        (id, u64_of(&scheduled[242..250]))
    }

    fn wait_until(&mut self, ms: u64) {
        let now = support::next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    fn history(&self, i: usize, cursor: u64) -> Vec<u8> {
        self.view(
            "restrictionHistory",
            cat(&[&self.addr(i), &cursor.to_le_bytes()]),
        )
    }

    /// The kinds of the account's history entries, in order (first page).
    fn history_kinds(&self, i: usize) -> Vec<u8> {
        let page = self.history(i, 0);
        let count = usize::try_from(u32::from_le_bytes(page[0..4].try_into().unwrap())).unwrap();
        (0..count).map(|k| page[4 + k * 81]).collect()
    }
}

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 5, &Codes::load().unwrap()).is_empty());
    let config = base_controller(&w.net, w.registry, w.court);
    assert_eq!(w.view("controllerSettings", Vec::new()), config.settings());
    assert_eq!(w.view("authorityList", Vec::new()), authorities(&[w.court]));
    for (set, who) in [
        (GOVERNORS, [G1, G2, G3]),
        (OFFICERS, [O1, O2, O3]),
        (AGENTS, [R1, R2, R3]),
    ] {
        let mut list = Encoder::new();
        members(&mut list, &who.map(|i| w.addr(i)));
        assert_eq!(w.view("membersOf", vec![set]), list.finish());
        assert_eq!(w.view("setThresholdOf", vec![set]), vec![2]);
    }
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    for (asset, standard) in [(w.fund, 1u16), (w.titles, 3), (w.shares, 4)] {
        assert_eq!(
            w.view("assetStandardOf", asset.to_bytes().to_vec()),
            standard.to_le_bytes()
        );
    }
    let mut info = Encoder::new();
    info.u16(5)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 5, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    // The assets name the controller in their settings.
    let settings = w.view_at(w.fund, "assetSettings", Vec::new());
    assert_eq!(
        &settings[settings.len() - 21..],
        {
            let mut e = Encoder::new();
            e.some().address(&w.controller.to_bytes());
            e.finish()
        }
        .as_slice()
    );
}

#[test]
fn c02_the_constructors_refuse_bad_settings_and_sets() {
    let mut w = world();
    let source = support::source(CONTROLLER_SOURCE);
    let template = base_controller(&w.net, w.registry, w.court);
    let base = || template.clone();
    let mut cases: Vec<(ControllerConfig, &str)> = Vec::new();
    let mut c = base();
    c.name = "";
    cases.push((c, "InvalidInput"));
    let mut c = base();
    c.institutions = [0; 20];
    cases.push((c, "ZeroAddress"));
    let mut c = base();
    c.delay = RECOVERY_DELAY_MS - 1;
    cases.push((c, "InvalidInput"));
    let mut c = base();
    c.delay = 30 * DAY_MS + 1;
    cases.push((c, "InvalidInput"));
    let mut c = base();
    c.governors = Vec::new();
    c.thresholds[0] = 0;
    cases.push((c, "InvalidInput"));
    let mut c = base();
    c.officers = vec![addr(&w.net, O1), addr(&w.net, R1)];
    cases.push((c, "InvalidInput"));
    let mut c = base();
    c.agents = vec![addr(&w.net, R1), addr(&w.net, G1)];
    cases.push((c, "InvalidInput"));
    let mut c = base();
    c.thresholds[2] = 4;
    cases.push((c, "InvalidInput"));
    let mut c = base();
    c.window = 9;
    cases.push((c, "InvalidInput"));
    let mut c = base();
    c.authorities = vec![w.court, w.court];
    cases.push((c, "AlreadyExists"));
    let mut c = base();
    c.authorities = vec![[0; 32]];
    cases.push((c, "InvalidInput"));
    for (config, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, config.args()).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
    // Empty officer and agent sets are allowed: no freezes, no recoveries.
    let mut quiet = base();
    quiet.officers = Vec::new();
    quiet.agents = Vec::new();
    quiet.thresholds = [2, 0, 0];
    assert!(support::deploy(&mut w.net, &source, quiet.args()).is_ok());

    // An asset's compliance controller must be a contract.
    let mut e = Encoder::new();
    e.text("Bond").text("B").u8(0).nothing();
    e.boolean(true).boolean(false).boolean(true).boolean(true);
    e.some().address(&addr(&w.net, OUTSIDER));
    e.raw(&asset_roles(&w.net)).count(0).nothing();
    let r = support::deploy(&mut w.net, &support::source(FUND_SOURCE), e.finish()).unwrap_err();
    assert_eq!(
        support::error_name(&w.fund_package, None, &r),
        "InvalidInput"
    );
}

#[test]
fn c03_assets_move_only_once_listed_and_only_abs_assets_are_listed() {
    let mut w = unlisted_world();
    let b = w.addr(B);
    // Fail closed: an asset naming the controller moves nothing until listed.
    let fund = w.fund;
    let r = w.call_at(fund, A, "transferTo", fund_send(&b, UNIT));
    w.screened_out(&r, "AssetNotRegistered");
    assert_eq!(w.can_transfer(&w.addr(A), &b, &fund, UNIT), NOT_REGISTERED);

    let r = w.governed("abs005.listAsset", "listAsset", &listing(&fund, true));
    World::ok(&r);
    let listed = event_named(&r, "AssetListed")[0];
    assert_eq!(&listed[70..90], &fund.to_bytes());
    assert_eq!(&listed[90..92], &1u16.to_le_bytes());
    World::ok(&w.call_at(fund, A, "transferTo", fund_send(&b, UNIT)));
    assert_eq!(w.fund_balance(B), 501 * UNIT);
    let r = w.governed("abs005.listAsset", "listAsset", &listing(&fund, true));
    w.refused(&r, "AlreadyExists");

    // Not ABS assets: the controller itself (ABS-005), a contract without discovery.
    let (bystander, _) = support::deploy(&mut w.net, BYSTANDER, Vec::new()).unwrap();
    let controller = w.controller;
    for target in [controller, bystander] {
        let r = w.governed("abs005.listAsset", "listAsset", &listing(&target, true));
        w.refused(&r, "AssetStandardUnsupported");
    }
    // Officers and agents cannot list.
    let titles = w.titles;
    let params = listing(&titles, true);
    let tag = w.next_reference();
    let action = w.action_at(controller, "abs005.listAsset", GOVERNORS, &params, &tag);
    World::ok(&w.call(O1, "approve", action.to_vec()));
    World::ok(&w.call(O2, "approve", action.to_vec()));
    let r = w.call(O3, "listAsset", cat(&[&params, &tag]));
    w.refused(&r, "Unauthorized");

    // Delisted, the asset stops again.
    World::ok(&w.governed("abs005.listAsset", "listAsset", &listing(&fund, false)));
    let r = w.call_at(fund, A, "transferTo", fund_send(&b, UNIT));
    w.screened_out(&r, "AssetNotRegistered");
    let r = w.governed("abs005.listAsset", "listAsset", &listing(&fund, false));
    w.refused(&r, "NotFound");
}

#[test]
fn c04_frozen_accounts_cannot_send_until_unfrozen_or_expired() {
    let mut w = world();
    let (a, b, c) = (w.addr(A), w.addr(B), w.addr(C));
    let fund = w.fund;
    let r = w.by_officers("abs005.freeze", "freeze", &freezing(&a, None));
    World::ok(&r);
    let frozen = event_named(&r, "AccountFrozen")[0];
    assert_eq!(&frozen[70..90], &a);
    assert_eq!(frozen[90], 0, "no expiry");
    assert_eq!(&frozen[91..123], &[53; 32]);

    // A sends nothing, by itself or through a spender, and destroys nothing; it still receives.
    let r = w.call_at(fund, A, "transferTo", fund_send(&b, UNIT));
    w.screened_out(&r, "SenderFrozen");
    let mut allow = Encoder::new();
    allow.address(&w.addr(SPENDER)).u128(0).u128(10 * UNIT);
    World::ok(&w.call_at(fund, A, "approveSpender", allow.finish()));
    let mut spend = Encoder::new();
    spend.address(&a).address(&c).u128(UNIT).hash(&[0; 32]);
    let r = w.call_at(fund, SPENDER, "transferFrom", spend.finish());
    w.screened_out(&r, "SenderFrozen");
    let r = w.call_at(fund, A, "destroy", cat(&[&UNIT.to_le_bytes(), &[0; 32]]));
    w.screened_out(&r, "SenderFrozen");
    World::ok(&w.call_at(fund, B, "transferTo", fund_send(&a, UNIT)));
    assert_eq!(w.fund_balance(A), 1_001 * UNIT);
    assert_eq!(w.can_transfer(&a, &b, &fund, 1), SENDER_FROZEN);
    assert_eq!(w.can_transfer(&b, &a, &fund, 1), ALLOWED);

    // Status and history.
    let status = w.view("complianceStatus", a.to_vec());
    assert_eq!(status[0], 1, "frozen");
    assert_eq!(status[1], 1, "a freeze record");
    assert_eq!(&status[2..34], &[53; 32]);
    let r = w.by_officers("abs005.freeze", "freeze", &freezing(&a, None));
    w.refused(&r, "AlreadyExists");

    // One officer is not enough; governors and agents cannot freeze.
    let params = freezing(&b, None);
    let tag = w.next_reference();
    let controller = w.controller;
    let action = w.action_at(controller, "abs005.freeze", OFFICERS, &params, &tag);
    World::ok(&w.call(O1, "approve", action.to_vec()));
    World::ok(&w.call(G1, "approve", action.to_vec()));
    World::ok(&w.call(R1, "approve", action.to_vec()));
    let r = w.call(O1, "freeze", cat(&[&params, &tag]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(G2, "freeze", cat(&[&params, &tag]));
    w.refused(&r, "Unauthorized");

    // Unfrozen with a basis.
    let r = w.by_officers("abs005.unfreeze", "unfreeze", &unfreezing(&a));
    World::ok(&r);
    World::ok(&w.call_at(fund, A, "transferTo", fund_send(&b, UNIT)));
    let r = w.by_officers("abs005.unfreeze", "unfreeze", &unfreezing(&a));
    w.refused(&r, "NotFound");
    assert_eq!(w.history_kinds(A), vec![KIND_FROZEN, KIND_UNFROZEN]);

    // A freeze with an expiry ends by itself.
    let until = support::next_block_ms(&w.net) + DAY_MS;
    w.freeze(B, Some(until));
    let r = w.call_at(fund, B, "transferTo", fund_send(&c, UNIT));
    w.screened_out(&r, "SenderFrozen");
    w.wait_until(until);
    World::ok(&w.call_at(fund, B, "transferTo", fund_send(&c, UNIT)));
    assert_eq!(w.view("complianceStatus", b.to_vec())[0], 0);
    // An expiry in the past is refused.
    let now = support::next_block_ms(&w.net);
    let r = w.by_officers(
        "abs005.freeze",
        "freeze",
        &freezing(&c, Some(now - SLOT_MS)),
    );
    w.refused(&r, "InvalidInput");
}

#[test]
fn c05_restrictions_enforce_the_allow_list_and_the_per_transfer_limit() {
    let mut w = world();
    let (a, b, c) = (w.addr(A), w.addr(B), w.addr(C));
    let fund = w.fund;
    let r = w.governed(
        "abs005.setRestriction",
        "setRestriction",
        &restriction(&fund, true, Some(100 * UNIT)),
    );
    World::ok(&r);
    let set = event_named(&r, "RestrictionSet")[0];
    assert_eq!(&set[70..90], &fund.to_bytes());
    assert_eq!(set[90], 1);
    let r = w.call_at(fund, A, "transferTo", fund_send(&b, UNIT));
    w.screened_out(&r, "NotEligible");
    assert_eq!(w.can_transfer(&a, &b, &fund, UNIT), SENDER_NOT_ELIGIBLE);
    w.allow(A, true);
    assert_eq!(w.can_transfer(&a, &b, &fund, UNIT), RECIPIENT_NOT_ELIGIBLE);
    w.allow(B, true);
    assert_eq!(w.can_transfer(&a, &b, &fund, UNIT), ALLOWED);
    assert_eq!(
        w.view(
            "canTransfer",
            cat(&[&a, &b, &fund.to_bytes(), &UNIT.to_le_bytes()])
        ),
        verdict(ALLOWED)
    );
    World::ok(&w.call_at(fund, A, "transferTo", fund_send(&b, 100 * UNIT)));
    let r = w.call_at(fund, A, "transferTo", fund_send(&b, 100 * UNIT + 1));
    w.screened_out(&r, "TransferLimitExceeded");
    assert_eq!(w.can_transfer(&a, &b, &fund, 100 * UNIT + 1), ABOVE_LIMIT);
    let r = w.call_at(fund, A, "transferTo", fund_send(&c, UNIT));
    w.screened_out(&r, "NotEligible");
    // Issuance needs an eligible recipient but no limit applies to it.
    let r = w.asset_issued(fund, "abs001.issue", "issue", &fund_issuance(&c, UNIT));
    w.screened_out(&r, "NotEligible");
    World::ok(&w.asset_issued(
        fund,
        "abs001.issue",
        "issue",
        &fund_issuance(&b, 200 * UNIT),
    ));
    // Eligibility removed.
    w.allow(B, false);
    let r = w.call_at(fund, B, "transferTo", fund_send(&a, UNIT));
    w.screened_out(&r, "NotEligible");
    assert_eq!(w.history_kinds(B), vec![KIND_ELIGIBLE, 4]);
    // Only officers keep the list; a basis is required.
    let r = w.call(G1, "setEligibility", eligibility(&c, true));
    w.refused(&r, "Unauthorized");
    let mut no_basis = Encoder::new();
    no_basis
        .address(&c)
        .boolean(true)
        .hash(&[1; 32])
        .text("")
        .text("");
    let r = w.call(O1, "setEligibility", no_basis.finish());
    w.refused(&r, "InvalidInput");
    // Restrictions apply to listed assets only, and a zero limit is refused.
    let (bystander, _) = support::deploy(&mut w.net, BYSTANDER, Vec::new()).unwrap();
    let r = w.governed(
        "abs005.setRestriction",
        "setRestriction",
        &restriction(&bystander, true, None),
    );
    w.refused(&r, "AssetNotRegistered");
    let r = w.governed(
        "abs005.setRestriction",
        "setRestriction",
        &restriction(&fund, false, Some(0)),
    );
    w.refused(&r, "InvalidInput");
    let mut rule = Encoder::new();
    rule.boolean(true).some().u128(100 * UNIT).hash(&[52; 32]);
    let mut found = Encoder::new();
    found.some().raw(&rule.finish());
    assert_eq!(
        w.view("restrictionOf", fund.to_bytes().to_vec()),
        found.finish()
    );
}

#[test]
fn c06_every_kind_of_asset_is_screened() {
    let mut w = world();
    let (a, b, c) = (w.addr(A), w.addr(B), w.addr(C));
    let (titles, shares) = (w.titles, w.shares);
    w.freeze(A, None);
    // ABS-003: transfers, safe transfers and burns of a frozen owner.
    let r = w.call_at(titles, A, "transferTo", cat(&[&b, &token(1)]));
    w.screened_out(&r, "SenderFrozen");
    let mut safe = Encoder::new();
    safe.address(&b).hash(&token(1)).text("");
    let r = w.call_at(titles, A, "safeTransfer", safe.finish());
    w.screened_out(&r, "SenderFrozen");
    let r = w.call_at(titles, A, "burn", token(1).to_vec());
    w.screened_out(&r, "SenderFrozen");
    assert_eq!(w.title_owner(1), a);
    // ABS-004: single transfers, batches and destruction.
    let r = w.call_at(shares, A, "transferTo", share_send(&b, 1, 10));
    w.screened_out(&r, "SenderFrozen");
    let mut batch = Encoder::new();
    batch
        .address(&b)
        .count(1)
        .hash(&token(1))
        .count(1)
        .u128(10)
        .text("");
    let r = w.call_at(shares, A, "transferBatch", batch.finish());
    w.screened_out(&r, "SenderFrozen");
    let r = w.call_at(
        shares,
        A,
        "destroy",
        cat(&[&token(1), &1u128.to_le_bytes()]),
    );
    w.screened_out(&r, "SenderFrozen");
    assert_eq!(w.shares_of(A, 1), 100);

    // Allow-lists on mints and issuance.
    w.restrict(titles, true, None);
    let r = w.asset_issued(titles, "abs003.mint", "mint", &title_minting(2, &c));
    w.screened_out(&r, "NotEligible");
    w.allow(C, true);
    World::ok(&w.asset_issued(titles, "abs003.mint", "mint", &title_minting(2, &c)));
    w.restrict(shares, false, Some(5));
    World::ok(&w.asset_issued(shares, "abs004.issue", "issue", &share_issuance(1, &c, 50)));
    // Each batch item counts against the limit; a refused item refuses the batch.
    let mut batch = Encoder::new();
    batch
        .address(&b)
        .count(2)
        .hash(&token(1))
        .hash(&token(1))
        .count(2)
        .u128(5)
        .u128(6)
        .text("");
    let r = w.call_at(shares, C, "transferBatch", batch.finish());
    w.screened_out(&r, "TransferLimitExceeded");
    assert_eq!(w.shares_of(C, 1), 50);
    World::ok(&w.call_at(shares, C, "transferTo", share_send(&b, 1, 5)));

    // Only the controller moves tokens and units by recovery.
    let r = w.call_at(
        titles,
        OUTSIDER,
        "recover",
        cat(&[&a, &c, &token(1), &[0; 32]]),
    );
    w.refused_by(&w.titles_package.clone(), titles, &r, "Unauthorized");
    let r = w.call_at(
        shares,
        OUTSIDER,
        "recover",
        cat(&[&a, &c, &token(1), &1u128.to_le_bytes(), &[0; 32]]),
    );
    w.refused_by(&w.shares_package.clone(), shares, &r, "Unauthorized");
}

#[test]
fn c07_a_confirmed_recovery_moves_units_after_its_delay_even_from_a_frozen_account() {
    let mut w = world();
    let (a, c) = (w.addr(A), w.addr(C));
    let fund = w.fund;
    w.freeze(A, None);
    let order = w.fund_order(A, C, 400 * UNIT);
    let (id, ready) = w.schedule(&order);
    assert_eq!(id, w.recovery_id(1));
    assert_eq!(w.recovery_status(&id), SCHEDULED);
    assert_eq!(*w.history_kinds(A).last().unwrap(), KIND_RECOVERY_SCHEDULED);

    // Not before the court confirms, nor before the delay.
    let r = w.call(OUTSIDER, "executeRecovery", id.to_vec());
    w.refused(&r, "OrderNotConfirmed");
    let r = w.call(JUDGE, "confirmRecovery", id.to_vec());
    World::ok(&r);
    let confirmed = event_named(&r, "RecoveryConfirmed")[0];
    assert_eq!(&confirmed[70..102], &w.court);
    let r = w.call(JUDGE, "confirmRecovery", id.to_vec());
    w.refused(&r, "AlreadyExists");
    let r = w.call(OUTSIDER, "executeRecovery", id.to_vec());
    w.refused(&r, "TimelockActive");
    w.wait_until(ready);

    let r = w.call(OUTSIDER, "executeRecovery", id.to_vec());
    World::ok(&r);
    let recovered = event_named(&r, "AssetRecovered")[0];
    assert_eq!(&recovered[10..42], &id);
    assert_eq!(&recovered[70..90], &fund.to_bytes());
    assert_eq!(&recovered[90..110], &a);
    assert_eq!(&recovered[110..130], &c);
    assert_eq!(u128_of(&recovered[162..178]), 400 * UNIT);
    assert_eq!(&recovered[178..210], &[0x77; 32]);
    // The asset records the move as a transfer and a recovery, under the recovery id.
    let moved = event_named(&r, "Transferred")[0];
    assert_eq!(&moved[10..42], &id);
    assert_eq!(event_named(&r, "Recovered").len(), 1);
    assert_eq!(w.fund_balance(A), 600 * UNIT);
    assert_eq!(w.fund_balance(C), 400 * UNIT);
    assert_eq!(
        u128_of(&w.view_at(fund, "totalSupply", Vec::new())),
        1_500 * UNIT,
        "recovery preserves the supply"
    );
    assert_eq!(w.recovery_status(&id), EXECUTED);
    assert_eq!(*w.history_kinds(A).last().unwrap(), KIND_RECOVERED_FROM);
    assert_eq!(w.history_kinds(C), vec![KIND_RECOVERED_TO]);
    let r = w.call(OUTSIDER, "executeRecovery", id.to_vec());
    w.refused(&r, "InvalidState");

    // Only the controller moves units this way; an unregulated asset has no such path.
    let r = w.call_at(
        fund,
        OUTSIDER,
        "recover",
        cat(&[&a, &c, &UNIT.to_le_bytes(), &[0; 32]]),
    );
    w.refused_by(&w.fund_package.clone(), fund, &r, "Unauthorized");
    let args = fund_args(&w.net, None);
    let (plain, plain_package) =
        support::deploy(&mut w.net, &support::source(FUND_SOURCE), args).unwrap();
    let r = w.call_at(
        plain,
        OUTSIDER,
        "recover",
        cat(&[&a, &c, &UNIT.to_le_bytes(), &[0; 32]]),
    );
    w.refused_by(&plain_package, plain, &r, "Unsupported");
    World::ok(&w.call_at(plain, A, "transferTo", fund_send(&c, UNIT)));
}

/// Changes one field of a recovery order.
type OrderEdit = Box<dyn Fn(&mut Order)>;

#[test]
fn c08_recovery_orders_are_checked_confirmed_by_the_authority_and_cancellable() {
    let mut w = world();
    // Validation when scheduling.
    let good = w.fund_order(A, B, UNIT);
    let edits: Vec<(OrderEdit, &str)> = vec![
        (Box::new(|o| o.authority = [0x99; 32]), "AuthorityNotListed"),
        (Box::new(|o| o.token = [1; 32]), "InvalidInput"),
        (Box::new(|o| o.amount = 0), "ZeroAmount"),
        (Box::new(|o| o.recipient = o.from), "InvalidInput"),
        (Box::new(|o| o.recipient = [0; 20]), "ZeroAddress"),
        (Box::new(|o| o.digest = [0; 32]), "InvalidInput"),
    ];
    for (edit, wanted) in edits {
        let mut o = good.clone();
        edit(&mut o);
        let r = w.by_agents(&o.encode());
        w.refused(&r, wanted);
    }
    let titles = w.titles;
    let mut nft = w.fund_order(A, B, 2);
    nft.asset = titles;
    nft.token = token(1);
    let r = w.by_agents(&nft.encode());
    w.refused(&r, "InvalidInput");
    let mut stray = w.fund_order(A, B, 1);
    stray.asset = w.controller;
    let r = w.by_agents(&stray.encode());
    w.refused(&r, "AssetNotRegistered");
    // A listed regulator's order would count, but this regulator is not listed.
    let mut regulator = w.fund_order(A, B, 1);
    regulator.authority = w.regulator;
    let r = w.by_agents(&regulator.encode());
    w.refused(&r, "AuthorityNotListed");
    // Officers cannot schedule recoveries (freeze and recover are separate roles).
    let params = good.encode();
    let tag = w.next_reference();
    let controller = w.controller;
    let action = w.action_at(controller, "abs005.recover", AGENTS, &params, &tag);
    World::ok(&w.call(O1, "approve", action.to_vec()));
    World::ok(&w.call(O2, "approve", action.to_vec()));
    let r = w.call(O3, "scheduleRecovery", cat(&[&params, &tag]));
    w.refused(&r, "Unauthorized");

    // Only the court's representative confirms.
    let (id, _) = w.schedule(&good);
    for who in [OUTSIDER, CLERK, G1, R1] {
        let r = w.call(who, "confirmRecovery", id.to_vec());
        w.refused(&r, "RoleMissing");
    }
    // Any one governor, or the court, cancels; an agent or outsider does not.
    for who in [R1, OUTSIDER] {
        let r = w.call(who, "cancelRecovery", cat(&[&id, &basis(58)]));
        w.refused(&r, "RoleMissing");
    }
    let r = w.call(G2, "cancelRecovery", cat(&[&id, &basis(58)]));
    World::ok(&r);
    assert_eq!(&event_named(&r, "RecoveryCancelled")[0][70..102], &[58; 32]);
    assert_eq!(w.recovery_status(&id), CANCELLED);
    let r = w.call(JUDGE, "confirmRecovery", id.to_vec());
    w.refused(&r, "InvalidState");
    let (id, _) = w.schedule(&good);
    World::ok(&w.call(JUDGE, "cancelRecovery", cat(&[&id, &basis(58)])));
    assert_eq!(*w.history_kinds(A).last().unwrap(), KIND_RECOVERY_CANCELLED);

    // Delisting the court stops its pending orders.
    let (id, ready) = w.schedule(&good);
    World::ok(&w.call(JUDGE, "confirmRecovery", id.to_vec()));
    World::ok(&w.governed(
        "abs005.setAuthorities",
        "setAuthorities",
        &cat(&[&authorities(&[w.regulator]), &basis(59)]),
    ));
    let (id2, _) = {
        let mut o = w.fund_order(A, B, UNIT);
        o.authority = w.regulator;
        w.schedule(&o)
    };
    World::ok(&w.call(CLERK, "confirmRecovery", id2.to_vec()));
    let r = w.call(JUDGE, "cancelRecovery", cat(&[&id, &basis(58)]));
    w.refused(&r, "AuthorityNotListed");
    w.wait_until(ready);
    // Confirmed before delisting, it still runs: confirmation is checked when given.
    World::ok(&w.call(OUTSIDER, "executeRecovery", id.to_vec()));
    assert_eq!(w.fund_balance(B), 501 * UNIT);

    // An order confirmed but never carried out expires.
    let (id, ready) = {
        let mut o = w.fund_order(A, B, UNIT);
        o.authority = w.regulator;
        w.schedule(&o)
    };
    World::ok(&w.call(CLERK, "confirmRecovery", id.to_vec()));
    w.wait_until(ready + VALIDITY_MS);
    let r = w.call(OUTSIDER, "executeRecovery", id.to_vec());
    w.refused(&r, "Expired");
}

#[test]
fn c09_recoveries_reach_tokens_and_classes_and_fail_whole_at_the_asset() {
    let mut w = world();
    let (a, b, c) = (w.addr(A), w.addr(B), w.addr(C));
    let (titles, shares, fund) = (w.titles, w.shares, w.fund);
    let spender = w.addr(SPENDER);
    let mut approve = Encoder::new();
    approve.some().address(&spender).hash(&token(1));
    World::ok(&w.call_at(titles, A, "approveSpender", approve.finish()));
    let orders = [
        Order {
            asset: titles,
            from: a,
            recipient: c,
            token: token(1),
            amount: 1,
            authority: w.court,
            digest: [0x78; 32],
        },
        Order {
            asset: shares,
            from: a,
            recipient: b,
            token: token(1),
            amount: 60,
            authority: w.court,
            digest: [0x79; 32],
        },
        w.fund_order(B, C, 501 * UNIT),
    ];
    let mut ids = Vec::new();
    let mut ready = 0;
    for o in &orders {
        let (id, at) = w.schedule(o);
        World::ok(&w.call(JUDGE, "confirmRecovery", id.to_vec()));
        ids.push(id);
        ready = at;
    }
    w.wait_until(ready);
    let r = w.call(OUTSIDER, "executeRecovery", ids[0].to_vec());
    World::ok(&r);
    assert_eq!(event_named(&r, "NftRecovered").len(), 1);
    assert_eq!(w.title_owner(1), c);
    let mut none = Encoder::new();
    none.nothing();
    assert_eq!(
        w.view_at(titles, "getApproved", token(1).to_vec()),
        none.finish(),
        "the approval is cleared"
    );
    World::ok(&w.call(OUTSIDER, "executeRecovery", ids[1].to_vec()));
    assert_eq!((w.shares_of(A, 1), w.shares_of(B, 1)), (40, 60));
    // B holds 500 units, not 501: the asset refuses, and the recovery stays scheduled.
    let r = w.call(OUTSIDER, "executeRecovery", ids[2].to_vec());
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
    let refusal = aletheia_abs::calls::Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, fund.to_bytes());
    assert_eq!(
        refusal.error(&w.fund_package).unwrap().name,
        "InsufficientBalance"
    );
    assert_eq!(w.recovery_status(&ids[2]), SCHEDULED);
    World::ok(&w.call_at(fund, A, "transferTo", fund_send(&b, UNIT)));
    World::ok(&w.call(OUTSIDER, "executeRecovery", ids[2].to_vec()));
    assert_eq!(w.fund_balance(C), 501 * UNIT);
}

#[test]
fn c10_governors_replace_sets_which_stay_disjoint() {
    let mut w = world();
    let (o1, o2, r1, g1) = (w.addr(O1), w.addr(O2), w.addr(R1), w.addr(G1));
    let a = w.addr(A);
    // A freeze pending under the old officers dies with them.
    let params = freezing(&a, None);
    let tag = w.next_reference();
    let controller = w.controller;
    let action = w.action_at(controller, "abs005.freeze", OFFICERS, &params, &tag);
    World::ok(&w.call(O1, "approve", action.to_vec()));
    World::ok(&w.call(O2, "approve", action.to_vec()));
    let r = w.governed(
        "abs005.replaceSet",
        "replaceSet",
        &set_change(OFFICERS, &[o1, o2], 1),
    );
    World::ok(&r);
    assert_eq!(w.view("setEpochOf", vec![OFFICERS]), 2u64.to_le_bytes());
    let r = w.call(O1, "freeze", cat(&[&params, &tag]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(O3, "setEligibility", eligibility(&a, true));
    w.refused(&r, "Unauthorized");
    for (change, wanted) in [
        (set_change(OFFICERS, &[o1, r1], 1), "InvalidInput"),
        (set_change(AGENTS, &[r1, g1], 1), "InvalidInput"),
        (set_change(GOVERNORS, &[], 0), "InvalidInput"),
        (set_change(GOVERNORS, &[g1, o1], 1), "InvalidInput"),
        (set_change(4, &[w.addr(OUTSIDER)], 1), "InvalidInput"),
        (set_change(AGENTS, &[r1], 2), "InvalidInput"),
    ] {
        let r = w.governed("abs005.replaceSet", "replaceSet", &change);
        w.refused(&r, wanted);
    }
    // Without agents, nothing can be recovered.
    World::ok(&w.governed(
        "abs005.replaceSet",
        "replaceSet",
        &set_change(AGENTS, &[], 0),
    ));
    let order = w.fund_order(A, B, UNIT);
    let params = order.encode();
    let r = w.call(R1, "scheduleRecovery", cat(&[&params, &[9; 32]]));
    w.refused(&r, "Unauthorized");
    // Approvals expire, are revoked, and run once.
    let tag = w.next_reference();
    let action = w.action_at(controller, "abs005.listAsset", GOVERNORS, &[1], &tag);
    World::ok(&w.call(G1, "approve", action.to_vec()));
    let r = w.call(G1, "approve", action.to_vec());
    w.refused(&r, "AlreadyExists");
    World::ok(&w.call(G1, "revokeApproval", action.to_vec()));
    let r = w.call(G1, "revokeApproval", action.to_vec());
    w.refused(&r, "NotFound");
    World::ok(&w.call(G1, "approve", action.to_vec()));
    for _ in 0..WINDOW {
        let r = w.call(OUTSIDER, "executeRecovery", [5; 32].to_vec());
        w.refused(&r, "NotFound");
    }
    let r = w.call(G2, "approve", action.to_vec());
    w.refused(&r, "Expired");
}

#[test]
fn c11_every_action_is_recorded_and_the_history_pages_by_cursor() {
    let mut w = world();
    for n in 0..20 {
        w.allow(C, n % 2 == 0);
    }
    let first = w.history(C, 0);
    assert_eq!(u32::from_le_bytes(first[0..4].try_into().unwrap()), 16);
    let tail = &first[4 + 16 * 81..];
    assert_eq!(tail, &[1, 16, 0, 0, 0, 0, 0, 0, 0]);
    let entry = &first[4..4 + 81];
    assert_eq!(entry[0], KIND_ELIGIBLE);
    assert_eq!(&entry[21..53], &[55; 32], "the basis");
    assert_eq!(&entry[53..73], &w.addr(O1), "the actor");
    let second = w.history(C, 16);
    assert_eq!(u32::from_le_bytes(second[0..4].try_into().unwrap()), 4);
    assert_eq!(&second[4 + 4 * 81..], &[0]);
    let past = w.history(C, 40);
    assert_eq!(past, vec![0, 0, 0, 0, 0]);
    let status = w.view("complianceStatus", w.addr(C).to_vec());
    assert_eq!(&status[status.len() - 8..], &20u64.to_le_bytes());
}

#[test]
fn c12_random_sequences_move_exactly_when_the_controller_allows() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(5_005),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // (operation, account, other, units 1..200)
    let op = (0u8..4, 0usize..3, 0usize..3, 1u128..200);
    runner
        .run(&proptest::collection::vec(op, 6..14), |ops| {
            let mut w = world();
            let fund = w.fund;
            w.restrict(fund, true, Some(150 * UNIT));
            let people = [A, B, C];
            let mut frozen: BTreeSet<usize> = BTreeSet::new();
            let mut eligible: BTreeSet<usize> = BTreeSet::new();
            for (kind, i, j, units) in ops {
                let (who, other) = (people[i], people[j]);
                match kind {
                    0 => {
                        if frozen.contains(&who) {
                            let account = w.addr(who);
                            World::ok(&w.by_officers(
                                "abs005.unfreeze",
                                "unfreeze",
                                &unfreezing(&account),
                            ));
                            frozen.remove(&who);
                        } else {
                            w.freeze(who, None);
                            frozen.insert(who);
                        }
                    }
                    1 => {
                        let on = !eligible.contains(&who);
                        w.allow(who, on);
                        if on {
                            eligible.insert(who);
                        } else {
                            eligible.remove(&who);
                        }
                    }
                    _ => {
                        let amount = units * UNIT;
                        let (from, to) = (w.addr(who), w.addr(other));
                        let reason = w.can_transfer(&from, &to, &fund, amount);
                        let expected = if frozen.contains(&who) {
                            SENDER_FROZEN
                        } else if !eligible.contains(&who) {
                            SENDER_NOT_ELIGIBLE
                        } else if !eligible.contains(&other) {
                            RECIPIENT_NOT_ELIGIBLE
                        } else if amount > 150 * UNIT {
                            ABOVE_LIMIT
                        } else {
                            ALLOWED
                        };
                        prop_assert_eq!(reason, expected);
                        let before = (w.fund_balance(who), w.fund_balance(other));
                        let r = w.call_at(fund, who, "transferTo", fund_send(&to, amount));
                        let moved = r.status == ReceiptStatus::Success;
                        // Allowed transfers fail only for the asset's own reasons.
                        if reason != ALLOWED {
                            prop_assert!(!moved);
                        } else if who != other && amount <= before.0 {
                            prop_assert!(moved);
                        }
                        if !moved {
                            prop_assert_eq!((w.fund_balance(who), w.fund_balance(other)), before);
                        }
                    }
                }
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c13_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let (b, c) = (w.addr(B), w.addr(C));
    let fund = w.fund;
    let r = w.call_at(fund, A, "transferTo", fund_send(&b, UNIT));
    World::ok(&r);
    let open_cost = r.eu_used;
    w.restrict(fund, true, Some(100 * UNIT));
    w.allow(A, true);
    w.allow(B, true);
    let r = w.call_at(fund, A, "transferTo", fund_send(&b, UNIT));
    World::ok(&r);
    let restricted_cost = r.eu_used;
    let r = w.by_officers("abs005.freeze", "freeze", &freezing(&c, Some(u64::MAX)));
    World::ok(&r);
    let freeze_cost = r.eu_used;
    let r = w.call(O1, "setEligibility", eligibility(&c, true));
    World::ok(&r);
    let eligibility_cost = r.eu_used;
    let params = w.fund_order(A, B, UNIT).encode();
    let r = w.by_agents(&params);
    World::ok(&r);
    let schedule_cost = r.eu_used;
    let id = w.recovery_id(1);
    let r = w.call(JUDGE, "confirmRecovery", id.to_vec());
    World::ok(&r);
    let confirm_cost = r.eu_used;
    w.wait_until(support::next_block_ms(&w.net) + RECOVERY_DELAY_MS);
    let r = w.call(OUTSIDER, "executeRecovery", id.to_vec());
    World::ok(&r);
    let execute_cost = r.eu_used;
    for n in 0..16 {
        w.allow(C, n % 2 == 1);
    }
    let r = support::simulate(
        &w.net,
        w.controller,
        "restrictionHistory",
        cat(&[&c, &0u64.to_le_bytes()]),
    );
    World::ok(&r);
    let page_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again =
        aletheia_abs::compile("contract.arno", &support::source(CONTROLLER_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(open_cost <= 73_000, "transferTo, listed: {open_cost}");
    assert!(
        restricted_cost <= 74_000,
        "transferTo, allow-list and limit: {restricted_cost}"
    );
    assert!(freeze_cost <= 75_000, "freeze: {freeze_cost}");
    assert!(
        eligibility_cost <= 52_000,
        "setEligibility: {eligibility_cost}"
    );
    assert!(schedule_cost <= 80_000, "scheduleRecovery: {schedule_cost}");
    assert!(confirm_cost <= 69_000, "confirmRecovery: {confirm_cost}");
    assert!(execute_cost <= 116_000, "executeRecovery: {execute_cost}");
    assert!(
        page_cost <= 54_000,
        "restrictionHistory, 16 entries: {page_cost}"
    );
}
