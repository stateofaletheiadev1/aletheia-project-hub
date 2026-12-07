//! ABS-017 Public Treasury, end to end: `Abs017Treasury.arno` with its institutions and roles in
//! an `Abs014InstitutionalRegistry.arno`, accounts in AEY, ALnT and an ABS-001 asset, all
//! compiled by the real compiler and driven by signed transactions on a devnet running protocol
//! version 4. Institutions, accounts and references are synthetic. Test names map to the
//! conformance requirements in docs/abs/standards/ABS-017.md.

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
const BUDGET: usize = 4;
const DISBURSER: usize = 5;
const PAYEE: usize = 6;
const DONOR: usize = 7;
const OUTSIDER: usize = 8;
const I1: usize = 9;
const I2: usize = 10;
const I3: usize = 11;
/// Approvers are accounts APPROVER .. APPROVER + 15.
const APPROVER: usize = 12;
const ACCOUNTS: usize = 28;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;
const YEAR: u32 = 2027;

const AEY: u16 = 0;
const ALNT: u16 = 1;
const FUNGIBLE: u16 = 2;

const PROPOSED: u16 = 0;
const EXECUTED: u16 = 1;
const CANCELLED: u16 = 2;

const TREASURY_SOURCE: &str = "contracts/standards/abs-017-public-treasury/Abs017Treasury.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const FUND_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";

fn approver(k: usize) -> usize {
    APPROVER + k
}

fn role(name: &str) -> [u8; 32] {
    blake3_text(&format!("abs.role.treasury.{name}"))
}

fn code(text: &str) -> [u8; 32] {
    blake3_text(text)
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

fn governor_args(governors: &[[u8; 20]], threshold: u8, registry: &[u8; 20]) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, governors);
    e.u8(threshold).u64(WINDOW).address(registry);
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

#[derive(Clone, Debug)]
struct Opening {
    owner: [u8; 32],
    code: [u8; 32],
    asset: Asset,
    threshold: u8,
    timelock: u64,
    basis: [u8; 32],
}

impl Opening {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.owner).hash(&self.code);
        self.asset.encode(&mut e);
        e.u8(self.threshold)
            .u64(self.timelock)
            .hash(&self.basis)
            .text("https://law.example/treasury-act")
            .text("abs.source/v1");
        e.finish()
    }
}

fn allocation(account: &[u8; 32], line: &str, amount: u128, act: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(account).hash(&code(line)).u32(YEAR).u128(amount);
    cite(&mut e, act);
    e.finish()
}

#[derive(Clone, Debug)]
struct Proposal {
    account: [u8; 32],
    line: [u8; 32],
    period: u32,
    payee: [u8; 20],
    amount: u128,
    purpose: [u8; 32],
    reference: [u8; 32],
}

impl Proposal {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.account)
            .hash(&self.line)
            .u32(self.period)
            .address(&self.payee)
            .u128(self.amount)
            .hash(&self.purpose)
            .text("https://treasury.example/vouchers/1")
            .text("abs.voucher/v1")
            .hash(&self.reference);
        e.finish()
    }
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
    fn done(&self) {
        assert_eq!(self.at, self.b.len());
    }
}

#[derive(Debug)]
struct Account {
    owner: [u8; 32],
    code: [u8; 32],
    kind: u16,
    threshold: u8,
    timelock: u64,
    balance: u128,
    reserved: u128,
}

fn account(b: &[u8]) -> Account {
    let mut r = Reader { b, at: 0 };
    let owner = r.hash();
    let code = r.hash();
    let kind = r.u16();
    r.address();
    let threshold = r.u8();
    let timelock = r.u64();
    let balance = r.u128();
    let reserved = r.u128();
    r.u64();
    r.done();
    Account {
        owner,
        code,
        kind,
        threshold,
        timelock,
        balance,
        reserved,
    }
}

#[derive(Debug, PartialEq)]
struct Line {
    code: [u8; 32],
    period: u32,
    appropriation: [u8; 32],
    allocated: u128,
    committed: u128,
    disbursed: u128,
}

fn read_line(r: &mut Reader) -> Line {
    r.hash();
    let code = r.hash();
    let period = r.u32();
    let appropriation = r.hash();
    Line {
        code,
        period,
        appropriation,
        allocated: r.u128(),
        committed: r.u128(),
        disbursed: r.u128(),
    }
}

#[derive(Debug)]
struct Disbursement {
    payee: [u8; 20],
    amount: u128,
    proposer: [u8; 20],
    approvers: Vec<[u8; 20]>,
    ready: Option<u64>,
    expires: u64,
    executed: Option<u64>,
    state: u16,
}

fn disbursement(b: &[u8]) -> Disbursement {
    let mut r = Reader { b, at: 0 };
    r.hash();
    r.hash();
    r.u32();
    let payee = r.address();
    let amount = r.u128();
    r.hash();
    let proposer = r.address();
    let n = r.u32();
    let approvers = (0..n).map(|_| r.address()).collect();
    let ready = if r.optional() { Some(r.u64()) } else { None };
    r.u64();
    let expires = r.u64();
    let executed = if r.optional() { Some(r.u64()) } else { None };
    let state = r.u16();
    r.done();
    Disbursement {
        payee,
        amount,
        proposer,
        approvers,
        ready,
        expires,
        executed,
        state,
    }
}

