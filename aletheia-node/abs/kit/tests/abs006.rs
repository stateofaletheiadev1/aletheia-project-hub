//! ABS-006 Universal Payment, end to end: `Abs006Payments.arno` paying AEY, ALnT, an ABS-001
//! asset and an ABS-004 class, with a regulated ABS-001 asset under an ABS-005 controller for
//! deliveries the asset refuses, all compiled by the real compiler and driven by signed
//! transactions on a devnet running protocol version 4. Accounts, keys and references are
//! synthetic. Test names map to the conformance requirements in docs/abs/standards/ABS-006.md.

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
use aletheia_core::monetary::{Attachment, ContractCall};
use aletheia_core::{Address, AssetId, ErrorCode, Hash32, Payload};
use aletheia_crypto::{Ed25519SigningKey, Secret};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const A: usize = 1;
const B: usize = 2;
const C: usize = 3;
const MERCHANT: usize = 4;
const COLLECTOR: usize = 5;
const RELAYER: usize = 6;
const OUTSIDER: usize = 7;
const G1: usize = 8;
const G2: usize = 9;
const G3: usize = 10;
const I1: usize = 11;
const I2: usize = 12;
const I3: usize = 13;
const O1: usize = 14;
const O2: usize = 15;
const O3: usize = 16;
const ACCOUNTS: usize = 17;

const FEE_BPS: u16 = 50;
const WINDOW: u64 = 20;
const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 86_400_000;
const HOLD_MS: u64 = 2 * DAY_MS;
const UNIT: u128 = 1_000_000;
const ISSUERS: u8 = 2;
const GOVERNORS: u8 = 1;

const PENDING: u16 = 0;
const SETTLED: u16 = 1;
const FAILED: u16 = 2;
const CANCELLED: u16 = 3;

const PAYMENTS_SOURCE: &str = "contracts/standards/abs-006-universal-payment/Abs006Payments.arno";
const FUND_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";
const SHARES_SOURCE: &str = "contracts/standards/abs-004-multi-asset/Abs004MultiAsset.arno";
const CONTROLLER_SOURCE: &str = "contracts/standards/abs-005-regulated-asset/Abs005Compliance.arno";

fn key(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x60 + n; 32]))
}

fn public(n: u8) -> [u8; 32] {
    key(n).public_key().to_bytes()
}

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

// ---------------------------------------------------------------- encodings

fn settings(name: &str, fee_bps: u16, collector: [u8; 20]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text(name).u16(fee_bps).address(&collector);
    e.finish()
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

fn asset_roles(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, &[addr(net, G1), addr(net, G2), addr(net, G3)]);
    e.u8(2);
    members(&mut e, &[addr(net, I1), addr(net, I2), addr(net, I3)]);
    e.u8(2).u64(WINDOW).u64(7 * DAY_MS);
    e.finish()
}

/// An ABS-001 asset; A holds 1,000 units and B 500 from deployment.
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
        .address(&addr(net, A))
        .u128(1_000 * UNIT)
        .address(&addr(net, B))
        .u128(500 * UNIT);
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

/// What is paid.
#[derive(Clone, Copy)]
enum Pay {
    Aey,
    Alnt,
    Fund(Address),
    Class(Address, [u8; 32]),
}

impl Pay {
    fn encode(self, e: &mut Encoder) {
        match self {
            Pay::Aey => e.variant(0).address(&[0; 20]).hash(&[0; 32]),
            Pay::Alnt => e.variant(1).address(&[0; 20]).hash(&[0; 32]),
            Pay::Fund(at) => e.variant(2).address(&at.to_bytes()).hash(&[0; 32]),
            Pay::Class(at, class) => e.variant(3).address(&at.to_bytes()).hash(&class),
        };
    }
}

#[derive(Clone)]
struct Order {
    payee: [u8; 20],
    asset: Pay,
    amount: u128,
    reference: [u8; 32],
    memo: Option<[u8; 32]>,
    two_step: bool,
}

impl Order {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.payee);
        self.asset.encode(&mut e);
        e.u128(self.amount).hash(&self.reference);
        match self.memo {
            Some(d) => e
                .some()
                .hash(&d)
                .text("https://invoices.example/1")
                .text("abs.memo/v1"),
            None => e.nothing(),
        };
        e.boolean(self.two_step);
        e.finish()
    }
}

