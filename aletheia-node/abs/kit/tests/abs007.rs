//! ABS-007 Universal Escrow, end to end: `Abs007Escrow.arno` holding AEY, ALnT and an ABS-001
//! asset, compiled by the real compiler and driven by signed transactions on a devnet running
//! protocol version 4. Accounts, parties and references are synthetic. Test names map to the
//! conformance requirements in docs/abs/standards/ABS-007.md.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::too_many_lines
)]

mod support;

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_abs::{conventions, interface, registry::Registry as Codes};
use aletheia_core::monetary::{Attachment, ContractCall};
use aletheia_core::{Address, AssetId, Payload};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const BUYER: usize = 1;
const SELLER: usize = 2;
const BENEFICIARY: usize = 3;
const AGENT: usize = 4;
const ARBITER: usize = 5;
const INSPECTOR: usize = 6;
const FUNDER: usize = 7;
const OUTSIDER: usize = 8;
const G1: usize = 9;
const G2: usize = 10;
const G3: usize = 11;
const I1: usize = 12;
const I2: usize = 13;
const I3: usize = 14;
const ACCOUNTS: usize = 15;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;

const CREATED: u16 = 0;
const PARTIALLY_FUNDED: u16 = 1;
const FUNDED: u16 = 2;
const ACTIVE: u16 = 3;
const DISPUTED: u16 = 4;
const COMPLETED: u16 = 5;
const CANCELLED: u16 = 6;
const LAPSED: u16 = 7;

const OPEN: u16 = 0;
const RELEASED: u16 = 1;
const REFUNDED: u16 = 2;
const RESOLVED: u16 = 3;

const ESCROW_SOURCE: &str = "contracts/standards/abs-007-universal-escrow/Abs007Escrow.arno";
const FUND_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";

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

fn reference(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://records.example/{n}"))
        .text("abs.source/v1");
}

fn reference_bytes(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    reference(&mut e, n);
    e.finish()
}

/// An ABS-001 asset; the buyer holds 1,000 units and the funder 500 from deployment.
fn fund_args(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Trade Note").text("ATN").u8(6).nothing();
    e.boolean(true).boolean(false).boolean(true).boolean(true);
    e.nothing();
    members(&mut e, &[addr(net, G1), addr(net, G2), addr(net, G3)]);
    e.u8(2);
    members(&mut e, &[addr(net, I1), addr(net, I2), addr(net, I3)]);
    e.u8(2).u64(WINDOW).u64(7 * DAY_MS);
    e.count(2)
        .address(&addr(net, BUYER))
        .u128(1_000 * UNIT)
        .address(&addr(net, FUNDER))
        .u128(500 * UNIT);
    e.nothing();
    e.finish()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asset {
    Aey,
    Alnt,
    Note(Address),
}

impl Asset {
    fn encode(self, e: &mut Encoder) {
        match self {
            Asset::Aey => e.variant(0).address(&[0; 20]),
            Asset::Alnt => e.variant(1).address(&[0; 20]),
            Asset::Note(at) => e.variant(2).address(&at.to_bytes()),
        };
    }

    fn bytes(self) -> Vec<u8> {
        let mut e = Encoder::new();
        self.encode(&mut e);
        e.finish()
    }
}

#[derive(Clone)]
struct Milestone {
    amount: u128,
    inspector: Option<[u8; 20]>,
    condition: Option<u8>,
}

#[derive(Clone)]
struct Terms {
    buyer: [u8; 20],
    seller: [u8; 20],
    beneficiary: Option<[u8; 20]>,
    agent: Option<[u8; 20]>,
    arbiter: Option<[u8; 20]>,
    asset: Asset,
    milestones: Vec<Milestone>,
    fund_by: u64,
    complete_by: u64,
    open_funding: bool,
    require_acceptance: bool,
    release_on_expiry: bool,
    agreement: Option<u8>,
}

fn optional_address(e: &mut Encoder, a: Option<[u8; 20]>) {
    match a {
        Some(a) => e.some().address(&a),
        None => e.nothing(),
    };
}

fn optional_reference(e: &mut Encoder, r: Option<u8>) {
    match r {
        Some(n) => {
            e.some();
            reference(e, n);
        }
        None => {
            e.nothing();
        }
    }
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.buyer).address(&self.seller);
        optional_address(&mut e, self.beneficiary);
        optional_address(&mut e, self.agent);
        optional_address(&mut e, self.arbiter);
        self.asset.encode(&mut e);
        e.count(self.milestones.len());
        for m in &self.milestones {
            e.u128(m.amount);
            optional_address(&mut e, m.inspector);
            optional_reference(&mut e, m.condition);
        }
        e.u64(self.fund_by)
            .u64(self.complete_by)
            .boolean(self.open_funding)
            .boolean(self.require_acceptance)
            .variant(u16::from(self.release_on_expiry));
        optional_reference(&mut e, self.agreement);
        e.finish()
    }

    fn total(&self) -> u128 {
        self.milestones.iter().map(|m| m.amount).sum()
    }
}

