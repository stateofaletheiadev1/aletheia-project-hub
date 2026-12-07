//! ABS-010 Invoice and Payment Request, end to end: `Abs010Invoices.arno` billing in AEY, ALnT,
//! an ABS-001 asset and an ABS-004 class, with a regulated ABS-001 asset under an ABS-005
//! controller for payments the asset refuses, all compiled by the real compiler and driven by
//! signed transactions on a devnet running protocol version 4. Accounts and references are
//! synthetic. Test names map to the conformance requirements in docs/abs/standards/ABS-010.md.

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

const ISSUER: usize = 1;
const PAYEE: usize = 2;
const BUYER: usize = 3;
const OTHER: usize = 4;
const OUTSIDER: usize = 5;
const G1: usize = 6;
const G2: usize = 7;
const G3: usize = 8;
const I1: usize = 9;
const I2: usize = 10;
const I3: usize = 11;
const O1: usize = 12;
const O2: usize = 13;
const O3: usize = 14;
const ACCOUNTS: usize = 15;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;
const ISSUERS: u8 = 2;
const GOVERNORS: u8 = 1;

const AEY: u16 = 0;
const ALNT: u16 = 1;
const FUNGIBLE: u16 = 2;
const MULTI_CLASS: u16 = 3;

const ISSUED: u16 = 0;
const PARTIALLY_PAID: u16 = 1;
const PAID: u16 = 2;
const OVERDUE: u16 = 3;
const CANCELLED: u16 = 4;
const LAPSED: u16 = 5;

const INVOICES_SOURCE: &str = "contracts/standards/abs-010-invoice/Abs010Invoices.arno";
const FUND_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";
const SHARES_SOURCE: &str = "contracts/standards/abs-004-multi-asset/Abs004MultiAsset.arno";
const CONTROLLER_SOURCE: &str = "contracts/standards/abs-005-regulated-asset/Abs005Compliance.arno";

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

/// An ABS-001 asset; the buyer holds 1,000,000 units and the other account 500.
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
        .address(&addr(net, BUYER))
        .u128(1_000_000 * UNIT)
        .address(&addr(net, OTHER))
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

/// What is billed.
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
struct Terms {
    recipient: [u8; 20],
    payee: [u8; 20],
    asset: Asset,
    due: u128,
    due_at: u64,
    expires_at: Option<u64>,
    metadata: [u8; 32],
    uri: String,
    reference: [u8; 32],
    partial: bool,
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.recipient).address(&self.payee);
        self.asset.encode(&mut e);
        e.u128(self.due).u64(self.due_at);
        match self.expires_at {
            Some(at) => e.some().u64(at),
            None => e.nothing(),
        };
        e.hash(&self.metadata)
            .text(&self.uri)
            .text("abs.invoice-lines/v1")
            .hash(&self.reference)
            .boolean(self.partial);
        e.finish()
    }
}

/// An invoice as `invoiceOf` returns it.
#[derive(Debug)]
struct Record {
    issuer: [u8; 20],
    recipient: [u8; 20],
    payee: [u8; 20],
    kind: u16,
    due: u128,
    paid: u128,
    issued_at: u64,
    due_at: u64,
    expires_at: Option<u64>,
    metadata: [u8; 32],
    uri: String,
    reference: [u8; 32],
    partial: bool,
    payments: u32,
    paid_at: Option<u64>,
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
    fn text(&mut self) -> String {
        let n = usize::try_from(self.u32()).unwrap();
        String::from_utf8(self.take(n).to_vec()).unwrap()
    }
    fn optional(&mut self) -> bool {
        self.take(1)[0] == 1
    }
}