/// A payment record as `paymentOf` returns it.
#[derive(Debug)]
struct Record {
    payer: [u8; 20],
    payee: [u8; 20],
    amount: u128,
    fee: u128,
    memo: Option<[u8; 32]>,
    status: u16,
    settled: Option<u64>,
    expires: Option<u64>,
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
    let payer = r.address();
    let payee = r.address();
    r.take(2 + 20 + 32);
    let amount = r.u128();
    let fee = r.u128();
    r.hash();
    let memo = if r.optional() { Some(r.hash()) } else { None };
    let status = r.u16();
    r.u64();
    let settled = if r.optional() { Some(r.u64()) } else { None };
    let expires = if r.optional() { Some(r.u64()) } else { None };
    assert_eq!(r.at, bytes.len());
    Record {
        payer,
        payee,
        amount,
        fee,
        memo,
        status,
        settled,
        expires,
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

fn fee_of(amount: u128) -> u128 {
    amount * u128::from(FEE_BPS) / 10_000
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    payments: Address,
    package: Package,
    fund: Address,
    fund_package: Package,
    shares: Address,
    shares_package: Package,
    reference: u64,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let collector = addr(&net, COLLECTOR);
    let (payments, package) = support::deploy(
        &mut net,
        &support::source(PAYMENTS_SOURCE),
        settings("Aletheia Pay", FEE_BPS, collector),
    )
    .unwrap();
    let args = fund_args(&net, None);
    let (fund, fund_package) =
        support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    let args = shares_args(&net);
    let (shares, shares_package) =
        support::deploy(&mut net, &support::source(SHARES_SOURCE), args).unwrap();
    let mut w = World {
        net,
        payments,
        package,
        fund,
        fund_package,
        shares,
        shares_package,
        reference: 0,
    };
    let a = w.addr(A);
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
        &share_issuance(1, &a, 1_000),
    ));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.payments;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn call_at(&mut self, at: Address, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.payments, routine, args)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.payments), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    /// A payment the asset refused, surfacing as the payment call's failure (ADR-081).
    fn refused_by_asset(&self, r: &Receipt, at: Address, package: &Package, error: &str) {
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

    fn order(&mut self, payee: usize, asset: Pay, amount: u128) -> Order {
        Order {
            payee: self.addr(payee),
            asset,
            amount,
            reference: self.next_reference(),
            memo: None,
            two_step: false,
        }
    }

    fn pay(&mut self, from: usize, o: &Order) -> Receipt {
        self.call(from, "pay", o.encode())
    }

    fn pay_native(&mut self, from: usize, attached: u128, o: &Order) -> Receipt {
        let (routine, asset) = match o.asset {
            Pay::Alnt => ("payAlnt", AssetId::ALNT),
            _ => ("payAey", AssetId::AEY),
        };
        let at = self.payments;
        support::submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: at,
                routine: routine.to_owned(),
                args: o.encode(),
                attach: Some(Attachment {
                    asset,
                    amount: attached,
                }),
            })),
        )
    }

    fn id_of(&self, payer: usize, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs006.payment")
            .u32(CHAIN_ID)
            .address(&self.payments.to_bytes())
            .address(&self.addr(payer))
            .hash(reference);
        hash_of(&e.finish())
    }

    fn payment(&self, payer: usize, reference: &[u8; 32]) -> Record {
        record(&self.view("paymentOf", self.id_of(payer, reference).to_vec()))
    }

    fn native(&self, i: usize, asset: AssetId) -> u128 {
        self.net.balance(&self.net.address(i), asset).available
    }

    fn native_at(&self, at: Address, asset: AssetId) -> u128 {
        self.net.balance(&at, asset).available
    }

    fn fund_of_addr(&self, who: &[u8; 20]) -> u128 {
        u128::from_le_bytes(
            support::view(&self.net, self.fund, "balanceOf", who.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn fund_of(&self, i: usize) -> u128 {
        self.fund_of_addr(&self.addr(i))
    }

    fn shares_of(&self, i: usize) -> u128 {
        u128::from_le_bytes(
            support::view(
                &self.net,
                self.shares,
                "balanceOf",
                cat(&[&self.addr(i), &class_id(1)]),
            )
            .try_into()
            .unwrap(),
        )
    }

    /// `who` lets the payment contract move up to `amount` of an ABS-001 asset.
    fn allow_at(&mut self, at: Address, who: usize, amount: u128) {
        let current = u128::from_le_bytes(
            support::view(
                &self.net,
                at,
                "allowance",
                cat(&[&self.addr(who), &self.payments.to_bytes()]),
            )
            .try_into()
            .unwrap(),
        );
        let mut e = Encoder::new();
        e.address(&self.payments.to_bytes())
            .u128(current)
            .u128(amount);
        World::ok(&self.call_at(at, who, "approveSpender", e.finish()));
    }

    fn allow(&mut self, who: usize, amount: u128) {
        let fund = self.fund;
        self.allow_at(fund, who, amount);
    }

    fn operator(&mut self, who: usize, approved: bool) {
        let mut e = Encoder::new();
        e.address(&self.payments.to_bytes()).boolean(approved);
        let shares = self.shares;
        World::ok(&self.call_at(shares, who, "setOperator", e.finish()));
    }

    fn terms(&mut self, who: usize, required: bool, hold: u64) -> Receipt {
        let mut e = Encoder::new();
        e.boolean(required).u64(hold);
        self.call(who, "setPayeeTerms", e.finish())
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

    /// The digest a payer's intent key signs, computed off chain.
    fn intent_digest(&self, payer: usize, o: &Order, expires: u64) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs006.payWithAuthorisation")
            .u32(CHAIN_ID)
            .address(&self.payments.to_bytes())
            .address(&self.addr(payer))
            .hash(&o.reference)
            .u64(expires)
            .hash(&hash_of(&o.encode()));
        hash_of(&e.finish())
    }

    fn intent(&self, payer: usize, o: &Order, expires: u64, signer: u8) -> Vec<u8> {
        let digest = self.intent_digest(payer, o, expires);
        let signature = key(signer).sign(&Hash32::from_bytes(digest)).to_bytes();
        let mut e = Encoder::new();
        e.address(&self.addr(payer))
            .raw(&o.encode())
            .u64(expires)
            .fixed(&signature);
        e.finish()
    }

    fn set_key(&mut self, who: usize, n: u8) -> Receipt {
        self.call(who, "setIntentKey", public(n).to_vec())
    }
}

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 6, &Codes::load().unwrap()).is_empty());
    assert_eq!(
        w.view("serviceSettings", Vec::new()),
        settings("Aletheia Pay", FEE_BPS, w.addr(COLLECTOR))
    );
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    assert_eq!(w.view("paymentCountOf", Vec::new()), 0u64.to_le_bytes());
    for amount in [0u128, 1, 199, 200, 1_000_000, u128::MAX] {
        let fee = u128::from_le_bytes(
            w.view("feeOf", amount.to_le_bytes().to_vec())
                .try_into()
                .unwrap(),
        );
        // u128::MAX * 50 overflows; the contract's mulDiv does not.
        let wanted = if amount == u128::MAX {
            (amount / 10_000) * 50 + (amount % 10_000) * 50 / 10_000
        } else {
            fee_of(amount)
        };
        assert_eq!(fee, wanted, "fee on {amount}");
    }
    let mut info = Encoder::new();
    info.u16(6)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 6, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    let id = w.id_of(A, &[7; 32]);
    assert_eq!(
        w.view("paymentIdOf", cat(&[&w.addr(A), &[7; 32]])),
        id.to_vec()
    );
}

