//! ABS-012 Recurring Payment, end to end: `Abs012Mandates.arno` collecting an ABS-001 asset and
//! an ABS-004 class under payers' mandates, all compiled by the real compiler and driven by
//! signed transactions on a devnet running protocol version 4. Accounts and references are
//! synthetic. Test names map to the conformance requirements in docs/abs/standards/ABS-012.md.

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
use aletheia_core::{Address, ErrorCode};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const PAYER: usize = 1;
const PAYEE: usize = 2;
const KEEPER: usize = 3;
const OUTSIDER: usize = 4;
const G1: usize = 5;
const G2: usize = 6;
const G3: usize = 7;
const I1: usize = 8;
const I2: usize = 9;
const I3: usize = 10;
const ACCOUNTS: usize = 11;

const WINDOW: u64 = 20;
const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;
const ISSUERS: u8 = 2;

const FUNGIBLE: u16 = 0;
const MULTI_CLASS: u16 = 1;

const SKIP: u16 = 0;
const ACCRUE: u16 = 1;

const ACTIVE: u16 = 0;
const PAUSED: u16 = 1;
const REVOKED: u16 = 2;
const COMPLETED: u16 = 3;

const MANDATES_SOURCE: &str = "contracts/standards/abs-012-recurring-payment/Abs012Mandates.arno";
const FUND_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";
const SHARES_SOURCE: &str = "contracts/standards/abs-004-multi-asset/Abs004MultiAsset.arno";

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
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

/// An ABS-001 asset; the payer holds 1,000,000 units.
fn fund_args(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Savings Note").text("ASN").u8(6).nothing();
    e.boolean(true).boolean(false).boolean(true).boolean(true);
    e.nothing();
    e.raw(&asset_roles(net));
    e.count(1).address(&addr(net, PAYER)).u128(1_000_000 * UNIT);
    e.nothing();
    e.finish()
}

fn shares_args(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Cooperative Shares")
        .boolean(true)
        .boolean(true)
        .nothing();
    e.raw(&asset_roles(net));
    e.nothing();
    e.finish()
}

fn class_id(n: u8) -> [u8; 32] {
    [n; 32]
}

fn share_class(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(&class_id(n))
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
    e.hash(&class_id(n)).address(to).u128(amount).text("");
    cite(&mut e, 64);
    e.finish()
}

/// What is collected.
#[derive(Clone, Copy, Debug)]
enum Asset {
    Fund(Address),
    Class(Address, [u8; 32]),
}

impl Asset {
    fn encode(self, e: &mut Encoder) {
        match self {
            Asset::Fund(at) => e.variant(FUNGIBLE).address(&at.to_bytes()).hash(&[0; 32]),
            Asset::Class(at, class) => e.variant(MULTI_CLASS).address(&at.to_bytes()).hash(&class),
        };
    }
}

#[derive(Clone, Debug)]
struct Terms {
    payee: [u8; 20],
    asset: Asset,
    amount: u128,
    max_total: u128,
    period: u64,
    start: u64,
    end: Option<u64>,
    policy: u16,
    accrued: u8,
    reference: [u8; 32],
    memo: Option<[u8; 32]>,
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.payee);
        self.asset.encode(&mut e);
        e.u128(self.amount)
            .u128(self.max_total)
            .u64(self.period)
            .u64(self.start);
        match self.end {
            Some(at) => e.some().u64(at),
            None => e.nothing(),
        };
        e.variant(self.policy)
            .u8(self.accrued)
            .hash(&self.reference);
        match self.memo {
            Some(d) => e
                .some()
                .hash(&d)
                .text("https://subscriptions.example/plan/1")
                .text("abs.memo/v1"),
            None => e.nothing(),
        };
        e.finish()
    }

    /// Periods fallen due by `now` (period k at start + k periods, none at or after the end).
    fn due_by(&self, now: u64) -> u64 {
        if now < self.start {
            return 0;
        }
        let mut due = (now - self.start) / self.period + 1;
        if let Some(end) = self.end {
            due = due.min((end - self.start - 1) / self.period + 1);
        }
        due
    }
}

/// A mandate as `mandateOf` returns it.
#[derive(Debug)]
struct Record {
    payer: [u8; 20],
    payee: [u8; 20],
    kind: u16,
    amount: u128,
    max_total: u128,
    period: u64,
    start: u64,
    end: Option<u64>,
    policy: u16,
    accrued: u8,
    reference: [u8; 32],
    memo: Option<[u8; 32]>,
    next: u64,
    paid_periods: u64,
    dropped: u64,
    total: u128,
    executions: u32,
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
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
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
        self.u8() == 1
    }
}