fn record(bytes: &[u8]) -> Record {
    let mut r = Reader { b: bytes, at: 0 };
    let issuer = r.address();
    let recipient = r.address();
    let payee = r.address();
    let kind = r.u16();
    r.take(20 + 32);
    let due = r.u128();
    let paid = r.u128();
    let issued_at = r.u64();
    let due_at = r.u64();
    let expires_at = if r.optional() { Some(r.u64()) } else { None };
    let metadata = r.hash();
    let uri = r.text();
    r.text();
    let reference = r.hash();
    let partial = r.optional();
    let payments = r.u32();
    let paid_at = if r.optional() { Some(r.u64()) } else { None };
    let state = r.u16();
    assert_eq!(r.at, bytes.len());
    Record {
        issuer,
        recipient,
        payee,
        kind,
        due,
        paid,
        issued_at,
        due_at,
        expires_at,
        metadata,
        uri,
        reference,
        partial,
        payments,
        paid_at,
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

/// (payer, n, amount, amount paid so far) of each InvoicePaymentReceived event.
fn received(r: &Receipt) -> Vec<([u8; 20], u32, u128, u128)> {
    event_named(r, "InvoicePaymentReceived")
        .into_iter()
        .map(|d| {
            (
                d[42..62].try_into().unwrap(),
                u32::from_le_bytes(d[70..74].try_into().unwrap()),
                u128::from_le_bytes(d[74..90].try_into().unwrap()),
                u128::from_le_bytes(d[90..106].try_into().unwrap()),
            )
        })
        .collect()
}

/// (amount due, payments) of each InvoicePaid event.
fn settled(r: &Receipt) -> Vec<(u128, u32)> {
    event_named(r, "InvoicePaid")
        .into_iter()
        .map(|d| {
            (
                u128::from_le_bytes(d[70..86].try_into().unwrap()),
                u32::from_le_bytes(d[86..90].try_into().unwrap()),
            )
        })
        .collect()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    invoices: Address,
    package: Package,
    fund: Address,
    fund_package: Package,
    shares: Address,
    shares_package: Package,
    reference: u64,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let (invoices, package) =
        support::deploy(&mut net, &support::source(INVOICES_SOURCE), Vec::new()).unwrap();
    let args = fund_args(&net, None);
    let (fund, fund_package) =
        support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    let args = shares_args(&net);
    let (shares, shares_package) =
        support::deploy(&mut net, &support::source(SHARES_SOURCE), args).unwrap();
    let mut w = World {
        net,
        invoices,
        package,
        fund,
        fund_package,
        shares,
        shares_package,
        reference: 0,
    };
    let buyer = w.addr(BUYER);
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
        &share_issuance(1, &buyer, 1_000),
    ));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.invoices;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn call_at(&mut self, at: Address, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.invoices, routine, args)
    }

    /// The error a view is refused with.
    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.invoices, routine, args);
        support::error_name(&self.package, Some(&self.invoices), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.invoices), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    /// A move the asset refused, surfacing as the invoice call's failure (ADR-081).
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

    /// The issuer bills the buyer, payable into the payee account within 30 days, in full.
    fn terms(&mut self, asset: Asset, due: u128) -> Terms {
        let reference = self.next_reference();
        Terms {
            recipient: self.addr(BUYER),
            payee: self.addr(PAYEE),
            asset,
            due,
            due_at: next_block_ms(&self.net) + 30 * DAY_MS,
            expires_at: None,
            metadata: blake3_text(&format!("lines/{}", self.reference)),
            uri: format!("https://billing.example/invoices/{}", self.reference),
            reference,
            partial: false,
        }
    }

    fn id_of(&self, issuer: usize, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs010.invoice")
            .u32(CHAIN_ID)
            .address(&self.invoices.to_bytes())
            .address(&self.addr(issuer))
            .hash(reference);
        hash_of(&e.finish())
    }

    fn issue(&mut self, from: usize, t: &Terms) -> Receipt {
        self.call(from, "issueInvoice", t.encode())
    }

    /// Issues and returns the id.
    fn issued(&mut self, t: &Terms) -> [u8; 32] {
        World::ok(&self.issue(ISSUER, t));
        self.id_of(ISSUER, &t.reference)
    }

    fn invoice(&self, id: &[u8; 32]) -> Record {
        record(&self.view("invoiceOf", id.to_vec()))
    }

    fn status(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(self.view("statusOf", id.to_vec()).try_into().unwrap())
    }

    fn settled(&self, id: &[u8; 32]) -> bool {
        self.view("verifySettlement", id.to_vec()) == vec![1]
    }

    /// (payer, amount, at) of the n-th payment.
    fn payment(&self, id: &[u8; 32], n: u32) -> ([u8; 20], u128, u64) {
        let b = self.view("paymentOf", cat(&[id, &n.to_le_bytes()]));
        let mut r = Reader { b: &b, at: 0 };
        let out = (r.address(), r.u128(), r.u64());
        assert_eq!(r.at, b.len());
        out
    }

    fn pay(&mut self, from: usize, id: &[u8; 32], amount: u128) -> Receipt {
        self.call(from, "payInvoice", cat(&[id, &amount.to_le_bytes()]))
    }

    fn pay_native(&mut self, from: usize, asset: Asset, attached: u128, id: &[u8; 32]) -> Receipt {
        let (routine, asset) = match asset {
            Asset::Alnt => ("payInvoiceAlnt", AssetId::ALNT),
            _ => ("payInvoiceAey", AssetId::AEY),
        };
        let at = self.invoices;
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

    fn cancel(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "cancelInvoice", cat(&[id, &[7; 32]]))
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

    /// `who` lets the invoice contract move up to `amount` of an ABS-001 asset.
    fn allow_at(&mut self, at: Address, who: usize, amount: u128) {
        let current = u128::from_le_bytes(
            support::view(
                &self.net,
                at,
                "allowance",
                cat(&[&self.addr(who), &self.invoices.to_bytes()]),
            )
            .try_into()
            .unwrap(),
        );
        let mut e = Encoder::new();
        e.address(&self.invoices.to_bytes())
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
        e.address(&self.invoices.to_bytes()).boolean(approved);
        let shares = self.shares;
        World::ok(&self.call_at(shares, who, "setOperator", e.finish()));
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

type TermsEdit = Box<dyn Fn(&mut Terms)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 10, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    assert_eq!(w.view("invoiceCountOf", Vec::new()), 0u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(10)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 10, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(
        w.view("invoiceIdOf", cat(&[&w.addr(ISSUER), &[3; 32]])),
        w.id_of(ISSUER, &[3; 32]).to_vec()
    );
    let r = w.view("supportsInterface", interface::core_id().to_vec());
    assert_eq!(r, vec![1]);
    // An unknown invoice is not settled.
    assert_eq!(w.view("verifySettlement", vec![9; 32]), vec![0]);
}

#[test]
fn c02_invoices_are_checked_when_issued() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    let good = w.terms(fund, 1_000 * UNIT);
    let here = w.invoices.to_bytes();
    let asset = w.fund.to_bytes();
    let issuer = w.addr(ISSUER);
    let payee = w.addr(PAYEE);
    let now = next_block_ms(&w.net);
    let five_years = 1_825 * DAY_MS;
    let shares = w.shares;
    let cases: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t| t.payee = [0; 20]), "ZeroAddress"),
        (Box::new(move |t| t.payee = here), "InvalidInput"),
        (Box::new(move |t| t.payee = asset), "InvalidInput"),
        (Box::new(move |t| t.recipient = issuer), "InvalidInput"),
        (Box::new(move |t| t.recipient = payee), "InvalidInput"),
        (Box::new(move |t| t.recipient = here), "InvalidInput"),
        // An open request is paid in full.
        (
            Box::new(|t| {
                t.recipient = [0; 20];
                t.partial = true;
            }),
            "InvalidInput",
        ),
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
        (Box::new(|t| t.due = 0), "ZeroAmount"),
        (Box::new(move |t| t.due_at = now - 1), "InvalidInput"),
        (
            Box::new(move |t| t.due_at = now + five_years + DAY_MS),
            "InvalidInput",
        ),
        (
            Box::new(|t| t.expires_at = Some(t.due_at - 1)),
            "InvalidInput",
        ),
        (
            Box::new(move |t| t.expires_at = Some(now + five_years + DAY_MS)),
            "InvalidInput",
        ),
        (Box::new(|t| t.metadata = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.reference = [0; 32]), "InvalidInput"),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.issue(ISSUER, &t);
        w.refused(&r, wanted);
    }
    // Native kinds and ABS-001 assets name no class; native kinds no contract.
    let mut e = Encoder::new();
    e.address(&good.recipient)
        .address(&good.payee)
        .variant(AEY)
        .address(&w.fund.to_bytes())
        .hash(&[0; 32]);
    let args = cat(&[&e.finish(), &good.encode()[94..]]);
    let r = w.call(ISSUER, "issueInvoice", args);
    w.refused(&r, "InvalidInput");
    let mut e = Encoder::new();
    e.address(&good.recipient)
        .address(&good.payee)
        .variant(FUNGIBLE)
        .address(&w.fund.to_bytes())
        .hash(&[1; 32]);
    let args = cat(&[&e.finish(), &good.encode()[94..]]);
    let r = w.call(ISSUER, "issueInvoice", args);
    w.refused(&r, "InvalidInput");
    assert_eq!(w.view("invoiceCountOf", Vec::new()), 0u64.to_le_bytes());

    let mut t = good.clone();
    t.expires_at = Some(t.due_at + 10 * DAY_MS);
    t.partial = true;
    let r = w.issue(ISSUER, &t);
    World::ok(&r);
    let id = w.id_of(ISSUER, &t.reference);
    let issued = event_named(&r, "InvoiceIssued");
    assert_eq!(issued.len(), 1);
    let d = issued[0];
    assert_eq!(&d[10..42], &id);
    assert_eq!(&d[42..62], &w.addr(ISSUER));
    assert_eq!(&d[70..90], &w.addr(BUYER));
    assert_eq!(&d[90..110], &w.addr(PAYEE));
    assert_eq!(
        u16::from_le_bytes(d[110..112].try_into().unwrap()),
        FUNGIBLE
    );
    assert_eq!(&d[112..132], &w.fund.to_bytes());
    assert_eq!(
        u128::from_le_bytes(d[164..180].try_into().unwrap()),
        1_000 * UNIT
    );
    assert_eq!(
        u64::from_le_bytes(d[180..188].try_into().unwrap()),
        t.due_at
    );
    assert_eq!(d[188], 1);
    assert_eq!(&d[189..221], &t.reference);
    let v = w.invoice(&id);
    assert_eq!(v.issuer, w.addr(ISSUER));
    assert_eq!(v.recipient, w.addr(BUYER));
    assert_eq!(v.payee, w.addr(PAYEE));
    assert_eq!(v.kind, FUNGIBLE);
    assert_eq!(v.due, 1_000 * UNIT);
    assert_eq!(v.paid, 0);
    assert!(v.issued_at > 0 && v.issued_at < t.due_at);
    assert_eq!(v.due_at, t.due_at);
    assert_eq!(v.expires_at, t.expires_at);
    assert_eq!(v.metadata, t.metadata);
    assert_eq!(v.uri, t.uri);
    assert_eq!(v.reference, t.reference);
    assert!(v.partial);
    assert_eq!(v.payments, 0);
    assert_eq!(v.paid_at, None);
    assert_eq!(v.state, ISSUED);
    assert_eq!(w.status(&id), ISSUED);
    assert!(!w.settled(&id));
    assert_eq!(w.view("invoiceCountOf", Vec::new()), 1u64.to_le_bytes());
    // The issuer uses each reference once; another issuer may use the same one.
    let r = w.issue(ISSUER, &t);
    w.refused(&r, "Replay");
    let mut theirs = t.clone();
    theirs.recipient = w.addr(ISSUER);
    World::ok(&w.issue(OTHER, &theirs));
    assert_ne!(w.id_of(OTHER, &t.reference), id);
    assert_eq!(w.view_error("invoiceOf", vec![1; 32]), "NotFound");
    assert_eq!(w.view_error("statusOf", vec![1; 32]), "NotFound");
}