#[test]
fn c02_the_constructor_refuses_bad_fee_settings() {
    let mut w = world();
    let source = support::source(PAYMENTS_SOURCE);
    let collector = w.addr(COLLECTOR);
    for (args, wanted) in [
        (settings("", FEE_BPS, collector), "InvalidInput"),
        (settings("Pay", 1_001, collector), "InvalidInput"),
        (settings("Pay", 1, [0; 20]), "ZeroAddress"),
        (settings("Pay", 0, collector), "InvalidInput"),
    ] {
        let r = support::deploy(&mut w.net, &source, args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
    // No fee, no collector; and the 10% ceiling.
    support::deploy(&mut w.net, &source, settings("Free", 0, [0; 20])).unwrap();
    support::deploy(&mut w.net, &source, settings("Max", 1_000, collector)).unwrap();
}

#[test]
fn c03_native_payments_settle_in_the_call_with_the_fee_taken_out() {
    let mut w = world();
    let amount = 3 * ONE_AEY + 7;
    let mut o = w.order(B, Pay::Aey, amount);
    o.memo = Some([0x33; 32]);
    let (payer0, payee0, collector0) = (
        w.native(A, AssetId::AEY),
        w.native(B, AssetId::AEY),
        w.native(COLLECTOR, AssetId::AEY),
    );
    let r = w.pay_native(A, amount, &o);
    World::ok(&r);
    let fee = fee_of(amount);
    assert_eq!(w.native(B, AssetId::AEY), payee0 + amount - fee);
    assert_eq!(w.native(COLLECTOR, AssetId::AEY), collector0 + fee);
    assert_eq!(payer0 - w.native(A, AssetId::AEY), amount);
    assert_eq!(w.native_at(w.payments, AssetId::AEY), 0);
    let settled = event_named(&r, "PaymentSettled");
    assert_eq!(settled.len(), 1);
    let id = w.id_of(A, &o.reference);
    assert_eq!(&settled[0][10..42], &id);
    assert_eq!(&settled[0][70..90], &w.addr(A));
    assert_eq!(&settled[0][90..110], &w.addr(B));
    assert_eq!(&settled[0][164..180], &amount.to_le_bytes());
    assert_eq!(&settled[0][180..196], &fee.to_le_bytes());
    assert_eq!(&settled[0][196..228], &o.reference);
    let p = w.payment(A, &o.reference);
    assert_eq!(
        (p.payer, p.payee, p.amount, p.fee, p.status),
        (w.addr(A), w.addr(B), amount, fee, SETTLED)
    );
    assert_eq!(p.memo, Some([0x33; 32]));
    assert!(p.settled.is_some() && p.expires.is_none());
    assert_eq!(
        w.view("isReferenceUsed", cat(&[&w.addr(A), &o.reference])),
        vec![1]
    );

    // The pair (payer, reference) is used once; another payer may use the same reference.
    let r = w.pay_native(A, amount, &o);
    w.refused(&r, "Replay");
    World::ok(&w.pay_native(C, amount, &o));
    assert_eq!(w.view("paymentCountOf", Vec::new()), 2u64.to_le_bytes());

    // ALnT the same way.
    let units = 1_234 * ONE_ALNT;
    let o = w.order(C, Pay::Alnt, units);
    let payee0 = w.native(C, AssetId::ALNT);
    let collector0 = w.native(COLLECTOR, AssetId::ALNT);
    World::ok(&w.pay_native(B, units, &o));
    assert_eq!(w.native(C, AssetId::ALNT), payee0 + units - fee_of(units));
    assert_eq!(
        w.native(COLLECTOR, AssetId::ALNT),
        collector0 + fee_of(units)
    );

    // The attachment must be the order's amount, of the order's coin.
    let o = w.order(B, Pay::Aey, ONE_AEY);
    let r = w.pay_native(A, ONE_AEY - 1, &o);
    w.refused(&r, "AttachedAmountMismatch");
    // The coin routine must match the order's asset.
    let mut wrong = o.clone();
    wrong.asset = Pay::Fund(w.fund);
    let r = w.pay_native(A, ONE_AEY, &wrong);
    w.refused(&r, "InvalidInput");
    // Native coins cannot go through `pay`.
    let r = w.pay(A, &o);
    w.refused(&r, "InvalidInput");
}

#[test]
fn c04_token_payments_move_through_the_payers_approval() {
    let mut w = world();
    let fund = w.fund;
    let amount = 100 * UNIT + 3;
    let o = w.order(B, Pay::Fund(fund), amount);
    // Without an allowance the asset refuses, and nothing is recorded.
    let r = w.pay(A, &o);
    let fund_package = w.fund_package.clone();
    w.refused_by_asset(&r, fund, &fund_package, "InsufficientAllowance");
    assert_eq!(
        w.view("isReferenceUsed", cat(&[&w.addr(A), &o.reference])),
        vec![0]
    );
    w.allow(A, 1_000 * UNIT);
    let r = w.pay(A, &o);
    World::ok(&r);
    let fee = fee_of(amount);
    assert_eq!(w.fund_of(A), 1_000 * UNIT - amount);
    assert_eq!(w.fund_of(B), 500 * UNIT + amount - fee);
    assert_eq!(w.fund_of(COLLECTOR), fee);
    assert_eq!(event_named(&r, "PaymentSettled").len(), 1);
    assert_eq!(w.payment(A, &o.reference).status, SETTLED);

    // An ABS-004 class needs the payer to appoint the contract as an operator.
    let shares = w.shares;
    let o = w.order(C, Pay::Class(shares, class_id(1)), 400);
    let r = w.pay(A, &o);
    let shares_package = w.shares_package.clone();
    w.refused_by_asset(&r, shares, &shares_package, "Unauthorized");
    w.operator(A, true);
    World::ok(&w.pay(A, &o));
    assert_eq!(w.shares_of(A), 600);
    assert_eq!(w.shares_of(C), 400 - fee_of(400));
    assert_eq!(w.shares_of(COLLECTOR), fee_of(400));

    // Order checks, each before anything moves.
    let good = w.order(B, Pay::Fund(fund), UNIT);
    let edits: Vec<(OrderEdit, &str)> = vec![
        (Box::new(|o| o.payee = [0; 20]), "ZeroAddress"),
        (Box::new(|o| o.amount = 0), "ZeroAmount"),
        (Box::new(|o| o.reference = [0; 32]), "InvalidInput"),
        (Box::new(|o| o.memo = Some([0; 32])), "InvalidInput"),
        (Box::new(|o| o.two_step = true), "PayeeTermsChanged"),
    ];
    for (edit, wanted) in edits {
        let mut o = good.clone();
        edit(&mut o);
        let r = w.pay(A, &o);
        w.refused(&r, wanted);
    }
    let mut own = good.clone();
    own.payee = w.addr(A);
    let r = w.pay(A, &own);
    w.refused(&r, "InvalidInput");
    let mut here = good.clone();
    here.payee = w.payments.to_bytes();
    let r = w.pay(A, &here);
    w.refused(&r, "InvalidInput");
    for asset in [
        Pay::Fund(Address::from_bytes([0; 20])),
        Pay::Class(shares, [0; 32]),
        Pay::Fund(w.payments),
    ] {
        let mut o = good.clone();
        o.asset = asset;
        let r = w.pay(A, &o);
        assert!(r.status != ReceiptStatus::Success, "{r:?}");
        assert!(r.events.is_empty());
    }
    let mut shaped = good.clone();
    shaped.reference = w.next_reference();
    let mut e = Encoder::new();
    e.address(&shaped.payee)
        .variant(2)
        .address(&fund.to_bytes())
        .hash(&[1; 32])
        .u128(UNIT)
        .hash(&shaped.reference)
        .nothing()
        .boolean(false);
    let r = w.call(A, "pay", e.finish());
    w.refused(&r, "InvalidInput");
    // A payment the payer cannot cover is refused by the asset.
    let mut big = good.clone();
    big.amount = 10_000 * UNIT;
    w.allow(A, 20_000 * UNIT);
    let r = w.pay(A, &big);
    w.refused_by_asset(&r, fund, &fund_package, "InsufficientBalance");
}

/// Changes one field of a payment order.
type OrderEdit = Box<dyn Fn(&mut Order)>;

#[test]
fn c05_a_payee_can_require_confirmation_of_native_payments() {
    let mut w = world();
    World::ok(&w.terms(MERCHANT, true, HOLD_MS));
    let mut terms = Encoder::new();
    terms.boolean(true).u64(HOLD_MS);
    assert_eq!(
        w.view("payeeTermsOf", w.addr(MERCHANT).to_vec()),
        terms.finish()
    );
    let amount = 2 * ONE_AEY;
    let mut o = w.order(MERCHANT, Pay::Aey, amount);
    let r = w.pay_native(A, amount, &o);
    w.refused(&r, "PayeeTermsChanged");
    o.two_step = true;
    let merchant0 = w.native(MERCHANT, AssetId::AEY);
    let created = next_block_ms(&w.net);
    let r = w.pay_native(A, amount, &o);
    World::ok(&r);
    let pending = event_named(&r, "PaymentPending");
    assert_eq!(pending.len(), 1);
    assert!(event_named(&r, "PaymentSettled").is_empty());
    let p = w.payment(A, &o.reference);
    assert_eq!(p.status, PENDING);
    assert_eq!(p.expires, Some(created + HOLD_MS));
    assert_eq!(w.native_at(w.payments, AssetId::AEY), amount);
    assert_eq!(w.view("heldOf", vec![0]), amount.to_le_bytes());
    let id = w.id_of(A, &o.reference);

    // Only the payee confirms; the payer cannot take it back during the hold.
    for who in [A, OUTSIDER] {
        let r = w.call(who, "confirm", id.to_vec());
        w.refused(&r, "Unauthorized");
    }
    let r = w.call(A, "cancel", cat(&[&id, &[1; 32]]));
    w.refused(&r, "TimelockActive");
    let r = w.call(OUTSIDER, "cancel", cat(&[&id, &[1; 32]]));
    w.refused(&r, "Unauthorized");
    let r = w.call(MERCHANT, "confirm", id.to_vec());
    World::ok(&r);
    assert_eq!(event_named(&r, "PaymentSettled").len(), 1);
    assert_eq!(
        w.native(MERCHANT, AssetId::AEY),
        merchant0 + amount - fee_of(amount)
    );
    assert_eq!(w.native_at(w.payments, AssetId::AEY), 0);
    assert_eq!(w.payment(A, &o.reference).status, SETTLED);
    let r = w.call(MERCHANT, "confirm", id.to_vec());
    w.refused(&r, "InvalidState");
    let r = w.call(MERCHANT, "cancel", cat(&[&id, &[1; 32]]));
    w.refused(&r, "InvalidState");

    // The payee rejects: everything goes back, no fee.
    let mut o = w.order(MERCHANT, Pay::Alnt, 50 * ONE_ALNT);
    o.two_step = true;
    let payer0 = w.native(C, AssetId::ALNT);
    World::ok(&w.pay_native(C, 50 * ONE_ALNT, &o));
    let id = w.id_of(C, &o.reference);
    let collector0 = w.native(COLLECTOR, AssetId::ALNT);
    let r = w.call(MERCHANT, "cancel", cat(&[&id, &[0x44; 32]]));
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "PaymentCancelled")[0][106..138],
        &[0x44; 32]
    );
    assert_eq!(w.payment(C, &o.reference).status, CANCELLED);
    assert_eq!(w.native_at(w.payments, AssetId::ALNT), 0);
    assert_eq!(w.native(COLLECTOR, AssetId::ALNT), collector0);
    // C paid the transaction fees in ALnT too; only the payment came back.
    assert!(w.native(C, AssetId::ALNT) <= payer0);

    // After the hold the payee can no longer confirm and the payer takes it back.
    let mut o = w.order(MERCHANT, Pay::Aey, ONE_AEY);
    o.two_step = true;
    World::ok(&w.pay_native(B, ONE_AEY, &o));
    let id = w.id_of(B, &o.reference);
    let payer0 = w.native(B, AssetId::AEY);
    let expires = w.payment(B, &o.reference).expires.unwrap();
    w.wait_until(expires);
    let r = w.call(MERCHANT, "confirm", id.to_vec());
    w.refused(&r, "Expired");
    World::ok(&w.call(B, "cancel", cat(&[&id, &[2; 32]])));
    assert_eq!(w.native(B, AssetId::AEY), payer0 + ONE_AEY);
    assert_eq!(w.payment(B, &o.reference).status, CANCELLED);

    let r = w.call(MERCHANT, "confirm", [9; 32].to_vec());
    w.refused(&r, "NotFound");
}