/// The escrow record as `escrowOf` returns it (the fields the tests read).
#[derive(Debug)]
struct Record {
    total: u128,
    funded: u128,
    released: u128,
    refunded: u128,
    dispute: Option<[u8; 32]>,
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
    fn u128(&mut self) -> u128 {
        u128::from_le_bytes(self.take(16).try_into().unwrap())
    }
    fn optional(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.take(1)[0] == 1 {
            Some(self.take(n))
        } else {
            None
        }
    }
}

fn record(bytes: &[u8]) -> Record {
    let mut r = Reader { b: bytes, at: 0 };
    r.take(80);
    r.optional(20);
    r.optional(20);
    r.take(22);
    let total = r.u128();
    let funded = r.u128();
    let released = r.u128();
    let refunded = r.u128();
    r.take(1 + 8 + 8 + 1 + 1 + 2);
    r.optional(32);
    let dispute = r.optional(32).map(|d| d.try_into().unwrap());
    let state = r.u16();
    assert_eq!(r.at, bytes.len());
    Record {
        total,
        funded,
        released,
        refunded,
        dispute,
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

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    escrow: Address,
    package: Package,
    note: Address,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let (escrow, package) =
        support::deploy(&mut net, &support::source(ESCROW_SOURCE), Vec::new()).unwrap();
    let args = fund_args(&net);
    let (note, _) = support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    let mut w = World {
        net,
        escrow,
        package,
        note,
    };
    w.allow(BUYER, 1_000_000 * UNIT);
    w.allow(FUNDER, 1_000_000 * UNIT);
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.escrow;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.escrow, routine, args)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.escrow), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    fn allow(&mut self, who: usize, amount: u128) {
        let mut e = Encoder::new();
        e.address(&self.escrow.to_bytes()).u128(0).u128(amount);
        let note = self.note;
        World::ok(&support::call(
            &mut self.net,
            who,
            note,
            "approveSpender",
            e.finish(),
        ));
    }

    /// Two milestones of 60 and 40 units of the note, every role named, the seller accepting.
    fn terms(&self) -> Terms {
        let now = next_block_ms(&self.net);
        Terms {
            buyer: self.addr(BUYER),
            seller: self.addr(SELLER),
            beneficiary: Some(self.addr(BENEFICIARY)),
            agent: Some(self.addr(AGENT)),
            arbiter: Some(self.addr(ARBITER)),
            asset: Asset::Note(self.note),
            milestones: vec![
                Milestone {
                    amount: 60 * UNIT,
                    inspector: Some(self.addr(INSPECTOR)),
                    condition: Some(21),
                },
                Milestone {
                    amount: 40 * UNIT,
                    inspector: None,
                    condition: None,
                },
            ],
            fund_by: now + 7 * DAY_MS,
            complete_by: now + 60 * DAY_MS,
            open_funding: false,
            require_acceptance: true,
            release_on_expiry: false,
            agreement: Some(20),
        }
    }

    fn create(&mut self, from: usize, t: &Terms) -> [u8; 32] {
        let n = self.count_of(from) + 1;
        let r = self.call(from, "createEscrow", t.encode());
        World::ok(&r);
        let id = self.id_of(from, n);
        assert_eq!(&event_named(&r, "EscrowCreated")[0][10..42], &id);
        id
    }

    fn count_of(&self, who: usize) -> u64 {
        u64::from_le_bytes(
            self.view("escrowCountOf", self.addr(who).to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn id_of(&self, creator: usize, n: u64) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs007.escrow")
            .u32(CHAIN_ID)
            .address(&self.escrow.to_bytes())
            .address(&self.addr(creator))
            .u64(n);
        hash_of(&e.finish())
    }

    fn fund(&mut self, from: usize, id: &[u8; 32], amount: u128) -> Receipt {
        self.call(from, "fund", cat(&[id, &amount.to_le_bytes()]))
    }

    fn fund_native(&mut self, from: usize, id: &[u8; 32], asset: AssetId, amount: u128) -> Receipt {
        let routine = if asset == AssetId::AEY {
            "fundAey"
        } else {
            "fundAlnt"
        };
        let at = self.escrow;
        support::submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: at,
                routine: routine.to_owned(),
                args: id.to_vec(),
                attach: Some(Attachment { asset, amount }),
            })),
        )
    }

    fn escrow(&self, id: &[u8; 32]) -> Record {
        record(&self.view("escrowOf", id.to_vec()))
    }

    fn milestone_state(&self, id: &[u8; 32], index: u8) -> u16 {
        let m = self.view("milestoneOf", cat(&[id, &[index]]));
        u16::from_le_bytes(m[m.len() - 2..].try_into().unwrap())
    }

    fn release(&mut self, from: usize, id: &[u8; 32], index: u8) -> Receipt {
        self.call(from, "releaseMilestone", cat(&[id, &[index]]))
    }

    fn refund(&mut self, from: usize, id: &[u8; 32], index: u8) -> Receipt {
        self.call(from, "refundMilestone", cat(&[id, &[index]]))
    }

    fn owed(&self, who: usize, asset: Asset) -> u128 {
        self.owed_addr(&self.addr(who), asset)
    }

    fn owed_addr(&self, who: &[u8; 20], asset: Asset) -> u128 {
        u128::from_le_bytes(
            self.view("owedOf", cat(&[who, &asset.bytes()]))
                .try_into()
                .unwrap(),
        )
    }

    fn withdraw(&mut self, who: usize, asset: Asset) -> Receipt {
        self.call(who, "withdraw", asset.bytes())
    }

    fn note_of_addr(&self, who: &[u8; 20]) -> u128 {
        u128::from_le_bytes(
            support::view(&self.net, self.note, "balanceOf", who.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn note_of(&self, i: usize) -> u128 {
        self.note_of_addr(&self.addr(i))
    }

    fn native(&self, i: usize, asset: AssetId) -> u128 {
        self.net.balance(&self.net.address(i), asset).available
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    /// A note escrow from `terms()`, fully funded by the buyer and accepted.
    fn active(&mut self) -> [u8; 32] {
        let t = self.terms();
        let id = self.create(BUYER, &t);
        World::ok(&self.fund(BUYER, &id, t.total()));
        World::ok(&self.call(SELLER, "accept", id.to_vec()));
        id
    }

    fn resolution(id: &[u8; 32], to_beneficiary: u128, to_buyer: u128) -> Vec<u8> {
        cat(&[
            id,
            &to_beneficiary.to_le_bytes(),
            &to_buyer.to_le_bytes(),
            &reference_bytes(31),
        ])
    }
}

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 7, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(7)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 7, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(
        w.view("escrowIdOf", cat(&[&w.addr(BUYER), &3u64.to_le_bytes()])),
        w.id_of(BUYER, 3).to_vec()
    );
    assert_eq!(w.count_of(BUYER), 0);
}

/// Changes one field of an escrow's terms.
type TermsEdit = Box<dyn Fn(&mut Terms)>;

#[test]
fn c02_creation_checks_parties_milestones_and_deadlines() {
    let mut w = world();
    let good = w.terms();
    let (buyer, seller, agent) = (w.addr(BUYER), w.addr(SELLER), w.addr(AGENT));
    let now = next_block_ms(&w.net);
    let edits: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t| t.buyer = [0; 20]), "ZeroAddress"),
        (Box::new(|t| t.seller = [0; 20]), "ZeroAddress"),
        (
            Box::new(move |t| t.arbiter = Some(buyer)),
            "PartiesNotDistinct",
        ),
        (
            Box::new(move |t| t.agent = Some(seller)),
            "PartiesNotDistinct",
        ),
        (
            Box::new(move |t| t.beneficiary = Some(seller)),
            "PartiesNotDistinct",
        ),
        (Box::new(move |t| t.seller = buyer), "PartiesNotDistinct"),
        (
            Box::new(move |t| t.arbiter = Some(agent)),
            "PartiesNotDistinct",
        ),
        (
            Box::new(move |t| t.milestones[1].inspector = Some(seller)),
            "PartiesNotDistinct",
        ),
        (Box::new(|t| t.milestones.clear()), "InvalidInput"),
        (Box::new(|t| t.milestones[0].amount = 0), "ZeroAmount"),
        (Box::new(move |t| t.fund_by = now - 1), "InvalidInput"),
        (Box::new(|t| t.complete_by = t.fund_by), "InvalidInput"),
        (
            Box::new(move |t| t.complete_by = now + 3_651 * DAY_MS),
            "InvalidInput",
        ),
        (
            Box::new(|t| t.asset = Asset::Note(Address::from_bytes([0; 20]))),
            "ZeroAddress",
        ),
    ];
    for (edit, wanted) in edits {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.call(BUYER, "createEscrow", t.encode());
        w.refused(&r, wanted);
    }
    // The escrow contract itself cannot be a party or the asset.
    let mut t = good.clone();
    t.seller = w.escrow.to_bytes();
    let r = w.call(BUYER, "createEscrow", t.encode());
    w.refused(&r, "InvalidInput");
    let mut t = good.clone();
    t.asset = Asset::Note(w.escrow);
    let r = w.call(BUYER, "createEscrow", t.encode());
    w.refused(&r, "InvalidInput");
    // A native escrow names no contract.
    let mut e = Encoder::new();
    let mut native = good.clone();
    native.asset = Asset::Aey;
    let encoded = native.encode();
    let asset_at = 20 + 20 + 21 + 21 + 21;
    e.raw(&encoded[..asset_at + 2])
        .address(&[1; 20])
        .raw(&encoded[asset_at + 22..]);
    let r = w.call(BUYER, "createEscrow", e.finish());
    w.refused(&r, "InvalidInput");

    // Anyone may create; the creator's count gives the id.
    let id = w.create(OUTSIDER, &good);
    assert_eq!(w.count_of(OUTSIDER), 1);
    let e = w.escrow(&id);
    assert_eq!((e.total, e.funded, e.state), (100 * UNIT, 0, CREATED));
    assert_eq!(w.milestone_state(&id, 0), OPEN);
    let r = w.call(OUTSIDER, "milestoneOf", cat(&[&id, &[2]]));
    w.refused(&r, "NotFound");
    let r = w.call(OUTSIDER, "escrowOf", [9; 32].to_vec());
    w.refused(&r, "NotFound");
    // Minimal terms: no beneficiary (the seller receives), agent or arbiter.
    let mut t = good.clone();
    t.beneficiary = None;
    t.agent = None;
    t.arbiter = None;
    t.agreement = None;
    w.create(BUYER, &t);
}

