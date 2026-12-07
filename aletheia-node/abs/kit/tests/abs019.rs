//! ABS-019 Government Revenue, end to end: `Abs019Revenue.arno` with its authorities and roles
//! in an `Abs014InstitutionalRegistry.arno`, collections allocated to accounts of an
//! `Abs017Treasury.arno`, items in AEY, ALnT and an ABS-001 asset, all compiled by the real
//! compiler and driven by signed transactions on a devnet running protocol version 4.
//! Authorities, payers and references are synthetic. Test names map to the conformance
//! requirements in docs/abs/standards/ABS-019.md.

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

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
/// Assessor of the revenue authority; also holds its approver role.
const ASSESSOR: usize = 4;
/// Approvers of the revenue authority are accounts APPROVER .. APPROVER + 15.
const APPROVER: usize = 5;
const PAYER: usize = 21;
const PAYER_2: usize = 22;
const OUTSIDER: usize = 23;
/// Holds 1,000,000 units of the ABS-001 asset.
const DONOR: usize = 24;
/// Assessor of the customs authority.
const CUSTOMS: usize = 25;
/// Issuers of the ABS-001 asset.
const I1: usize = 26;
const I2: usize = 27;
const I3: usize = 28;
const ACCOUNTS: usize = 29;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;
const YEAR: u32 = 2027;

const AEY: u16 = 0;
const ALNT: u16 = 1;
const FUNGIBLE: u16 = 2;

const TAX: u16 = 0;
const FINE: u16 = 4;

const ASSESSED: u16 = 0;
const PARTIALLY_PAID: u16 = 1;
const PAID: u16 = 2;
const REFUNDED: u16 = 3;
const WRITTEN_OFF: u16 = 4;

const WRITE_OFF: u16 = 0;
const REFUND: u16 = 1;

const REVENUE_SOURCE: &str = "contracts/standards/abs-019-government-revenue/Abs019Revenue.arno";
const TREASURY_SOURCE: &str = "contracts/standards/abs-017-public-treasury/Abs017Treasury.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const FUND_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";

fn approver(k: usize) -> usize {
    APPROVER + k
}

fn role(name: &str) -> [u8; 32] {
    blake3_text(&format!("abs.role.revenue.{name}"))
}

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

fn revenue_args(
    governors: &[[u8; 20]],
    registry: &[u8; 20],
    treasury: &[u8; 20],
    m: u8,
) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, governors);
    e.u8(2)
        .u64(WINDOW)
        .address(registry)
        .address(treasury)
        .u8(m);
    e.finish()
}

/// An ABS-001 asset; the donor holds 1,000,000 units.
fn fund_args(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Savings Note").text("ASN").u8(6).nothing();
    e.boolean(true).boolean(false).boolean(true).boolean(true);
    e.nothing();
    members(&mut e, &[addr(net, G1), addr(net, G2), addr(net, G3)]);
    e.u8(2);
    members(&mut e, &[addr(net, I1), addr(net, I2), addr(net, I3)]);
    e.u8(2).u64(WINDOW).u64(7 * DAY_MS);
    e.count(1).address(&addr(net, DONOR)).u128(1_000_000 * UNIT);
    e.nothing();
    e.finish()
}

#[derive(Clone, Copy, Debug, PartialEq)]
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

#[derive(Clone, Debug)]
struct Rule {
    code: [u8; 32],
    authority: [u8; 32],
    asset: Asset,
    shares: Vec<([u8; 32], u16)>,
    hold: u64,
    basis: [u8; 32],
}

impl Rule {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.code).hash(&self.authority);
        self.asset.encode(&mut e);
        e.count(self.shares.len());
        for (account, bps) in &self.shares {
            e.hash(account).u16(*bps);
        }
        e.u64(self.hold)
            .hash(&self.basis)
            .text("https://law.example/revenue-act")
            .text("abs.source/v1");
        e.finish()
    }
}

#[derive(Clone, Debug)]
struct Assessment {
    authority: [u8; 32],
    reference: [u8; 32],
    class: u16,
    period: u32,
    payer: [u8; 32],
    amount: u128,
    rule: [u8; 32],
    due: u64,
    invoice: Option<[u8; 32]>,
    basis: [u8; 32],
}

impl Assessment {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.authority)
            .hash(&self.reference)
            .variant(self.class)
            .u32(self.period)
            .hash(&self.payer)
            .u128(self.amount)
            .hash(&self.rule)
            .u64(self.due);
        match self.invoice {
            Some(i) => e.some().hash(&i),
            None => e.nothing(),
        };
        e.hash(&self.basis)
            .text("https://law.example/income-tax")
            .text("abs.source/v1");
        e.finish()
    }
}

fn decision(item: &[u8; 32], kind: u16, amount: u128, recipient: &[u8; 20], reason: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(item).variant(kind).u128(amount).address(recipient);
    cite(&mut e, reason);
    e.finish()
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
    fn done(&self) {
        assert_eq!(self.at, self.b.len());
    }
}

#[derive(Debug)]
struct Item {
    authority: [u8; 32],
    class: u16,
    period: u32,
    payer: [u8; 32],
    amount: u128,
    kind: u16,
    rule: [u8; 32],
    invoice: Option<[u8; 32]>,
    assessor: [u8; 20],
    paid: u128,
    allocated: u128,
    refunded: u128,
    written_off: u128,
    status: u16,
}

fn item(b: &[u8]) -> Item {
    let mut r = Reader { b, at: 0 };
    let authority = r.hash();
    r.hash();
    let class = r.u16();
    let period = r.u32();
    let payer = r.hash();
    let amount = r.u128();
    let kind = r.u16();
    r.address();
    let rule = r.hash();
    let invoice = if r.u8() == 1 { Some(r.hash()) } else { None };
    let assessor = r.address();
    r.u64();
    r.u64();
    let paid = r.u128();
    let allocated = r.u128();
    let refunded = r.u128();
    let written_off = r.u128();
    r.u64();
    let status = r.u16();
    r.done();
    Item {
        authority,
        class,
        period,
        payer,
        amount,
        kind,
        rule,
        invoice,
        assessor,
        paid,
        allocated,
        refunded,
        written_off,
        status,
    }
}