fn record(bytes: &[u8]) -> Record {
    let mut r = Reader { b: bytes, at: 0 };
    let payer = r.address();
    let payee = r.address();
    let kind = r.u16();
    r.take(20 + 32);
    let amount = r.u128();
    let max_total = r.u128();
    let period = r.u64();
    let start = r.u64();
    let end = if r.optional() { Some(r.u64()) } else { None };
    let policy = r.u16();
    let accrued = r.u8();
    let reference = r.hash();
    let memo = if r.optional() { Some(r.hash()) } else { None };
    let next = r.u64();
    let paid_periods = r.u64();
    let dropped = r.u64();
    let total = r.u128();
    let executions = r.u32();
    let state = r.u16();
    assert_eq!(r.at, bytes.len());
    Record {
        payer,
        payee,
        kind,
        amount,
        max_total,
        period,
        start,
        end,
        policy,
        accrued,
        reference,
        memo,
        next,
        paid_periods,
        dropped,
        total,
        executions,
        state,
    }
}

/// (at, first period, periods, amount, dropped) of an execution.
type Execution = (u64, u64, u8, u128, u64);

fn read_execution(r: &mut Reader) -> Execution {
    (r.u64(), r.u64(), r.u8(), r.u128(), r.u64())
}

fn event_named<'a>(r: &'a Receipt, name: &str) -> Vec<&'a [u8]> {
    let wanted = blake3_text(&format!("arno.{name}"));
    r.events
        .iter()
        .filter(|e| e.event_type.as_bytes() == &wanted)
        .map(|e| e.data.as_slice())
        .collect()
}

/// (n, first period, periods, amount, dropped, total paid) of each MandateExecuted event.
fn executed(r: &Receipt) -> Vec<(u32, u64, u8, u128, u64, u128)> {
    event_named(r, "MandateExecuted")
        .into_iter()
        .map(|d| {
            (
                u32::from_le_bytes(d[70..74].try_into().unwrap()),
                u64::from_le_bytes(d[74..82].try_into().unwrap()),
                d[82],
                u128::from_le_bytes(d[83..99].try_into().unwrap()),
                u64::from_le_bytes(d[99..107].try_into().unwrap()),
                u128::from_le_bytes(d[107..123].try_into().unwrap()),
            )
        })
        .collect()
}