#[test]
fn c03_funding_is_pulled_in_before_the_escrow_is_active() {
    let mut w = world();
    let t = w.terms();
    let id = w.create(BUYER, &t);
    // Only the buyer funds unless the terms allow anyone.
    let r = w.fund(FUNDER, &id, UNIT);
    w.refused(&r, "Unauthorized");
    let r = w.fund(BUYER, &id, 0);
    w.refused(&r, "ZeroAmount");
    let r = w.fund(BUYER, &id, 101 * UNIT);
    w.refused(&r, "FundingExceedsTotal");
    let r = w.fund(BUYER, &id, 30 * UNIT);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "EscrowFunded")[0][86..102],
        &(30 * UNIT).to_le_bytes()
    );
    assert_eq!(w.escrow(&id).state, PARTIALLY_FUNDED);
    assert_eq!(w.note_of_addr(&w.escrow.to_bytes()), 30 * UNIT);
    // Nothing can be released before it is active, and a funded escrow cannot be cancelled.
    let r = w.release(BUYER, &id, 0);
    w.refused(&r, "InvalidState");
    let r = w.call(BUYER, "cancel", cat(&[&id, &[1; 32]]));
    w.refused(&r, "InvalidState");
    let r = w.fund(BUYER, &id, 71 * UNIT);
    w.refused(&r, "FundingExceedsTotal");
    World::ok(&w.fund(BUYER, &id, 70 * UNIT));
    assert_eq!(w.escrow(&id).state, FUNDED);
    let r = w.fund(BUYER, &id, 1);
    w.refused(&r, "InvalidState");
    // The seller accepts; nobody else.
    let r = w.call(BUYER, "accept", id.to_vec());
    w.refused(&r, "Unauthorized");
    let r = w.call(SELLER, "accept", id.to_vec());
    World::ok(&r);
    assert_eq!(event_named(&r, "EscrowActivated").len(), 1);
    assert_eq!(w.escrow(&id).state, ACTIVE);
    let r = w.call(SELLER, "accept", id.to_vec());
    w.refused(&r, "InvalidState");

    // Open funding and automatic activation.
    let mut t = w.terms();
    t.open_funding = true;
    t.require_acceptance = false;
    let id = w.create(BUYER, &t);
    let r = w.fund(FUNDER, &id, 100 * UNIT);
    World::ok(&r);
    assert_eq!(event_named(&r, "EscrowActivated").len(), 1);
    assert_eq!(w.escrow(&id).state, ACTIVE);
    assert_eq!(w.note_of(FUNDER), 400 * UNIT);

    // The creator cancels an unfunded escrow; nobody else.
    let t = w.terms();
    let id = w.create(OUTSIDER, &t);
    let r = w.call(BUYER, "cancel", cat(&[&id, &[1; 32]]));
    w.refused(&r, "Unauthorized");
    let r = w.call(OUTSIDER, "cancel", cat(&[&id, &[7; 32]]));
    World::ok(&r);
    assert_eq!(&event_named(&r, "EscrowCancelled")[0][70..102], &[7; 32]);
    assert_eq!(w.escrow(&id).state, CANCELLED);
    let r = w.fund(BUYER, &id, UNIT);
    w.refused(&r, "InvalidState");

    // No funding after the deadline.
    let t = w.terms();
    let id = w.create(BUYER, &t);
    w.wait_until(t.fund_by);
    let r = w.fund(BUYER, &id, UNIT);
    w.refused(&r, "Expired");
}