#[test]
fn c06_token_payments_can_be_held_for_confirmation() {
    let mut w = world();
    let fund = w.fund;
    World::ok(&w.terms(MERCHANT, true, HOLD_MS));
    w.allow(A, 1_000 * UNIT);
    let amount = 40 * UNIT;
    let mut o = w.order(MERCHANT, Pay::Fund(fund), amount);
    o.two_step = true;
    World::ok(&w.pay(A, &o));
    assert_eq!(w.fund_of(A), 960 * UNIT);
    assert_eq!(w.fund_of_addr(&w.payments.to_bytes()), amount);
    let id = w.id_of(A, &o.reference);
    World::ok(&w.call(MERCHANT, "confirm", id.to_vec()));
    assert_eq!(w.fund_of(MERCHANT), amount - fee_of(amount));
    assert_eq!(w.fund_of(COLLECTOR), fee_of(amount));
    assert_eq!(w.fund_of_addr(&w.payments.to_bytes()), 0);

    let mut o = w.order(MERCHANT, Pay::Fund(fund), amount);
    o.two_step = true;
    World::ok(&w.pay(A, &o));
    let id = w.id_of(A, &o.reference);
    World::ok(&w.call(MERCHANT, "cancel", cat(&[&id, &[3; 32]])));
    assert_eq!(w.fund_of(A), 960 * UNIT);
    assert_eq!(w.fund_of_addr(&w.payments.to_bytes()), 0);

    // ABS-004 classes settle directly only.
    let shares = w.shares;
    w.operator(A, true);
    let mut o = w.order(MERCHANT, Pay::Class(shares, class_id(1)), 10);
    o.two_step = true;
    let r = w.pay(A, &o);
    w.refused(&r, "Unsupported");

    // A pending payment keeps its hold when the payee changes its terms.
    let mut o = w.order(MERCHANT, Pay::Fund(fund), UNIT);
    o.two_step = true;
    World::ok(&w.pay(A, &o));
    World::ok(&w.terms(MERCHANT, false, 0));
    let id = w.id_of(A, &o.reference);
    World::ok(&w.call(MERCHANT, "confirm", id.to_vec()));
    let o = w.order(MERCHANT, Pay::Fund(fund), UNIT);
    World::ok(&w.pay(A, &o));
}