#[test]
fn c03_native_invoices_are_paid_with_the_attached_coins() {
    let mut w = world();
    let due = 10 * ONE_AEY + 7;
    let t = w.terms(Asset::Aey, due);
    let id = w.issued(&t);
    let payee = w.addr(PAYEE);
    let payee_before = w.native_of(&payee, AssetId::AEY);
    let buyer_before = w.native_of(&w.addr(BUYER), AssetId::AEY);
    // Only the recipient, only the full amount, only through the matching routine.
    let r = w.pay_native(OTHER, Asset::Aey, due, &id);
    w.refused(&r, "Unauthorized");
    let r = w.pay_native(BUYER, Asset::Aey, due - 1, &id);
    w.refused(&r, "PartialPaymentNotAllowed");
    let r = w.pay_native(BUYER, Asset::Aey, due + 1, &id);
    w.refused(&r, "Overpayment");
    let r = w.pay_native(BUYER, Asset::Alnt, 1, &id);
    w.refused(&r, "InvalidInput");
    let r = w.pay(BUYER, &id, due);
    w.refused(&r, "InvalidInput");
    let r = w.pay_native(BUYER, Asset::Aey, due, &[3; 32]);
    w.refused(&r, "NotFound");
    let r = w.pay_native(BUYER, Asset::Aey, due, &id);
    World::ok(&r);
    assert_eq!(received(&r), vec![(w.addr(BUYER), 1, due, due)]);
    assert_eq!(settled(&r), vec![(due, 1)]);
    assert_eq!(&event_named(&r, "InvoicePaid")[0][10..42], &id);
    // Fees are paid in ALnT, so AEY moves exactly, straight to the payee.
    assert_eq!(w.native_of(&payee, AssetId::AEY), payee_before + due);
    assert_eq!(
        w.native_of(&w.addr(BUYER), AssetId::AEY),
        buyer_before - due
    );
    assert_eq!(w.native_of(&w.invoices.to_bytes(), AssetId::AEY), 0);
    let v = w.invoice(&id);
    assert_eq!(v.paid, due);
    assert_eq!(v.payments, 1);
    assert_eq!(v.state, PAID);
    assert!(v.paid_at.is_some());
    assert_eq!(w.status(&id), PAID);
    assert!(w.settled(&id));
    let (payer, amount, at) = w.payment(&id, 1);
    assert_eq!((payer, amount), (w.addr(BUYER), due));
    assert_eq!(Some(at), v.paid_at);
    let r = w.pay_native(BUYER, Asset::Aey, 1, &id);
    w.refused(&r, "InvalidState");

    // ALnT: the buyer pays the amount plus the transaction fee.
    let due = 30 * ONE_ALNT + 1;
    let t = w.terms(Asset::Alnt, due);
    let id = w.issued(&t);
    let payee_before = w.native_of(&payee, AssetId::ALNT);
    let buyer_before = w.native_of(&w.addr(BUYER), AssetId::ALNT);
    let r = w.pay_native(BUYER, Asset::Alnt, due, &id);
    World::ok(&r);
    assert_eq!(r.fee_asset, AssetId::ALNT);
    assert_eq!(
        w.native_of(&w.addr(BUYER), AssetId::ALNT),
        buyer_before - due - r.fee_amount
    );
    assert_eq!(w.native_of(&payee, AssetId::ALNT), payee_before + due);
    assert!(w.settled(&id));
}

