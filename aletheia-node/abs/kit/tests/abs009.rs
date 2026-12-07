//! ABS-009 Multi-Party Settlement, end to end: `Abs009Settlement.arno` dividing AEY, ALnT and an
//! ABS-001 asset among recipients, with a regulated ABS-001 asset under an ABS-005 controller
//! for payouts the asset refuses, all compiled by the real compiler and driven by signed
//! transactions on a devnet running protocol version 4. Accounts and references are synthetic.
//! Test names map to the conformance requirements in docs/abs/standards/ABS-009.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use aletheia_abs::calls::Refusal;
use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::monetary::{Attachment, ContractCall};
use aletheia_core::{Address, AssetId, ErrorCode, Payload};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const FUNDER: usize = 1;
const HOLDER: usize = 2;
const PREPARER: usize = 3;
const R1: usize = 4;
const R2: usize = 5;
const R3: usize = 6;
const RESIDUAL: usize = 7;
const OUTSIDER: usize = 8;
const G1: usize = 9;
const G2: usize = 10;
const G3: usize = 11;
const I1: usize = 12;
const I2: usize = 13;
const I3: usize = 14;
const O1: usize = 15;
const O2: usize = 16;
const O3: usize = 17;
const ACCOUNTS: usize = 18;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;
const GOVERNORS: u8 = 1;

const AEY: u16 = 0;
const ALNT: u16 = 1;
const FUNGIBLE: u16 = 2;

const FIXED: u16 = 0;
const BPS: u16 = 1;

const PREPARED: u16 = 0;
const EXECUTED: u16 = 1;
const CANCELLED: u16 = 2;

const SETTLEMENT_SOURCE: &str =
    "contracts/standards/abs-009-multi-party-settlement/Abs009Settlement.arno";
const FUND_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";
const CONTROLLER_SOURCE: &str = "contracts/standards/abs-005-regulated-asset/Abs005Compliance.arno";

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

/// A recipient that is not one of the devnet's funded accounts.
fn synthetic(k: u8) -> [u8; 20] {
    [0x80 + k; 20]
}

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

fn asset_roles(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, &[addr(net, G1), addr(net, G2), addr(net, G3)]);
    e.u8(2);
    members(&mut e, &[addr(net, I1), addr(net, I2), addr(net, I3)]);
    e.u8(2).u64(WINDOW).u64(7 * DAY_MS);
    e.finish()
}

/// An ABS-001 asset; the funder holds 1,000,000 units and the holder 500 from deployment.
fn fund_args(net: &Devnet, controller: Option<&Address>) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Savings Note").text("ASN").u8(6).nothing();
    e.boolean(true).boolean(false).boolean(true).boolean(true);
    match controller {
        Some(c) => e.some().address(&c.to_bytes()),
        None => e.nothing(),
    };
    e.raw(&asset_roles(net));
    e.count(2)
        .address(&addr(net, FUNDER))
        .u128(1_000_000 * UNIT)
        .address(&addr(net, HOLDER))
        .u128(500 * UNIT);
    e.nothing();
    e.finish()
}

fn controller_args(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Note Compliance")
        .address(&addr(net, OUTSIDER))
        .u64(2 * DAY_MS);
    members(&mut e, &[addr(net, G1), addr(net, G2), addr(net, G3)]);
    e.u8(2);
    members(&mut e, &[addr(net, O1), addr(net, O2), addr(net, O3)]);
    e.u8(2);
    members(&mut e, &[]);
    e.u8(0).u64(WINDOW).count(0);
    e.finish()
}

/// What is settled.
#[derive(Clone, Copy, Debug)]
enum Asset {
    Aey,
    Alnt,
    Fund(Address),
}

impl Asset {
    fn encode(self, e: &mut Encoder) {
        match self {
            Asset::Aey => e.variant(AEY).address(&[0; 20]),
            Asset::Alnt => e.variant(ALNT).address(&[0; 20]),
            Asset::Fund(at) => e.variant(FUNGIBLE).address(&at.to_bytes()),
        };
    }
}

#[derive(Clone, Copy, Debug)]
struct Share {
    recipient: [u8; 20],
    mode: u16,
    value: u128,
}

fn fixed(recipient: [u8; 20], amount: u128) -> Share {
    Share {
        recipient,
        mode: FIXED,
        value: amount,
    }
}

fn bps(recipient: [u8; 20], points: u128) -> Share {
    Share {
        recipient,
        mode: BPS,
        value: points,
    }
}

