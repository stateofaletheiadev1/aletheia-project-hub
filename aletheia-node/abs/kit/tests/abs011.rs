//! ABS-011 Refund and Reversal, end to end: `Abs011Refunds.arno` refunding payments made
//! through `Abs006Payments.arno` in AEY, ALnT, an ABS-001 asset and an ABS-004 class, all
//! compiled by the real compiler and driven by signed transactions on a devnet running protocol
//! version 4. Accounts and references are synthetic. Test names map to the conformance
//! requirements in docs/abs/standards/ABS-011.md.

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
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat};

const PAYER: usize = 1;
const MERCHANT: usize = 2;
const RESOLVER: usize = 3;
const OTHER: usize = 4;
const COLLECTOR: usize = 5;
const OUTSIDER: usize = 6;
const G1: usize = 7;
const G2: usize = 8;
const G3: usize = 9;
const I1: usize = 10;
const I2: usize = 11;
const I3: usize = 12;
const ACCOUNTS: usize = 13;

const FEE_BPS: u16 = 50;
const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;
const ISSUERS: u8 = 2;

const AEY: u16 = 0;
const ALNT: u16 = 1;
const FUNGIBLE: u16 = 2;
const MULTI_CLASS: u16 = 3;

const REQUESTED: u16 = 0;
const APPROVED: u16 = 1;
const EXECUTED: u16 = 2;
const REJECTED: u16 = 3;

const CUSTOMER_REQUEST: u16 = 1;
const DISPUTE_RESOLUTION: u16 = 7;

const REFUNDS_SOURCE: &str = "contracts/standards/abs-011-refund/Abs011Refunds.arno";
const PAYMENTS_SOURCE: &str = "contracts/standards/abs-006-universal-payment/Abs006Payments.arno";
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

/// An ABS-001 asset; the payer holds 1,000,000 units, the merchant and the resolver 1,000.
fn fund_args(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Savings Note").text("ASN").u8(6).nothing();
    e.boolean(true).boolean(false).boolean(true).boolean(true);
    e.nothing();
    e.raw(&asset_roles(net));
    e.count(3)
        .address(&addr(net, PAYER))
        .u128(1_000_000 * UNIT)
        .address(&addr(net, MERCHANT))
        .u128(1_000 * UNIT)
        .address(&addr(net, RESOLVER))
        .u128(1_000 * UNIT);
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

fn payment_settings(collector: [u8; 20]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Pay").u16(FEE_BPS).address(&collector);
    e.finish()
}

fn refund_settings(name: &str, sources: &[[u8; 20]], resolvers: &[[u8; 20]]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text(name);
    members(&mut e, sources);
    members(&mut e, resolvers);
    e.finish()
}

/// What was paid.
#[derive(Clone, Copy, Debug)]
enum Asset {
    Aey,
    Alnt,
    Fund(Address),
    Class(Address, [u8; 32]),
}

impl Asset {
    fn encode(self, e: &mut Encoder) {
        match self {
            Asset::Aey => e.variant(AEY).address(&[0; 20]).hash(&[0; 32]),
            Asset::Alnt => e.variant(ALNT).address(&[0; 20]).hash(&[0; 32]),
            Asset::Fund(at) => e.variant(FUNGIBLE).address(&at.to_bytes()).hash(&[0; 32]),
            Asset::Class(at, class) => e.variant(MULTI_CLASS).address(&at.to_bytes()).hash(&class),
        };
    }
}

#[derive(Clone, Debug)]
struct Request {
    source: Address,
    payment: [u8; 32],
    amount: u128,
    reason: u16,
    reference: [u8; 32],
    memo: Option<[u8; 32]>,
    authorisation: [u8; 32],
}

impl Request {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.source.to_bytes())
            .hash(&self.payment)
            .u128(self.amount)
            .u16(self.reason)
            .hash(&self.reference);
        match self.memo {
            Some(d) => e
                .some()
                .hash(&d)
                .text("https://support.example/case/1")
                .text("abs.memo/v1"),
            None => e.nothing(),
        };
        e.hash(&self.authorisation);
        e.finish()
    }
}