#[test]
fn c07_a_held_payment_the_asset_will_not_deliver_fails_and_returns_to_the_payer() {
    let mut w = world();
    let args = controller_args(&w.net);
    let (controller, _) =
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
    let eligible = |w: &mut World, who: [u8; 20], allowed: bool| {
        let mut e = Encoder::new();
        e.address(&who).boolean(allowed);
        cite(&mut e, 55);
        World::ok(&w.call_at(controller, O1, "setEligibility", e.finish()));
    };
    for who in [
        w.addr(A),
        w.addr(B),
        w.addr(COLLECTOR),
        w.payments.to_bytes(),
    ] {
        eligible(&mut w, who, true);
    }
    w.allow_at(note, A, 1_000 * UNIT);
    World::ok(&w.terms(B, true, HOLD_MS));
    let amount = 70 * UNIT;
    let mut o = w.order(B, Pay::Fund(note), amount);
    o.two_step = true;
    World::ok(&w.pay(A, &o));
    let id = w.id_of(A, &o.reference);
    // B leaves the allow-list while the payment is held.
    let b = w.addr(B);
    eligible(&mut w, b, false);
    let r = w.call(B, "confirm", id.to_vec());
    World::ok(&r);
    let failed = event_named(&r, "PaymentFailed");
    assert_eq!(failed.len(), 1);
    assert_eq!(&failed[0][70..90], &w.addr(A));
    assert!(event_named(&r, "PaymentSettled").is_empty());
    let p = w.payment(A, &o.reference);
    assert_eq!(p.status, FAILED);
    assert!(p.settled.is_none());
    let balance = |w: &World, who: [u8; 20]| {
        u128::from_le_bytes(
            support::view(&w.net, note, "balanceOf", who.to_vec())
                .try_into()
                .unwrap(),
        )
    };
    assert_eq!(balance(&w, w.addr(A)), 1_000 * UNIT);
    assert_eq!(balance(&w, w.addr(B)), 500 * UNIT);
    assert_eq!(balance(&w, w.payments.to_bytes()), 0);
    let r = w.call(B, "confirm", id.to_vec());
    w.refused(&r, "InvalidState");
    // A direct payment to an ineligible payee is refused whole by the asset's controller.
    World::ok(&w.terms(B, false, 0));
    let o = w.order(B, Pay::Fund(note), UNIT);
    let r = w.pay(A, &o);
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    assert!(r.events.is_empty());
}