#[test]
fn c04_milestones_are_released_or_refunded_once_by_the_right_parties() {
    let mut w = world();
    let note = Asset::Note(w.note);
    let id = w.active();
    // Releases: buyer, agent or the milestone's inspector; never the seller's side.
    for who in [SELLER, BENEFICIARY, ARBITER, OUTSIDER] {
        let r = w.release(who, &id, 0);
        w.refused(&r, "Unauthorized");
    }
    // The inspector of milestone 0 has no say over milestone 1.
    let r = w.release(INSPECTOR, &id, 1);
    w.refused(&r, "Unauthorized");
    let r = w.release(BUYER, &id, 2);
    w.refused(&r, "NotFound");
    let r = w.release(INSPECTOR, &id, 0);
    World::ok(&r);
    let released = event_named(&r, "MilestoneReleased");
    assert_eq!(released[0][70], 0);
    assert_eq!(&released[0][71..87], &(60 * UNIT).to_le_bytes());
    assert_eq!(&released[0][87..107], &w.addr(BENEFICIARY));
    assert_eq!(w.milestone_state(&id, 0), RELEASED);
    assert_eq!(w.owed(BENEFICIARY, note), 60 * UNIT);
    for who in [BUYER, AGENT, INSPECTOR] {
        let r = w.release(who, &id, 0);
        w.refused(&r, "MilestoneAlreadySettled");
    }
    let r = w.refund(SELLER, &id, 0);
    w.refused(&r, "MilestoneAlreadySettled");
    // Refunds: seller, beneficiary or agent; never the buyer or the inspector.
    for who in [BUYER, INSPECTOR, ARBITER, OUTSIDER] {
        let r = w.refund(who, &id, 1);
        w.refused(&r, "Unauthorized");
    }
    let r = w.refund(BENEFICIARY, &id, 1);
    World::ok(&r);
    assert_eq!(event_named(&r, "MilestoneRefunded").len(), 1);
    let completed = event_named(&r, "EscrowCompleted");
    assert_eq!(&completed[0][70..86], &(60 * UNIT).to_le_bytes());
    assert_eq!(&completed[0][86..102], &(40 * UNIT).to_le_bytes());
    let e = w.escrow(&id);
    assert_eq!(
        (e.funded, e.released, e.refunded, e.state),
        (100 * UNIT, 60 * UNIT, 40 * UNIT, COMPLETED)
    );
    assert_eq!(w.owed(BUYER, note), 40 * UNIT);
    let r = w.refund(SELLER, &id, 1);
    w.refused(&r, "InvalidState");

    // Each party withdraws what it is owed, once.
    let r = w.withdraw(BENEFICIARY, note);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "Withdrawn")[0][42..62],
        &w.addr(BENEFICIARY)
    );
    assert_eq!(w.note_of(BENEFICIARY), 60 * UNIT);
    let r = w.withdraw(BENEFICIARY, note);
    w.refused(&r, "NothingOwed");
    World::ok(&w.withdraw(BUYER, note));
    assert_eq!(w.note_of(BUYER), 940 * UNIT);
    assert_eq!(w.note_of_addr(&w.escrow.to_bytes()), 0);
    let r = w.withdraw(SELLER, note);
    w.refused(&r, "NothingOwed");

    // The agent can do both; without a beneficiary the seller receives.
    let mut t = w.terms();
    t.beneficiary = None;
    let id = w.create(BUYER, &t);
    World::ok(&w.fund(BUYER, &id, 100 * UNIT));
    World::ok(&w.call(SELLER, "accept", id.to_vec()));
    World::ok(&w.release(AGENT, &id, 1));
    World::ok(&w.refund(AGENT, &id, 0));
    assert_eq!(w.owed(SELLER, note), 40 * UNIT);
    assert_eq!(w.owed(BUYER, note), 60 * UNIT);

    // What one account is owed accumulates across escrows and is withdrawn once.
    let second = w.active();
    World::ok(&w.refund(SELLER, &second, 0));
    assert_eq!(w.owed(BUYER, note), 120 * UNIT);
    let before = w.note_of(BUYER);
    World::ok(&w.withdraw(BUYER, note));
    assert_eq!(w.note_of(BUYER), before + 120 * UNIT);
}