#[derive(Clone, Debug)]
struct Terms {
    funder: [u8; 20],
    asset: Asset,
    total: u128,
    shares: Vec<Share>,
    residual: [u8; 20],
    execute_by: u64,
    memo: Option<[u8; 32]>,
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.funder);
        self.asset.encode(&mut e);
        e.u128(self.total).count(self.shares.len());
        for s in &self.shares {
            e.address(&s.recipient).variant(s.mode).u128(s.value);
        }
        e.address(&self.residual).u64(self.execute_by);
        match self.memo {
            Some(d) => e
                .some()
                .hash(&d)
                .text("https://payroll.example/run/1")
                .text("abs.memo/v1"),
            None => e.nothing(),
        };
        e.finish()
    }

    /// The amounts the standard defines: fixed as given, basis points of the remainder
    /// rounded down, the residual what is left.
    fn amounts(&self) -> (Vec<u128>, u128) {
        let fixed: u128 = self
            .shares
            .iter()
            .filter(|s| s.mode == FIXED)
            .map(|s| s.value)
            .sum();
        let remainder = self.total - fixed;
        let amounts: Vec<u128> = self
            .shares
            .iter()
            .map(|s| {
                if s.mode == FIXED {
                    s.value
                } else {
                    remainder * s.value / 10_000
                }
            })
            .collect();
        let residual = self.total - amounts.iter().sum::<u128>();
        (amounts, residual)
    }
}

/// A settlement as `settlementOf` returns it.
#[derive(Debug)]
struct Record {
    preparer: [u8; 20],
    funder: [u8; 20],
    total: u128,
    payouts: Vec<([u8; 20], u128)>,
    residual_recipient: [u8; 20],
    residual: u128,
    memo: Option<[u8; 32]>,
    executed: Option<u64>,
    credited: u128,
    state: u16,
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.b[self.at..self.at + n];
        self.at += n;
        s
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take(2).try_into().unwrap())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    fn u128(&mut self) -> u128 {
        u128::from_le_bytes(self.take(16).try_into().unwrap())
    }
    fn address(&mut self) -> [u8; 20] {
        self.take(20).try_into().unwrap()
    }
    fn hash(&mut self) -> [u8; 32] {
        self.take(32).try_into().unwrap()
    }
    fn optional(&mut self) -> bool {
        self.take(1)[0] == 1
    }
}

fn record(bytes: &[u8]) -> Record {
    let mut r = Reader { b: bytes, at: 0 };
    let preparer = r.address();
    let funder = r.address();
    r.take(2 + 20);
    let total = r.u128();
    let count = r.u32();
    let mut payouts = Vec::new();
    for _ in 0..count {
        let recipient = r.address();
        r.u16();
        r.u128();
        payouts.push((recipient, r.u128()));
    }
    let residual_recipient = r.address();
    let residual = r.u128();
    r.u64();
    let memo = if r.optional() { Some(r.hash()) } else { None };
    let executed = if r.optional() { Some(r.u64()) } else { None };
    let credited = r.u128();
    let state = r.u16();
    assert_eq!(r.at, bytes.len());
    Record {
        preparer,
        funder,
        total,
        payouts,
        residual_recipient,
        residual,
        memo,
        executed,
        credited,
        state,
    }
}

fn event_named<'a>(r: &'a Receipt, name: &str) -> Vec<&'a [u8]> {
    let wanted = blake3_text(&format!("arno.{name}"));
    r.events
        .iter()
        .filter(|e| e.event_type.as_bytes() == &wanted)
        .map(|e| e.data.as_slice())
        .collect()
}