fn completed(r: &Receipt) -> Vec<u128> {
    event_named(r, "MandateCompleted")
        .into_iter()
        .map(|d| u128::from_le_bytes(d[70..86].try_into().unwrap()))
        .collect()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    mandates: Address,
    package: Package,
    fund: Address,
    fund_package: Package,
    shares: Address,
    shares_package: Package,
    reference: u64,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let (mandates, package) =
        support::deploy(&mut net, &support::source(MANDATES_SOURCE), Vec::new()).unwrap();
    let args = fund_args(&net);
    let (fund, fund_package) =
        support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    let args = shares_args(&net);
    let (shares, shares_package) =
        support::deploy(&mut net, &support::source(SHARES_SOURCE), args).unwrap();
    let mut w = World {
        net,
        mandates,
        package,
        fund,
        fund_package,
        shares,
        shares_package,
        reference: 0,
    };
    let payer = w.addr(PAYER);
    World::ok(&w.by(
        shares,
        [I1, I2, I3],
        ISSUERS,
        "abs004.createClass",
        "createClass",
        &share_class(1),
    ));
    World::ok(&w.by(
        shares,
        [I1, I2, I3],
        ISSUERS,
        "abs004.issue",
        "issue",
        &share_issuance(1, &payer, 1_000),
    ));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.mandates;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn call_at(&mut self, at: Address, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.mandates, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.mandates, routine, args);
        support::error_name(&self.package, Some(&self.mandates), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.mandates), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    /// A move the asset refused, surfacing as the execution's failure (ADR-081).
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

    /// The payer pays the payee 10 units a day from the next block, at most 1,000, skipping
    /// uncollected days.
    fn terms(&mut self) -> Terms {
        Terms {
            payee: self.addr(PAYEE),
            asset: Asset::Fund(self.fund),
            amount: 10 * UNIT,
            max_total: 1_000 * UNIT,
            period: DAY_MS,
            start: next_block_ms(&self.net),
            end: None,
            policy: SKIP,
            accrued: 0,
            reference: self.next_reference(),
            memo: None,
        }
    }

    fn id_of(&self, payer: usize, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs012.mandate")
            .u32(CHAIN_ID)
            .address(&self.mandates.to_bytes())
            .address(&self.addr(payer))
            .hash(reference);
        hash_of(&e.finish())
    }

    fn create(&mut self, from: usize, t: &Terms) -> Receipt {
        self.call(from, "createMandate", t.encode())
    }

    fn created(&mut self, t: &Terms) -> [u8; 32] {
        World::ok(&self.create(PAYER, t));
        self.id_of(PAYER, &t.reference)
    }

    fn mandate(&self, id: &[u8; 32]) -> Record {
        record(&self.view("mandateOf", id.to_vec()))
    }

    /// (owed, periods, amount, dropped) that executing now would give.
    fn due(&self, id: &[u8; 32]) -> (u64, u8, u128, u64) {
        let b = self.view("dueOf", id.to_vec());
        let mut r = Reader { b: &b, at: 0 };
        let out = (r.u64(), r.u8(), r.u128(), r.u64());
        assert_eq!(r.at, b.len());
        out
    }

    fn history(&self, id: &[u8; 32], cursor: u32) -> (Vec<Execution>, u32) {
        let b = self.view("history", cat(&[id, &cursor.to_le_bytes()]));
        let mut r = Reader { b: &b, at: 0 };
        let n = r.u32();
        let items = (0..n).map(|_| read_execution(&mut r)).collect();
        let next = r.u32();
        assert_eq!(r.at, b.len());
        (items, next)
    }

    fn execute(&mut self, id: &[u8; 32]) -> Receipt {
        self.call(KEEPER, "executeDue", id.to_vec())
    }

    fn units(&self, who: &[u8; 20]) -> u128 {
        u128::from_le_bytes(
            support::view(&self.net, self.fund, "balanceOf", who.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn shares_of(&self, who: &[u8; 20]) -> u128 {
        u128::from_le_bytes(
            support::view(
                &self.net,
                self.shares,
                "balanceOf",
                cat(&[who, &class_id(1)]),
            )
            .try_into()
            .unwrap(),
        )
    }

    fn allow(&mut self, amount: u128) {
        let current = u128::from_le_bytes(
            support::view(
                &self.net,
                self.fund,
                "allowance",
                cat(&[&self.addr(PAYER), &self.mandates.to_bytes()]),
            )
            .try_into()
            .unwrap(),
        );
        let mut e = Encoder::new();
        e.address(&self.mandates.to_bytes())
            .u128(current)
            .u128(amount);
        let fund = self.fund;
        World::ok(&self.call_at(fund, PAYER, "approveSpender", e.finish()));
    }

    fn operator(&mut self) {
        let mut e = Encoder::new();
        e.address(&self.mandates.to_bytes()).boolean(true);
        let shares = self.shares;
        World::ok(&self.call_at(shares, PAYER, "setOperator", e.finish()));
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    /// Waits until a little into period `k` of `t`.
    fn wait_for_period(&mut self, t: &Terms, k: u64) {
        self.wait_until(t.start + k * t.period + 1);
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

type TermsEdit = Box<dyn Fn(&mut Terms)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 12, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    assert_eq!(w.view("mandateCountOf", Vec::new()), 0u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(12)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 12, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(
        w.view("mandateIdOf", cat(&[&w.addr(PAYER), &[3; 32]])),
        w.id_of(PAYER, &[3; 32]).to_vec()
    );
    assert_eq!(
        w.view("supportsInterface", interface::core_id().to_vec()),
        vec![1]
    );
    assert_eq!(w.view_error("mandateOf", vec![1; 32]), "NotFound");
    assert_eq!(w.view_error("dueOf", vec![1; 32]), "NotFound");
}

#[test]
fn c02_mandates_are_checked_when_created() {
    let mut w = world();
    let good = w.terms();
    let here = w.mandates.to_bytes();
    let asset = w.fund.to_bytes();
    let payer = w.addr(PAYER);
    let now = next_block_ms(&w.net);
    let shares = w.shares;
    let fund = w.fund;
    let cases: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t| t.payee = [0; 20]), "ZeroAddress"),
        (Box::new(move |t| t.payee = payer), "InvalidInput"),
        (Box::new(move |t| t.payee = here), "InvalidInput"),
        (Box::new(move |t| t.payee = asset), "InvalidInput"),
        (
            Box::new(|t| t.asset = Asset::Fund(Address::from_bytes([0; 20]))),
            "ZeroAddress",
        ),
        (
            Box::new(move |t| t.asset = Asset::Fund(Address::from_bytes(here))),
            "InvalidInput",
        ),
        (
            Box::new(move |t| t.asset = Asset::Class(shares, [0; 32])),
            "InvalidInput",
        ),
        (Box::new(|t| t.amount = 0), "ZeroAmount"),
        (Box::new(|t| t.max_total = t.amount - 1), "InvalidInput"),
        (Box::new(|t| t.period = HOUR_MS - 1), "InvalidInput"),
        (Box::new(|t| t.period = 367 * DAY_MS), "InvalidInput"),
        (Box::new(move |t| t.start = now - 1), "InvalidInput"),
        (
            Box::new(move |t| t.start = now + 366 * DAY_MS),
            "InvalidInput",
        ),
        (Box::new(|t| t.end = Some(t.start)), "InvalidInput"),
        (
            Box::new(|t| t.end = Some(t.start + 30 * 366 * DAY_MS)),
            "InvalidInput",
        ),
        (Box::new(|t| t.accrued = 1), "InvalidInput"),
        (Box::new(|t| t.policy = ACCRUE), "InvalidInput"),
        (
            Box::new(|t| {
                t.policy = ACCRUE;
                t.accrued = 13;
            }),
            "InvalidInput",
        ),
        (Box::new(|t| t.reference = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.memo = Some([0; 32])), "InvalidInput"),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.create(PAYER, &t);
        w.refused(&r, wanted);
    }
    // An ABS-001 asset names no class.
    let mut e = Encoder::new();
    e.address(&good.payee)
        .variant(FUNGIBLE)
        .address(&fund.to_bytes())
        .hash(&[1; 32]);
    let args = cat(&[&e.finish(), &good.encode()[74..]]);
    let r = w.call(PAYER, "createMandate", args);
    w.refused(&r, "InvalidInput");
    assert_eq!(w.view("mandateCountOf", Vec::new()), 0u64.to_le_bytes());

    // The refusals above took blocks; start from the next one.
    let mut t = good.clone();
    t.start = next_block_ms(&w.net);
    t.policy = ACCRUE;
    t.accrued = 12;
    t.end = Some(t.start + 90 * DAY_MS);
    t.memo = Some([9; 32]);
    let r = w.create(PAYER, &t);
    World::ok(&r);
    let id = w.id_of(PAYER, &t.reference);
    let created = event_named(&r, "MandateCreated");
    assert_eq!(created.len(), 1);
    let d = created[0];
    assert_eq!(&d[10..42], &id);
    assert_eq!(&d[42..62], &payer);
    assert_eq!(&d[70..90], &w.addr(PAYEE));
    assert_eq!(u16::from_le_bytes(d[90..92].try_into().unwrap()), FUNGIBLE);
    assert_eq!(&d[92..112], &fund.to_bytes());
    assert_eq!(
        u128::from_le_bytes(d[144..160].try_into().unwrap()),
        10 * UNIT
    );
    assert_eq!(
        u128::from_le_bytes(d[160..176].try_into().unwrap()),
        1_000 * UNIT
    );
    assert_eq!(u64::from_le_bytes(d[176..184].try_into().unwrap()), DAY_MS);
    assert_eq!(u64::from_le_bytes(d[184..192].try_into().unwrap()), t.start);
    assert_eq!(u16::from_le_bytes(d[192..194].try_into().unwrap()), ACCRUE);
    assert_eq!(d[194], 12);
    assert_eq!(&d[195..227], &t.reference);
    let m = w.mandate(&id);
    assert_eq!(m.payer, payer);
    assert_eq!(m.payee, w.addr(PAYEE));
    assert_eq!(m.kind, FUNGIBLE);
    assert_eq!((m.amount, m.max_total), (10 * UNIT, 1_000 * UNIT));
    assert_eq!((m.period, m.start, m.end), (DAY_MS, t.start, t.end));
    assert_eq!((m.policy, m.accrued), (ACCRUE, 12));
    assert_eq!(m.reference, t.reference);
    assert_eq!(m.memo, Some([9; 32]));
    assert_eq!((m.next, m.paid_periods, m.dropped, m.total), (0, 0, 0, 0));
    assert_eq!((m.executions, m.state), (0, ACTIVE));
    t.start = next_block_ms(&w.net);
    t.end = Some(t.start + 90 * DAY_MS);
    let r = w.create(PAYER, &t);
    w.refused(&r, "Replay");
    assert_eq!(w.view("mandateCountOf", Vec::new()), 1u64.to_le_bytes());
}

#[test]
fn c03_each_period_is_paid_once_and_skipped_periods_are_dropped() {
    let mut w = world();
    w.allow(u128::MAX - 1);
    let payee = w.addr(PAYEE);
    let mut t = w.terms();
    t.start += DAY_MS;
    let id = w.created(&t);
    // Nothing before the start.
    let r = w.execute(&id);
    w.refused(&r, "NotYetValid");
    assert_eq!(w.due(&id), (0, 0, 0, 0));
    w.wait_for_period(&t, 0);
    assert_eq!(w.due(&id), (1, 1, 10 * UNIT, 0));
    // Anyone may collect.
    let r = w.execute(&id);
    World::ok(&r);
    assert_eq!(executed(&r), vec![(1, 0, 1, 10 * UNIT, 0, 10 * UNIT)]);
    assert_eq!(w.units(&payee), 10 * UNIT);
    // A period is never paid twice.
    let r = w.execute(&id);
    w.refused(&r, "NothingDue");
    assert_eq!(w.due(&id), (0, 0, 0, 0));
    // Periods 1 and 2 go uncollected; under Skip only period 3 is paid.
    w.wait_for_period(&t, 3);
    assert_eq!(w.due(&id), (3, 1, 10 * UNIT, 2));
    let r = w.execute(&id);
    World::ok(&r);
    assert_eq!(executed(&r), vec![(2, 3, 1, 10 * UNIT, 2, 20 * UNIT)]);
    let m = w.mandate(&id);
    assert_eq!((m.next, m.paid_periods, m.dropped), (4, 2, 2));
    assert_eq!((m.total, m.executions), (20 * UNIT, 2));
    assert_eq!(w.units(&payee), 20 * UNIT);
    assert_eq!(w.units(&w.mandates.to_bytes()), 0);
    let (items, next) = w.history(&id, 1);
    assert_eq!(next, 0);
    assert_eq!(items.len(), 2);
    assert_eq!(
        items
            .iter()
            .map(|x| (x.1, x.2, x.3, x.4))
            .collect::<Vec<_>>(),
        vec![(0, 1, 10 * UNIT, 0), (3, 1, 10 * UNIT, 2)]
    );
    assert!(items[0].0 >= t.start && items[1].0 >= t.start + 3 * DAY_MS);
    assert_eq!(
        w.view_error("history", cat(&[&id, &0u32.to_le_bytes()])),
        "InvalidInput"
    );
    assert!(w.history(&id, 3).0.is_empty());
}

#[test]
fn c04_accrued_periods_are_paid_up_to_the_limit_and_the_maximum_total() {
    let mut w = world();
    w.allow(u128::MAX - 1);
    let payee = w.addr(PAYEE);
    let mut t = w.terms();
    t.policy = ACCRUE;
    t.accrued = 3;
    t.max_total = 45 * UNIT;
    let id = w.created(&t);
    World::ok(&w.execute(&id));
    // Five periods owed (1..5); three are paid, the two oldest dropped.
    w.wait_for_period(&t, 5);
    assert_eq!(w.due(&id), (5, 3, 30 * UNIT, 2));
    let r = w.execute(&id);
    World::ok(&r);
    assert_eq!(executed(&r), vec![(2, 3, 3, 30 * UNIT, 2, 40 * UNIT)]);
    // Only 5 units of room are left, less than a period: the mandate completes with it.
    assert_eq!(completed(&r), vec![40 * UNIT]);
    let m = w.mandate(&id);
    assert_eq!((m.total, m.paid_periods, m.dropped), (40 * UNIT, 4, 2));
    assert_eq!(m.state, COMPLETED);
    assert!(m.total <= m.max_total);
    assert_eq!(w.units(&payee), 40 * UNIT);
    w.wait_for_period(&t, 7);
    let r = w.execute(&id);
    w.refused(&r, "InvalidState");
    assert_eq!(w.due(&id), (0, 0, 0, 0));

    // A maximum total that is a whole number of periods completes on the last of them.
    let mut t = w.terms();
    t.policy = ACCRUE;
    t.accrued = 12;
    t.max_total = 30 * UNIT;
    let id = w.created(&t);
    w.wait_for_period(&t, 11);
    assert_eq!(w.due(&id), (12, 3, 30 * UNIT, 9));
    let r = w.execute(&id);
    World::ok(&r);
    assert_eq!(executed(&r)[0].1, 9);
    assert_eq!(completed(&r), vec![30 * UNIT]);
    assert_eq!(w.units(&payee), 70 * UNIT);
}

#[test]
fn c05_nothing_is_paid_for_periods_at_or_after_the_end() {
    let mut w = world();
    w.allow(u128::MAX - 1);
    let payee = w.addr(PAYEE);
    // Periods 0, 1 and 2 fall before the end; 3 would fall on it.
    let mut t = w.terms();
    t.policy = ACCRUE;
    t.accrued = 4;
    t.end = Some(t.start + 3 * DAY_MS);
    let id = w.created(&t);
    World::ok(&w.execute(&id));
    w.wait_until(t.start + 3 * DAY_MS - HOUR_MS);
    assert_eq!(w.due(&id), (2, 2, 20 * UNIT, 0));
    let r = w.execute(&id);
    World::ok(&r);
    assert_eq!(executed(&r), vec![(2, 1, 2, 20 * UNIT, 0, 30 * UNIT)]);
    // That was the last period before the end.
    assert_eq!(completed(&r), vec![30 * UNIT]);
    assert_eq!(w.mandate(&id).state, COMPLETED);

    // Left uncollected until the end, the mandate closes without paying.
    let mut t = w.terms();
    t.end = Some(t.start + 2 * DAY_MS);
    let id = w.created(&t);
    w.wait_until(t.start + 2 * DAY_MS);
    assert_eq!(w.due(&id), (0, 0, 0, 0));
    let before = w.units(&payee);
    let r = w.execute(&id);
    World::ok(&r);
    assert!(executed(&r).is_empty());
    assert_eq!(completed(&r), vec![0]);
    assert_eq!(w.units(&payee), before);
    let m = w.mandate(&id);
    assert_eq!((m.state, m.total, m.executions), (COMPLETED, 0, 0));
}

#[test]
fn c06_the_payer_pauses_resumes_and_revokes() {
    let mut w = world();
    w.allow(u128::MAX - 1);
    let payee = w.addr(PAYEE);
    let mut t = w.terms();
    t.policy = ACCRUE;
    t.accrued = 12;
    let id = w.created(&t);
    World::ok(&w.execute(&id));
    let r = w.call(OUTSIDER, "pause", id.to_vec());
    w.refused(&r, "Unauthorized");
    let r = w.call(PAYEE, "pause", id.to_vec());
    w.refused(&r, "Unauthorized");
    let r = w.call(PAYER, "resume", id.to_vec());
    w.refused(&r, "InvalidState");
    let r = w.call(PAYER, "pause", id.to_vec());
    World::ok(&r);
    assert_eq!(event_named(&r, "MandatePaused").len(), 1);
    assert_eq!(w.mandate(&id).state, PAUSED);
    let r = w.call(PAYER, "pause", id.to_vec());
    w.refused(&r, "InvalidState");
    // Nothing is collected while paused, and what fell due meanwhile is not owed.
    w.wait_for_period(&t, 3);
    let r = w.execute(&id);
    w.refused(&r, "InvalidState");
    assert_eq!(w.due(&id), (0, 0, 0, 0));
    let r = w.call(OUTSIDER, "resume", id.to_vec());
    w.refused(&r, "Unauthorized");
    let r = w.call(PAYER, "resume", id.to_vec());
    World::ok(&r);
    let resumed = event_named(&r, "MandateResumed");
    assert_eq!(
        u64::from_le_bytes(resumed[0][70..78].try_into().unwrap()),
        3
    );
    let m = w.mandate(&id);
    assert_eq!((m.state, m.next, m.dropped), (ACTIVE, 4, 3));
    let r = w.execute(&id);
    w.refused(&r, "NothingDue");
    w.wait_for_period(&t, 4);
    let r = w.execute(&id);
    World::ok(&r);
    assert_eq!(executed(&r)[0].1, 4);
    assert_eq!(w.units(&payee), 20 * UNIT);

    // Revoked by the payer at once; the payee may revoke too.
    let r = w.call(OUTSIDER, "revoke", cat(&[&id, &[2; 32]]));
    w.refused(&r, "Unauthorized");
    let r = w.call(PAYER, "revoke", cat(&[&id, &[2; 32]]));
    World::ok(&r);
    assert_eq!(&event_named(&r, "MandateRevoked")[0][70..102], &[2; 32]);
    assert_eq!(w.mandate(&id).state, REVOKED);
    w.wait_for_period(&t, 5);
    let r = w.execute(&id);
    w.refused(&r, "InvalidState");
    let r = w.call(PAYER, "resume", id.to_vec());
    w.refused(&r, "InvalidState");
    let r = w.call(PAYER, "revoke", cat(&[&id, &[2; 32]]));
    w.refused(&r, "InvalidState");
    let t = w.terms();
    let id = w.created(&t);
    World::ok(&w.call(PAYER, "pause", id.to_vec()));
    World::ok(&w.call(PAYEE, "revoke", cat(&[&id, &[3; 32]])));
    assert_eq!(w.mandate(&id).state, REVOKED);
    assert_eq!(w.units(&payee), 20 * UNIT);
}

#[test]
fn c07_a_collection_the_asset_refuses_changes_nothing() {
    let mut w = world();
    let payer = w.addr(PAYER);
    let payee = w.addr(PAYEE);
    let t = w.terms();
    let id = w.created(&t);
    let r = w.execute(&id);
    let (at, package) = (w.fund, w.fund_package.clone());
    World::refused_by_asset(&r, at, &package, "InsufficientAllowance");
    let m = w.mandate(&id);
    assert_eq!((m.next, m.executions, m.total), (0, 0, 0));
    w.allow(10 * UNIT);
    World::ok(&w.execute(&id));
    // The period stays owed while the payer's allowance is short, and is collected later.
    w.wait_for_period(&t, 1);
    let r = w.execute(&id);
    World::refused_by_asset(&r, at, &package, "InsufficientAllowance");
    w.allow(10 * UNIT);
    World::ok(&w.execute(&id));
    assert_eq!(w.units(&payee), 20 * UNIT);

    // An ABS-004 class, under the payer's operator approval.
    let shares = w.shares;
    let mut t = w.terms();
    t.asset = Asset::Class(shares, class_id(1));
    t.amount = 25;
    t.max_total = 100;
    let id = w.created(&t);
    assert_eq!(w.mandate(&id).kind, MULTI_CLASS);
    let r = w.execute(&id);
    let shares_package = w.shares_package.clone();
    World::refused_by_asset(&r, shares, &shares_package, "Unauthorized");
    w.operator();
    World::ok(&w.execute(&id));
    assert_eq!(w.shares_of(&payer), 975);
    assert_eq!(w.shares_of(&payee), 25);
}

#[test]
fn c08_random_schedules_never_pay_a_period_twice_or_past_the_limits() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(12_012),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Terms: accrual limit (0 is Skip), maximum total in periods, end in periods (0: none);
    // then steps: days to wait, hours into the day, and an action.
    let terms = (0u8..5, 2u128..30, 0u64..15);
    let step = (0u64..4, 0u64..23, 0u8..6);
    runner
        .run(
            &(terms, proptest::collection::vec(step, 4..14)),
            |((accrued, cap, ends), steps)| {
                let mut w = world();
                w.allow(u128::MAX - 1);
                let payee = w.addr(PAYEE);
                let mut t = w.terms();
                if accrued > 0 {
                    t.policy = ACCRUE;
                    t.accrued = accrued;
                }
                t.amount = 7 * UNIT;
                t.max_total = cap * t.amount + 3;
                if ends > 0 {
                    t.end = Some(t.start + ends * DAY_MS);
                }
                let id = w.created(&t);
                // The model.
                let mut next = 0u64;
                let mut paid = 0u64;
                let mut dropped = 0u64;
                let mut total = 0u128;
                let mut state = ACTIVE;
                let mut last_paid: Option<u64> = None;
                let mut day = 0u64;
                for (wait, hour, action) in steps {
                    day += wait;
                    w.wait_until(t.start + day * DAY_MS + hour * HOUR_MS);
                    let now = next_block_ms(&w.net);
                    let r = match action {
                        0 => w.call(PAYER, "pause", id.to_vec()),
                        1 => w.call(PAYER, "resume", id.to_vec()),
                        _ => w.execute(&id),
                    };
                    match action {
                        0 => {
                            if state == ACTIVE {
                                World::ok(&r);
                                state = PAUSED;
                            } else {
                                w.refused(&r, "InvalidState");
                            }
                        }
                        1 => {
                            if state == PAUSED {
                                World::ok(&r);
                                let due = t.due_by(now);
                                if due > next {
                                    dropped += due - next;
                                    next = due;
                                }
                                state = ACTIVE;
                            } else {
                                w.refused(&r, "InvalidState");
                            }
                        }
                        _ => {
                            if state != ACTIVE {
                                w.refused(&r, "InvalidState");
                            } else if t.end.is_some_and(|e| now >= e) {
                                World::ok(&r);
                                prop_assert!(executed(&r).is_empty());
                                state = COMPLETED;
                            } else if t.due_by(now) <= next {
                                w.refused(&r, "NothingDue");
                            } else {
                                World::ok(&r);
                                let owed = t.due_by(now) - next;
                                let mut pay = if accrued == 0 {
                                    1
                                } else {
                                    owed.min(u64::from(accrued))
                                };
                                let fit = (t.max_total - total) / t.amount;
                                pay = pay.min(u64::try_from(fit).unwrap());
                                let first = next + owed - pay;
                                let ex = executed(&r);
                                prop_assert_eq!(ex.len(), 1);
                                prop_assert_eq!(ex[0].1, first);
                                prop_assert_eq!(u64::from(ex[0].2), pay);
                                prop_assert_eq!(ex[0].4, owed - pay);
                                // No period twice: each payment starts after the last paid.
                                if let Some(p) = last_paid {
                                    prop_assert!(first > p);
                                }
                                last_paid = Some(first + pay - 1);
                                next += owed;
                                paid += pay;
                                dropped += owed - pay;
                                total += t.amount * u128::from(pay);
                                let ended =
                                    t.end.is_some_and(|e| next > (e - t.start - 1) / t.period);
                                if t.max_total - total < t.amount || ended {
                                    state = COMPLETED;
                                    prop_assert_eq!(completed(&r), vec![total]);
                                }
                            }
                        }
                    }
                    let m = w.mandate(&id);
                    prop_assert_eq!(m.next, next);
                    prop_assert_eq!(m.paid_periods, paid);
                    prop_assert_eq!(m.dropped, dropped);
                    prop_assert_eq!(m.total, total);
                    prop_assert_eq!(m.state, state);
                    prop_assert!(m.total <= m.max_total);
                    prop_assert!(paid + dropped <= t.due_by(now).max(next));
                    prop_assert_eq!(w.units(&payee), total);
                }
                // The history accounts for every period paid.
                let mut cursor = 1;
                let mut periods = 0u64;
                loop {
                    let (items, more) = w.history(&id, cursor);
                    periods += items.iter().map(|x| u64::from(x.2)).sum::<u64>();
                    if more == 0 {
                        break;
                    }
                    cursor = more;
                }
                prop_assert_eq!(periods, paid);
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    w.allow(u128::MAX - 1);
    let mut t = w.terms();
    t.policy = ACCRUE;
    t.accrued = 12;
    t.end = Some(t.start + 400 * DAY_MS);
    t.memo = Some([4; 32]);
    let r = w.create(PAYER, &t);
    World::ok(&r);
    let create_cost = r.eu_used;
    let id = w.id_of(PAYER, &t.reference);
    // Twelve periods at once, the most an execution pays.
    w.wait_for_period(&t, 20);
    let r = w.execute(&id);
    World::ok(&r);
    assert_eq!(executed(&r)[0].2, 12);
    let execute_cost = r.eu_used;
    let r = w.call(PAYER, "pause", id.to_vec());
    World::ok(&r);
    let pause_cost = r.eu_used;
    w.wait_for_period(&t, 30);
    let r = w.call(PAYER, "resume", id.to_vec());
    World::ok(&r);
    let resume_cost = r.eu_used;
    let r = w.call(PAYER, "revoke", cat(&[&id, &[1; 32]]));
    World::ok(&r);
    let revoke_cost = r.eu_used;
    // An ABS-004 class.
    let shares = w.shares;
    w.operator();
    let mut t = w.terms();
    t.asset = Asset::Class(shares, class_id(1));
    t.amount = 25;
    t.max_total = 100;
    let id = w.created(&t);
    let r = w.execute(&id);
    World::ok(&r);
    let class_cost = r.eu_used;
    // A full page of history.
    let mut t = w.terms();
    t.period = HOUR_MS;
    let id = w.created(&t);
    for k in 0..17 {
        w.wait_for_period(&t, k);
        World::ok(&w.execute(&id));
    }
    let (items, next) = w.history(&id, 1);
    assert_eq!((items.len(), next), (16, 17));
    let page = support::simulate(
        &w.net,
        w.mandates,
        "history",
        cat(&[&id, &1u32.to_le_bytes()]),
    );
    let history_cost = page.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(MANDATES_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(create_cost <= 33_000, "createMandate: {create_cost}");
    assert!(
        execute_cost <= 102_000,
        "executeDue, 12 periods: {execute_cost}"
    );
    assert!(class_cost <= 113_000, "executeDue, ABS-004: {class_cost}");
    assert!(pause_cost <= 24_000, "pause: {pause_cost}");
    assert!(resume_cost <= 26_000, "resume: {resume_cost}");
    assert!(revoke_cost <= 25_000, "revoke: {revoke_cost}");
    assert!(history_cost <= 42_000, "history, 16: {history_cost}");
}