#[test]
fn c05_only_the_arbiter_settles_a_dispute_dividing_everything_held() {
    let mut w = world();
    let note = Asset::Note(w.note);
    let id = w.active();
    World::ok(&w.release(BUYER, &id, 0));
    for who in [AGENT, INSPECTOR, ARBITER, OUTSIDER] {
        let r = w.call(who, "openDispute", cat(&[&id, &reference_bytes(30)]));
        w.refused(&r, "Unauthorized");
    }
    let mut blank = Encoder::new();
    blank.hash(&[0; 32]).text("https://x").text("s");
    let r = w.call(SELLER, "openDispute", cat(&[&id, &blank.finish()]));
    w.refused(&r, "InvalidInput");
    let r = w.call(SELLER, "openDispute", cat(&[&id, &reference_bytes(30)]));
    World::ok(&r);
    assert_eq!(&event_named(&r, "DisputeOpened")[0][70..102], &[30; 32]);
    let e = w.escrow(&id);
    assert_eq!((e.state, e.dispute), (DISPUTED, Some([30; 32])));
    // Everything stops: no releases, refunds, second dispute or expiry, even after the deadline.
    let r = w.release(BUYER, &id, 1);
    w.refused(&r, "InvalidState");
    let r = w.refund(SELLER, &id, 1);
    w.refused(&r, "InvalidState");
    let r = w.call(BUYER, "openDispute", cat(&[&id, &reference_bytes(30)]));
    w.refused(&r, "InvalidState");
    let t = w.terms();
    w.wait_until(t.complete_by + DAY_MS);
    let r = w.call(OUTSIDER, "expire", id.to_vec());
    w.refused(&r, "InvalidState");
    // Only the arbiter, dividing exactly the 40 units held.
    for who in [BUYER, SELLER, AGENT, OUTSIDER] {
        let r = w.call(
            who,
            "applyResolution",
            World::resolution(&id, 20 * UNIT, 20 * UNIT),
        );
        w.refused(&r, "Unauthorized");
    }
    let r = w.call(
        ARBITER,
        "applyResolution",
        World::resolution(&id, 20 * UNIT, 21 * UNIT),
    );
    w.refused(&r, "ResolutionMismatch");
    let r = w.call(
        ARBITER,
        "applyResolution",
        World::resolution(&id, 15 * UNIT, 25 * UNIT),
    );
    World::ok(&r);
    let resolved = event_named(&r, "DisputeResolved");
    assert_eq!(&resolved[0][70..86], &(15 * UNIT).to_le_bytes());
    assert_eq!(&resolved[0][86..102], &(25 * UNIT).to_le_bytes());
    assert_eq!(&resolved[0][102..134], &[31; 32]);
    assert_eq!(event_named(&r, "EscrowCompleted").len(), 1);
    let e = w.escrow(&id);
    assert_eq!(
        (e.released, e.refunded, e.state),
        (75 * UNIT, 25 * UNIT, COMPLETED)
    );
    assert_eq!(w.milestone_state(&id, 0), RELEASED);
    assert_eq!(w.milestone_state(&id, 1), RESOLVED);
    assert_eq!(w.owed(BENEFICIARY, note), 75 * UNIT);
    assert_eq!(w.owed(BUYER, note), 25 * UNIT);
    let r = w.call(ARBITER, "applyResolution", World::resolution(&id, 0, 0));
    w.refused(&r, "InvalidState");

    // An escrow without an arbiter cannot be disputed.
    let mut t = w.terms();
    t.arbiter = None;
    t.fund_by = next_block_ms(&w.net) + DAY_MS;
    t.complete_by = t.fund_by + DAY_MS;
    let id = w.create(BUYER, &t);
    World::ok(&w.fund(BUYER, &id, 100 * UNIT));
    World::ok(&w.call(SELLER, "accept", id.to_vec()));
    let r = w.call(BUYER, "openDispute", cat(&[&id, &reference_bytes(30)]));
    w.refused(&r, "NoArbiter");
}