#[test]
fn c04_token_invoices_accept_partial_payments_up_to_the_amount_due() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    let due = 1_000 * UNIT;
    let mut t = w.terms(fund, due);
    t.partial = true;
    let id = w.issued(&t);
    let buyer = w.addr(BUYER);
    let payee = w.addr(PAYEE);
    // Without enough allowance the asset refuses and nothing changes.
    w.allow(BUYER, 300 * UNIT - 1);
    let r = w.pay(BUYER, &id, 300 * UNIT);
    let (at, package) = (w.fund, w.fund_package.clone());
    World::refused_by_asset(&r, at, &package, "InsufficientAllowance");
    assert_eq!(w.invoice(&id).state, ISSUED);
    w.allow(BUYER, u128::MAX - 1);
    let r = w.pay(OTHER, &id, 300 * UNIT);
    w.refused(&r, "Unauthorized");
    let r = w.pay(BUYER, &id, 300 * UNIT);
    World::ok(&r);
    assert_eq!(received(&r), vec![(buyer, 1, 300 * UNIT, 300 * UNIT)]);
    assert!(settled(&r).is_empty());
    assert_eq!(w.status(&id), PARTIALLY_PAID);
    assert!(!w.settled(&id));
    // Once paid in part, the issuer can no longer cancel.
    let r = w.cancel(ISSUER, &id);
    w.refused(&r, "InvoiceHasPayments");
    let r = w.pay(BUYER, &id, 700 * UNIT + 1);
    w.refused(&r, "Overpayment");
    World::ok(&w.pay(BUYER, &id, 200 * UNIT));
    let r = w.pay(BUYER, &id, 500 * UNIT);
    World::ok(&r);
    assert_eq!(received(&r), vec![(buyer, 3, 500 * UNIT, due)]);
    assert_eq!(settled(&r), vec![(due, 3)]);
    assert_eq!(w.units(&payee), due);
    assert_eq!(w.units(&buyer), 1_000_000 * UNIT - due);
    assert_eq!(w.units(&w.invoices.to_bytes()), 0);
    let v = w.invoice(&id);
    assert_eq!((v.paid, v.payments, v.state), (due, 3, PAID));
    assert!(w.settled(&id));
    let amounts: Vec<u128> = (1..=3).map(|n| w.payment(&id, n).1).collect();
    assert_eq!(amounts, vec![300 * UNIT, 200 * UNIT, 500 * UNIT]);
    assert_eq!(
        w.view_error("paymentOf", cat(&[&id, &4u32.to_le_bytes()])),
        "NotFound"
    );
    let r = w.pay(BUYER, &id, 1);
    w.refused(&r, "InvalidState");
    let r = w.cancel(ISSUER, &id);
    w.refused(&r, "InvalidState");

    // An ABS-004 class needs the buyer to appoint the contract as an operator.
    let shares = w.shares;
    let t = w.terms(Asset::Class(shares, class_id(1)), 400);
    let id = w.issued(&t);
    let r = w.pay(BUYER, &id, 400);
    let shares_package = w.shares_package.clone();
    World::refused_by_asset(&r, shares, &shares_package, "Unauthorized");
    w.operator(BUYER, true);
    let r = w.pay(BUYER, &id, 399);
    w.refused(&r, "PartialPaymentNotAllowed");
    World::ok(&w.pay(BUYER, &id, 400));
    assert_eq!(w.shares_of(&buyer), 600);
    assert_eq!(w.shares_of(&payee), 400);
    assert!(w.settled(&id));
}