/// A refund as `refundOf` returns it.
#[derive(Debug)]
struct Record {
    source: [u8; 20],
    payment: [u8; 32],
    requester: [u8; 20],
    recipient: [u8; 20],
    payee: [u8; 20],
    kind: u16,
    original: u128,
    amount: u128,
    reason: u16,
    reference: [u8; 32],
    memo: Option<[u8; 32]>,
    approver: [u8; 20],
    authorisation: [u8; 32],
    refunder: [u8; 20],
    executed: Option<u64>,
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
    let source = r.address();
    let payment = r.hash();
    let requester = r.address();
    let recipient = r.address();
    let payee = r.address();
    let kind = r.u16();
    r.take(20 + 32);
    let original = r.u128();
    let amount = r.u128();
    let reason = r.u16();
    let reference = r.hash();
    let memo = if r.optional() { Some(r.hash()) } else { None };
    let approver = r.address();
    let authorisation = r.hash();
    let refunder = r.address();
    r.u64();
    let executed = if r.optional() { Some(r.u64()) } else { None };
    let state = r.u16();
    assert_eq!(r.at, bytes.len());
    Record {
        source,
        payment,
        requester,
        recipient,
        payee,
        kind,
        original,
        amount,
        reason,
        reference,
        memo,
        approver,
        authorisation,
        refunder,
        executed,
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

/// (refunder, recipient, amount, refunded total) of each RefundExecuted event.
fn executed(r: &Receipt) -> Vec<([u8; 20], [u8; 20], u128, u128)> {
    event_named(r, "RefundExecuted")
        .into_iter()
        .map(|d| {
            (
                d[42..62].try_into().unwrap(),
                d[70..90].try_into().unwrap(),
                u128::from_le_bytes(d[90..106].try_into().unwrap()),
                u128::from_le_bytes(d[106..122].try_into().unwrap()),
            )
        })
        .collect()
}

/// (approver, by resolver, authorisation) of each RefundApproved event.
fn approvals(r: &Receipt) -> Vec<([u8; 20], bool, [u8; 32])> {
    event_named(r, "RefundApproved")
        .into_iter()
        .map(|d| {
            (
                d[42..62].try_into().unwrap(),
                d[70] == 1,
                d[71..103].try_into().unwrap(),
            )
        })
        .collect()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    refunds: Address,
    package: Package,
    payments: Address,
    fund: Address,
    fund_package: Package,
    shares: Address,
    shares_package: Package,
    reference: u64,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let collector = addr(&net, COLLECTOR);
    let (payments, _) = support::deploy(
        &mut net,
        &support::source(PAYMENTS_SOURCE),
        payment_settings(collector),
    )
    .unwrap();
    let args = refund_settings(
        "Aletheia Refunds",
        &[payments.to_bytes()],
        &[addr(&net, RESOLVER)],
    );
    let (refunds, package) =
        support::deploy(&mut net, &support::source(REFUNDS_SOURCE), args).unwrap();
    let args = fund_args(&net);
    let (fund, fund_package) =
        support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    let args = shares_args(&net);
    let (shares, shares_package) =
        support::deploy(&mut net, &support::source(SHARES_SOURCE), args).unwrap();
    let mut w = World {
        net,
        refunds,
        package,
        payments,
        fund,
        fund_package,
        shares,
        shares_package,
        reference: 0,
    };
    let payer = w.addr(PAYER);
    let merchant = w.addr(MERCHANT);
    World::ok(&w.by(
        shares,
        [I1, I2, I3],
        ISSUERS,
        "abs004.createClass",
        "createClass",
        &share_class(1),
    ));
    for (to, amount) in [(payer, 1_000), (merchant, 100)] {
        World::ok(&w.by(
            shares,
            [I1, I2, I3],
            ISSUERS,
            "abs004.issue",
            "issue",
            &share_issuance(1, &to, amount),
        ));
    }
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.refunds;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn call_at(&mut self, at: Address, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.refunds, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.refunds, routine, args);
        support::error_name(&self.package, Some(&self.refunds), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.refunds), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    /// A move the asset refused, surfacing as the refund call's failure (ADR-081).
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

    fn submit(
        &mut self,
        from: usize,
        at: Address,
        routine: &str,
        args: Vec<u8>,
        attach: Option<Attachment>,
    ) -> Receipt {
        support::submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: at,
                routine: routine.to_owned(),
                args,
                attach,
            })),
        )
    }

    /// The payer pays the merchant through ABS-006 (single step); returns the payment id.
    fn paid_through(&mut self, payments: Address, asset: Asset, amount: u128) -> [u8; 32] {
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.address(&self.addr(MERCHANT));
        asset.encode(&mut e);
        e.u128(amount).hash(&reference).nothing().boolean(false);
        let order = e.finish();
        let r = match asset {
            Asset::Aey => self.submit(
                PAYER,
                payments,
                "payAey",
                order,
                Some(Attachment {
                    asset: AssetId::AEY,
                    amount,
                }),
            ),
            Asset::Alnt => self.submit(
                PAYER,
                payments,
                "payAlnt",
                order,
                Some(Attachment {
                    asset: AssetId::ALNT,
                    amount,
                }),
            ),
            _ => self.call_at(payments, PAYER, "pay", order),
        };
        World::ok(&r);
        self.payment_id(payments, &reference)
    }

    fn paid(&mut self, asset: Asset, amount: u128) -> [u8; 32] {
        let payments = self.payments;
        self.paid_through(payments, asset, amount)
    }

    fn payment_id(&self, payments: Address, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs006.payment")
            .u32(CHAIN_ID)
            .address(&payments.to_bytes())
            .address(&self.addr(PAYER))
            .hash(reference);
        hash_of(&e.finish())
    }

    fn request(&mut self, payment: &[u8; 32], amount: u128) -> Request {
        Request {
            source: self.payments,
            payment: *payment,
            amount,
            reason: CUSTOMER_REQUEST,
            reference: self.next_reference(),
            memo: None,
            authorisation: [0; 32],
        }
    }

    fn id_of(&self, requester: usize, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs011.refund")
            .u32(CHAIN_ID)
            .address(&self.refunds.to_bytes())
            .address(&self.addr(requester))
            .hash(reference);
        hash_of(&e.finish())
    }

    fn ask(&mut self, from: usize, q: &Request) -> Receipt {
        self.call(from, "requestRefund", q.encode())
    }

    /// Requests and returns the id.
    fn asked(&mut self, from: usize, q: &Request) -> [u8; 32] {
        World::ok(&self.ask(from, q));
        self.id_of(from, &q.reference)
    }

    fn refund(&self, id: &[u8; 32]) -> Record {
        record(&self.view("refundOf", id.to_vec()))
    }

    fn refunded(&self, payment: &[u8; 32]) -> u128 {
        u128::from_le_bytes(
            self.view("refundedOf", cat(&[&self.payments.to_bytes(), payment]))
                .try_into()
                .unwrap(),
        )
    }

    fn approve(&mut self, from: usize, id: &[u8; 32], authorisation: [u8; 32]) -> Receipt {
        self.call(from, "approveRefund", cat(&[id, &authorisation]))
    }

    fn reject(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "rejectRefund", cat(&[id, &[6; 32]]))
    }

    fn execute(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "executeRefund", id.to_vec())
    }

    fn execute_native(
        &mut self,
        from: usize,
        asset: AssetId,
        attached: u128,
        id: &[u8; 32],
    ) -> Receipt {
        let routine = if asset == AssetId::ALNT {
            "executeRefundAlnt"
        } else {
            "executeRefundAey"
        };
        let at = self.refunds;
        self.submit(
            from,
            at,
            routine,
            id.to_vec(),
            Some(Attachment {
                asset,
                amount: attached,
            }),
        )
    }

    fn native_of(&self, who: &[u8; 20], asset: AssetId) -> u128 {
        self.net
            .balance(&Address::from_bytes(*who), asset)
            .available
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

    /// `who` lets `spender` move up to `amount` of the ABS-001 asset.
    fn allow(&mut self, who: usize, spender: Address, amount: u128) {
        let current = u128::from_le_bytes(
            support::view(
                &self.net,
                self.fund,
                "allowance",
                cat(&[&self.addr(who), &spender.to_bytes()]),
            )
            .try_into()
            .unwrap(),
        );
        let mut e = Encoder::new();
        e.address(&spender.to_bytes()).u128(current).u128(amount);
        let fund = self.fund;
        World::ok(&self.call_at(fund, who, "approveSpender", e.finish()));
    }

    fn operator(&mut self, who: usize, spender: Address) {
        let mut e = Encoder::new();
        e.address(&spender.to_bytes()).boolean(true);
        let shares = self.shares;
        World::ok(&self.call_at(shares, who, "setOperator", e.finish()));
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

type RequestEdit = Box<dyn Fn(&mut Request)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 11, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    assert_eq!(w.view("refundCountOf", Vec::new()), 0u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(11)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 11, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(
        w.view("serviceSettings", Vec::new()),
        refund_settings(
            "Aletheia Refunds",
            &[w.payments.to_bytes()],
            &[w.addr(RESOLVER)]
        )
    );
    assert_eq!(
        w.view("refundIdOf", cat(&[&w.addr(PAYER), &[3; 32]])),
        w.id_of(PAYER, &[3; 32]).to_vec()
    );
    assert_eq!(
        w.view("supportsInterface", interface::core_id().to_vec()),
        vec![1]
    );
    assert_eq!(w.view_error("refundOf", vec![1; 32]), "NotFound");

    // Deployment settings are checked.
    let source = support::source(REFUNDS_SOURCE);
    let p = w.payments.to_bytes();
    let resolver = w.addr(RESOLVER);
    for (args, wanted) in [
        (refund_settings("", &[p], &[]), "InvalidInput"),
        (refund_settings("R", &[], &[]), "InvalidInput"),
        (refund_settings("R", &[[0; 20]], &[]), "ZeroAddress"),
        (refund_settings("R", &[p, p], &[]), "InvalidInput"),
        (refund_settings("R", &[p], &[[0; 20]]), "ZeroAddress"),
        (
            refund_settings("R", &[p], &[resolver, resolver]),
            "InvalidInput",
        ),
    ] {
        let r = support::deploy(&mut w.net, &source, args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
    support::deploy(&mut w.net, &source, refund_settings("R", &[p], &[])).unwrap();
}

#[test]
fn c02_requests_are_checked_against_the_original_payment() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    let payments = w.payments;
    w.allow(PAYER, payments, u128::MAX - 1);
    let amount = 100 * UNIT;
    let payment = w.paid(fund, amount);
    let good = w.request(&payment, 40 * UNIT);
    let cases: Vec<(RequestEdit, &str)> = vec![
        (Box::new(|q| q.amount = 0), "ZeroAmount"),
        (Box::new(|q| q.reason = 0), "InvalidInput"),
        (Box::new(|q| q.reason = 9), "InvalidInput"),
        (Box::new(|q| q.reference = [0; 32]), "InvalidInput"),
        (Box::new(|q| q.memo = Some([0; 32])), "InvalidInput"),
        (Box::new(|q| q.payment = [4; 32]), "NotFound"),
        (Box::new(|q| q.authorisation = [8; 32]), "InvalidInput"),
        (
            Box::new(move |q| q.amount = amount + 1),
            "RefundExceedsOriginal",
        ),
    ];
    for (edit, wanted) in cases {
        let mut q = good.clone();
        edit(&mut q);
        let r = w.ask(PAYER, &q);
        w.refused(&r, wanted);
    }
    // Only the payer, the payee or a resolver; a resolver acting alone cites its authority.
    let r = w.ask(OTHER, &good);
    w.refused(&r, "Unauthorized");
    let r = w.ask(RESOLVER, &good);
    w.refused(&r, "InvalidInput");
    let mut q = good.clone();
    q.authorisation = [8; 32];
    let r = w.ask(MERCHANT, &q);
    w.refused(&r, "InvalidInput");

    // Payments of a contract not named at deployment are not refunded here.
    let collector = w.addr(COLLECTOR);
    let (elsewhere, _) = support::deploy(
        &mut w.net,
        &support::source(PAYMENTS_SOURCE),
        payment_settings(collector),
    )
    .unwrap();
    w.allow(PAYER, elsewhere, u128::MAX - 1);
    let foreign = w.paid_through(elsewhere, fund, UNIT);
    let mut q = w.request(&foreign, UNIT);
    q.source = elsewhere;
    let r = w.ask(PAYER, &q);
    w.refused(&r, "Unsupported");

    // A pending two-step payment is refunded by ABS-006 itself, not here.
    let mut e = Encoder::new();
    e.boolean(true).u64(2 * DAY_MS);
    World::ok(&w.call_at(payments, MERCHANT, "setPayeeTerms", e.finish()));
    let reference = w.next_reference();
    let mut e = Encoder::new();
    e.address(&w.addr(MERCHANT));
    fund.encode(&mut e);
    e.u128(UNIT).hash(&reference).nothing().boolean(true);
    World::ok(&w.call_at(payments, PAYER, "pay", e.finish()));
    let pending = w.payment_id(payments, &reference);
    let q = w.request(&pending, UNIT);
    let r = w.ask(PAYER, &q);
    w.refused(&r, "OriginalNotSettled");
    assert_eq!(w.view("refundCountOf", Vec::new()), 0u64.to_le_bytes());

    // A good request is recorded as Requested with the original's terms.
    let mut q = good.clone();
    q.memo = Some([9; 32]);
    let r = w.ask(PAYER, &q);
    World::ok(&r);
    let id = w.id_of(PAYER, &q.reference);
    let requested = event_named(&r, "RefundRequested");
    assert_eq!(requested.len(), 1);
    let d = requested[0];
    assert_eq!(&d[10..42], &id);
    assert_eq!(&d[70..90], &payments.to_bytes());
    assert_eq!(&d[90..122], &payment);
    assert_eq!(&d[122..142], &w.addr(PAYER));
    assert_eq!(&d[142..162], &w.addr(MERCHANT));
    assert_eq!(
        u128::from_le_bytes(d[162..178].try_into().unwrap()),
        40 * UNIT
    );
    assert_eq!(
        u16::from_le_bytes(d[178..180].try_into().unwrap()),
        CUSTOMER_REQUEST
    );
    assert_eq!(&d[180..212], &q.reference);
    assert!(approvals(&r).is_empty());
    let f = w.refund(&id);
    assert_eq!(f.source, payments.to_bytes());
    assert_eq!(f.payment, payment);
    assert_eq!(f.requester, w.addr(PAYER));
    assert_eq!(f.recipient, w.addr(PAYER));
    assert_eq!(f.payee, w.addr(MERCHANT));
    assert_eq!(f.kind, FUNGIBLE);
    assert_eq!(f.original, amount);
    assert_eq!(f.amount, 40 * UNIT);
    assert_eq!(f.reason, CUSTOMER_REQUEST);
    assert_eq!(f.reference, q.reference);
    assert_eq!(f.memo, Some([9; 32]));
    assert_eq!(f.approver, [0; 20]);
    assert_eq!(f.refunder, [0; 20]);
    assert_eq!(f.executed, None);
    assert_eq!(f.state, REQUESTED);
    // Each requester uses each reference once.
    let r = w.ask(PAYER, &q);
    w.refused(&r, "Replay");
    assert_eq!(w.view("refundCountOf", Vec::new()), 1u64.to_le_bytes());
}

#[test]
fn c03_the_payee_approves_and_pays_back_never_more_than_the_original() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    let (payments, refunds) = (w.payments, w.refunds);
    w.allow(PAYER, payments, u128::MAX - 1);
    let amount = 100 * UNIT;
    let payment = w.paid(fund, amount);
    let payer = w.addr(PAYER);
    let merchant = w.addr(MERCHANT);
    let q = w.request(&payment, 60 * UNIT);
    let id = w.asked(PAYER, &q);
    // Only the payee (or a resolver) approves; nobody pays before approval.
    let r = w.approve(PAYER, &id, [0; 32]);
    w.refused(&r, "Unauthorized");
    let r = w.approve(MERCHANT, &id, [5; 32]);
    w.refused(&r, "InvalidInput");
    let r = w.execute(MERCHANT, &id);
    w.refused(&r, "InvalidState");
    let r = w.approve(MERCHANT, &id, [0; 32]);
    World::ok(&r);
    assert_eq!(approvals(&r), vec![(merchant, false, [0; 32])]);
    assert_eq!(w.refund(&id).state, APPROVED);
    let r = w.approve(MERCHANT, &id, [0; 32]);
    w.refused(&r, "InvalidState");
    let r = w.reject(MERCHANT, &id);
    w.refused(&r, "InvalidState");
    // Without allowance the asset refuses and nothing changes.
    let r = w.execute(MERCHANT, &id);
    let (at, package) = (w.fund, w.fund_package.clone());
    World::refused_by_asset(&r, at, &package, "InsufficientAllowance");
    assert_eq!(w.refunded(&payment), 0);
    w.allow(MERCHANT, refunds, u128::MAX - 1);
    let r = w.execute(PAYER, &id);
    w.refused(&r, "Unauthorized");
    let payer_before = w.units(&payer);
    let merchant_before = w.units(&merchant);
    let r = w.execute(MERCHANT, &id);
    World::ok(&r);
    assert_eq!(executed(&r), vec![(merchant, payer, 60 * UNIT, 60 * UNIT)]);
    assert_eq!(w.units(&payer), payer_before + 60 * UNIT);
    assert_eq!(w.units(&merchant), merchant_before - 60 * UNIT);
    assert_eq!(w.units(&refunds.to_bytes()), 0);
    let f = w.refund(&id);
    assert_eq!((f.state, f.refunder), (EXECUTED, merchant));
    assert!(f.executed.is_some());
    assert_eq!(w.refunded(&payment), 60 * UNIT);
    let r = w.execute(MERCHANT, &id);
    w.refused(&r, "InvalidState");
    // The original payment itself is untouched.
    let record = support::view(&w.net, payments, "paymentOf", payment.to_vec());
    assert!(!record.is_empty());

    // What is left is 40: a request for more is refused at once; two approved requests that
    // fit separately but not together are caught when the second is paid.
    let q = w.request(&payment, 40 * UNIT + 1);
    let r = w.ask(PAYER, &q);
    w.refused(&r, "RefundExceedsOriginal");
    let first = w.request(&payment, 30 * UNIT);
    let first = w.asked(PAYER, &first);
    let second = w.request(&payment, 20 * UNIT);
    let second = w.asked(PAYER, &second);
    World::ok(&w.approve(MERCHANT, &first, [0; 32]));
    World::ok(&w.approve(MERCHANT, &second, [0; 32]));
    let r = w.execute(MERCHANT, &first);
    World::ok(&r);
    assert_eq!(executed(&r)[0].3, 90 * UNIT);
    let r = w.execute(MERCHANT, &second);
    w.refused(&r, "RefundExceedsOriginal");
    assert_eq!(w.refund(&second).state, APPROVED);
    let last = w.request(&payment, 10 * UNIT);
    let last = w.asked(PAYER, &last);
    World::ok(&w.approve(MERCHANT, &last, [0; 32]));
    World::ok(&w.execute(MERCHANT, &last));
    assert_eq!(w.refunded(&payment), amount);
    let q = w.request(&payment, 1);
    let r = w.ask(PAYER, &q);
    w.refused(&r, "RefundExceedsOriginal");
}

#[test]
fn c04_native_and_class_refunds_pay_back_in_the_original_asset() {
    let mut w = world();
    let refunds = w.refunds;
    let payer = w.addr(PAYER);
    let merchant = w.addr(MERCHANT);
    // The merchant opens a refund itself: it is approved at once.
    let amount = 10 * ONE_AEY;
    let payment = w.paid(Asset::Aey, amount);
    let q = w.request(&payment, 4 * ONE_AEY + 1);
    let r = w.ask(MERCHANT, &q);
    World::ok(&r);
    assert_eq!(event_named(&r, "RefundRequested").len(), 1);
    assert_eq!(approvals(&r), vec![(merchant, false, [0; 32])]);
    let id = w.id_of(MERCHANT, &q.reference);
    let f = w.refund(&id);
    assert_eq!((f.kind, f.state, f.requester), (AEY, APPROVED, merchant));
    assert_eq!(f.recipient, payer);
    let r = w.execute_native(MERCHANT, AssetId::AEY, 4 * ONE_AEY, &id);
    w.refused(&r, "AttachmentNotRefund");
    let r = w.execute_native(MERCHANT, AssetId::ALNT, 1, &id);
    w.refused(&r, "InvalidInput");
    let r = w.execute(MERCHANT, &id);
    w.refused(&r, "InvalidInput");
    let before = w.native_of(&payer, AssetId::AEY);
    let r = w.execute_native(MERCHANT, AssetId::AEY, 4 * ONE_AEY + 1, &id);
    World::ok(&r);
    assert_eq!(w.native_of(&payer, AssetId::AEY), before + 4 * ONE_AEY + 1);
    assert_eq!(w.native_of(&refunds.to_bytes(), AssetId::AEY), 0);
    assert_eq!(w.refunded(&payment), 4 * ONE_AEY + 1);

    // ALnT.
    let payment = w.paid(Asset::Alnt, 20 * ONE_ALNT);
    let q = w.request(&payment, 20 * ONE_ALNT);
    let id = w.asked(MERCHANT, &q);
    let before = w.native_of(&payer, AssetId::ALNT);
    World::ok(&w.execute_native(MERCHANT, AssetId::ALNT, 20 * ONE_ALNT, &id));
    assert_eq!(w.native_of(&payer, AssetId::ALNT), before + 20 * ONE_ALNT);

    // An ABS-004 class, moved under the merchant's operator approval.
    let (payments, shares) = (w.payments, w.shares);
    w.operator(PAYER, payments);
    let payment = w.paid(Asset::Class(shares, class_id(1)), 400);
    assert_eq!(w.shares_of(&payer), 600);
    let q = w.request(&payment, 400);
    let id = w.asked(PAYER, &q);
    World::ok(&w.approve(MERCHANT, &id, [0; 32]));
    let r = w.execute(MERCHANT, &id);
    let shares_package = w.shares_package.clone();
    World::refused_by_asset(&r, shares, &shares_package, "Unauthorized");
    assert_eq!(w.refund(&id).state, APPROVED);
    w.operator(MERCHANT, refunds);
    World::ok(&w.execute(MERCHANT, &id));
    assert_eq!(w.shares_of(&payer), 1_000);
    assert_eq!(w.refund(&id).kind, MULTI_CLASS);
}

#[test]
fn c05_a_resolver_decides_in_the_payees_place_citing_its_authority() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    let (payments, refunds) = (w.payments, w.refunds);
    w.allow(PAYER, payments, u128::MAX - 1);
    w.allow(RESOLVER, refunds, u128::MAX - 1);
    let payment = w.paid(fund, 100 * UNIT);
    let payer = w.addr(PAYER);
    let resolver = w.addr(RESOLVER);
    // The payee rejects; that request is closed for good.
    let q = w.request(&payment, 100 * UNIT);
    let id = w.asked(PAYER, &q);
    let r = w.reject(OUTSIDER, &id);
    w.refused(&r, "Unauthorized");
    let r = w.reject(MERCHANT, &id);
    World::ok(&r);
    let rejected = event_named(&r, "RefundRejected");
    assert_eq!(&rejected[0][70..102], &[6; 32]);
    assert_eq!(w.refund(&id).state, REJECTED);
    let r = w.approve(RESOLVER, &id, [21; 32]);
    w.refused(&r, "InvalidState");
    // The payer asks again; the dispute's resolution authorises the refund.
    let mut q = w.request(&payment, 100 * UNIT);
    q.reason = DISPUTE_RESOLUTION;
    let id = w.asked(PAYER, &q);
    let r = w.approve(RESOLVER, &id, [0; 32]);
    w.refused(&r, "InvalidInput");
    let r = w.approve(OTHER, &id, [21; 32]);
    w.refused(&r, "Unauthorized");
    let r = w.approve(RESOLVER, &id, [21; 32]);
    World::ok(&r);
    assert_eq!(approvals(&r), vec![(resolver, true, [21; 32])]);
    let f = w.refund(&id);
    assert_eq!((f.approver, f.authorisation), (resolver, [21; 32]));
    // The resolver pays from what it holds (an escrow, say).
    let before = w.units(&payer);
    let r = w.execute(RESOLVER, &id);
    World::ok(&r);
    assert_eq!(executed(&r)[0].0, resolver);
    assert_eq!(w.units(&payer), before + 100 * UNIT);
    assert_eq!(w.refund(&id).refunder, resolver);

    // A resolver may open an approved refund itself, citing a recovery.
    w.allow(MERCHANT, refunds, u128::MAX - 1);
    let payment = w.paid(fund, 50 * UNIT);
    let mut q = w.request(&payment, 50 * UNIT);
    q.authorisation = [5; 32];
    let r = w.ask(RESOLVER, &q);
    World::ok(&r);
    assert_eq!(approvals(&r), vec![(resolver, true, [5; 32])]);
    let id = w.id_of(RESOLVER, &q.reference);
    let f = w.refund(&id);
    assert_eq!((f.state, f.recipient), (APPROVED, payer));
    // The payee may pay it too.
    World::ok(&w.execute(MERCHANT, &id));
    assert_eq!(w.refunded(&payment), 50 * UNIT);
}

#[test]
fn c06_random_refunds_never_exceed_the_original() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(11_011),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // The original amount, then refunds: an amount and the order they are executed in.
    let refund = (1u128..400_000, any::<u8>());
    runner
        .run(
            &(1u128..1_000_000, proptest::collection::vec(refund, 3..9)),
            |(original, wanted)| {
                let mut w = world();
                let fund = Asset::Fund(w.fund);
                let (payments, refunds) = (w.payments, w.refunds);
                w.allow(PAYER, payments, u128::MAX - 1);
                w.allow(MERCHANT, refunds, u128::MAX - 1);
                let payment = w.paid(fund, original);
                let payer = w.addr(PAYER);
                let start = w.units(&payer);
                // Requests are checked against what has been refunded so far.
                let mut approved = Vec::new();
                for (amount, order) in &wanted {
                    let q = w.request(&payment, *amount);
                    let r = w.ask(PAYER, &q);
                    if *amount <= original {
                        World::ok(&r);
                        let id = w.id_of(PAYER, &q.reference);
                        World::ok(&w.approve(MERCHANT, &id, [0; 32]));
                        approved.push((*order, id, *amount));
                    } else {
                        w.refused(&r, "RefundExceedsOriginal");
                    }
                }
                approved.sort_by_key(|a| a.0);
                let mut done = 0u128;
                for (_, id, amount) in approved {
                    let r = w.execute(MERCHANT, &id);
                    if done + amount <= original {
                        World::ok(&r);
                        done += amount;
                        prop_assert_eq!(executed(&r)[0].3, done);
                        prop_assert_eq!(w.refund(&id).state, EXECUTED);
                    } else {
                        w.refused(&r, "RefundExceedsOriginal");
                        prop_assert_eq!(w.refund(&id).state, APPROVED);
                    }
                    prop_assert_eq!(w.refunded(&payment), done);
                    prop_assert_eq!(w.units(&payer), start + done);
                    prop_assert!(done <= original);
                }
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn c07_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    let (payments, refunds) = (w.payments, w.refunds);
    w.allow(PAYER, payments, u128::MAX - 1);
    w.allow(MERCHANT, refunds, u128::MAX - 1);
    let payment = w.paid(fund, 100 * UNIT);
    let mut q = w.request(&payment, 10 * UNIT);
    q.memo = Some([4; 32]);
    let r = w.ask(PAYER, &q);
    World::ok(&r);
    let request_cost = r.eu_used;
    let id = w.id_of(PAYER, &q.reference);
    let r = w.approve(MERCHANT, &id, [0; 32]);
    World::ok(&r);
    let approve_cost = r.eu_used;
    let r = w.execute(MERCHANT, &id);
    World::ok(&r);
    let execute_cost = r.eu_used;
    let q = w.request(&payment, 10 * UNIT);
    let r = w.ask(MERCHANT, &q);
    World::ok(&r);
    let open_cost = r.eu_used;
    let q = w.request(&payment, 10 * UNIT);
    let id = w.asked(PAYER, &q);
    let r = w.reject(MERCHANT, &id);
    World::ok(&r);
    let reject_cost = r.eu_used;
    let native = w.paid(Asset::Aey, ONE_AEY);
    let q = w.request(&native, ONE_AEY);
    let id = w.asked(MERCHANT, &q);
    let r = w.execute_native(MERCHANT, AssetId::AEY, ONE_AEY, &id);
    World::ok(&r);
    let native_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(REFUNDS_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(request_cost <= 59_000, "requestRefund: {request_cost}");
    assert!(approve_cost <= 27_000, "approveRefund: {approve_cost}");
    assert!(execute_cost <= 97_000, "executeRefund: {execute_cost}");
    assert!(open_cost <= 65_000, "requestRefund, payee: {open_cost}");
    assert!(reject_cost <= 25_000, "rejectRefund: {reject_cost}");
    assert!(native_cost <= 40_000, "executeRefundAey: {native_cost}");
}