#[test]
fn c06_expiry_returns_what_is_held_to_the_buyer_or_by_the_terms() {
    let mut w = world();
    let note = Asset::Note(w.note);
    // Partly funded, by the buyer and an open funder: everything goes back to the buyer.
    let mut t = w.terms();
    t.open_funding = true;
    let partial = w.create(BUYER, &t);
    World::ok(&w.fund(BUYER, &partial, 10 * UNIT));
    World::ok(&w.fund(FUNDER, &partial, 5 * UNIT));
    // Funded, never accepted.
    let plain = w.terms();
    let unaccepted = w.create(BUYER, &plain);
    World::ok(&w.fund(BUYER, &unaccepted, 100 * UNIT));
    let unfunded = w.create(BUYER, &plain);
    // Active, one released: the rest refunds; and one whose terms release to the beneficiary.
    let active = w.active();
    World::ok(&w.release(BUYER, &active, 1));
    let mut t = w.terms();
    t.release_on_expiry = true;
    let releasing = w.create(BUYER, &t);
    World::ok(&w.fund(BUYER, &releasing, 100 * UNIT));
    World::ok(&w.call(SELLER, "accept", releasing.to_vec()));

    let r = w.call(OUTSIDER, "expire", partial.to_vec());
    w.refused(&r, "TimelockActive");
    w.wait_until(t.fund_by);
    let r = w.call(SELLER, "accept", unaccepted.to_vec());
    w.refused(&r, "Expired");
    let r = w.call(OUTSIDER, "expire", active.to_vec());
    w.refused(&r, "TimelockActive");
    for id in [partial, unaccepted, unfunded] {
        let r = w.call(OUTSIDER, "expire", id.to_vec());
        World::ok(&r);
        assert_eq!(w.escrow(&id).state, LAPSED);
    }
    assert_eq!(w.milestone_state(&unaccepted, 0), REFUNDED);
    assert_eq!(w.owed(BUYER, note), 115 * UNIT);
    assert_eq!(w.owed(FUNDER, note), 0);
    let r = w.call(OUTSIDER, "expire", partial.to_vec());
    w.refused(&r, "InvalidState");

    w.wait_until(t.complete_by);
    let r = w.call(OUTSIDER, "expire", active.to_vec());
    World::ok(&r);
    let expired = event_named(&r, "EscrowExpired");
    assert_eq!(&expired[0][70..86], &(60 * UNIT).to_le_bytes());
    assert_eq!(&expired[0][86..102], &0u128.to_le_bytes());
    assert_eq!(w.owed(BUYER, note), 175 * UNIT);
    World::ok(&w.call(OUTSIDER, "expire", releasing.to_vec()));
    assert_eq!(w.owed(BENEFICIARY, note), 140 * UNIT);
    assert_eq!(w.milestone_state(&releasing, 0), RELEASED);
    let e = w.escrow(&releasing);
    assert_eq!((e.released, e.refunded, e.state), (100 * UNIT, 0, LAPSED));
    // Every unit the contract holds is owed to someone.
    assert_eq!(
        w.note_of_addr(&w.escrow.to_bytes()),
        w.owed(BUYER, note) + w.owed(BENEFICIARY, note)
    );
}