#[test]
fn c05_anyone_may_pay_an_open_request_in_full() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    let mut t = w.terms(fund, 50 * UNIT);
    t.recipient = [0; 20];
    let id = w.issued(&t);
    w.allow(OTHER, u128::MAX - 1);
    // The issuer and the payee cannot settle it by paying themselves.
    let r = w.pay(ISSUER, &id, 50 * UNIT);
    w.refused(&r, "InvalidInput");
    let r = w.pay(PAYEE, &id, 50 * UNIT);
    w.refused(&r, "InvalidInput");
    let r = w.pay(OTHER, &id, 49 * UNIT);
    w.refused(&r, "PartialPaymentNotAllowed");
    let r = w.pay(OTHER, &id, 50 * UNIT);
    World::ok(&r);
    assert_eq!(received(&r)[0].0, w.addr(OTHER));
    assert_eq!(w.units(&w.addr(OTHER)), 450 * UNIT);
    assert_eq!(w.units(&w.addr(PAYEE)), 50 * UNIT);
    assert_eq!(w.payment(&id, 1).0, w.addr(OTHER));
    assert!(w.settled(&id));
    let r = w.pay(BUYER, &id, 50 * UNIT);
    w.refused(&r, "InvalidState");
}

#[test]
fn c06_invoices_are_cancelled_fall_overdue_and_lapse() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    w.allow(BUYER, u128::MAX - 1);
    let t = w.terms(fund, 10 * UNIT);
    let id = w.issued(&t);
    let r = w.cancel(BUYER, &id);
    w.refused(&r, "Unauthorized");
    let r = w.cancel(ISSUER, &id);
    World::ok(&r);
    let cancelled = event_named(&r, "InvoiceCancelled");
    assert_eq!(cancelled.len(), 1);
    assert_eq!(&cancelled[0][70..102], &[7; 32]);
    assert_eq!(w.invoice(&id).state, CANCELLED);
    assert_eq!(w.status(&id), CANCELLED);
    assert!(!w.settled(&id));
    let r = w.pay(BUYER, &id, 10 * UNIT);
    w.refused(&r, "InvalidState");
    let r = w.cancel(ISSUER, &id);
    w.refused(&r, "InvalidState");

    // Past the due date an invoice is overdue and still payable; past its expiry it lapses.
    let mut t = w.terms(fund, 10 * UNIT);
    t.partial = true;
    t.expires_at = Some(t.due_at + 5 * DAY_MS);
    let late = w.issued(&t);
    let mut t2 = w.terms(fund, 10 * UNIT);
    t2.due_at = t.due_at;
    t2.expires_at = t.expires_at;
    let lapsing = w.issued(&t2);
    let open = w.terms(fund, 10 * UNIT);
    let unpaid = w.issued(&Terms {
        due_at: t.due_at,
        ..open
    });
    World::ok(&w.pay(BUYER, &late, 4 * UNIT));
    w.wait_until(t.due_at);
    World::ok(&w.pay(BUYER, &late, UNIT));
    assert_eq!(w.status(&late), OVERDUE);
    assert_eq!(w.invoice(&late).state, PARTIALLY_PAID);
    assert_eq!(w.status(&lapsing), OVERDUE);
    assert_eq!(w.status(&unpaid), OVERDUE);
    w.wait_until(t.expires_at.unwrap());
    let r = w.pay(BUYER, &late, 5 * UNIT);
    w.refused(&r, "Expired");
    assert_eq!(w.status(&late), LAPSED);
    assert_eq!(w.status(&lapsing), LAPSED);
    // Without an expiry it stays overdue and payable.
    assert_eq!(w.status(&unpaid), OVERDUE);
    World::ok(&w.pay(BUYER, &unpaid, 10 * UNIT));
    assert_eq!(w.status(&unpaid), PAID);
    // A lapsed invoice nobody paid towards can still be withdrawn; one paid in part cannot.
    World::ok(&w.cancel(ISSUER, &lapsing));
    assert_eq!(w.status(&lapsing), CANCELLED);
    let r = w.cancel(ISSUER, &late);
    w.refused(&r, "InvoiceHasPayments");
    assert_eq!(w.invoice(&late).paid, 5 * UNIT);
    assert!(!w.settled(&late));
}