/// (allocated, committed, disbursed, lines, disbursements).
fn report(b: &[u8]) -> (u128, u128, u128, u32, u32) {
    let mut r = Reader { b, at: 0 };
    let out = (r.u128(), r.u128(), r.u128(), r.u32(), r.u32());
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
    treasury: Address,
    package: Package,
    registry: Address,
    fund: Address,
    fund_package: Package,
    /// Ministry of Finance: BUDGET, DISBURSER (also an approver) and the sixteen approvers.
    mof: [u8; 32],
    /// Ministry of Health: OUTSIDER is its budget officer and approver.
    moh: [u8; 32],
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
    let (treasury, package) = support::deploy(
        &mut net,
        &support::source(TREASURY_SOURCE),
        governor_args(&governors, 2, &registry.to_bytes()),
    )
    .unwrap();
    let args = fund_args(&net);
    let (fund, fund_package) =
        support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    let mut w = World {
        net,
        treasury,
        package,
        registry,
        fund,
        fund_package,
        mof: [0; 32],
        moh: [0; 32],
        reference: 0,
    };
    let mut reps = vec![
        (BUDGET, role("budget-officer")),
        (DISBURSER, role("disbursing-officer")),
        (DISBURSER, role("approver")),
    ];
    for k in 0..16 {
        reps.push((approver(k), role("approver")));
    }
    w.mof = w.institution("MOF", &reps);
    w.moh = w.institution(
        "MOH",
        &[
            (OUTSIDER, role("budget-officer")),
            (OUTSIDER, role("approver")),
        ],
    );
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.treasury;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.treasury, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.treasury, routine, args);
        support::error_name(&self.package, Some(&self.treasury), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.treasury), r),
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
        e.text(&format!("Ministry {short}"))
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

    fn dismiss(&mut self, institution: &[u8; 32], who: usize, r: [u8; 32]) {
        let mut e = Encoder::new();
        e.hash(institution).address(&self.addr(who)).hash(&r);
        cite(&mut e, 82);
        self.registrars(
            "abs014.removeRepresentative",
            "removeRepresentative",
            &e.finish(),
        );
    }

    fn suspend(&mut self, institution: &[u8; 32]) {
        let mut e = Encoder::new();
        e.hash(institution);
        cite(&mut e, 83);
        self.registrars("abs014.suspend", "suspend", &e.finish());
    }

    fn opening(&self, asset: Asset) -> Opening {
        Opening {
            owner: self.mof,
            code: code(&format!("consolidated-fund/{asset:?}")),
            asset,
            threshold: 2,
            timelock: DAY_MS,
            basis: [40; 32],
        }
    }

    fn account_id(&self, owner: &[u8; 32], account_code: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs017.account")
            .u32(CHAIN_ID)
            .address(&self.treasury.to_bytes())
            .hash(owner)
            .hash(account_code);
        hash_of(&e.finish())
    }

    fn open(&mut self, o: &Opening) -> Receipt {
        let at = self.treasury;
        self.governed_at(at, "abs017.openAccount", "openAccount", &o.encode())
    }

    fn opened(&mut self, asset: Asset) -> [u8; 32] {
        let o = self.opening(asset);
        World::ok(&self.open(&o));
        self.account_id(&o.owner, &o.code)
    }

    fn account(&self, id: &[u8; 32]) -> Account {
        account(&self.view("accountOf", id.to_vec()))
    }

    fn line(&self, id: &[u8; 32], name: &str) -> Line {
        let b = self.view("lineOf", cat(&[id, &code(name), &YEAR.to_le_bytes()]));
        let mut r = Reader { b: &b, at: 0 };
        let l = read_line(&mut r);
        r.done();
        l
    }

    fn report(&self, id: &[u8; 32]) -> (u128, u128, u128, u32, u32) {
        report(&self.view("report", cat(&[id, &YEAR.to_le_bytes()])))
    }

    fn submit(&mut self, from: usize, routine: &str, args: Vec<u8>, attach: Attachment) -> Receipt {
        let at = self.treasury;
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

    fn deposit_aey(&mut self, from: usize, id: &[u8; 32], amount: u128) -> Receipt {
        self.submit(
            from,
            "depositAey",
            id.to_vec(),
            Attachment {
                asset: AssetId::AEY,
                amount,
            },
        )
    }

    fn deposit_units(&mut self, id: &[u8; 32], amount: u128) -> Receipt {
        self.call(DONOR, "deposit", cat(&[id, &amount.to_le_bytes()]))
    }

    fn allow(&mut self, amount: u128) {
        let current = u128::from_le_bytes(
            support::view(
                &self.net,
                self.fund,
                "allowance",
                cat(&[&self.addr(DONOR), &self.treasury.to_bytes()]),
            )
            .try_into()
            .unwrap(),
        );
        let mut e = Encoder::new();
        e.address(&self.treasury.to_bytes())
            .u128(current)
            .u128(amount);
        let fund = self.fund;
        World::ok(&support::call(
            &mut self.net,
            DONOR,
            fund,
            "approveSpender",
            e.finish(),
        ));
    }

    fn allocate(&mut self, from: usize, id: &[u8; 32], line: &str, amount: u128) -> Receipt {
        self.call(from, "allocate", allocation(id, line, amount, 41))
    }

    fn proposal(&mut self, id: &[u8; 32], line: &str, amount: u128) -> Proposal {
        Proposal {
            account: *id,
            line: code(line),
            period: YEAR,
            payee: self.addr(PAYEE),
            amount,
            purpose: [42; 32],
            reference: self.next_reference(),
        }
    }

    fn disbursement_id(&self, account: &[u8; 32], reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs017.disbursement")
            .u32(CHAIN_ID)
            .address(&self.treasury.to_bytes())
            .hash(account)
            .hash(reference);
        hash_of(&e.finish())
    }

    fn propose(&mut self, from: usize, p: &Proposal) -> Receipt {
        self.call(from, "proposeDisbursement", p.encode())
    }

    fn proposed(&mut self, p: &Proposal) -> [u8; 32] {
        World::ok(&self.propose(DISBURSER, p));
        self.disbursement_id(&p.account, &p.reference)
    }

    fn disbursement(&self, id: &[u8; 32]) -> Disbursement {
        disbursement(&self.view("disbursementOf", id.to_vec()))
    }

    fn approve(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "approveDisbursement", id.to_vec())
    }

    fn execute(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "executeDisbursement", id.to_vec())
    }

    fn cancel(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "cancelDisbursement", cat(&[id, &[9; 32]]))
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