#[test]
fn c07_native_escrows_hold_coins_and_pay_them_out_exactly() {
    let mut w = world();
    let mut t = w.terms();
    t.asset = Asset::Aey;
    t.milestones[0].amount = 3 * ONE_AEY;
    t.milestones[1].amount = 2 * ONE_AEY;
    let id = w.create(BUYER, &t);
    let r = w.fund(BUYER, &id, ONE_AEY);
    w.refused(&r, "InvalidInput");
    let r = w.fund_native(BUYER, &id, AssetId::ALNT, ONE_ALNT);
    w.refused(&r, "InvalidInput");
    let r = w.fund_native(BUYER, &id, AssetId::AEY, 6 * ONE_AEY);
    w.refused(&r, "FundingExceedsTotal");
    let buyer0 = w.native(BUYER, AssetId::AEY);
    World::ok(&w.fund_native(BUYER, &id, AssetId::AEY, 5 * ONE_AEY));
    assert_eq!(buyer0 - w.native(BUYER, AssetId::AEY), 5 * ONE_AEY);
    assert_eq!(
        w.net.balance(&w.escrow, AssetId::AEY).available,
        5 * ONE_AEY
    );
    World::ok(&w.call(SELLER, "accept", id.to_vec()));
    World::ok(&w.release(BUYER, &id, 0));
    World::ok(&w.refund(SELLER, &id, 1));
    let beneficiary0 = w.native(BENEFICIARY, AssetId::AEY);
    World::ok(&w.withdraw(BENEFICIARY, Asset::Aey));
    assert_eq!(
        w.native(BENEFICIARY, AssetId::AEY),
        beneficiary0 + 3 * ONE_AEY
    );
    let buyer1 = w.native(BUYER, AssetId::AEY);
    World::ok(&w.withdraw(BUYER, Asset::Aey));
    assert_eq!(w.native(BUYER, AssetId::AEY), buyer1 + 2 * ONE_AEY);
    assert_eq!(w.net.balance(&w.escrow, AssetId::AEY).available, 0);

    let mut t = w.terms();
    t.asset = Asset::Alnt;
    t.milestones[0].amount = 600 * ONE_ALNT;
    t.milestones[1].amount = 400 * ONE_ALNT;
    t.require_acceptance = false;
    let id = w.create(BUYER, &t);
    World::ok(&w.fund_native(BUYER, &id, AssetId::ALNT, 1_000 * ONE_ALNT));
    assert_eq!(w.escrow(&id).state, ACTIVE);
    World::ok(&w.release(BUYER, &id, 0));
    World::ok(&w.release(BUYER, &id, 1));
    assert_eq!(w.owed(BENEFICIARY, Asset::Alnt), 1_000 * ONE_ALNT);
    let beneficiary0 = w.native(BENEFICIARY, AssetId::ALNT);
    let r = w.withdraw(BENEFICIARY, Asset::Alnt);
    World::ok(&r);
    // The beneficiary paid this transaction's fee in ALnT.
    assert_eq!(r.fee_asset, AssetId::ALNT);
    assert_eq!(
        w.native(BENEFICIARY, AssetId::ALNT) + r.fee_amount,
        beneficiary0 + 1_000 * ONE_ALNT
    );
    assert_eq!(w.net.balance(&w.escrow, AssetId::ALNT).available, 0);
}