#[test]
fn c07_a_payment_the_asset_refuses_changes_nothing() {
    let mut w = world();
    let reg = Regulated::deploy(&mut w);
    let note = reg.note;
    let buyer = w.addr(BUYER);
    reg.eligible(&mut w, buyer, true);
    w.allow_at(note, BUYER, u128::MAX - 1);
    let mut t = w.terms(Asset::Fund(note), 100 * UNIT);
    t.partial = true;
    let id = w.issued(&t);
    // The payee is not admitted: the whole payment is refused and nothing is recorded.
    let r = w.pay(BUYER, &id, 40 * UNIT);
    World::refused_by_asset(&r, reg.controller, &reg.controller_package, "NotEligible");
    let v = w.invoice(&id);
    assert_eq!((v.paid, v.payments, v.state), (0, 0, ISSUED));
    assert_eq!(w.units_at(note, &buyer), 1_000_000 * UNIT);
    let payee = w.addr(PAYEE);
    reg.eligible(&mut w, payee, true);
    World::ok(&w.pay(BUYER, &id, 40 * UNIT));
    assert_eq!(w.units_at(note, &payee), 40 * UNIT);
    assert_eq!(w.invoice(&id).payments, 1);
    // Nor may a buyer the controller has stopped pay.
    reg.eligible(&mut w, buyer, false);
    let r = w.pay(BUYER, &id, 60 * UNIT);
    World::refused_by_asset(&r, reg.controller, &reg.controller_package, "NotEligible");
    assert_eq!(w.invoice(&id).paid, 40 * UNIT);
}