#[test]
fn c08_signed_intents_pay_from_the_payers_approval_once_each() {
    let mut w = world();
    let fund = w.fund;
    w.allow(A, 1_000 * UNIT);
    let amount = 25 * UNIT;
    let o = w.order(B, Pay::Fund(fund), amount);
    let expires = next_block_ms(&w.net) + HOUR_MS;
    let intent = w.intent(A, &o, expires, 1);
    let r = w.call(RELAYER, "payWithAuthorisation", intent.clone());
    w.refused(&r, "IntentKeyMissing");
    let r = w.set_key(A, 1);
    World::ok(&r);
    assert_eq!(&event_named(&r, "IntentKeySet")[0][70..102], &public(1));
    let mut held = Encoder::new();
    held.some().fixed(&public(1));
    assert_eq!(w.view("intentKeyOf", w.addr(A).to_vec()), held.finish());
    let r = w.call(RELAYER, "payWithAuthorisation", intent.clone());
    World::ok(&r);
    let settled = event_named(&r, "PaymentSettled");
    assert_eq!(&settled[0][42..62], &w.addr(RELAYER));
    assert_eq!(&settled[0][70..90], &w.addr(A));
    assert_eq!(w.fund_of(B), 500 * UNIT + amount - fee_of(amount));
    assert_eq!(w.payment(A, &o.reference).payer, w.addr(A));
    // Once only, whoever submits it.
    let r = w.call(OUTSIDER, "payWithAuthorisation", intent);
    w.refused(&r, "Replay");

    // A signature by another key, or over other terms, does not verify.
    let o = w.order(B, Pay::Fund(fund), amount);
    let expires = next_block_ms(&w.net) + HOUR_MS;
    let r = w.call(RELAYER, "payWithAuthorisation", w.intent(A, &o, expires, 2));
    w.refused(&r, "InvalidSignature");
    let mut altered = o.clone();
    altered.payee = w.addr(C);
    let digest = w.intent_digest(A, &o, expires);
    let signature = key(1).sign(&Hash32::from_bytes(digest)).to_bytes();
    let mut e = Encoder::new();
    e.address(&w.addr(A))
        .raw(&altered.encode())
        .u64(expires)
        .fixed(&signature);
    let r = w.call(RELAYER, "payWithAuthorisation", e.finish());
    w.refused(&r, "InvalidSignature");
    // Expiry: not passed, and at most 30 days ahead.
    let now = next_block_ms(&w.net);
    let r = w.call(RELAYER, "payWithAuthorisation", w.intent(A, &o, now - 1, 1));
    w.refused(&r, "Expired");
    let r = w.call(
        RELAYER,
        "payWithAuthorisation",
        w.intent(A, &o, now + 31 * DAY_MS, 1),
    );
    w.refused(&r, "InvalidInput");
    // Native coins need the payer's own transaction.
    let n = w.order(B, Pay::Aey, ONE_AEY);
    let r = w.call(
        RELAYER,
        "payWithAuthorisation",
        w.intent(A, &n, now + HOUR_MS, 1),
    );
    w.refused(&r, "Unsupported");

    // Replacing the key voids intents signed by the old one; removing it voids all.
    let signed_by_old = w.intent(A, &o, now + HOUR_MS, 1);
    World::ok(&w.set_key(A, 2));
    let r = w.call(RELAYER, "payWithAuthorisation", signed_by_old);
    w.refused(&r, "InvalidSignature");
    World::ok(&w.call(
        RELAYER,
        "payWithAuthorisation",
        w.intent(A, &o, now + HOUR_MS, 2),
    ));
    World::ok(&w.call(A, "removeIntentKey", Vec::new()));
    assert_eq!(w.view("intentKeyOf", w.addr(A).to_vec()), vec![0]);
    let r = w.call(A, "removeIntentKey", Vec::new());
    w.refused(&r, "NotFound");
    let r = w.call(A, "setIntentKey", [0; 32].to_vec());
    w.refused(&r, "InvalidInput");

    // An intent to a payee that confirms is held like any payment.
    World::ok(&w.set_key(A, 3));
    World::ok(&w.terms(MERCHANT, true, HOLD_MS));
    let mut held = w.order(MERCHANT, Pay::Fund(fund), UNIT);
    held.two_step = true;
    let expires = next_block_ms(&w.net) + HOUR_MS;
    World::ok(&w.call(
        RELAYER,
        "payWithAuthorisation",
        w.intent(A, &held, expires, 3),
    ));
    assert_eq!(w.payment(A, &held.reference).status, PENDING);
}