type OpeningEdit = Box<dyn Fn(&mut Opening)>;
type ProposalEdit = Box<dyn Fn(&mut Proposal)>;

// A pending disbursement in the C08 model: id, line, amount, approvals so far.
type Pending = ([u8; 32], usize, u128, u8);

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 17, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(17)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 17, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(
        w.view("budgetOfficerRole", Vec::new()),
        role("budget-officer")
    );
    assert_eq!(
        w.view("disbursingOfficerRole", Vec::new()),
        role("disbursing-officer")
    );
    assert_eq!(w.view("approverRole", Vec::new()), role("approver"));
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes()
    );
    assert_eq!(w.view("governorThreshold", Vec::new()), vec![2]);
    assert_eq!(
        w.view("accountIdOf", cat(&[&w.mof, &[3; 32]])),
        w.account_id(&w.mof, &[3; 32]).to_vec()
    );
    assert_eq!(w.view_error("accountOf", vec![1; 32]), "NotFound");
    assert_eq!(w.view_error("disbursementOf", vec![1; 32]), "NotFound");
    // Deployment settings are checked.
    let source = support::source(TREASURY_SOURCE);
    let g = w.addr(G1);
    let registry = w.registry.to_bytes();
    for (args, wanted) in [
        (governor_args(&[], 1, &registry), "InvalidInput"),
        (governor_args(&[g], 2, &registry), "InvalidInput"),
        (governor_args(&[g, g], 1, &registry), "AlreadyExists"),
        (governor_args(&[g], 1, &[0; 20]), "ZeroAddress"),
    ] {
        let r = support::deploy(&mut w.net, &source, args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

#[test]
fn c02_the_governors_open_accounts_for_institutions() {
    let mut w = world();
    let good = w.opening(Asset::Aey);
    let fund = w.fund;
    let here = w.treasury;
    let cases: Vec<(OpeningEdit, &str)> = vec![
        (Box::new(|o| o.owner = [0; 32]), "InvalidInput"),
        (Box::new(|o| o.code = [0; 32]), "InvalidInput"),
        (Box::new(|o| o.basis = [0; 32]), "InvalidInput"),
        (Box::new(|o| o.threshold = 1), "InvalidInput"),
        (Box::new(|o| o.threshold = 17), "InvalidInput"),
        (Box::new(|o| o.timelock = 31 * DAY_MS), "InvalidInput"),
        (
            Box::new(|o| o.asset = Asset::Fund(Address::from_bytes([0; 20]))),
            "ZeroAddress",
        ),
        (
            Box::new(move |o| o.asset = Asset::Fund(here)),
            "InvalidInput",
        ),
    ];
    for (edit, wanted) in cases {
        let mut o = good.clone();
        edit(&mut o);
        let r = w.open(&o);
        w.refused(&r, wanted);
    }
    // A native account names no asset contract.
    let mut bad = good.encode();
    bad[66..86].copy_from_slice(&fund.to_bytes());
    let at = w.treasury;
    let r = w.governed_at(at, "abs017.openAccount", "openAccount", &bad);
    w.refused(&r, "InvalidInput");
    // Without the governors' approvals nothing opens.
    let r = w.call(G1, "openAccount", cat(&[&good.encode(), &[1; 32]]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(OUTSIDER, "openAccount", cat(&[&good.encode(), &[1; 32]]));
    w.refused(&r, "Unauthorized");

    let r = w.open(&good);
    World::ok(&r);
    let id = w.account_id(&good.owner, &good.code);
    let opened = event_named(&r, "AccountOpened");
    assert_eq!(opened.len(), 1);
    assert_eq!(&opened[0][10..42], &id);
    assert_eq!(&opened[0][70..102], &w.mof);
    let a = w.account(&id);
    assert_eq!((a.owner, a.code, a.kind), (w.mof, good.code, AEY));
    assert_eq!((a.threshold, a.timelock), (2, DAY_MS));
    assert_eq!((a.balance, a.reserved), (0, 0));
    let r = w.open(&good);
    w.refused(&r, "AlreadyExists");
    // Token accounts name their asset.
    let id = w.opened(Asset::Fund(fund));
    assert_eq!(w.account(&id).kind, FUNGIBLE);
}

#[test]
fn c03_deposits_are_allocated_to_lines_within_the_balance() {
    let mut w = world();
    let id = w.opened(Asset::Aey);
    let r = w.deposit_aey(OUTSIDER, &id, 30 * ONE_AEY);
    World::ok(&r);
    let deposited = event_named(&r, "Deposited");
    assert_eq!(
        u128::from_le_bytes(deposited[0][86..102].try_into().unwrap()),
        30 * ONE_AEY
    );
    assert_eq!(w.account(&id).balance, 30 * ONE_AEY);
    assert_eq!(
        w.native_of(&w.treasury.to_bytes(), AssetId::AEY),
        30 * ONE_AEY
    );
    let r = w.submit(
        OUTSIDER,
        "depositAlnt",
        id.to_vec(),
        Attachment {
            asset: AssetId::ALNT,
            amount: 1,
        },
    );
    w.refused(&r, "InvalidInput");
    let r = w.call(DONOR, "deposit", cat(&[&id, &1u128.to_le_bytes()]));
    w.refused(&r, "InvalidInput");

    // Only the owner's budget officers allocate, citing the appropriation.
    for who in [DISBURSER, OUTSIDER, approver(0)] {
        let r = w.allocate(who, &id, "health/2027", ONE_AEY);
        w.refused(&r, "RoleMissing");
    }
    let mut bad = allocation(&id, "roads", ONE_AEY, 41);
    bad[32..64].copy_from_slice(&[0; 32]);
    let r = w.call(BUDGET, "allocate", bad);
    w.refused(&r, "InvalidInput");
    let mut bad = allocation(&id, "roads", ONE_AEY, 41);
    bad[64..68].copy_from_slice(&0u32.to_le_bytes());
    let r = w.call(BUDGET, "allocate", bad);
    w.refused(&r, "InvalidInput");
    let r = w.allocate(BUDGET, &id, "roads", 0);
    w.refused(&r, "ZeroAmount");
    let r = w.allocate(BUDGET, &id, "roads", 30 * ONE_AEY + 1);
    w.refused(&r, "InsufficientUnallocated");
    let r = w.allocate(BUDGET, &id, "roads", 12 * ONE_AEY);
    World::ok(&r);
    let allocated = event_named(&r, "Allocated");
    assert_eq!(&allocated[0][170..202], &[41; 32]);
    World::ok(&w.call(
        BUDGET,
        "allocate",
        allocation(&id, "roads", 3 * ONE_AEY, 43),
    ));
    World::ok(&w.allocate(BUDGET, &id, "schools", 10 * ONE_AEY));
    let roads = w.line(&id, "roads");
    assert_eq!(
        roads,
        Line {
            code: code("roads"),
            period: YEAR,
            appropriation: [41; 32],
            allocated: 15 * ONE_AEY,
            committed: 0,
            disbursed: 0,
        }
    );
    assert_eq!(w.account(&id).reserved, 25 * ONE_AEY);
    let r = w.allocate(BUDGET, &id, "parks", 5 * ONE_AEY + 1);
    w.refused(&r, "InsufficientUnallocated");
    assert_eq!(w.report(&id), (25 * ONE_AEY, 0, 0, 2, 0));
    let page = w.view(
        "linesOf",
        cat(&[&id, &YEAR.to_le_bytes(), &1u32.to_le_bytes()]),
    );
    let mut r = Reader { b: &page, at: 0 };
    assert_eq!(r.u32(), 2);
    assert_eq!(read_line(&mut r).code, code("roads"));
    assert_eq!(read_line(&mut r).code, code("schools"));
    assert_eq!(r.u32(), 0);
    r.done();
    assert_eq!(
        w.view_error("lineOf", cat(&[&id, &code("parks"), &YEAR.to_le_bytes()])),
        "NotFound"
    );

    // Releasing returns allocation to the account, never more than is free.
    let r = w.call(
        BUDGET,
        "releaseAllocation",
        allocation(&id, "schools", 10 * ONE_AEY + 1, 44),
    );
    w.refused(&r, "ExceedsAllocation");
    let r = w.call(
        OUTSIDER,
        "releaseAllocation",
        allocation(&id, "schools", ONE_AEY, 44),
    );
    w.refused(&r, "RoleMissing");
    let r = w.call(
        BUDGET,
        "releaseAllocation",
        allocation(&id, "schools", 4 * ONE_AEY, 44),
    );
    World::ok(&r);
    assert_eq!(event_named(&r, "AllocationReleased").len(), 1);
    assert_eq!(w.line(&id, "schools").allocated, 6 * ONE_AEY);
    assert_eq!(w.account(&id).reserved, 21 * ONE_AEY);
    assert_eq!(w.report(&id).0, 21 * ONE_AEY);
}

#[test]
fn c04_disbursements_need_approvers_other_than_the_proposer_and_the_timelock() {
    let mut w = world();
    let id = w.opened(Asset::Aey);
    World::ok(&w.deposit_aey(OUTSIDER, &id, 40 * ONE_AEY));
    World::ok(&w.allocate(BUDGET, &id, "roads", 20 * ONE_AEY));
    // Only the owner's disbursing officers propose, within the line.
    let p = w.proposal(&id, "roads", 8 * ONE_AEY);
    for who in [BUDGET, approver(0), OUTSIDER] {
        let r = w.propose(who, &p);
        w.refused(&r, "RoleMissing");
    }
    let edits: Vec<(ProposalEdit, &str)> = vec![
        (Box::new(|p| p.payee = [0; 20]), "ZeroAddress"),
        (Box::new(|p| p.amount = 0), "ZeroAmount"),
        (Box::new(|p| p.purpose = [0; 32]), "InvalidInput"),
        (Box::new(|p| p.reference = [0; 32]), "InvalidInput"),
        (Box::new(|p| p.line = code("parks")), "NotFound"),
        (
            Box::new(|p| p.amount = 20 * ONE_AEY + 1),
            "ExceedsAllocation",
        ),
    ];
    for (edit, wanted) in edits {
        let mut q = p.clone();
        edit(&mut q);
        let r = w.propose(DISBURSER, &q);
        w.refused(&r, wanted);
    }
    let r = w.propose(DISBURSER, &p);
    World::ok(&r);
    let did = w.disbursement_id(&id, &p.reference);
    assert_eq!(event_named(&r, "DisbursementProposed").len(), 1);
    let r = w.propose(DISBURSER, &p);
    w.refused(&r, "Replay");
    let d = w.disbursement(&did);
    assert_eq!(
        (d.payee, d.amount, d.state),
        (w.addr(PAYEE), 8 * ONE_AEY, PROPOSED)
    );
    assert_eq!(d.proposer, w.addr(DISBURSER));
    assert_eq!(w.line(&id, "roads").committed, 8 * ONE_AEY);
    // What is committed cannot be committed again or released.
    let q = w.proposal(&id, "roads", 12 * ONE_AEY + 1);
    let r = w.propose(DISBURSER, &q);
    w.refused(&r, "ExceedsAllocation");
    let r = w.call(
        BUDGET,
        "releaseAllocation",
        allocation(&id, "roads", 12 * ONE_AEY + 1, 44),
    );
    w.refused(&r, "ExceedsAllocation");

    // The proposer cannot approve its own disbursement, even holding the approver role.
    let r = w.approve(DISBURSER, &did);
    w.refused(&r, "Unauthorized");
    let r = w.approve(OUTSIDER, &did);
    w.refused(&r, "RoleMissing");
    let r = w.execute(OUTSIDER, &did);
    w.refused(&r, "ThresholdNotMet");
    World::ok(&w.approve(approver(0), &did));
    let r = w.approve(approver(0), &did);
    w.refused(&r, "AlreadyExists");
    let r = w.execute(OUTSIDER, &did);
    w.refused(&r, "ThresholdNotMet");
    let r = w.approve(approver(1), &did);
    World::ok(&r);
    let approved = event_named(&r, "DisbursementApproved");
    assert_eq!(approved[0][70], 2);
    let d = w.disbursement(&did);
    assert_eq!(d.approvers, vec![w.addr(approver(0)), w.addr(approver(1))]);
    let ready = d.ready.unwrap();
    // The timelock runs from the threshold being reached.
    let r = w.execute(OUTSIDER, &did);
    w.refused(&r, "TimelockActive");
    w.wait_until(ready + DAY_MS);
    let payee_before = w.native_of(&w.addr(PAYEE), AssetId::AEY);
    let r = w.execute(OUTSIDER, &did);
    World::ok(&r);
    let executed = event_named(&r, "DisbursementExecuted");
    assert_eq!(&executed[0][70..90], &w.addr(PAYEE));
    assert_eq!(executed[0][106], 2);
    assert_eq!(
        w.native_of(&w.addr(PAYEE), AssetId::AEY),
        payee_before + 8 * ONE_AEY
    );
    assert_eq!(
        w.native_of(&w.treasury.to_bytes(), AssetId::AEY),
        32 * ONE_AEY
    );
    let a = w.account(&id);
    assert_eq!((a.balance, a.reserved), (32 * ONE_AEY, 12 * ONE_AEY));
    let l = w.line(&id, "roads");
    assert_eq!(
        (l.allocated, l.committed, l.disbursed),
        (20 * ONE_AEY, 0, 8 * ONE_AEY)
    );
    assert_eq!(w.report(&id), (20 * ONE_AEY, 0, 8 * ONE_AEY, 1, 1));
    let d = w.disbursement(&did);
    assert_eq!(d.state, EXECUTED);
    assert!(d.executed.is_some());
    // Never twice.
    let r = w.execute(OUTSIDER, &did);
    w.refused(&r, "InvalidState");
    let r = w.approve(approver(2), &did);
    w.refused(&r, "InvalidState");
    let r = w.cancel(DISBURSER, &did);
    w.refused(&r, "InvalidState");
}

#[test]
fn c05_approvals_count_only_while_the_approver_holds_the_role() {
    let mut w = world();
    let id = w.opened(Asset::Alnt);
    let r = w.submit(
        DONOR,
        "depositAlnt",
        id.to_vec(),
        Attachment {
            asset: AssetId::ALNT,
            amount: 500 * ONE_ALNT,
        },
    );
    World::ok(&r);
    World::ok(&w.allocate(BUDGET, &id, "salaries", 500 * ONE_ALNT));
    let p = w.proposal(&id, "salaries", 100 * ONE_ALNT);
    let did = w.proposed(&p);
    World::ok(&w.approve(approver(0), &did));
    World::ok(&w.approve(approver(1), &did));
    let ready = w.disbursement(&did).ready.unwrap();
    w.wait_until(ready + DAY_MS);
    // Approver 0 is dismissed before execution: its approval no longer counts.
    let mof = w.mof;
    w.dismiss(&mof, approver(0), role("approver"));
    let r = w.execute(OUTSIDER, &did);
    w.refused(&r, "ThresholdNotMet");
    let r = w.approve(approver(0), &did);
    w.refused(&r, "RoleMissing");
    World::ok(&w.approve(approver(2), &did));
    let before = w.native_of(&w.addr(PAYEE), AssetId::ALNT);
    let r = w.execute(OUTSIDER, &did);
    World::ok(&r);
    assert_eq!(event_named(&r, "DisbursementExecuted")[0][106], 2);
    assert_eq!(
        w.native_of(&w.addr(PAYEE), AssetId::ALNT),
        before + 100 * ONE_ALNT
    );
    // A suspended institution's officers and approvers act for nobody.
    let p = w.proposal(&id, "salaries", 50 * ONE_ALNT);
    let did = w.proposed(&p);
    World::ok(&w.approve(approver(1), &did));
    World::ok(&w.approve(approver(2), &did));
    w.wait_until(next_block_ms(&w.net) + DAY_MS);
    w.suspend(&mof);
    let r = w.execute(OUTSIDER, &did);
    w.refused(&r, "ThresholdNotMet");
    let q = w.proposal(&id, "salaries", ONE_ALNT);
    let r = w.propose(DISBURSER, &q);
    w.refused(&r, "RoleMissing");
    let r = w.allocate(BUDGET, &id, "salaries", 0);
    w.refused(&r, "RoleMissing");
    // Another institution's budget officer has no power over this account.
    let r = w.allocate(OUTSIDER, &id, "salaries", ONE_ALNT);
    w.refused(&r, "RoleMissing");
}

#[test]
fn c06_disbursements_are_cancelled_or_expire_and_release_their_commitment() {
    let mut w = world();
    let id = w.opened(Asset::Aey);
    World::ok(&w.deposit_aey(OUTSIDER, &id, 10 * ONE_AEY));
    World::ok(&w.allocate(BUDGET, &id, "roads", 10 * ONE_AEY));
    let p = w.proposal(&id, "roads", 6 * ONE_AEY);
    let did = w.proposed(&p);
    let r = w.cancel(OUTSIDER, &did);
    w.refused(&r, "RoleMissing");
    let r = w.cancel(BUDGET, &did);
    w.refused(&r, "RoleMissing");
    // An approver may stop it, as may the proposer.
    let r = w.cancel(approver(3), &did);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "DisbursementCancelled")[0][70..102],
        &[9; 32]
    );
    assert_eq!(w.disbursement(&did).state, CANCELLED);
    assert_eq!(w.line(&id, "roads").committed, 0);
    let r = w.approve(approver(0), &did);
    w.refused(&r, "InvalidState");
    let p = w.proposal(&id, "roads", 6 * ONE_AEY);
    let did = w.proposed(&p);
    World::ok(&w.cancel(DISBURSER, &did));
    // Unexecuted past 90 days, it can no longer be approved or executed; anyone may cancel it.
    let p = w.proposal(&id, "roads", 10 * ONE_AEY);
    let did = w.proposed(&p);
    World::ok(&w.approve(approver(0), &did));
    World::ok(&w.approve(approver(1), &did));
    let expires = w.disbursement(&did).expires;
    w.wait_until(expires);
    let r = w.execute(OUTSIDER, &did);
    w.refused(&r, "Expired");
    let r = w.approve(approver(2), &did);
    w.refused(&r, "Expired");
    World::ok(&w.cancel(OUTSIDER, &did));
    assert_eq!(w.line(&id, "roads").committed, 0);
    assert_eq!(w.report(&id), (10 * ONE_AEY, 0, 0, 1, 3));
    assert_eq!(w.account(&id).balance, 10 * ONE_AEY);
}

#[test]
fn c07_token_accounts_take_deposits_by_allowance_and_pay_by_transfer() {
    let mut w = world();
    let fund = w.fund;
    let id = w.opened(Asset::Fund(fund));
    // Without allowance the asset refuses and nothing is credited.
    let r = w.deposit_units(&id, 1_000 * UNIT);
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    let refusal = Refusal::decode(&r.return_data).unwrap();
    assert_eq!(
        refusal.error(&w.fund_package).unwrap().name,
        "InsufficientAllowance"
    );
    assert_eq!(w.account(&id).balance, 0);
    w.allow(u128::MAX - 1);
    let r = w.deposit_units(&id, 0);
    w.refused(&r, "ZeroAmount");
    World::ok(&w.deposit_units(&id, 1_000 * UNIT));
    World::ok(&w.deposit_units(&id, 500 * UNIT));
    assert_eq!(w.units(&w.treasury.to_bytes()), 1_500 * UNIT);
    let r = w.deposit_aey(OUTSIDER, &id, ONE_AEY);
    w.refused(&r, "InvalidInput");
    World::ok(&w.allocate(BUDGET, &id, "grants", 900 * UNIT));
    let mut p = w.proposal(&id, "grants", 900 * UNIT);
    p.payee = fund.to_bytes();
    let r = w.propose(DISBURSER, &p);
    w.refused(&r, "InvalidInput");
    p.payee = w.treasury.to_bytes();
    let r = w.propose(DISBURSER, &p);
    w.refused(&r, "InvalidInput");
    let p = w.proposal(&id, "grants", 900 * UNIT);
    let did = w.proposed(&p);
    World::ok(&w.approve(approver(4), &did));
    World::ok(&w.approve(approver(5), &did));
    w.wait_until(next_block_ms(&w.net) + DAY_MS);
    World::ok(&w.execute(PAYEE, &did));
    assert_eq!(w.units(&w.addr(PAYEE)), 900 * UNIT);
    assert_eq!(w.units(&w.treasury.to_bytes()), 600 * UNIT);
    let a = w.account(&id);
    assert_eq!((a.balance, a.reserved), (600 * UNIT, 0));
}

#[test]
fn c08_random_operations_keep_every_line_and_account_within_its_limits() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(17_017),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Steps: an operation, a line, an amount, and which pending disbursement it concerns.
    let step = (0u8..7, 0usize..2, 1u128..400, 0usize..4);
    runner
        .run(&proptest::collection::vec(step, 6..20), |steps| {
            let mut w = world();
            let fund = w.fund;
            let id = w.opened(Asset::Fund(fund));
            w.allow(u128::MAX - 1);
            let names = ["roads", "schools"];
            // The model: balance; per line (allocated, committed, disbursed); pending ids.
            let mut balance = 0u128;
            let mut lines = [(0u128, 0u128, 0u128); 2];
            let mut pending: Vec<Pending> = Vec::new();
            let mut paid = 0u128;
            for (op, k, raw, which) in steps {
                let amount = raw * UNIT;
                let reserved: u128 = lines.iter().map(|l| l.0 - l.2).sum();
                match op {
                    0 => {
                        World::ok(&w.deposit_units(&id, amount));
                        balance += amount;
                    }
                    1 => {
                        let r = w.allocate(BUDGET, &id, names[k], amount);
                        if amount <= balance - reserved {
                            World::ok(&r);
                            lines[k].0 += amount;
                        } else {
                            w.refused(&r, "InsufficientUnallocated");
                        }
                    }
                    2 => {
                        let r = w.call(
                            BUDGET,
                            "releaseAllocation",
                            allocation(&id, names[k], amount, 44),
                        );
                        let l = lines[k];
                        if l.0 == 0 && l.1 == 0 && l.2 == 0 {
                            w.refused(&r, "NotFound");
                        } else if amount <= l.0 - l.1 - l.2 {
                            World::ok(&r);
                            lines[k].0 -= amount;
                        } else {
                            w.refused(&r, "ExceedsAllocation");
                        }
                    }
                    3 => {
                        let p = w.proposal(&id, names[k], amount);
                        let r = w.propose(DISBURSER, &p);
                        let l = lines[k];
                        if l.0 == 0 && l.1 == 0 && l.2 == 0 {
                            w.refused(&r, "NotFound");
                        } else if amount <= l.0 - l.1 - l.2 {
                            World::ok(&r);
                            lines[k].1 += amount;
                            pending.push((w.disbursement_id(&id, &p.reference), k, amount, 0));
                        } else {
                            w.refused(&r, "ExceedsAllocation");
                        }
                    }
                    4 if !pending.is_empty() => {
                        let i = which % pending.len();
                        let n = pending[i].3;
                        let r = w.approve(approver(usize::from(n)), &pending[i].0);
                        World::ok(&r);
                        pending[i].3 += 1;
                    }
                    5 if !pending.is_empty() => {
                        let i = which % pending.len();
                        let (did, line, amt, approvals) = pending[i];
                        w.wait_until(next_block_ms(&w.net) + DAY_MS);
                        let r = w.execute(OUTSIDER, &did);
                        if approvals >= 2 {
                            World::ok(&r);
                            lines[line].1 -= amt;
                            lines[line].2 += amt;
                            balance -= amt;
                            paid += amt;
                            pending.remove(i);
                        } else {
                            w.refused(&r, "ThresholdNotMet");
                        }
                    }
                    6 if !pending.is_empty() => {
                        let i = which % pending.len();
                        let (did, line, amt, _) = pending[i];
                        World::ok(&w.cancel(DISBURSER, &did));
                        lines[line].1 -= amt;
                        pending.remove(i);
                    }
                    _ => {}
                }
                let a = w.account(&id);
                let reserved: u128 = lines.iter().map(|l| l.0 - l.2).sum();
                prop_assert_eq!(a.balance, balance);
                prop_assert_eq!(a.reserved, reserved);
                prop_assert!(a.reserved <= a.balance);
                for (k, name) in names.iter().enumerate() {
                    if lines[k] != (0, 0, 0) {
                        let l = w.line(&id, name);
                        prop_assert_eq!((l.allocated, l.committed, l.disbursed), lines[k]);
                        prop_assert!(l.committed + l.disbursed <= l.allocated);
                    }
                }
                prop_assert_eq!(w.units(&w.treasury.to_bytes()), balance);
                prop_assert_eq!(w.units(&w.addr(PAYEE)), paid);
                let rep = w.report(&id);
                prop_assert_eq!(rep.0, lines[0].0 + lines[1].0);
                prop_assert_eq!(rep.1, lines[0].1 + lines[1].1);
                prop_assert_eq!(rep.2, lines[0].2 + lines[1].2);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let fund = w.fund;
    let o = w.opening(Asset::Fund(fund));
    let r = w.open(&o);
    World::ok(&r);
    let open_cost = r.eu_used;
    let id = w.account_id(&o.owner, &o.code);
    w.allow(u128::MAX - 1);
    let r = w.deposit_units(&id, 10_000 * UNIT);
    World::ok(&r);
    let deposit_cost = r.eu_used;
    let aey = w.opened(Asset::Aey);
    let r = w.deposit_aey(OUTSIDER, &aey, ONE_AEY);
    World::ok(&r);
    let native_deposit_cost = r.eu_used;
    let r = w.allocate(BUDGET, &id, "roads", 5_000 * UNIT);
    World::ok(&r);
    let allocate_cost = r.eu_used;
    let p = w.proposal(&id, "roads", 1_000 * UNIT);
    let r = w.propose(DISBURSER, &p);
    World::ok(&r);
    let propose_cost = r.eu_used;
    let did = w.disbursement_id(&id, &p.reference);
    // Sixteen approvals, every one re-checked at execution.
    let mut approve_cost = 0;
    for k in 0..16 {
        let r = w.approve(approver(k), &did);
        World::ok(&r);
        approve_cost = approve_cost.max(r.eu_used);
    }
    w.wait_until(next_block_ms(&w.net) + DAY_MS);
    let r = w.execute(OUTSIDER, &did);
    World::ok(&r);
    assert_eq!(event_named(&r, "DisbursementExecuted")[0][106], 16);
    let execute_cost = r.eu_used;
    let p = w.proposal(&id, "roads", UNIT);
    let did = w.proposed(&p);
    let r = w.cancel(DISBURSER, &did);
    World::ok(&r);
    let cancel_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(TREASURY_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(open_cost <= 52_000, "openAccount: {open_cost}");
    assert!(deposit_cost <= 99_000, "deposit: {deposit_cost}");
    assert!(
        native_deposit_cost <= 37_000,
        "depositAey: {native_deposit_cost}"
    );
    assert!(allocate_cost <= 95_000, "allocate: {allocate_cost}");
    assert!(
        propose_cost <= 85_000,
        "proposeDisbursement: {propose_cost}"
    );
    assert!(
        approve_cost <= 73_000,
        "approveDisbursement, 16th: {approve_cost}"
    );
    assert!(
        execute_cost <= 611_000,
        "executeDisbursement, 16: {execute_cost}"
    );
    assert!(cancel_cost <= 46_000, "cancelDisbursement: {cancel_cost}");
}