/// (index, recipient, amount) of each PayoutDelivered or PayoutCredited event.
fn payouts(r: &Receipt, name: &str) -> Vec<(u8, [u8; 20], u128)> {
    event_named(r, name)
        .into_iter()
        .map(|d| {
            (
                d[70],
                d[71..91].try_into().unwrap(),
                u128::from_le_bytes(d[91..107].try_into().unwrap()),
            )
        })
        .collect()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    settle: Address,
    package: Package,
    fund: Address,
    fund_package: Package,
    reference: u64,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let (settle, package) =
        support::deploy(&mut net, &support::source(SETTLEMENT_SOURCE), Vec::new()).unwrap();
    let args = fund_args(&net, None);
    let (fund, fund_package) =
        support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    World {
        net,
        settle,
        package,
        fund,
        fund_package,
        reference: 0,
    }
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.settle;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn call_at(&mut self, at: Address, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.settle, routine, args)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.settle), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    /// A call the asset refused, surfacing as the settlement call's failure (ADR-081).
    fn refused_by_asset(r: &Receipt, at: Address, package: &Package, error: &str) {
        assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
        let refusal = Refusal::decode(&r.return_data).unwrap();
        assert_eq!(refusal.contract, at.to_bytes());
        assert_eq!(refusal.error(package).unwrap().name, error);
        assert!(r.events.is_empty());
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x5A; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    fn deadline(&self) -> u64 {
        next_block_ms(&self.net) + 30 * DAY_MS
    }

    /// Terms the funder pays: R1 a fixed 100 units, then R2 and R3 split the rest 60/40.
    fn terms(&self, asset: Asset, total: u128) -> Terms {
        Terms {
            funder: self.addr(FUNDER),
            asset,
            total,
            shares: vec![
                fixed(self.addr(R1), 100 * UNIT),
                bps(self.addr(R2), 6_000),
                bps(self.addr(R3), 4_000),
            ],
            residual: self.addr(RESIDUAL),
            execute_by: self.deadline(),
            memo: None,
        }
    }

    fn id_of(&self, preparer: usize, n: u64) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs009.settlement")
            .u32(CHAIN_ID)
            .address(&self.settle.to_bytes())
            .address(&self.addr(preparer))
            .u64(n);
        hash_of(&e.finish())
    }

    fn count_of(&self, preparer: usize) -> u64 {
        u64::from_le_bytes(
            self.view("settlementCountOf", self.addr(preparer).to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn prepare(&mut self, from: usize, t: &Terms) -> Receipt {
        self.call(from, "prepareSettlement", t.encode())
    }

    /// Prepares and returns the id.
    fn prepared(&mut self, from: usize, t: &Terms) -> [u8; 32] {
        World::ok(&self.prepare(from, t));
        self.id_of(from, self.count_of(from))
    }

    fn settlement(&self, id: &[u8; 32]) -> Record {
        record(&self.view("settlementOf", id.to_vec()))
    }

    fn execute(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "executeSettlement", id.to_vec())
    }

    fn execute_native(
        &mut self,
        from: usize,
        asset: Asset,
        attached: u128,
        id: &[u8; 32],
    ) -> Receipt {
        let (routine, asset) = match asset {
            Asset::Alnt => ("executeSettlementAlnt", AssetId::ALNT),
            _ => ("executeSettlementAey", AssetId::AEY),
        };
        let at = self.settle;
        support::submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: at,
                routine: routine.to_owned(),
                args: id.to_vec(),
                attach: Some(Attachment {
                    asset,
                    amount: attached,
                }),
            })),
        )
    }

    fn native_of(&self, who: &[u8; 20], asset: AssetId) -> u128 {
        self.net
            .balance(&Address::from_bytes(*who), asset)
            .available
    }

    fn units_at(&self, at: Address, who: &[u8; 20]) -> u128 {
        u128::from_le_bytes(
            support::view(&self.net, at, "balanceOf", who.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn units(&self, who: &[u8; 20]) -> u128 {
        self.units_at(self.fund, who)
    }

    fn claimable(&self, who: &[u8; 20], at: Address) -> u128 {
        u128::from_le_bytes(
            self.view("claimableOf", cat(&[who, &at.to_bytes()]))
                .try_into()
                .unwrap(),
        )
    }

    /// `who` lets the settlement contract move up to `amount` of an ABS-001 asset.
    fn allow_at(&mut self, at: Address, who: usize, amount: u128) {
        let current = u128::from_le_bytes(
            support::view(
                &self.net,
                at,
                "allowance",
                cat(&[&self.addr(who), &self.settle.to_bytes()]),
            )
            .try_into()
            .unwrap(),
        );
        let mut e = Encoder::new();
        e.address(&self.settle.to_bytes())
            .u128(current)
            .u128(amount);
        World::ok(&self.call_at(at, who, "approveSpender", e.finish()));
    }

    fn allow(&mut self, amount: u128) {
        let fund = self.fund;
        self.allow_at(fund, FUNDER, amount);
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    fn action_at(
        &self,
        at: Address,
        kind: &str,
        set: u8,
        params: &[u8],
        reference: &[u8; 32],
    ) -> [u8; 32] {
        let epoch = u64::from_le_bytes(
            support::view(&self.net, at, "setEpochOf", vec![set])
                .try_into()
                .unwrap(),
        );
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
}

/// A regulated ABS-001 asset whose controller admits only allow-listed accounts.
struct Regulated {
    controller: Address,
    controller_package: Package,
    note: Address,
}

impl Regulated {
    fn deploy(w: &mut World) -> Regulated {
        let args = controller_args(&w.net);
        let (controller, controller_package) =
            support::deploy(&mut w.net, &support::source(CONTROLLER_SOURCE), args).unwrap();
        let args = fund_args(&w.net, Some(&controller));
        let (note, _) = support::deploy(&mut w.net, &support::source(FUND_SOURCE), args).unwrap();
        let mut listing = Encoder::new();
        listing.address(&note.to_bytes()).boolean(true);
        cite(&mut listing, 51);
        World::ok(&w.by(
            controller,
            [G1, G2, G3],
            GOVERNORS,
            "abs005.listAsset",
            "listAsset",
            &listing.finish(),
        ));
        let mut rule = Encoder::new();
        rule.address(&note.to_bytes()).boolean(true).nothing();
        cite(&mut rule, 52);
        World::ok(&w.by(
            controller,
            [G1, G2, G3],
            GOVERNORS,
            "abs005.setRestriction",
            "setRestriction",
            &rule.finish(),
        ));
        Regulated {
            controller,
            controller_package,
            note,
        }
    }

    fn eligible(&self, w: &mut World, who: [u8; 20], allowed: bool) {
        let mut e = Encoder::new();
        e.address(&who).boolean(allowed);
        cite(&mut e, 55);
        World::ok(&w.call_at(self.controller, O1, "setEligibility", e.finish()));
    }
}

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 9, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    assert_eq!(w.count_of(PREPARER), 0);
    let mut info = Encoder::new();
    info.u16(9)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 9, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(
        w.view(
            "settlementIdOf",
            cat(&[&w.addr(PREPARER), &3u64.to_le_bytes()])
        ),
        w.id_of(PREPARER, 3).to_vec()
    );
    let r = w.view("supportsInterface", interface::core_id().to_vec());
    assert_eq!(r, vec![1]);
}

#[test]
fn c02_allocations_must_reconcile_when_prepared() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    let good = w.terms(fund, 1_000 * UNIT);
    let here = w.settle.to_bytes();
    let r1 = w.addr(R1);
    let asset = w.fund.to_bytes();
    let now = next_block_ms(&w.net);
    type Edit = Box<dyn Fn(&mut Terms)>;
    let cases: Vec<(Edit, &str)> = vec![
        (Box::new(|t: &mut Terms| t.funder = [0; 20]), "ZeroAddress"),
        (
            Box::new(move |t: &mut Terms| t.funder = here),
            "InvalidInput",
        ),
        (
            Box::new(|t: &mut Terms| t.residual = [0; 20]),
            "ZeroAddress",
        ),
        (
            Box::new(move |t: &mut Terms| t.residual = here),
            "InvalidInput",
        ),
        (
            Box::new(|t: &mut Terms| t.asset = Asset::Fund(Address::from_bytes([0; 20]))),
            "ZeroAddress",
        ),
        (
            Box::new(move |t: &mut Terms| t.asset = Asset::Fund(Address::from_bytes(here))),
            "InvalidInput",
        ),
        (Box::new(|t: &mut Terms| t.total = 0), "ZeroAmount"),
        (Box::new(|t: &mut Terms| t.shares.clear()), "InvalidInput"),
        (
            Box::new(move |t: &mut Terms| t.execute_by = now - 1),
            "InvalidInput",
        ),
        (
            Box::new(move |t: &mut Terms| t.execute_by = now + 366 * DAY_MS),
            "InvalidInput",
        ),
        (
            Box::new(|t: &mut Terms| t.memo = Some([0; 32])),
            "InvalidInput",
        ),
        (
            Box::new(|t: &mut Terms| t.shares[1].recipient = [0; 20]),
            "ZeroAddress",
        ),
        (
            Box::new(move |t: &mut Terms| t.shares[1].recipient = here),
            "InvalidInput",
        ),
        (
            Box::new(move |t: &mut Terms| t.shares[1].recipient = asset),
            "InvalidInput",
        ),
        (
            Box::new(move |t: &mut Terms| t.residual = asset),
            "InvalidInput",
        ),
        (
            Box::new(|t: &mut Terms| t.shares[0].value = 0),
            "ZeroAmount",
        ),
        (
            Box::new(|t: &mut Terms| t.shares[2].value = 0),
            "ZeroAmount",
        ),
        (
            Box::new(|t: &mut Terms| t.shares[2].value = 10_001),
            "InvalidInput",
        ),
        (
            Box::new(|t: &mut Terms| t.shares[2].value = 3_999),
            "AllocationsDoNotReconcile",
        ),
        (
            Box::new(|t: &mut Terms| t.shares[2].value = 4_001),
            "AllocationsDoNotReconcile",
        ),
        (
            Box::new(|t: &mut Terms| t.shares[0].value = 1_000 * UNIT + 1),
            "AllocationsDoNotReconcile",
        ),
        (
            Box::new(|t: &mut Terms| t.shares.push(fixed([7; 20], 901 * UNIT))),
            "AllocationsDoNotReconcile",
        ),
        (
            Box::new(move |t: &mut Terms| t.shares[2].recipient = r1),
            "DuplicateRecipient",
        ),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.prepare(PREPARER, &t);
        w.refused(&r, wanted);
    }
    // Native kinds name no asset contract.
    let mut t = w.terms(Asset::Aey, ONE_AEY);
    t.shares[0].value = 1;
    let mut e = Encoder::new();
    e.address(&t.funder)
        .variant(AEY)
        .address(&w.fund.to_bytes());
    let args = cat(&[&e.finish(), &t.encode()[42..]]);
    let r = w.call(PREPARER, "prepareSettlement", args);
    w.refused(&r, "InvalidInput");
    assert_eq!(w.count_of(PREPARER), 0);

    // 1,001 units: 1 fixed, then thirds of 1,000 by basis points, each rounded down.
    let mut t = w.terms(fund, 1_001);
    t.shares = vec![
        fixed(w.addr(R1), 1),
        bps(w.addr(R2), 3_333),
        bps(w.addr(R3), 3_333),
        bps(w.addr(RESIDUAL), 3_334),
    ];
    t.memo = Some([9; 32]);
    let r = w.prepare(PREPARER, &t);
    World::ok(&r);
    let id = w.id_of(PREPARER, 1);
    let prepared = event_named(&r, "SettlementPrepared");
    assert_eq!(prepared.len(), 1);
    assert_eq!(&prepared[0][10..42], &id);
    let s = w.settlement(&id);
    assert_eq!(s.preparer, w.addr(PREPARER));
    assert_eq!(s.funder, w.addr(FUNDER));
    assert_eq!(s.total, 1_001);
    let amounts: Vec<u128> = s.payouts.iter().map(|p| p.1).collect();
    assert_eq!(amounts, vec![1, 333, 333, 333]);
    // The residual recipient may also hold a share.
    assert_eq!(s.residual_recipient, w.addr(RESIDUAL));
    assert_eq!(s.residual, 1);
    assert_eq!(s.memo, Some([9; 32]));
    assert_eq!(s.executed, None);
    assert_eq!(s.state, PREPARED);
    assert_eq!(t.amounts(), (amounts, 1));
    // Fixed amounts alone; what they leave is the residual.
    let mut t = w.terms(fund, 1_000);
    t.shares = vec![fixed(w.addr(R1), 400), fixed(w.addr(R2), 350)];
    let id = w.prepared(PREPARER, &t);
    let s = w.settlement(&id);
    assert_eq!(s.residual, 250);
    // Basis points alone over the whole total.
    let mut t = w.terms(fund, 7);
    t.shares = vec![bps(w.addr(R1), 5_000), bps(w.addr(R2), 5_000)];
    let id = w.prepared(PREPARER, &t);
    let s = w.settlement(&id);
    assert_eq!(
        s.payouts.iter().map(|p| p.1).collect::<Vec<_>>(),
        vec![3, 3]
    );
    assert_eq!(s.residual, 1);
    // Thirty-two recipients is the limit the type sets.
    let mut t = w.terms(fund, 32 * UNIT);
    t.shares = (0..33).map(|k| fixed(synthetic(k), UNIT / 2)).collect();
    let r = w.prepare(PREPARER, &t);
    assert_ne!(r.status, ReceiptStatus::Success);
    t.shares.pop();
    World::ok(&w.prepare(PREPARER, &t));
}

#[test]
fn c03_native_settlements_pay_every_recipient_in_the_call() {
    let mut w = world();
    let total = 40 * ONE_AEY + 7;
    let mut t = w.terms(Asset::Aey, total);
    t.shares[0].value = 5 * ONE_AEY;
    let id = w.prepared(PREPARER, &t);
    let (amounts, residual) = t.amounts();
    let recipients = [w.addr(R1), w.addr(R2), w.addr(R3), w.addr(RESIDUAL)];
    let before: Vec<u128> = recipients
        .iter()
        .map(|a| w.native_of(a, AssetId::AEY))
        .collect();
    let funder_before = w.native_of(&w.addr(FUNDER), AssetId::AEY);
    // Only the funder, and only with exactly the total attached.
    let r = w.execute_native(OUTSIDER, Asset::Aey, total, &id);
    w.refused(&r, "Unauthorized");
    let r = w.execute_native(FUNDER, Asset::Aey, total - 1, &id);
    w.refused(&r, "AttachmentNotTotal");
    let r = w.execute_native(FUNDER, Asset::Alnt, 1, &id);
    w.refused(&r, "InvalidInput");
    let r = w.execute(FUNDER, &id);
    w.refused(&r, "InvalidInput");
    let r = w.execute_native(FUNDER, Asset::Aey, total, &id);
    World::ok(&r);
    let delivered = payouts(&r, "PayoutDelivered");
    assert_eq!(
        delivered,
        vec![
            (1, recipients[0], amounts[0]),
            (2, recipients[1], amounts[1]),
            (3, recipients[2], amounts[2]),
            (0, recipients[3], residual),
        ]
    );
    assert!(payouts(&r, "PayoutCredited").is_empty());
    let executed = event_named(&r, "SettlementExecuted");
    assert_eq!(executed.len(), 1);
    assert_eq!(
        u128::from_le_bytes(executed[0][70..86].try_into().unwrap()),
        total
    );
    assert_eq!(
        u128::from_le_bytes(executed[0][86..102].try_into().unwrap()),
        residual
    );
    assert_eq!(
        u128::from_le_bytes(executed[0][102..118].try_into().unwrap()),
        0
    );
    // Fees are paid in ALnT, so AEY moves exactly.
    assert_eq!(
        w.native_of(&w.addr(FUNDER), AssetId::AEY),
        funder_before - total
    );
    let wanted = [amounts[0], amounts[1], amounts[2], residual];
    for (k, a) in recipients.iter().enumerate() {
        assert_eq!(w.native_of(a, AssetId::AEY) - before[k], wanted[k]);
    }
    assert_eq!(w.native_of(&w.settle.to_bytes(), AssetId::AEY), 0);
    let s = w.settlement(&id);
    assert_eq!(s.state, EXECUTED);
    assert!(s.executed.is_some());
    assert_eq!(s.credited, 0);
    let r = w.execute_native(FUNDER, Asset::Aey, total, &id);
    w.refused(&r, "InvalidState");

    // ALnT: the funder pays the total plus the transaction fee.
    let total = 30 * ONE_ALNT + 1;
    let mut t = w.terms(Asset::Alnt, total);
    t.shares[0].value = ONE_ALNT;
    let id = w.prepared(PREPARER, &t);
    let (amounts, residual) = t.amounts();
    let before: Vec<u128> = recipients
        .iter()
        .map(|a| w.native_of(a, AssetId::ALNT))
        .collect();
    let funder_before = w.native_of(&w.addr(FUNDER), AssetId::ALNT);
    let r = w.execute_native(FUNDER, Asset::Alnt, total, &id);
    World::ok(&r);
    assert_eq!(r.fee_asset, AssetId::ALNT);
    assert_eq!(
        w.native_of(&w.addr(FUNDER), AssetId::ALNT),
        funder_before - total - r.fee_amount
    );
    let wanted = [amounts[0], amounts[1], amounts[2], residual];
    for (k, a) in recipients.iter().enumerate() {
        assert_eq!(w.native_of(a, AssetId::ALNT) - before[k], wanted[k]);
    }
    assert_eq!(w.native_of(&w.settle.to_bytes(), AssetId::ALNT), 0);
}

#[test]
fn c04_token_settlements_move_through_the_funders_allowance() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    let total = 1_000 * UNIT + 3;
    let t = w.terms(fund, total);
    let id = w.prepared(PREPARER, &t);
    let (amounts, residual) = t.amounts();
    // Without enough allowance the asset refuses and nothing moves.
    w.allow(total - 1);
    let r = w.execute(FUNDER, &id);
    let (at, package) = (w.fund, w.fund_package.clone());
    World::refused_by_asset(&r, at, &package, "InsufficientAllowance");
    assert_eq!(w.settlement(&id).state, PREPARED);
    w.allow(total);
    let r = w.execute(OUTSIDER, &id);
    w.refused(&r, "Unauthorized");
    let r = w.execute(FUNDER, &id);
    World::ok(&r);
    assert_eq!(payouts(&r, "PayoutDelivered").len(), 4);
    assert_eq!(w.units(&w.addr(FUNDER)), 1_000_000 * UNIT - total);
    assert_eq!(w.units(&w.addr(R1)), amounts[0]);
    assert_eq!(w.units(&w.addr(R2)), amounts[1]);
    assert_eq!(w.units(&w.addr(R3)), amounts[2]);
    assert_eq!(w.units(&w.addr(RESIDUAL)), residual);
    assert_eq!(w.units(&w.settle.to_bytes()), 0);
    assert_eq!(
        amounts.iter().sum::<u128>() + residual,
        total,
        "to the smallest unit"
    );
    let r = w.execute(FUNDER, &id);
    w.refused(&r, "InvalidState");
}

#[test]
fn c05_a_recipient_the_asset_refuses_is_credited_and_claims_later() {
    let mut w = world();
    let reg = Regulated::deploy(&mut w);
    for who in [
        w.addr(FUNDER),
        w.addr(R1),
        w.addr(R3),
        w.addr(RESIDUAL),
        w.settle.to_bytes(),
    ] {
        reg.eligible(&mut w, who, true);
    }
    let note = reg.note;
    w.allow_at(note, FUNDER, u128::MAX - 1);
    let total = 500 * UNIT + 1;
    let t = w.terms(Asset::Fund(note), total);
    let id = w.prepared(PREPARER, &t);
    let (amounts, residual) = t.amounts();
    let r = w.execute(FUNDER, &id);
    World::ok(&r);
    let r2 = w.addr(R2);
    assert_eq!(payouts(&r, "PayoutCredited"), vec![(2, r2, amounts[1])]);
    assert_eq!(payouts(&r, "PayoutDelivered").len(), 3);
    let executed = event_named(&r, "SettlementExecuted");
    assert_eq!(
        u128::from_le_bytes(executed[0][102..118].try_into().unwrap()),
        amounts[1]
    );
    let s = w.settlement(&id);
    assert_eq!(s.credited, amounts[1]);
    assert_eq!(w.claimable(&r2, note), amounts[1]);
    assert_eq!(w.units_at(note, &w.settle.to_bytes()), amounts[1]);
    assert_eq!(w.units_at(note, &w.addr(R1)), amounts[0]);
    assert_eq!(w.units_at(note, &w.addr(R3)), amounts[2]);
    assert_eq!(w.units_at(note, &w.addr(RESIDUAL)), residual);
    assert_eq!(w.units_at(note, &r2), 0);
    // While R2 is still refused, its claim is refused whole and stays credited.
    let r = w.call(R2, "claim", note.to_bytes().to_vec());
    World::refused_by_asset(&r, reg.controller, &reg.controller_package, "NotEligible");
    assert_eq!(w.claimable(&r2, note), amounts[1]);
    reg.eligible(&mut w, r2, true);
    let r = w.call(R2, "claim", note.to_bytes().to_vec());
    World::ok(&r);
    assert_eq!(event_named(&r, "Claimed").len(), 1);
    assert_eq!(w.units_at(note, &r2), amounts[1]);
    assert_eq!(w.units_at(note, &w.settle.to_bytes()), 0);
    assert_eq!(w.claimable(&r2, note), 0);
    let r = w.call(R2, "claim", note.to_bytes().to_vec());
    w.refused(&r, "NoClaimableBalance");
    // A funder the asset refuses cannot fund: the whole execution is refused.
    let t = w.terms(Asset::Fund(note), 200 * UNIT);
    let id = w.prepared(PREPARER, &t);
    let funder = w.addr(FUNDER);
    reg.eligible(&mut w, funder, false);
    let r = w.execute(FUNDER, &id);
    World::refused_by_asset(&r, reg.controller, &reg.controller_package, "NotEligible");
    assert_eq!(w.settlement(&id).state, PREPARED);
}

#[test]
fn c06_settlements_are_cancelled_or_expire_unexecuted() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    w.allow(u128::MAX - 1);
    let t = w.terms(fund, 300 * UNIT);
    let id = w.prepared(PREPARER, &t);
    let r = w.call(OUTSIDER, "cancelSettlement", cat(&[&id, &[1; 32]]));
    w.refused(&r, "Unauthorized");
    let r = w.call(PREPARER, "cancelSettlement", cat(&[&id, &[1; 32]]));
    World::ok(&r);
    assert_eq!(event_named(&r, "SettlementCancelled").len(), 1);
    assert_eq!(w.settlement(&id).state, CANCELLED);
    let r = w.execute(FUNDER, &id);
    w.refused(&r, "InvalidState");
    let r = w.call(FUNDER, "cancelSettlement", cat(&[&id, &[1; 32]]));
    w.refused(&r, "InvalidState");
    // The funder may cancel too; an executed settlement cannot be.
    let id = w.prepared(PREPARER, &t);
    World::ok(&w.call(FUNDER, "cancelSettlement", cat(&[&id, &[2; 32]])));
    let id = w.prepared(PREPARER, &t);
    World::ok(&w.execute(FUNDER, &id));
    let r = w.call(PREPARER, "cancelSettlement", cat(&[&id, &[3; 32]]));
    w.refused(&r, "InvalidState");
    // Past its deadline a settlement can no longer be executed.
    let id = w.prepared(PREPARER, &t);
    w.wait_until(t.execute_by);
    let r = w.execute(FUNDER, &id);
    w.refused(&r, "Expired");
    let r = w.call(FUNDER, "claim", w.fund.to_bytes().to_vec());
    w.refused(&r, "NoClaimableBalance");
}