/// (assessed, collected, allocated, held, refunded, written off, items).
type Report = (u128, u128, u128, u128, u128, u128, u32);

fn report(b: &[u8]) -> Report {
    let mut r = Reader { b, at: 0 };
    let out = (
        r.u128(),
        r.u128(),
        r.u128(),
        r.u128(),
        r.u128(),
        r.u128(),
        r.u32(),
    );
    r.done();
    out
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
    net: Devnet,
    revenue: Address,
    package: Package,
    registry: Address,
    treasury: Address,
    fund: Address,
    fund_package: Package,
    /// The revenue authority: ASSESSOR and sixteen approvers.
    rev: [u8; 32],
    /// The customs authority: CUSTOMS assesses.
    cus: [u8; 32],
    /// Ministries owning the treasury accounts.
    mof: [u8; 32],
    moh: [u8; 32],
    /// ABS-017 accounts: MOF and MOH in AEY, MOF in ALnT, MOF in the ABS-001 asset.
    mof_aey: [u8; 32],
    moh_aey: [u8; 32],
    mof_alnt: [u8; 32],
    mof_fund: [u8; 32],
    reference: u64,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors: Vec<[u8; 20]> = [G1, G2, G3].iter().map(|i| addr(&net, *i)).collect();
    let mut registrars = Encoder::new();
    members(&mut registrars, &governors);
    registrars.u8(2).u64(WINDOW).u64(12);
    let (registry, _) = support::deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        registrars.finish(),
    )
    .unwrap();
    let mut treasury_args = Encoder::new();
    members(&mut treasury_args, &governors);
    treasury_args
        .u8(2)
        .u64(WINDOW)
        .address(&registry.to_bytes());
    let (treasury, _) = support::deploy(
        &mut net,
        &support::source(TREASURY_SOURCE),
        treasury_args.finish(),
    )
    .unwrap();
    let (revenue, package) = support::deploy(
        &mut net,
        &support::source(REVENUE_SOURCE),
        revenue_args(&governors, &registry.to_bytes(), &treasury.to_bytes(), 2),
    )
    .unwrap();
    let args = fund_args(&net);
    let (fund, fund_package) =
        support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    let mut w = World {
        net,
        revenue,
        package,
        registry,
        treasury,
        fund,
        fund_package,
        rev: [0; 32],
        cus: [0; 32],
        mof: [0; 32],
        moh: [0; 32],
        mof_aey: [0; 32],
        moh_aey: [0; 32],
        mof_alnt: [0; 32],
        mof_fund: [0; 32],
        reference: 0,
    };
    let mut reps = vec![(ASSESSOR, role("assessor")), (ASSESSOR, role("approver"))];
    for k in 0..16 {
        reps.push((approver(k), role("approver")));
    }
    w.rev = w.institution("REV", &reps);
    w.cus = w.institution("CUS", &[(CUSTOMS, role("assessor"))]);
    w.mof = w.institution("MOF", &[]);
    w.moh = w.institution("MOH", &[]);
    let (mof, moh) = (w.mof, w.moh);
    w.mof_aey = w.open_account(&mof, "consolidated", Asset::Aey);
    w.moh_aey = w.open_account(&moh, "health", Asset::Aey);
    w.mof_alnt = w.open_account(&mof, "consolidated", Asset::Alnt);
    w.mof_fund = w.open_account(&mof, "consolidated", Asset::Fund(fund));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.revenue;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.revenue, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.revenue, routine, args);
        support::error_name(&self.package, Some(&self.revenue), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.revenue), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x5A; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    fn action_at(&self, at: Address, kind: &str, params: &[u8], reference: &[u8; 32]) -> [u8; 32] {
        let epoch = u64::from_le_bytes(
            support::view(&self.net, at, "governorEpoch", Vec::new())
                .try_into()
                .unwrap_or(1u64.to_le_bytes()),
        );
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(reference);
        hash_of(&e.finish())
    }

    /// G1 and G2 approve at `at`; G3 carries it out.
    fn governed_at(&mut self, at: Address, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let reference = self.next_reference();
        let action = self.action_at(at, kind, params, &reference);
        for who in [G1, G2] {
            World::ok(&support::call(
                &mut self.net,
                who,
                at,
                "approve",
                action.to_vec(),
            ));
        }
        support::call(&mut self.net, G3, at, routine, cat(&[params, &reference]))
    }

    /// An ABS-014 change through its registrars (the same three accounts).
    fn registrars(&mut self, kind: &str, routine: &str, params: &[u8]) {
        let reference = self.next_reference();
        let mut a = Encoder::new();
        a.text(kind)
            .u32(CHAIN_ID)
            .address(&self.registry.to_bytes())
            .u64(1)
            .hash(&hash_of(params))
            .hash(&reference);
        let action = hash_of(&a.finish());
        let registry = self.registry;
        for who in [G1, G2] {
            World::ok(&support::call(
                &mut self.net,
                who,
                registry,
                "approve",
                action.to_vec(),
            ));
        }
        World::ok(&support::call(
            &mut self.net,
            G3,
            registry,
            routine,
            cat(&[params, &reference]),
        ));
    }

    fn institution(&mut self, short: &str, reps: &[(usize, [u8; 32])]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(&format!("Office {short}"))
            .text(short)
            .variant(0)
            .nothing();
        cite(&mut e, 80);
        e.count(1).fixed(&[31; 32]);
        e.u8(1).count(reps.len() + 1);
        e.address(&self.addr(G1))
            .hash(&blake3_text("abs.role.institution.keys"))
            .u64(0)
            .nothing();
        for (who, r) in reps {
            e.address(&self.addr(*who)).hash(r).u64(0).nothing();
        }
        let params = e.finish();
        self.registrars("abs014.register", "register", &params);
        support::view(
            &self.net,
            self.registry,
            "institutionId",
            Encoder::new().text(short).finish(),
        )
        .try_into()
        .unwrap()
    }

    fn dismiss(&mut self, who: usize, r: [u8; 32]) {
        let mut e = Encoder::new();
        e.hash(&self.rev).address(&self.addr(who)).hash(&r);
        cite(&mut e, 82);
        self.registrars(
            "abs014.removeRepresentative",
            "removeRepresentative",
            &e.finish(),
        );
    }

    fn open_account(&mut self, owner: &[u8; 32], name: &str, asset: Asset) -> [u8; 32] {
        let account_code = blake3_text(&format!("{name}/{asset:?}"));
        let mut e = Encoder::new();
        e.hash(owner).hash(&account_code);
        asset.encode(&mut e);
        e.u8(2).u64(DAY_MS);
        cite(&mut e, 40);
        let at = self.treasury;
        World::ok(&self.governed_at(at, "abs017.openAccount", "openAccount", &e.finish()));
        let mut k = Encoder::new();
        k.text("abs017.account")
            .u32(CHAIN_ID)
            .address(&self.treasury.to_bytes())
            .hash(owner)
            .hash(&account_code);
        hash_of(&k.finish())
    }

    /// An ABS-017 account's balance.
    fn treasury_balance(&self, account: &[u8; 32]) -> u128 {
        let b = support::view(&self.net, self.treasury, "accountOf", account.to_vec());
        u128::from_le_bytes(b[95..111].try_into().unwrap())
    }

    fn rule(&mut self, asset: Asset, shares: &[([u8; 32], u16)], hold: u64) -> Rule {
        let code = self.next_reference();
        Rule {
            code,
            authority: self.rev,
            asset,
            shares: shares.to_vec(),
            hold,
            basis: [44; 32],
        }
    }

    fn rule_id(&self, code: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs019.rule")
            .u32(CHAIN_ID)
            .address(&self.revenue.to_bytes())
            .hash(code);
        hash_of(&e.finish())
    }

    fn define(&mut self, r: &Rule) -> Receipt {
        let at = self.revenue;
        self.governed_at(at, "abs019.defineRule", "defineRule", &r.encode())
    }

    fn defined(&mut self, r: &Rule) -> [u8; 32] {
        World::ok(&self.define(r));
        self.rule_id(&r.code)
    }

    /// The standard AEY rule: 70% to the finance ministry, 30% to health, held a day.
    fn aey_rule(&mut self) -> [u8; 32] {
        let shares = [(self.mof_aey, 7000), (self.moh_aey, 3000)];
        let r = self.rule(Asset::Aey, &shares, DAY_MS);
        self.defined(&r)
    }

    fn assessment(&mut self, rule: &[u8; 32], amount: u128) -> Assessment {
        Assessment {
            authority: self.rev,
            reference: self.next_reference(),
            class: TAX,
            period: YEAR,
            payer: [61; 32],
            amount,
            rule: *rule,
            due: next_block_ms(&self.net) + 30 * DAY_MS,
            invoice: None,
            basis: [45; 32],
        }
    }

    fn item_id(&self, authority: &[u8; 32], reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs019.item")
            .u32(CHAIN_ID)
            .address(&self.revenue.to_bytes())
            .hash(authority)
            .hash(reference);
        hash_of(&e.finish())
    }

    fn assess(&mut self, from: usize, a: &Assessment) -> Receipt {
        self.call(from, "assess", a.encode())
    }

    fn assessed(&mut self, rule: &[u8; 32], amount: u128) -> [u8; 32] {
        let a = self.assessment(rule, amount);
        World::ok(&self.assess(ASSESSOR, &a));
        self.item_id(&a.authority, &a.reference)
    }

    fn item(&self, id: &[u8; 32]) -> Item {
        item(&self.view("itemOf", id.to_vec()))
    }

    fn report(&self, class: u16) -> Report {
        let mut e = Encoder::new();
        e.hash(&self.rev).variant(class).u32(YEAR);
        report(&self.view("report", e.finish()))
    }

    fn outstanding(&self, id: &[u8; 32]) -> u128 {
        u128::from_le_bytes(self.view("outstandingOf", id.to_vec()).try_into().unwrap())
    }

    fn ledger(&self, id: &[u8; 32], payer: usize) -> (u128, u128) {
        let b = self.view("payerLedgerOf", cat(&[id, &self.addr(payer)]));
        let mut r = Reader { b: &b, at: 0 };
        let out = (r.u128(), r.u128());
        r.done();
        out
    }

    fn submit(&mut self, from: usize, routine: &str, args: Vec<u8>, attach: Attachment) -> Receipt {
        let at = self.revenue;
        support::submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: at,
                routine: routine.to_owned(),
                args,
                attach: Some(attach),
            })),
        )
    }

    fn pay_aey(&mut self, from: usize, id: &[u8; 32], amount: u128) -> Receipt {
        self.submit(
            from,
            "payAey",
            id.to_vec(),
            Attachment {
                asset: AssetId::AEY,
                amount,
            },
        )
    }

    fn pay_units(&mut self, id: &[u8; 32], amount: u128) -> Receipt {
        self.call(DONOR, "pay", cat(&[id, &amount.to_le_bytes()]))
    }

    fn allowance(&self, holder: &[u8; 20], spender: &[u8; 20]) -> u128 {
        u128::from_le_bytes(
            support::view(&self.net, self.fund, "allowance", cat(&[holder, spender]))
                .try_into()
                .unwrap(),
        )
    }

    fn allow(&mut self, amount: u128) {
        let revenue = self.revenue.to_bytes();
        let current = self.allowance(&self.addr(DONOR), &revenue);
        let mut e = Encoder::new();
        e.address(&revenue).u128(current).u128(amount);
        let fund = self.fund;
        World::ok(&support::call(
            &mut self.net,
            DONOR,
            fund,
            "approveSpender",
            e.finish(),
        ));
    }

    fn allocate(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "allocate", id.to_vec())
    }

    fn approve_decision(&mut self, from: usize, d: &[u8]) -> Receipt {
        self.call(from, "approveDecision", d.to_vec())
    }

    fn execute_decision(&mut self, from: usize, d: &[u8]) -> Receipt {
        self.call(from, "executeDecision", d.to_vec())
    }

    /// Approvers 0 and 1 approve; OUTSIDER carries it out.
    fn decide(&mut self, d: &[u8]) -> Receipt {
        for k in 0..2 {
            World::ok(&self.approve_decision(approver(k), d));
        }
        self.execute_decision(OUTSIDER, d)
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

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }
}