#[test]
fn c09_payee_terms_are_bounded() {
    let mut w = world();
    for (required, hold) in [
        (true, HOUR_MS - 1),
        (true, 30 * DAY_MS + 1),
        (false, HOUR_MS),
    ] {
        let r = w.terms(MERCHANT, required, hold);
        w.refused(&r, "InvalidInput");
    }
    let r = w.terms(MERCHANT, true, HOUR_MS);
    World::ok(&r);
    let set = event_named(&r, "PayeeTermsSet");
    assert_eq!(&set[0][42..62], &w.addr(MERCHANT));
    World::ok(&w.terms(MERCHANT, true, 30 * DAY_MS));
    World::ok(&w.terms(MERCHANT, false, 0));
    let mut none = Encoder::new();
    none.boolean(false).u64(0);
    assert_eq!(
        w.view("payeeTermsOf", w.addr(MERCHANT).to_vec()),
        none.finish()
    );
}

#[test]
fn c10_random_sequences_debit_the_payer_exactly_what_payee_and_collector_receive() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(6_006),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // (operation, payer, payee, units 1..60)
    let op = (0u8..4, 0usize..3, 0usize..3, 1u128..60);
    runner
        .run(&proptest::collection::vec(op, 6..14), |ops| {
            let mut w = world();
            let fund = w.fund;
            World::ok(&w.terms(MERCHANT, true, HOLD_MS));
            let people = [A, B, C];
            for p in people {
                w.allow(p, 1_000_000 * UNIT);
            }
            let here = w.payments.to_bytes();
            let mut model: BTreeMap<[u8; 20], u128> = BTreeMap::new();
            for who in [A, B, C, MERCHANT, COLLECTOR] {
                model.insert(w.addr(who), w.fund_of(who));
            }
            model.insert(here, 0);
            let mut pending: Vec<(usize, [u8; 32], u128)> = Vec::new();
            for (kind, payer, payee, units) in ops {
                let payer = people[payer];
                let amount = units * UNIT + u128::from(kind);
                match kind {
                    0 | 1 => {
                        let to = if kind == 1 { MERCHANT } else { people[payee] };
                        let mut o = w.order(to, Pay::Fund(fund), amount);
                        o.two_step = kind == 1;
                        let r = w.pay(payer, &o);
                        let from = w.addr(payer);
                        if to == payer {
                            w.refused(&r, "InvalidInput");
                        } else if model[&from] < amount {
                            assert_eq!(r.error(), Some(ErrorCode::VmCallFailed));
                        } else {
                            World::ok(&r);
                            *model.get_mut(&from).unwrap() -= amount;
                            if kind == 1 {
                                *model.get_mut(&here).unwrap() += amount;
                                pending.push((payer, o.reference, amount));
                            } else {
                                *model.get_mut(&w.addr(to)).unwrap() += amount - fee_of(amount);
                                *model.get_mut(&w.addr(COLLECTOR)).unwrap() += fee_of(amount);
                            }
                        }
                    }
                    _ => {
                        if pending.is_empty() {
                            continue;
                        }
                        let (payer, reference, amount) = pending.remove(0);
                        let id = w.id_of(payer, &reference);
                        *model.get_mut(&here).unwrap() -= amount;
                        if kind == 2 {
                            World::ok(&w.call(MERCHANT, "confirm", id.to_vec()));
                            *model.get_mut(&w.addr(MERCHANT)).unwrap() += amount - fee_of(amount);
                            *model.get_mut(&w.addr(COLLECTOR)).unwrap() += fee_of(amount);
                        } else {
                            World::ok(&w.call(MERCHANT, "cancel", cat(&[&id, &[5; 32]])));
                            *model.get_mut(&w.addr(payer)).unwrap() += amount;
                        }
                    }
                }
                for (who, held) in &model {
                    prop_assert_eq!(w.fund_of_addr(who), *held);
                }
                prop_assert_eq!(model.values().sum::<u128>(), 1_500 * UNIT);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c11_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let fund = w.fund;
    let shares = w.shares;
    w.allow(A, 1_000 * UNIT);
    w.operator(A, true);
    World::ok(&w.terms(MERCHANT, true, HOLD_MS));
    let mut o = w.order(B, Pay::Aey, ONE_AEY);
    o.memo = Some([1; 32]);
    let r = w.pay_native(A, ONE_AEY, &o);
    World::ok(&r);
    let native_cost = r.eu_used;
    let mut o = w.order(B, Pay::Fund(fund), 10 * UNIT);
    o.memo = Some([1; 32]);
    let r = w.pay(A, &o);
    World::ok(&r);
    let token_cost = r.eu_used;
    let o = w.order(B, Pay::Class(shares, class_id(1)), 100);
    let r = w.pay(A, &o);
    World::ok(&r);
    let class_cost = r.eu_used;
    let mut o = w.order(MERCHANT, Pay::Fund(fund), 10 * UNIT);
    o.two_step = true;
    let r = w.pay(A, &o);
    World::ok(&r);
    let hold_cost = r.eu_used;
    let id = w.id_of(A, &o.reference);
    let r = w.call(MERCHANT, "confirm", id.to_vec());
    World::ok(&r);
    let confirm_cost = r.eu_used;
    World::ok(&w.set_key(A, 1));
    let o = w.order(B, Pay::Fund(fund), 10 * UNIT);
    let expires = next_block_ms(&w.net) + HOUR_MS;
    let r = w.call(RELAYER, "payWithAuthorisation", w.intent(A, &o, expires, 1));
    World::ok(&r);
    let intent_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(PAYMENTS_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(native_cost <= 46_000, "payAey with a memo: {native_cost}");
    assert!(
        token_cost <= 169_000,
        "pay, ABS-001 with a fee and memo: {token_cost}"
    );
    assert!(
        class_cost <= 118_000,
        "pay, ABS-004 class with a fee: {class_cost}"
    );
    assert!(hold_cost <= 106_000, "pay, ABS-001 held: {hold_cost}");
    assert!(
        confirm_cost <= 141_000,
        "confirm, ABS-001 with a fee: {confirm_cost}"
    );
    assert!(
        intent_cost <= 169_000,
        "payWithAuthorisation, ABS-001: {intent_cost}"
    );
}