#[test]
fn c07_zero_shares_and_residuals_pay_nothing() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    w.allow(u128::MAX - 1);
    // Fixed amounts that are the whole total leave no residual; a share that rounds to zero
    // is recorded and skipped.
    let mut t = w.terms(fund, 1_000);
    t.shares = vec![
        fixed(w.addr(R1), 999),
        bps(w.addr(R2), 9_999),
        bps(w.addr(R3), 1),
    ];
    let id = w.prepared(PREPARER, &t);
    let s = w.settlement(&id);
    assert_eq!(
        s.payouts.iter().map(|p| p.1).collect::<Vec<_>>(),
        vec![999, 0, 0]
    );
    assert_eq!(s.residual, 1);
    let r = w.execute(FUNDER, &id);
    World::ok(&r);
    assert_eq!(
        payouts(&r, "PayoutDelivered"),
        vec![(1, w.addr(R1), 999), (0, w.addr(RESIDUAL), 1)]
    );
    let mut t = w.terms(fund, 1_000);
    t.shares = vec![fixed(w.addr(R1), 600), fixed(w.addr(R2), 400)];
    let id = w.prepared(PREPARER, &t);
    assert_eq!(w.settlement(&id).residual, 0);
    let r = w.execute(FUNDER, &id);
    World::ok(&r);
    assert_eq!(
        payouts(&r, "PayoutDelivered"),
        vec![(1, w.addr(R1), 600), (2, w.addr(R2), 400)]
    );
    assert_eq!(w.units(&w.settle.to_bytes()), 0);
}