#[test]
fn c08_random_payments_never_exceed_the_amount_due() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(10_010),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Two invoices (amount due, partial allowed), then payments: which invoice, how the amount
    // is chosen, and a raw amount.
    let invoice = (1u128..5_000_000, any::<bool>());
    let payment = (0usize..2, 0u8..5, 0u128..5_000_000);
    runner
        .run(
            &(
                proptest::collection::vec(invoice, 2..=2),
                proptest::collection::vec(payment, 4..14),
            ),
            |(invoices, payments)| {
                let mut w = world();
                let fund = Asset::Fund(w.fund);
                w.allow(BUYER, u128::MAX - 1);
                let mut ids = Vec::new();
                let mut paid = [0u128; 2];
                let mut count = [0u32; 2];
                for (due, partial) in &invoices {
                    let mut t = w.terms(fund, *due);
                    t.partial = *partial;
                    ids.push(w.issued(&t));
                }
                let mut total = 0u128;
                for (k, how, raw) in payments {
                    let (due, partial) = invoices[k];
                    let outstanding = due - paid[k];
                    let amount = match how {
                        0 => outstanding,
                        1 => outstanding + 1,
                        2 => outstanding / 2,
                        _ => raw % (due + 1),
                    };
                    let wanted = if outstanding == 0 {
                        Some("InvalidState")
                    } else if amount == 0 {
                        Some("ZeroAmount")
                    } else if amount > outstanding {
                        Some("Overpayment")
                    } else if !partial && amount != outstanding {
                        Some("PartialPaymentNotAllowed")
                    } else {
                        None
                    };
                    let r = w.pay(BUYER, &ids[k], amount);
                    match wanted {
                        Some(error) => w.refused(&r, error),
                        None => {
                            World::ok(&r);
                            paid[k] += amount;
                            count[k] += 1;
                            total += amount;
                            prop_assert_eq!(settled(&r).len(), usize::from(paid[k] == due));
                        }
                    }
                    let v = w.invoice(&ids[k]);
                    prop_assert_eq!(v.paid, paid[k]);
                    prop_assert_eq!(v.payments, count[k]);
                    let state = if paid[k] == due {
                        PAID
                    } else if paid[k] > 0 {
                        PARTIALLY_PAID
                    } else {
                        ISSUED
                    };
                    prop_assert_eq!(v.state, state);
                    prop_assert_eq!(w.settled(&ids[k]), paid[k] == due);
                    prop_assert!(v.paid <= v.due);
                    prop_assert_eq!(w.units(&w.addr(PAYEE)), total);
                    prop_assert_eq!(w.units(&w.addr(BUYER)), 1_000_000 * UNIT - total);
                    prop_assert_eq!(w.units(&w.invoices.to_bytes()), 0);
                }
                for k in 0..2 {
                    let recorded: u128 = (1..=count[k]).map(|n| w.payment(&ids[k], n).1).sum();
                    prop_assert_eq!(recorded, paid[k]);
                }
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let fund = Asset::Fund(w.fund);
    w.allow(BUYER, u128::MAX - 1);
    // The longest metadata location, an expiry and partial payments.
    let mut t = w.terms(fund, 1_000 * UNIT);
    t.uri = format!("https://billing.example/{}", "l".repeat(176));
    assert_eq!(t.uri.len(), 200);
    t.expires_at = Some(t.due_at + DAY_MS);
    t.partial = true;
    let r = w.issue(ISSUER, &t);
    World::ok(&r);
    let issue_cost = r.eu_used;
    let id = w.id_of(ISSUER, &t.reference);
    assert_eq!(w.invoice(&id).uri, t.uri);
    let r = w.pay(BUYER, &id, 400 * UNIT);
    World::ok(&r);
    let part_cost = r.eu_used;
    let r = w.pay(BUYER, &id, 600 * UNIT);
    World::ok(&r);
    assert_eq!(settled(&r).len(), 1);
    let token_cost = r.eu_used;
    let shares = w.shares;
    w.operator(BUYER, true);
    let t = w.terms(Asset::Class(shares, class_id(1)), 400);
    let id = w.issued(&t);
    let r = w.pay(BUYER, &id, 400);
    World::ok(&r);
    let class_cost = r.eu_used;
    let t = w.terms(Asset::Aey, ONE_AEY);
    let id = w.issued(&t);
    let r = w.pay_native(BUYER, Asset::Aey, ONE_AEY, &id);
    World::ok(&r);
    let native_cost = r.eu_used;
    let t = w.terms(fund, UNIT);
    let id = w.issued(&t);
    let r = w.cancel(ISSUER, &id);
    World::ok(&r);
    let cancel_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(INVOICES_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(issue_cost <= 35_000, "issueInvoice: {issue_cost}");
    assert!(part_cost <= 103_000, "payInvoice, part: {part_cost}");
    assert!(token_cost <= 103_000, "payInvoice, settling: {token_cost}");
    assert!(class_cost <= 116_000, "payInvoice, ABS-004: {class_cost}");
    assert!(native_cost <= 42_000, "payInvoiceAey: {native_cost}");
    assert!(cancel_cost <= 24_000, "cancelInvoice: {cancel_cost}");
}