type RuleEdit = Box<dyn Fn(&mut Rule)>;
type AssessmentEdit = Box<dyn Fn(&mut Assessment)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 19, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(19)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 19, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(w.view("assessorRole", Vec::new()), role("assessor"));
    assert_eq!(w.view("approverRole", Vec::new()), role("approver"));
    assert_eq!(w.view("decisionThresholdOf", Vec::new()), vec![2]);
    assert_eq!(w.view("treasuryAddress", Vec::new()), w.treasury.to_bytes());
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes()
    );
    assert_eq!(
        w.view("itemIdOf", cat(&[&w.rev, &[3; 32]])),
        w.item_id(&w.rev, &[3; 32]).to_vec()
    );
    assert_eq!(
        w.view("ruleIdOf", vec![3; 32]),
        w.rule_id(&[3; 32]).to_vec()
    );
    assert_eq!(w.view_error("itemOf", vec![1; 32]), "NotFound");
    assert_eq!(w.view_error("ruleOf", vec![1; 32]), "NotFound");
    // Deployment settings are checked.
    let source = support::source(REVENUE_SOURCE);
    let g = w.addr(G1);
    let h = w.addr(G2);
    let registry = w.registry.to_bytes();
    let treasury = w.treasury.to_bytes();
    for (args, wanted) in [
        (
            revenue_args(&[g, h], &registry, &treasury, 1),
            "InvalidInput",
        ),
        (
            revenue_args(&[g, h], &registry, &treasury, 17),
            "InvalidInput",
        ),
        (revenue_args(&[g, h], &registry, &[0; 20], 2), "ZeroAddress"),
        (revenue_args(&[g, h], &[0; 20], &treasury, 2), "ZeroAddress"),
        (
            revenue_args(&[g, g], &registry, &treasury, 2),
            "AlreadyExists",
        ),
    ] {
        let r = support::deploy(&mut w.net, &source, args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

#[test]
fn c02_the_governors_define_fixed_allocation_rules_to_treasury_accounts() {
    let mut w = world();
    let good = w.rule(Asset::Aey, &[(w.mof_aey, 7000), (w.moh_aey, 3000)], DAY_MS);
    let mof_aey = w.mof_aey;
    let mof_alnt = w.mof_alnt;
    let cases: Vec<(RuleEdit, &str)> = vec![
        (Box::new(|r| r.code = [0; 32]), "InvalidInput"),
        (Box::new(|r| r.authority = [0; 32]), "InvalidInput"),
        (Box::new(|r| r.basis = [0; 32]), "InvalidInput"),
        (
            Box::new(|r| r.asset = Asset::Fund(Address::from_bytes([0; 20]))),
            "ZeroAddress",
        ),
        (Box::new(|r| r.hold = 91 * DAY_MS), "InvalidInput"),
        (Box::new(|r| r.shares.clear()), "InvalidInput"),
        (Box::new(|r| r.shares[1].1 = 0), "InvalidInput"),
        (Box::new(|r| r.shares[1].1 = 2999), "InvalidInput"),
        (Box::new(|r| r.shares[1].0 = [9; 32]), "NotFound"),
        (Box::new(move |r| r.shares[1].0 = mof_alnt), "InvalidInput"),
        (Box::new(move |r| r.shares[1].0 = mof_aey), "AlreadyExists"),
        (Box::new(|r| r.asset = Asset::Alnt), "InvalidInput"),
    ];
    for (edit, wanted) in cases {
        let mut r = good.clone();
        edit(&mut r);
        let receipt = w.define(&r);
        w.refused(&receipt, wanted);
    }
    // A native rule names no asset contract.
    let mut bad = good.encode();
    bad[66..86].copy_from_slice(&w.fund.to_bytes());
    let at = w.revenue;
    let r = w.governed_at(at, "abs019.defineRule", "defineRule", &bad);
    w.refused(&r, "InvalidInput");
    let r = w.call(G1, "defineRule", cat(&[&good.encode(), &[1; 32]]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(OUTSIDER, "defineRule", cat(&[&good.encode(), &[1; 32]]));
    w.refused(&r, "Unauthorized");

    let r = w.define(&good);
    World::ok(&r);
    let id = w.rule_id(&good.code);
    let defined = event_named(&r, "RuleDefined");
    assert_eq!(&defined[0][10..42], &id);
    assert_eq!(&defined[0][70..102], &w.rev);
    let stored = w.view("ruleOf", id.to_vec());
    let mut expect = Encoder::new();
    expect.hash(&w.rev);
    Asset::Aey.encode(&mut expect);
    expect
        .count(2)
        .hash(&w.mof_aey)
        .u16(7000)
        .hash(&w.moh_aey)
        .u16(3000)
        .u64(DAY_MS)
        .boolean(true);
    assert_eq!(stored, expect.finish());
    let r = w.define(&good);
    w.refused(&r, "AlreadyExists");

    // Retiring stops new assessments; it happens once.
    let mut retirement = Encoder::new();
    retirement.hash(&id);
    cite(&mut retirement, 46);
    let retirement = retirement.finish();
    let r = w.governed_at(at, "abs019.retireRule", "retireRule", &retirement);
    World::ok(&r);
    assert_eq!(event_named(&r, "AllocationRuleRetired").len(), 1);
    let a = w.assessment(&id, 100);
    let r = w.assess(ASSESSOR, &a);
    w.refused(&r, "RuleRetired");
    let r = w.governed_at(at, "abs019.retireRule", "retireRule", &retirement);
    w.refused(&r, "RuleRetired");
}

#[test]
fn c03_assessors_assess_and_anyone_pays_up_to_the_outstanding_amount() {
    let mut w = world();
    let rule = w.aey_rule();
    let good = w.assessment(&rule, 10 * ONE_AEY);
    // A rule of another authority is not for this one.
    let shares = [(w.mof_aey, 10000)];
    let mut customs = w.rule(Asset::Aey, &shares, 0);
    customs.authority = w.cus;
    let customs_rule = w.defined(&customs);
    let cases: Vec<(AssessmentEdit, &str)> = vec![
        (Box::new(|a| a.reference = [0; 32]), "InvalidInput"),
        (Box::new(|a| a.payer = [0; 32]), "InvalidInput"),
        (Box::new(|a| a.period = 0), "InvalidInput"),
        (Box::new(|a| a.amount = 0), "ZeroAmount"),
        (Box::new(|a| a.basis = [0; 32]), "InvalidInput"),
        (Box::new(|a| a.due = 1), "InvalidInput"),
        (Box::new(|a| a.invoice = Some([0; 32])), "InvalidInput"),
        (Box::new(|a| a.rule = [9; 32]), "NotFound"),
        (Box::new(move |a| a.rule = customs_rule), "InvalidInput"),
    ];
    for (edit, wanted) in cases {
        let mut a = good.clone();
        edit(&mut a);
        let r = w.assess(ASSESSOR, &a);
        w.refused(&r, wanted);
    }
    for who in [approver(0), OUTSIDER, CUSTOMS] {
        let r = w.assess(who, &good);
        w.refused(&r, "RoleMissing");
    }
    let mut invoiced = good.clone();
    invoiced.invoice = Some([47; 32]);
    let r = w.assess(ASSESSOR, &invoiced);
    World::ok(&r);
    let id = w.item_id(&w.rev, &good.reference);
    let assessed = event_named(&r, "RevenueAssessed");
    assert_eq!(&assessed[0][10..42], &id);
    assert_eq!(&assessed[0][70..102], &w.rev);
    assert_eq!(&assessed[0][108..140], &[61; 32]);
    let it = w.item(&id);
    assert_eq!((it.authority, it.class, it.period), (w.rev, TAX, YEAR));
    assert_eq!(
        (it.payer, it.amount, it.kind),
        ([61; 32], 10 * ONE_AEY, AEY)
    );
    assert_eq!((it.rule, it.invoice), (rule, Some([47; 32])));
    assert_eq!((it.assessor, it.status), (w.addr(ASSESSOR), ASSESSED));
    let r = w.assess(ASSESSOR, &good);
    w.refused(&r, "AlreadyExists");
    assert_eq!(w.outstanding(&id), 10 * ONE_AEY);

    // Anyone pays, in part, never more than is outstanding, only in the item's asset.
    let r = w.pay_aey(PAYER, &id, 6 * ONE_AEY);
    World::ok(&r);
    let paid = event_named(&r, "RevenuePaid");
    assert_eq!(&paid[0][42..62], &w.addr(PAYER));
    assert_eq!(&paid[0][86..102], &(6 * ONE_AEY).to_le_bytes());
    assert_eq!(&paid[0][102..104], &PARTIALLY_PAID.to_le_bytes());
    let r = w.pay_aey(PAYER_2, &id, 4 * ONE_AEY + 1);
    w.refused(&r, "AmountExceedsOutstanding");
    let r = w.submit(
        PAYER_2,
        "payAlnt",
        id.to_vec(),
        Attachment {
            asset: AssetId::ALNT,
            amount: 1,
        },
    );
    w.refused(&r, "InvalidInput");
    let r = w.pay_units(&id, 1);
    w.refused(&r, "InvalidInput");
    World::ok(&w.pay_aey(PAYER_2, &id, 4 * ONE_AEY));
    let it = w.item(&id);
    assert_eq!((it.paid, it.status), (10 * ONE_AEY, PAID));
    assert_eq!(w.outstanding(&id), 0);
    assert_eq!(w.ledger(&id, PAYER), (6 * ONE_AEY, 0));
    assert_eq!(w.ledger(&id, PAYER_2), (4 * ONE_AEY, 0));
    assert_eq!(
        w.native_of(&w.revenue.to_bytes(), AssetId::AEY),
        10 * ONE_AEY
    );
    let r = w.pay_aey(PAYER, &id, 1);
    w.refused(&r, "InvalidState");
    assert_eq!(
        w.report(TAX),
        (10 * ONE_AEY, 10 * ONE_AEY, 0, 10 * ONE_AEY, 0, 0, 1)
    );
    assert_eq!(w.report(FINE), (0, 0, 0, 0, 0, 0, 0));
}

#[test]
fn c04_held_collections_are_allocated_by_share_after_the_hold() {
    let mut w = world();
    let rule = w.aey_rule();
    let id = w.assessed(&rule, 1001);
    let r = w.allocate(OUTSIDER, &id);
    w.refused(&r, "NothingToAllocate");
    World::ok(&w.pay_aey(PAYER, &id, 1001));
    let r = w.allocate(OUTSIDER, &id);
    w.refused(&r, "TimelockActive");
    let r = w.allocate(OUTSIDER, &[9; 32]);
    w.refused(&r, "NotFound");
    w.wait_until(next_block_ms(&w.net) + DAY_MS);
    let r = w.allocate(OUTSIDER, &id);
    World::ok(&r);
    let allocated = event_named(&r, "RevenueAllocated");
    assert_eq!(&allocated[0][70..86], &1001u128.to_le_bytes());
    // 70% of 1001 is 700.7 and 30% is 300.3: the first share takes the remainder.
    assert_eq!(w.treasury_balance(&w.mof_aey), 701);
    assert_eq!(w.treasury_balance(&w.moh_aey), 300);
    assert_eq!(w.native_of(&w.treasury.to_bytes(), AssetId::AEY), 1001);
    assert_eq!(w.native_of(&w.revenue.to_bytes(), AssetId::AEY), 0);
    assert_eq!(w.item(&id).allocated, 1001);
    assert_eq!(w.report(TAX), (1001, 1001, 1001, 0, 0, 0, 1));
    let r = w.allocate(OUTSIDER, &id);
    w.refused(&r, "NothingToAllocate");

    // ALnT revenue reaches an ALnT account.
    let shares = [(w.mof_alnt, 10000)];
    let alnt_rule = w.rule(Asset::Alnt, &shares, 0);
    let alnt_rule = w.defined(&alnt_rule);
    let id = w.assessed(&alnt_rule, 5 * ONE_ALNT);
    World::ok(&w.submit(
        PAYER,
        "payAlnt",
        id.to_vec(),
        Attachment {
            asset: AssetId::ALNT,
            amount: 5 * ONE_ALNT,
        },
    ));
    World::ok(&w.allocate(OUTSIDER, &id));
    assert_eq!(w.treasury_balance(&w.mof_alnt), 5 * ONE_ALNT);
}

#[test]
fn c05_write_offs_need_approvers_other_than_the_assessor() {
    let mut w = world();
    let rule = w.aey_rule();
    let id = w.assessed(&rule, 10 * ONE_AEY);
    World::ok(&w.pay_aey(PAYER, &id, 3 * ONE_AEY));
    let zero = [0; 20];
    let d = decision(&id, WRITE_OFF, 7 * ONE_AEY, &zero, 50);
    let r = w.approve_decision(OUTSIDER, &d);
    w.refused(&r, "RoleMissing");
    let r = w.approve_decision(ASSESSOR, &d);
    w.refused(&r, "Unauthorized");
    for bad in [
        decision(&id, WRITE_OFF, 6 * ONE_AEY, &zero, 50),
        decision(&id, WRITE_OFF, 7 * ONE_AEY, &w.addr(PAYER), 50),
        decision(&id, WRITE_OFF, 7 * ONE_AEY, &zero, 0),
    ] {
        let r = w.approve_decision(approver(0), &bad);
        w.refused(&r, "InvalidInput");
    }
    let r = w.approve_decision(approver(0), &d);
    World::ok(&r);
    let approved = event_named(&r, "DecisionApproved");
    assert_eq!(&approved[0][70..102], &hash_of(&d));
    assert_eq!(&approved[0][102..104], &WRITE_OFF.to_le_bytes());
    assert_eq!(approved[0][104], 1);
    let r = w.approve_decision(approver(0), &d);
    w.refused(&r, "AlreadyExists");
    let r = w.execute_decision(OUTSIDER, &d);
    w.refused(&r, "ThresholdNotMet");
    World::ok(&w.approve_decision(approver(1), &d));
    // An approver dismissed before execution no longer counts.
    w.dismiss(approver(1), role("approver"));
    let r = w.execute_decision(OUTSIDER, &d);
    w.refused(&r, "ThresholdNotMet");
    World::ok(&w.approve_decision(approver(2), &d));
    let r = w.execute_decision(OUTSIDER, &d);
    World::ok(&r);
    let written = event_named(&r, "RevenueWrittenOff");
    assert_eq!(&written[0][70..86], &(7 * ONE_AEY).to_le_bytes());
    assert_eq!(written[0][86], 2);
    assert_eq!(&written[0][87..119], &[50; 32]);
    let it = w.item(&id);
    assert_eq!((it.written_off, it.status), (7 * ONE_AEY, WRITTEN_OFF));
    assert_eq!(w.outstanding(&id), 0);
    let r = w.execute_decision(OUTSIDER, &d);
    w.refused(&r, "InvalidState");
    let r = w.pay_aey(PAYER, &id, ONE_AEY);
    w.refused(&r, "InvalidState");
    // What was paid before the write-off is still allocated.
    w.wait_until(next_block_ms(&w.net) + DAY_MS);
    World::ok(&w.allocate(OUTSIDER, &id));
    assert_eq!(
        w.report(TAX),
        (10 * ONE_AEY, 3 * ONE_AEY, 3 * ONE_AEY, 0, 0, 7 * ONE_AEY, 1)
    );
    // A paid item has nothing to write off.
    let paid = w.assessed(&rule, ONE_AEY);
    World::ok(&w.pay_aey(PAYER, &paid, ONE_AEY));
    let r = w.approve_decision(approver(0), &decision(&paid, WRITE_OFF, 1, &zero, 50));
    w.refused(&r, "InvalidState");
}

#[test]
fn c06_refunds_go_back_to_payers_from_what_is_still_held() {
    let mut w = world();
    let rule = w.aey_rule();
    let id = w.assessed(&rule, 10 * ONE_AEY);
    let r = w.approve_decision(approver(0), &decision(&id, REFUND, 1, &w.addr(PAYER), 51));
    w.refused(&r, "InvalidState");
    World::ok(&w.pay_aey(PAYER, &id, 6 * ONE_AEY));
    World::ok(&w.pay_aey(PAYER_2, &id, 4 * ONE_AEY));
    let payer = w.addr(PAYER);
    let r = w.approve_decision(
        approver(0),
        &decision(&id, REFUND, ONE_AEY, &w.addr(OUTSIDER), 51),
    );
    w.refused(&r, "NotFound");
    let r = w.approve_decision(approver(0), &decision(&id, REFUND, ONE_AEY, &[0; 20], 51));
    w.refused(&r, "ZeroAddress");
    let r = w.approve_decision(
        approver(0),
        &decision(&id, REFUND, 6 * ONE_AEY + 1, &payer, 51),
    );
    w.refused(&r, "RefundExceedsAvailable");
    let d = decision(&id, REFUND, 3 * ONE_AEY, &payer, 51);
    let before = w.native_of(&payer, AssetId::AEY);
    let r = w.decide(&d);
    World::ok(&r);
    let refunded = event_named(&r, "RevenueRefunded");
    assert_eq!(&refunded[0][70..90], &payer);
    assert_eq!(&refunded[0][90..106], &(3 * ONE_AEY).to_le_bytes());
    assert_eq!(w.native_of(&payer, AssetId::AEY), before + 3 * ONE_AEY);
    let it = w.item(&id);
    assert_eq!((it.refunded, it.status), (3 * ONE_AEY, REFUNDED));
    assert_eq!(w.ledger(&id, PAYER), (6 * ONE_AEY, 3 * ONE_AEY));
    // A refund closes the item to payment; further refunds stay possible.
    assert_eq!(w.outstanding(&id), 0);
    let r = w.pay_aey(PAYER, &id, ONE_AEY);
    w.refused(&r, "InvalidState");
    let r = w.execute_decision(OUTSIDER, &d);
    w.refused(&r, "Replay");
    let again = decision(&id, REFUND, 3 * ONE_AEY + 1, &payer, 52);
    let r = w.approve_decision(approver(0), &again);
    w.refused(&r, "RefundExceedsAvailable");
    World::ok(&w.decide(&decision(&id, REFUND, 4 * ONE_AEY, &w.addr(PAYER_2), 53)));
    // Allocated collections are no longer refundable here.
    w.wait_until(next_block_ms(&w.net) + DAY_MS);
    World::ok(&w.allocate(OUTSIDER, &id));
    let r = w.approve_decision(approver(0), &decision(&id, REFUND, 1, &payer, 54));
    w.refused(&r, "RefundExceedsAvailable");
    let (_, collected, allocated, held, refunded, _, _) = w.report(TAX);
    assert_eq!(
        (collected, allocated, held, refunded),
        (10 * ONE_AEY, 3 * ONE_AEY, 0, 7 * ONE_AEY)
    );
    assert_eq!(collected, allocated + held + refunded);
}

#[test]
fn c07_token_revenue_is_paid_by_allowance_and_allocated_through_the_treasury() {
    let mut w = world();
    let fund = w.fund;
    let shares = [(w.mof_fund, 10000)];
    let r = w.rule(Asset::Fund(fund), &shares, 0);
    let rule = w.defined(&r);
    let id = w.assessed(&rule, 1_000 * UNIT);
    let r = w.pay_units(&id, 400 * UNIT);
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    let refusal = Refusal::decode(&r.return_data).unwrap();
    assert_eq!(
        refusal.error(&w.fund_package).unwrap().name,
        "InsufficientAllowance"
    );
    assert_eq!(w.item(&id).paid, 0);
    w.allow(u128::MAX - 1);
    let r = w.pay_units(&id, 0);
    w.refused(&r, "ZeroAmount");
    World::ok(&w.pay_units(&id, 400 * UNIT));
    assert_eq!(w.units(&w.revenue.to_bytes()), 400 * UNIT);
    let r = w.pay_aey(PAYER, &id, 1);
    w.refused(&r, "InvalidInput");
    // A refund by transfer, then allocation of the rest through the treasury.
    World::ok(&w.decide(&decision(&id, REFUND, 100 * UNIT, &w.addr(DONOR), 55)));
    assert_eq!(w.units(&w.addr(DONOR)), 1_000_000 * UNIT - 300 * UNIT);
    let r = w.allocate(OUTSIDER, &id);
    World::ok(&r);
    assert_eq!(w.treasury_balance(&w.mof_fund), 300 * UNIT);
    assert_eq!(w.units(&w.treasury.to_bytes()), 300 * UNIT);
    assert_eq!(w.units(&w.revenue.to_bytes()), 0);
    assert_eq!(
        w.allowance(&w.revenue.to_bytes(), &w.treasury.to_bytes()),
        0
    );
}

#[test]
fn c08_random_operations_keep_collected_equal_to_allocated_held_and_refunded() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(19_019),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Steps: an operation, which payer, an amount in whole AEY.
    let step = (0u8..4, 0usize..2, 1u128..6);
    runner
        .run(&proptest::collection::vec(step, 5..12), |steps| {
            let mut w = world();
            let rule = w.aey_rule();
            let amount = 12 * ONE_AEY;
            let id = w.assessed(&rule, amount);
            let payers = [PAYER, PAYER_2];
            let mut paid = [0u128; 2];
            let mut refunded = [0u128; 2];
            let mut allocated = 0u128;
            let mut written_off = 0u128;
            let mut status = ASSESSED;
            let mut reason = 100u8;
            for (op, k, raw) in steps {
                let value = raw * ONE_AEY;
                let total_paid = paid[0] + paid[1];
                let total_refunded = refunded[0] + refunded[1];
                let held = total_paid - allocated - total_refunded;
                let open = status == ASSESSED || status == PARTIALLY_PAID;
                reason += 1;
                match op {
                    0 => {
                        let r = w.pay_aey(payers[k], &id, value);
                        if !open {
                            w.refused(&r, "InvalidState");
                        } else if value > amount - total_paid {
                            w.refused(&r, "AmountExceedsOutstanding");
                        } else {
                            World::ok(&r);
                            paid[k] += value;
                            status = if paid[0] + paid[1] == amount {
                                PAID
                            } else {
                                PARTIALLY_PAID
                            };
                        }
                    }
                    1 => {
                        w.wait_until(next_block_ms(&w.net) + DAY_MS);
                        let r = w.allocate(OUTSIDER, &id);
                        if held == 0 {
                            w.refused(&r, "NothingToAllocate");
                        } else {
                            World::ok(&r);
                            allocated += held;
                        }
                    }
                    2 => {
                        let d = decision(&id, REFUND, value, &w.addr(payers[k]), reason);
                        let r = w.approve_decision(approver(0), &d);
                        if total_paid == 0 {
                            w.refused(&r, "InvalidState");
                        } else if paid[k] == 0 {
                            w.refused(&r, "NotFound");
                        } else if value > paid[k] - refunded[k] || value > held {
                            w.refused(&r, "RefundExceedsAvailable");
                        } else {
                            World::ok(&r);
                            World::ok(&w.approve_decision(approver(1), &d));
                            World::ok(&w.execute_decision(OUTSIDER, &d));
                            refunded[k] += value;
                            status = REFUNDED;
                        }
                    }
                    _ => {
                        let owed = if open { amount - total_paid } else { 0 };
                        let zero = [0; 20];
                        let d = decision(&id, WRITE_OFF, owed.max(1), &zero, reason);
                        let r = w.approve_decision(approver(0), &d);
                        if !open {
                            w.refused(&r, "InvalidState");
                        } else {
                            World::ok(&r);
                            World::ok(&w.approve_decision(approver(1), &d));
                            World::ok(&w.execute_decision(OUTSIDER, &d));
                            written_off = owed;
                            status = WRITTEN_OFF;
                        }
                    }
                }
                let it = w.item(&id);
                let total_paid = paid[0] + paid[1];
                let total_refunded = refunded[0] + refunded[1];
                prop_assert_eq!(it.paid, total_paid);
                prop_assert_eq!(it.allocated, allocated);
                prop_assert_eq!(it.refunded, total_refunded);
                prop_assert_eq!(it.written_off, written_off);
                prop_assert_eq!(it.status, status);
                let rep = w.report(TAX);
                prop_assert_eq!(rep.1, total_paid);
                prop_assert_eq!(rep.1, rep.2 + rep.3 + rep.4);
                prop_assert_eq!(
                    w.native_of(&w.revenue.to_bytes(), AssetId::AEY),
                    total_paid - allocated - total_refunded
                );
                prop_assert_eq!(
                    w.treasury_balance(&w.mof_aey) + w.treasury_balance(&w.moh_aey),
                    allocated
                );
                for (j, who) in payers.iter().enumerate() {
                    if paid[j] > 0 {
                        prop_assert_eq!(w.ledger(&id, *who), (paid[j], refunded[j]));
                    }
                }
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let fund = w.fund;
    let mof = w.mof;
    // Eight accounts per asset for the widest rules.
    let mut native_shares = Vec::new();
    let mut token_shares = Vec::new();
    for k in 0..8 {
        native_shares.push((w.open_account(&mof, &format!("line-{k}"), Asset::Aey), 1250));
        token_shares.push((
            w.open_account(&mof, &format!("line-{k}"), Asset::Fund(fund)),
            1250,
        ));
    }
    let r = w.rule(Asset::Aey, &native_shares, 0);
    let receipt = w.define(&r);
    World::ok(&receipt);
    let define_cost = receipt.eu_used;
    let native_rule = w.rule_id(&r.code);
    let r = w.rule(Asset::Fund(fund), &token_shares, 0);
    let token_rule = w.defined(&r);
    let a = w.assessment(&native_rule, 10 * ONE_AEY);
    let r = w.assess(ASSESSOR, &a);
    World::ok(&r);
    let assess_cost = r.eu_used;
    let id = w.item_id(&a.authority, &a.reference);
    let r = w.pay_aey(PAYER, &id, 10 * ONE_AEY);
    World::ok(&r);
    let pay_native_cost = r.eu_used;
    let r = w.allocate(OUTSIDER, &id);
    World::ok(&r);
    let allocate_native_cost = r.eu_used;
    let token = w.assessed(&token_rule, 1_000 * UNIT);
    w.allow(u128::MAX - 1);
    let r = w.pay_units(&token, 1_000 * UNIT);
    World::ok(&r);
    let pay_token_cost = r.eu_used;
    let r = w.allocate(OUTSIDER, &token);
    World::ok(&r);
    let allocate_token_cost = r.eu_used;
    // A refund with sixteen approvals, every one re-checked.
    let refundable = w.assessed(&native_rule, 10 * ONE_AEY);
    World::ok(&w.pay_aey(PAYER, &refundable, 10 * ONE_AEY));
    let d = decision(&refundable, REFUND, ONE_AEY, &w.addr(PAYER), 56);
    let mut approve_cost = 0;
    for k in 0..16 {
        let r = w.approve_decision(approver(k), &d);
        World::ok(&r);
        approve_cost = approve_cost.max(r.eu_used);
    }
    let r = w.execute_decision(OUTSIDER, &d);
    World::ok(&r);
    assert_eq!(event_named(&r, "RevenueRefunded")[0][106], 16);
    let refund_cost = r.eu_used;
    let open = w.assessed(&native_rule, 10 * ONE_AEY);
    let r = w.decide(&decision(&open, WRITE_OFF, 10 * ONE_AEY, &[0; 20], 57));
    World::ok(&r);
    let write_off_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(REVENUE_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(
        define_cost <= 280_000,
        "defineRule, 8 shares: {define_cost}"
    );
    assert!(assess_cost <= 87_000, "assess: {assess_cost}");
    assert!(pay_native_cost <= 56_000, "payAey: {pay_native_cost}");
    assert!(pay_token_cost <= 119_000, "pay: {pay_token_cost}");
    assert!(
        allocate_native_cost <= 395_000,
        "allocate, AEY, 8: {allocate_native_cost}"
    );
    assert!(
        allocate_token_cost <= 1_426_000,
        "allocate, ABS-001, 8: {allocate_token_cost}"
    );
    assert!(
        approve_cost <= 75_000,
        "approveDecision, 16th: {approve_cost}"
    );
    assert!(
        refund_cost <= 558_000,
        "executeDecision, refund, 16: {refund_cost}"
    );
    assert!(
        write_off_cost <= 116_000,
        "executeDecision, write-off: {write_off_cost}"
    );
}