#[test]
fn c08_random_settlements_distribute_exactly_the_total() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(9_009),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Per settlement: total, fixed amounts, basis-point weights, whether to spoil the points.
    let one = (
        1u128..5_000_000,
        proptest::collection::vec(1u128..400_000, 0..4),
        proptest::collection::vec(1u128..100, 0..5),
        0u8..6,
    );
    runner
        .run(&proptest::collection::vec(one, 2..5), |batch| {
            let mut w = world();
            let fund = Asset::Fund(w.fund);
            w.allow(u128::MAX - 1);
            let mut paid_out = 0u128;
            let mut next = 0u8;
            for (total, fixed_amounts, weights, spoil) in batch {
                let mut shares = Vec::new();
                for f in &fixed_amounts {
                    shares.push(fixed(synthetic(next), *f));
                    next += 1;
                }
                if !weights.is_empty() {
                    let sum: u128 = weights.iter().sum();
                    let mut points: Vec<u128> = weights.iter().map(|x| x * 10_000 / sum).collect();
                    let short = 10_000 - points.iter().sum::<u128>();
                    points[0] += short;
                    if spoil == 0 && points[0] > 1 {
                        points[0] -= 1;
                    }
                    for p in points.into_iter().filter(|p| *p > 0) {
                        shares.push(bps(synthetic(next), p));
                        next += 1;
                    }
                }
                if shares.is_empty() {
                    shares.push(fixed(synthetic(next), 1));
                    next += 1;
                }
                let t = Terms {
                    shares,
                    total,
                    ..w.terms(fund, total)
                };
                let fixed_sum: u128 = t
                    .shares
                    .iter()
                    .filter(|s| s.mode == FIXED)
                    .map(|s| s.value)
                    .sum();
                let points: u128 = t
                    .shares
                    .iter()
                    .filter(|s| s.mode == BPS)
                    .map(|s| s.value)
                    .sum();
                let valid = fixed_sum <= total && (points == 0 || points == 10_000);
                let r = w.prepare(PREPARER, &t);
                prop_assert_eq!(r.status == ReceiptStatus::Success, valid);
                if !valid {
                    w.refused(&r, "AllocationsDoNotReconcile");
                    continue;
                }
                let id = w.id_of(PREPARER, w.count_of(PREPARER));
                let (amounts, residual) = t.amounts();
                let s = w.settlement(&id);
                prop_assert_eq!(
                    s.payouts.iter().map(|p| p.1).collect::<Vec<_>>(),
                    amounts.clone()
                );
                prop_assert_eq!(s.residual, residual);
                let before: Vec<u128> = t.shares.iter().map(|s| w.units(&s.recipient)).collect();
                let residual_before = w.units(&w.addr(RESIDUAL));
                World::ok(&w.execute(FUNDER, &id));
                let mut received = 0;
                for (k, share) in t.shares.iter().enumerate() {
                    let got = w.units(&share.recipient) - before[k];
                    prop_assert_eq!(got, amounts[k]);
                    received += got;
                }
                let rest = w.units(&w.addr(RESIDUAL)) - residual_before;
                prop_assert_eq!(rest, residual);
                prop_assert_eq!(received + rest, total);
                paid_out += total;
                prop_assert_eq!(w.units(&w.settle.to_bytes()), 0);
                prop_assert_eq!(w.units(&w.addr(FUNDER)), 1_000_000 * UNIT - paid_out);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    w.allow(u128::MAX - 1);
    // Thirty-two recipients, half fixed and half by basis points, and a residual.
    let mut t = w.terms(fund, 10_000 * UNIT + 31);
    t.shares = (0..32)
        .map(|k| {
            if k < 16 {
                fixed(synthetic(k), UNIT + u128::from(k))
            } else {
                bps(synthetic(k), 625)
            }
        })
        .collect();
    t.memo = Some([4; 32]);
    let r = w.prepare(PREPARER, &t);
    World::ok(&r);
    let prepare_cost = r.eu_used;
    let id = w.id_of(PREPARER, 1);
    assert!(w.settlement(&id).residual > 0);
    let r = w.execute(FUNDER, &id);
    World::ok(&r);
    assert_eq!(payouts(&r, "PayoutDelivered").len(), 33);
    let token_cost = r.eu_used;
    let mut native = t.clone();
    native.asset = Asset::Aey;
    native.total = 50 * ONE_AEY + 31;
    let id = w.prepared(PREPARER, &native);
    let r = w.execute_native(FUNDER, Asset::Aey, native.total, &id);
    World::ok(&r);
    let native_cost = r.eu_used;
    // Every payout refused and credited.
    let reg = Regulated::deploy(&mut w);
    for who in [w.addr(FUNDER), w.settle.to_bytes()] {
        reg.eligible(&mut w, who, true);
    }
    let note = reg.note;
    w.allow_at(note, FUNDER, u128::MAX - 1);
    let mut refused = t.clone();
    refused.asset = Asset::Fund(note);
    refused.total = 1_000 * UNIT + 31;
    refused.shares[0] = fixed(w.addr(R1), UNIT);
    let id = w.prepared(PREPARER, &refused);
    let r = w.execute(FUNDER, &id);
    World::ok(&r);
    assert_eq!(payouts(&r, "PayoutCredited").len(), 33);
    let credit_cost = r.eu_used;
    let r1 = w.addr(R1);
    reg.eligible(&mut w, r1, true);
    let r = w.call(R1, "claim", note.to_bytes().to_vec());
    World::ok(&r);
    let claim_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again =
        aletheia_abs::compile("contract.arno", &support::source(SETTLEMENT_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(
        prepare_cost <= 130_000,
        "prepareSettlement, 32: {prepare_cost}"
    );
    assert!(
        token_cost <= 2_407_000,
        "executeSettlement, 32: {token_cost}"
    );
    assert!(
        native_cost <= 437_000,
        "executeSettlementAey, 32: {native_cost}"
    );
    assert!(
        credit_cost <= 2_852_000,
        "executeSettlement, 32 credited: {credit_cost}"
    );
    assert!(claim_cost <= 114_000, "claim: {claim_cost}");
}