#[test]
fn c08_random_sequences_pay_each_unit_out_at_most_once() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(7_007),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // (operation, escrow, milestone, split)
    let op = (0u8..6, 0usize..3, 0u8..2, 0u128..=40);
    runner
        .run(&proptest::collection::vec(op, 6..16), |ops| {
            let mut w = world();
            let note = Asset::Note(w.note);
            let ids: Vec<[u8; 32]> = (0..3).map(|_| w.active()).collect();
            for (kind, which, index, split) in ops {
                let id = ids[which];
                let before = w.escrow(&id);
                let r = match kind {
                    0 | 1 => w.release(if kind == 0 { BUYER } else { AGENT }, &id, index),
                    2 | 3 => w.refund(if kind == 2 { SELLER } else { AGENT }, &id, index),
                    4 => w.call(BUYER, "openDispute", cat(&[&id, &reference_bytes(30)])),
                    _ => {
                        let held = before.funded - before.released - before.refunded;
                        let to_beneficiary = held.min(split * UNIT);
                        w.call(
                            ARBITER,
                            "applyResolution",
                            World::resolution(&id, to_beneficiary, held - to_beneficiary),
                        )
                    }
                };
                let after = w.escrow(&id);
                if r.status != ReceiptStatus::Success {
                    prop_assert_eq!(after.released, before.released);
                    prop_assert_eq!(after.refunded, before.refunded);
                    prop_assert_eq!(after.state, before.state);
                }
                for id in &ids {
                    let e = w.escrow(id);
                    prop_assert!(e.released + e.refunded <= e.funded);
                    if e.state == COMPLETED {
                        prop_assert_eq!(e.released + e.refunded, e.funded);
                    }
                }
                let held: u128 = ids
                    .iter()
                    .map(|id| {
                        let e = w.escrow(id);
                        e.funded - e.released - e.refunded
                    })
                    .sum();
                let owed = w.owed(BUYER, note) + w.owed(BENEFICIARY, note);
                prop_assert_eq!(w.note_of_addr(&w.escrow.to_bytes()), held + owed);
                prop_assert_eq!(held + owed, 300 * UNIT);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let mut t = w.terms();
    let inspector = w.addr(INSPECTOR);
    t.milestones = (0..16)
        .map(|_| Milestone {
            amount: 5 * UNIT,
            inspector: Some(inspector),
            condition: Some(22),
        })
        .collect();
    let r = w.call(BUYER, "createEscrow", t.encode());
    World::ok(&r);
    let create_cost = r.eu_used;
    let id = w.id_of(BUYER, 1);
    let r = w.fund(BUYER, &id, 80 * UNIT);
    World::ok(&r);
    let fund_cost = r.eu_used;
    World::ok(&w.call(SELLER, "accept", id.to_vec()));
    let r = w.release(INSPECTOR, &id, 15);
    World::ok(&r);
    let release_cost = r.eu_used;
    World::ok(&w.call(BUYER, "openDispute", cat(&[&id, &reference_bytes(30)])));
    let r = w.call(
        ARBITER,
        "applyResolution",
        World::resolution(&id, 40 * UNIT, 35 * UNIT),
    );
    World::ok(&r);
    let resolve_cost = r.eu_used;
    let second = w.call(BUYER, "createEscrow", t.encode());
    World::ok(&second);
    let id = w.id_of(BUYER, 2);
    World::ok(&w.fund(BUYER, &id, 80 * UNIT));
    w.wait_until(t.fund_by);
    let r = w.call(OUTSIDER, "expire", id.to_vec());
    World::ok(&r);
    let expire_cost = r.eu_used;
    let r = w.withdraw(BUYER, Asset::Note(w.note));
    World::ok(&r);
    let withdraw_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(ESCROW_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(
        create_cost <= 196_000,
        "createEscrow, 16 milestones: {create_cost}"
    );
    assert!(fund_cost <= 100_000, "fund, ABS-001: {fund_cost}");
    assert!(release_cost <= 49_000, "releaseMilestone: {release_cost}");
    assert!(
        resolve_cost <= 122_000,
        "applyResolution, 15 open milestones: {resolve_cost}"
    );
    assert!(
        expire_cost <= 110_000,
        "expire, 16 open milestones: {expire_cost}"
    );
    assert!(
        withdraw_cost <= 82_000,
        "withdraw, ABS-001: {withdraw_cost}"
    );
}
