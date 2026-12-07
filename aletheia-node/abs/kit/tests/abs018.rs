//! ABS-018 Public Procurement, end to end: `Abs018Procurement.arno` with its institutions and
//! roles in an `Abs014InstitutionalRegistry.arno`, bidder credentials in an
//! `Abs013GovernmentIdentity.arno` and contract payment through an `Abs007Escrow.arno`, all
//! compiled by the real compiler and driven by signed transactions on a devnet running protocol
//! version 4. Institutions, bidders, bids and credentials are synthetic. Test names map to the
//! conformance requirements in docs/abs/standards/ABS-018.md.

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
use aletheia_core::{Address, Hash32};
use aletheia_crypto::{Ed25519SigningKey, Secret};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const OFFICER: usize = 4;
/// A second procurement officer of the ministry of works.
const OFFICER_2: usize = 5;
const BUYER: usize = 6;
const BIDDER_A: usize = 7;
const BIDDER_B: usize = 8;
const BIDDER_C: usize = 9;
/// Procurement officer of the ministry of health, and nobody at works.
const OUTSIDER: usize = 10;
/// Credential issuer of the business registry.
const ISSUER: usize = 11;
/// Evaluators of the ministry of works are accounts EVALUATOR .. EVALUATOR + 15.
const EVALUATOR: usize = 12;
const ACCOUNTS: usize = 28;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const MAX_PRICE: u128 = 1_000_000;

const AEY: u16 = 0;
const ALNT: u16 = 1;
const FUNGIBLE: u16 = 2;

const DRAFT: u16 = 0;
const PUBLISHED: u16 = 1;
const BIDDING_OPEN: u16 = 2;
const BIDDING_CLOSED: u16 = 3;
const REVEAL_OPEN: u16 = 4;
const EVALUATION: u16 = 5;
const AWARDED: u16 = 6;
const CONTRACTED: u16 = 7;
const IN_EXECUTION: u16 = 8;
const DELIVERED: u16 = 9;
const WITHDRAWN: u16 = 10;
const FAILED: u16 = 11;

const PROCUREMENT_SOURCE: &str =
    "contracts/standards/abs-018-public-procurement/Abs018Procurement.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const IDENTITY_SOURCE: &str =
    "contracts/standards/abs-013-government-identity/Abs013GovernmentIdentity.arno";
const ESCROW_SOURCE: &str = "contracts/standards/abs-007-universal-escrow/Abs007Escrow.arno";

const LICENCE: &str = "abs.credential.business-licence";

fn evaluator(k: usize) -> usize {
    EVALUATOR + k
}

fn role(name: &str) -> [u8; 32] {
    blake3_text(&format!("abs.role.procurement.{name}"))
}

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

fn signer() -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x61; 32]))
}

fn public_key() -> [u8; 32] {
    signer().public_key().to_bytes()
}

fn schema_of(code: &str) -> [u8; 32] {
    blake3_text(&format!("schema:{code}"))
}

fn document_of(bidder: usize) -> [u8; 32] {
    blake3_text(&format!("bid-document-{bidder}"))
}

fn salt_of(bidder: usize) -> [u8; 32] {
    [u8::try_from(bidder).unwrap(); 32]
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
        .text(&format!("https://works.example/{n}"))
        .text("abs.source/v1");
}

fn reference_of(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    cite(&mut e, n);
    e.finish()
}

#[derive(Clone, Debug)]
struct Terms {
    institution: [u8; 32],
    reference: [u8; 32],
    subject: [u8; 32],
    kind: u16,
    asset_contract: [u8; 20],
    max_price: u128,
    buyer: [u8; 20],
    escrow: [u8; 20],
    committee: Vec<[u8; 20]>,
    threshold: u8,
    opens: u64,
    closes: u64,
    reveal_opens: u64,
    reveal_closes: u64,
    evaluation_ends: u64,
    eligibility: bool,
    credentials: Option<[u8; 20]>,
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.institution)
            .hash(&self.reference)
            .hash(&self.subject)
            .text("https://works.example/tenders/bridge")
            .text("abs.tender/v1")
            .variant(self.kind)
            .address(&self.asset_contract)
            .u128(self.max_price)
            .address(&self.buyer)
            .address(&self.escrow);
        members(&mut e, &self.committee);
        e.u8(self.threshold)
            .u64(self.opens)
            .u64(self.closes)
            .u64(self.reveal_opens)
            .u64(self.reveal_closes)
            .u64(self.evaluation_ends)
            .boolean(self.eligibility);
        match self.credentials {
            Some(c) => e.some().address(&c),
            None => e.nothing(),
        };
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
    fn optional_address(&mut self) -> Option<[u8; 20]> {
        if self.u8() == 1 {
            Some(self.address())
        } else {
            None
        }
    }
    fn optional_hash(&mut self) -> Option<[u8; 32]> {
        if self.u8() == 1 {
            Some(self.hash())
        } else {
            None
        }
    }
    fn done(&self) {
        assert_eq!(self.at, self.b.len());
    }
}

#[derive(Debug)]
struct Tender {
    institution: [u8; 32],
    subject: [u8; 32],
    max_price: u128,
    buyer: [u8; 20],
    committee: Vec<[u8; 20]>,
    threshold: u8,
    credentials: Option<[u8; 20]>,
    creator: [u8; 20],
    stage: u16,
    bids: u32,
    revealed: u32,
    winner: Option<[u8; 20]>,
    price: u128,
    agreement: Option<[u8; 32]>,
    escrow: Option<[u8; 32]>,
    milestones: u8,
    recorded: u8,
    reason: Option<[u8; 32]>,
}

fn tender(b: &[u8]) -> Tender {
    let mut r = Reader { b, at: 0 };
    let institution = r.hash();
    r.hash();
    let subject = r.hash();
    r.u16();
    r.address();
    let max_price = r.u128();
    let buyer = r.address();
    r.address();
    let n = r.u32();
    let committee = (0..n).map(|_| r.address()).collect();
    let threshold = r.u8();
    for _ in 0..5 {
        r.u64();
    }
    r.u8();
    let credentials = r.optional_address();
    let creator = r.address();
    let stage = r.u16();
    let bids = r.u32();
    let revealed = r.u32();
    let winner = r.optional_address();
    let price = r.u128();
    let agreement = r.optional_hash();
    let escrow = r.optional_hash();
    let milestones = r.u8();
    let recorded = r.u8();
    let reason = r.optional_hash();
    r.done();
    Tender {
        institution,
        subject,
        max_price,
        buyer,
        committee,
        threshold,
        credentials,
        creator,
        stage,
        bids,
        revealed,
        winner,
        price,
        agreement,
        escrow,
        milestones,
        recorded,
        reason,
    }
}

#[derive(Debug, PartialEq)]
struct Bid {
    commitment: [u8; 32],
    revealed: bool,
    document: [u8; 32],
    price: u128,
}

fn bid(b: &[u8]) -> Bid {
    let mut r = Reader { b, at: 0 };
    let commitment = r.hash();
    r.u64();
    let revealed = r.u8() == 1;
    let document = r.hash();
    let price = r.u128();
    r.done();
    Bid {
        commitment,
        revealed,
        document,
        price,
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

/// An ABS-007 escrow as a buyer would create it: no agent, arbiter or conditions.
struct EscrowSpec {
    buyer: [u8; 20],
    seller: [u8; 20],
    beneficiary: Option<[u8; 20]>,
    kind: u16,
    amounts: Vec<u128>,
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    procurement: Address,
    package: Package,
    registry: Address,
    identity: Address,
    escrow: Address,
    /// Ministry of works: OFFICER, OFFICER_2 and sixteen evaluators.
    mow: [u8; 32],
    /// Business registry: issues business licences with `public_key()`.
    brg: [u8; 32],
    reference: u64,
    serial: u64,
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
    let (procurement, package) = support::deploy(
        &mut net,
        &support::source(PROCUREMENT_SOURCE),
        registry.to_bytes().to_vec(),
    )
    .unwrap();
    let mut identity_args = Encoder::new();
    members(&mut identity_args, &governors);
    identity_args
        .u8(2)
        .u64(WINDOW)
        .address(&registry.to_bytes());
    let (identity, _) = support::deploy(
        &mut net,
        &support::source(IDENTITY_SOURCE),
        identity_args.finish(),
    )
    .unwrap();
    let (escrow, _) =
        support::deploy(&mut net, &support::source(ESCROW_SOURCE), Vec::new()).unwrap();
    let mut w = World {
        net,
        procurement,
        package,
        registry,
        identity,
        escrow,
        mow: [0; 32],
        brg: [0; 32],
        reference: 0,
        serial: 0,
    };
    let mut reps = vec![(OFFICER, role("officer")), (OFFICER_2, role("officer"))];
    for k in 0..16 {
        reps.push((evaluator(k), role("evaluator")));
    }
    w.mow = w.institution("MOW", &[[31; 32]], &reps);
    w.institution("MOH", &[[32; 32]], &[(OUTSIDER, role("officer"))]);
    w.brg = w.institution(
        "BRG",
        &[public_key()],
        &[(ISSUER, blake3_text("abs.role.identity.issuer"))],
    );
    // The business registry may issue business licences.
    let brg = w.brg;
    let mut d = Encoder::new();
    d.text(LICENCE).count(1).hash(&brg);
    d.hash(&schema_of(LICENCE))
        .text("https://schema.example/licence")
        .text("abs.schema/v1");
    d.u64(10 * 365 * DAY_MS).boolean(true);
    cite(&mut d, 82);
    let at = w.identity;
    World::ok(&w.governed_at(at, "abs013.defineType", "defineType", &d.finish()));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.procurement;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.procurement, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.procurement, routine, args);
        support::error_name(&self.package, Some(&self.procurement), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.procurement), r),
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

    fn institution(
        &mut self,
        short: &str,
        keys: &[[u8; 32]],
        reps: &[(usize, [u8; 32])],
    ) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(&format!("Office {short}"))
            .text(short)
            .variant(0)
            .nothing();
        cite(&mut e, 80);
        e.count(keys.len());
        for k in keys {
            e.fixed(k);
        }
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
        e.hash(&self.mow).address(&self.addr(who)).hash(&r);
        cite(&mut e, 83);
        self.registrars(
            "abs014.removeRepresentative",
            "removeRepresentative",
            &e.finish(),
        );
    }

    /// A business licence for a synthetic bidder, issued now and valid for a year.
    fn licence(&mut self) -> [u8; 32] {
        self.serial += 1;
        let id = blake3_text(&format!("licence-{}", self.serial));
        let mut subject = vec![u8::try_from(self.serial).unwrap(); 32];
        subject.extend_from_slice(b"synthetic-business");
        let subject = *blake3::hash(&subject).as_bytes();
        let expires = next_block_ms(&self.net) + 365 * DAY_MS;
        let mut claim = Encoder::new();
        claim
            .text("abs013.credential")
            .u32(CHAIN_ID)
            .address(&self.identity.to_bytes())
            .hash(&id)
            .hash(&self.brg)
            .hash(&subject)
            .hash(&blake3_text(LICENCE))
            .hash(&schema_of(LICENCE))
            .u64(expires);
        let signature = signer()
            .sign(&Hash32::from_bytes(hash_of(&claim.finish())))
            .to_bytes();
        let mut e = Encoder::new();
        e.hash(&id)
            .hash(&self.brg)
            .hash(&subject)
            .hash(&blake3_text(LICENCE))
            .u64(expires)
            .fixed(&public_key())
            .fixed(&signature);
        let at = self.identity;
        World::ok(&support::call(
            &mut self.net,
            ISSUER,
            at,
            "issueCredential",
            e.finish(),
        ));
        id
    }

    fn revoke_licence(&mut self, id: &[u8; 32]) {
        let at = self.identity;
        World::ok(&support::call(
            &mut self.net,
            ISSUER,
            at,
            "revoke",
            cat(&[id, &1u16.to_le_bytes()]),
        ));
    }

    fn terms(&mut self) -> Terms {
        let start = next_block_ms(&self.net) + DAY_MS;
        let closes = start + 7 * DAY_MS;
        let reveal_opens = closes + DAY_MS;
        let reveal_closes = reveal_opens + 2 * DAY_MS;
        Terms {
            institution: self.mow,
            reference: self.next_reference(),
            subject: [50; 32],
            kind: AEY,
            asset_contract: [0; 20],
            max_price: MAX_PRICE,
            buyer: self.addr(BUYER),
            escrow: self.escrow.to_bytes(),
            committee: (0..3).map(|k| self.addr(evaluator(k))).collect(),
            threshold: 2,
            opens: start,
            closes,
            reveal_opens,
            reveal_closes,
            evaluation_ends: reveal_closes + 14 * DAY_MS,
            eligibility: false,
            credentials: None,
        }
    }

    fn tender_id(&self, t: &Terms) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs018.tender")
            .u32(CHAIN_ID)
            .address(&self.procurement.to_bytes())
            .hash(&t.institution)
            .hash(&t.reference);
        hash_of(&e.finish())
    }

    fn create(&mut self, from: usize, t: &Terms) -> Receipt {
        self.call(from, "createTender", t.encode())
    }

    fn published(&mut self, t: &Terms) -> [u8; 32] {
        World::ok(&self.create(OFFICER, t));
        let id = self.tender_id(t);
        World::ok(&self.call(OFFICER, "publishTender", id.to_vec()));
        id
    }

    fn tender(&self, id: &[u8; 32]) -> Tender {
        tender(&self.view("tenderOf", id.to_vec()))
    }

    fn status(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(self.view("statusOf", id.to_vec()).try_into().unwrap())
    }

    fn bid(&self, id: &[u8; 32], bidder: usize) -> Bid {
        bid(&self.view("bidOf", cat(&[id, &self.addr(bidder)])))
    }

    fn seal(&self, id: &[u8; 32], bidder: usize, document: &[u8; 32], price: u128) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs018.bid")
            .u32(CHAIN_ID)
            .address(&self.procurement.to_bytes())
            .hash(id)
            .address(&self.addr(bidder))
            .hash(document)
            .u128(price)
            .hash(&salt_of(bidder));
        hash_of(&e.finish())
    }

    fn commit(&mut self, bidder: usize, id: &[u8; 32], price: u128) -> Receipt {
        let seal = self.seal(id, bidder, &document_of(bidder), price);
        self.call(bidder, "commitBid", cat(&[id, &seal]))
    }

    fn reveal_as(
        &mut self,
        bidder: usize,
        id: &[u8; 32],
        document: &[u8; 32],
        price: u128,
    ) -> Receipt {
        let args = cat(&[id, document, &price.to_le_bytes(), &salt_of(bidder)]);
        self.call(bidder, "revealBid", args)
    }

    fn reveal(&mut self, bidder: usize, id: &[u8; 32], price: u128) -> Receipt {
        self.reveal_as(bidder, id, &document_of(bidder), price)
    }

    fn register(&mut self, id: &[u8; 32], bidder: usize, licence: Option<[u8; 32]>) -> Receipt {
        let mut e = Encoder::new();
        e.hash(id)
            .address(&self.addr(bidder))
            .hash(&blake3_text(&format!("business-{bidder}")));
        match licence {
            Some(l) => e.some().hash(&l),
            None => e.nothing(),
        };
        self.call(OFFICER, "registerEligibility", e.finish())
    }

    fn evaluate(&mut self, member: usize, id: &[u8; 32], bidder: usize, scores: u8) -> Receipt {
        let args = cat(&[id, &self.addr(bidder), &reference_of(scores)]);
        self.call(member, "recordEvaluation", args)
    }

    fn award(&mut self, from: usize, id: &[u8; 32], bidder: usize, scores: u8) -> Receipt {
        let args = cat(&[id, &self.addr(bidder), &[scores; 32], &reference_of(60)]);
        self.call(from, "award", args)
    }

    fn cancel(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "cancelTender", cat(&[id, &reference_of(70)]))
    }

    fn milestone(&mut self, from: usize, id: &[u8; 32], index: u8) -> Receipt {
        self.call(
            from,
            "recordMilestone",
            cat(&[id, &[index], &reference_of(90 + index)]),
        )
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    /// Publishes `t`; each bidder commits and reveals its price; returns once evaluation opens.
    fn through_bidding(&mut self, t: &Terms, bids: &[(usize, u128)]) -> [u8; 32] {
        let id = self.published(t);
        self.wait_until(t.opens);
        for (bidder, price) in bids {
            World::ok(&self.commit(*bidder, &id, *price));
        }
        self.wait_until(t.reveal_opens);
        for (bidder, price) in bids {
            World::ok(&self.reveal(*bidder, &id, *price));
        }
        self.wait_until(t.reveal_closes);
        id
    }

    /// A tender awarded to BIDDER_B at 400 over BIDDER_A at 500.
    fn awarded(&mut self) -> [u8; 32] {
        let t = self.terms();
        let id = self.through_bidding(&t, &[(BIDDER_A, 500), (BIDDER_B, 400)]);
        for k in 0..2 {
            World::ok(&self.evaluate(evaluator(k), &id, BIDDER_B, 7));
        }
        World::ok(&self.award(OFFICER, &id, BIDDER_B, 7));
        id
    }

    fn escrow_spec(&self, seller: usize, amounts: &[u128]) -> EscrowSpec {
        EscrowSpec {
            buyer: self.addr(BUYER),
            seller: self.addr(seller),
            beneficiary: None,
            kind: AEY,
            amounts: amounts.to_vec(),
        }
    }

    /// Creates the escrow as `creator` and returns its id.
    fn create_escrow(&mut self, creator: usize, s: &EscrowSpec) -> [u8; 32] {
        let now = next_block_ms(&self.net);
        let mut e = Encoder::new();
        e.address(&s.buyer).address(&s.seller);
        match s.beneficiary {
            Some(b) => e.some().address(&b),
            None => e.nothing(),
        };
        e.nothing().nothing();
        e.variant(s.kind).address(&[0; 20]);
        e.count(s.amounts.len());
        for a in &s.amounts {
            e.u128(*a).nothing().nothing();
        }
        e.u64(now + 30 * DAY_MS)
            .u64(now + 365 * DAY_MS)
            .boolean(false)
            .boolean(false)
            .variant(0)
            .nothing();
        let at = self.escrow;
        World::ok(&support::call(
            &mut self.net,
            creator,
            at,
            "createEscrow",
            e.finish(),
        ));
        let who = self.addr(creator);
        let count = support::view(&self.net, at, "escrowCountOf", who.to_vec());
        support::view(&self.net, at, "escrowIdOf", cat(&[&who, &count]))
            .try_into()
            .unwrap()
    }

    fn link(&mut self, from: usize, id: &[u8; 32], escrow: &[u8; 32]) -> Receipt {
        self.call(from, "linkEscrow", cat(&[id, escrow]))
    }
}

type TermsEdit = Box<dyn Fn(&mut Terms)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 18, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(18)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 18, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(w.view("officerRole", Vec::new()), role("officer"));
    assert_eq!(w.view("evaluatorRole", Vec::new()), role("evaluator"));
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes()
    );
    let t = w.terms();
    assert_eq!(
        w.view("tenderIdOf", cat(&[&t.institution, &t.reference])),
        w.tender_id(&t).to_vec()
    );
    let id = [4; 32];
    let seal = w.view(
        "sealOf",
        cat(&[
            &id,
            &w.addr(BIDDER_A),
            &document_of(BIDDER_A),
            &77u128.to_le_bytes(),
            &salt_of(BIDDER_A),
        ]),
    );
    assert_eq!(
        seal,
        w.seal(&id, BIDDER_A, &document_of(BIDDER_A), 77).to_vec()
    );
    assert_eq!(w.view_error("tenderOf", vec![1; 32]), "NotFound");
    assert_eq!(w.view_error("statusOf", vec![1; 32]), "NotFound");
    assert_eq!(
        w.view_error("bidOf", cat(&[&[1; 32], &w.addr(BIDDER_A)])),
        "NotFound"
    );
    let r = support::deploy(
        &mut w.net,
        &support::source(PROCUREMENT_SOURCE),
        vec![0; 20],
    )
    .unwrap_err();
    assert_eq!(support::error_name(&w.package, None, &r), "ZeroAddress");
}

#[test]
fn c02_officers_draft_and_publish_tenders_with_valid_terms() {
    let mut w = world();
    let good = w.terms();
    let here = w.procurement.to_bytes();
    let identity = w.identity.to_bytes();
    let buyer = w.addr(BUYER);
    let officer = w.addr(OFFICER);
    let first = good.committee[0];
    let cases: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t| t.reference = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.subject = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.kind = FUNGIBLE), "ZeroAddress"),
        (Box::new(|t| t.asset_contract = [9; 20]), "InvalidInput"),
        (Box::new(|t| t.max_price = 0), "ZeroAmount"),
        (Box::new(|t| t.buyer = [0; 20]), "ZeroAddress"),
        (Box::new(|t| t.escrow = [0; 20]), "ZeroAddress"),
        (Box::new(move |t| t.escrow = here), "InvalidInput"),
        (
            Box::new(|t| {
                t.eligibility = true;
                t.credentials = Some([0; 20]);
            }),
            "ZeroAddress",
        ),
        (
            Box::new(move |t| t.credentials = Some(identity)),
            "InvalidInput",
        ),
        (Box::new(|t| t.committee.truncate(1)), "InvalidInput"),
        (Box::new(|t| t.threshold = 1), "InvalidInput"),
        (Box::new(|t| t.threshold = 4), "InvalidInput"),
        (Box::new(|t| t.committee[1] = [0; 20]), "ZeroAddress"),
        (Box::new(move |t| t.committee[1] = buyer), "InvalidInput"),
        (Box::new(move |t| t.committee[2] = officer), "InvalidInput"),
        (Box::new(move |t| t.committee[2] = first), "AlreadyExists"),
        (Box::new(|t| t.opens = 1), "InvalidInput"),
        (Box::new(|t| t.closes = t.opens), "InvalidInput"),
        (Box::new(|t| t.reveal_opens = t.closes - 1), "InvalidInput"),
        (
            Box::new(|t| t.reveal_closes = t.reveal_opens),
            "InvalidInput",
        ),
        (
            Box::new(|t| t.evaluation_ends = t.reveal_closes),
            "InvalidInput",
        ),
        (
            Box::new(|t| t.evaluation_ends = t.opens + 800 * DAY_MS),
            "InvalidInput",
        ),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.create(OFFICER, &t);
        w.refused(&r, wanted);
    }
    // Only the institution's own procurement officers draft its tenders.
    for who in [OUTSIDER, evaluator(0), BUYER] {
        let r = w.create(who, &good);
        w.refused(&r, "RoleMissing");
    }
    let r = w.create(OFFICER, &good);
    World::ok(&r);
    let id = w.tender_id(&good);
    let created = event_named(&r, "TenderCreated");
    assert_eq!(&created[0][10..42], &id);
    assert_eq!(&created[0][70..102], &w.mow);
    assert_eq!(&created[0][134..166], &[50; 32]);
    let t = w.tender(&id);
    assert_eq!(
        (t.institution, t.subject, t.max_price),
        (w.mow, [50; 32], MAX_PRICE)
    );
    assert_eq!(
        (t.buyer, t.creator, t.threshold),
        (w.addr(BUYER), w.addr(OFFICER), 2)
    );
    assert_eq!(t.committee, good.committee);
    assert_eq!((t.stage, t.bids, t.revealed, t.winner), (DRAFT, 0, 0, None));
    assert_eq!(w.status(&id), DRAFT);
    let r = w.create(OFFICER_2, &good);
    w.refused(&r, "AlreadyExists");
    // A draft takes no bids.
    let r = w.commit(BIDDER_A, &id, 10);
    w.refused(&r, "InvalidState");

    let r = w.call(OUTSIDER, "publishTender", id.to_vec());
    w.refused(&r, "RoleMissing");
    let r = w.call(OFFICER_2, "publishTender", id.to_vec());
    World::ok(&r);
    assert_eq!(event_named(&r, "TenderPublished").len(), 1);
    assert_eq!(w.status(&id), PUBLISHED);
    let r = w.call(OFFICER, "publishTender", id.to_vec());
    w.refused(&r, "InvalidState");
    // A draft left until bidding should have opened can no longer be published.
    let late = w.terms();
    World::ok(&w.create(OFFICER, &late));
    w.wait_until(late.opens);
    let r = w.call(OFFICER, "publishTender", w.tender_id(&late).to_vec());
    w.refused(&r, "Expired");
}

#[test]
fn c03_bids_are_sealed_until_bidding_closes_and_void_unless_revealed() {
    let mut w = world();
    let t = w.terms();
    let id = w.published(&t);
    let r = w.commit(BIDDER_A, &id, 500);
    w.refused(&r, "NotYetValid");
    w.wait_until(t.opens);
    assert_eq!(w.status(&id), BIDDING_OPEN);
    // Committee members, the buyer and the drafting officer cannot bid.
    for who in [evaluator(0), BUYER, OFFICER] {
        let r = w.commit(who, &id, 500);
        w.refused(&r, "ConflictedBidder");
    }
    let r = w.call(BIDDER_A, "commitBid", cat(&[&id, &[0; 32]]));
    w.refused(&r, "InvalidInput");
    // A bidder may replace its commitment while bidding is open.
    let first = w.seal(&id, BIDDER_A, &[66; 32], 500);
    let r = w.call(BIDDER_A, "commitBid", cat(&[&id, &first]));
    World::ok(&r);
    let committed = event_named(&r, "BidCommitted");
    assert_eq!(&committed[0][70..102], &first);
    assert_eq!(&committed[0][102..106], &1u32.to_le_bytes());
    let r = w.commit(BIDDER_A, &id, 500);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "BidCommitted")[0][102..106],
        &1u32.to_le_bytes()
    );
    World::ok(&w.commit(BIDDER_B, &id, 400));
    World::ok(&w.commit(BIDDER_C, &id, MAX_PRICE + 1));
    assert_eq!(w.tender(&id).bids, 3);
    let page = w.view("biddersOf", cat(&[&id, &1u32.to_le_bytes()]));
    let mut r = Reader { b: &page, at: 0 };
    assert_eq!(r.u32(), 3);
    for who in [BIDDER_A, BIDDER_B, BIDDER_C] {
        assert_eq!(r.address(), w.addr(who));
    }
    assert_eq!(r.u32(), 0);
    r.done();
    assert_eq!(
        w.view_error("biddersOf", cat(&[&id, &0u32.to_le_bytes()])),
        "InvalidInput"
    );
    let r = w.reveal(BIDDER_A, &id, 500);
    w.refused(&r, "NotYetValid");

    w.wait_until(t.closes);
    assert_eq!(w.status(&id), BIDDING_CLOSED);
    let r = w.commit(OUTSIDER, &id, 300);
    w.refused(&r, "Expired");
    let r = w.reveal(BIDDER_A, &id, 500);
    w.refused(&r, "NotYetValid");

    w.wait_until(t.reveal_opens);
    assert_eq!(w.status(&id), REVEAL_OPEN);
    let r = w.evaluate(evaluator(0), &id, BIDDER_A, 7);
    w.refused(&r, "InvalidState");
    let r = w.reveal(BIDDER_A, &id, 501);
    w.refused(&r, "BidMismatch");
    // The replaced commitment no longer counts.
    let r = w.reveal_as(BIDDER_A, &id, &[66; 32], 500);
    w.refused(&r, "BidMismatch");
    let r = w.reveal(OUTSIDER, &id, 500);
    w.refused(&r, "NotFound");
    let r = w.reveal(BIDDER_A, &id, 500);
    World::ok(&r);
    let revealed = event_named(&r, "BidRevealed");
    assert_eq!(&revealed[0][70..86], &500u128.to_le_bytes());
    assert_eq!(&revealed[0][86..118], &document_of(BIDDER_A));
    let r = w.reveal(BIDDER_A, &id, 500);
    w.refused(&r, "AlreadyExists");
    let r = w.reveal(BIDDER_C, &id, MAX_PRICE + 1);
    w.refused(&r, "PriceAboveCeiling");

    w.wait_until(t.reveal_closes);
    let r = w.reveal(BIDDER_B, &id, 400);
    w.refused(&r, "Expired");
    assert_eq!(w.status(&id), EVALUATION);
    assert_eq!(
        w.bid(&id, BIDDER_A),
        Bid {
            commitment: w.seal(&id, BIDDER_A, &document_of(BIDDER_A), 500),
            revealed: true,
            document: document_of(BIDDER_A),
            price: 500,
        }
    );
    assert!(!w.bid(&id, BIDDER_B).revealed);
    assert!(!w.bid(&id, BIDDER_C).revealed);
    let after = w.tender(&id);
    assert_eq!((after.bids, after.revealed), (3, 1));
}

#[test]
fn c04_the_committee_evaluates_and_an_officer_awards_on_its_threshold() {
    let mut w = world();
    let t = w.terms();
    let id = w.published(&t);
    w.wait_until(t.opens);
    World::ok(&w.commit(BIDDER_A, &id, 500));
    World::ok(&w.commit(BIDDER_B, &id, 400));
    World::ok(&w.commit(BIDDER_C, &id, 300));
    w.wait_until(t.reveal_opens);
    World::ok(&w.reveal(BIDDER_A, &id, 500));
    World::ok(&w.reveal(BIDDER_B, &id, 400));
    w.wait_until(t.reveal_closes);

    // Only committee members who hold the evaluator role evaluate, and only revealed bids.
    for who in [OUTSIDER, evaluator(3), OFFICER] {
        let r = w.evaluate(who, &id, BIDDER_A, 7);
        w.refused(&r, "RoleMissing");
    }
    let r = w.evaluate(evaluator(0), &id, BIDDER_C, 7);
    w.refused(&r, "InvalidState");
    let r = w.evaluate(evaluator(0), &id, OUTSIDER, 7);
    w.refused(&r, "NotFound");
    let mut zero = Encoder::new();
    zero.hash(&[0; 32]).text("").text("");
    let r = w.call(
        evaluator(0),
        "recordEvaluation",
        cat(&[&id, &w.addr(BIDDER_B), &zero.finish()]),
    );
    w.refused(&r, "InvalidInput");

    let r = w.evaluate(evaluator(0), &id, BIDDER_B, 7);
    World::ok(&r);
    let recorded = event_named(&r, "EvaluationRecorded");
    assert_eq!(&recorded[0][70..90], &w.addr(BIDDER_B));
    assert_eq!(&recorded[0][90..122], &[7; 32]);
    let r = w.award(OFFICER, &id, BIDDER_B, 7);
    w.refused(&r, "ThresholdNotMet");
    // A split committee awards nothing.
    World::ok(&w.evaluate(evaluator(1), &id, BIDDER_A, 7));
    for bidder in [BIDDER_A, BIDDER_B] {
        let r = w.award(OFFICER, &id, bidder, 7);
        w.refused(&r, "ThresholdNotMet");
    }
    // A member changes its evaluation by recording again.
    World::ok(&w.evaluate(evaluator(1), &id, BIDDER_B, 7));
    let b = w.view("evaluationOf", cat(&[&id, &w.addr(evaluator(1))]));
    assert_eq!(b, cat(&[&w.addr(BIDDER_B), &[7; 32]]));
    let r = w.award(evaluator(0), &id, BIDDER_B, 7);
    w.refused(&r, "RoleMissing");
    let r = w.award(OFFICER, &id, BIDDER_B, 8);
    w.refused(&r, "ThresholdNotMet");
    let mut blank = Encoder::new();
    blank.hash(&[0; 32]).text("").text("");
    let r = w.call(
        OFFICER,
        "award",
        cat(&[&id, &w.addr(BIDDER_B), &[7; 32], &blank.finish()]),
    );
    w.refused(&r, "InvalidInput");
    let r = w.award(OFFICER, &id, BIDDER_C, 7);
    w.refused(&r, "InvalidState");
    // A member dismissed from the evaluator role no longer counts.
    w.dismiss(evaluator(1), role("evaluator"));
    let r = w.award(OFFICER, &id, BIDDER_B, 7);
    w.refused(&r, "ThresholdNotMet");
    let r = w.evaluate(evaluator(1), &id, BIDDER_B, 7);
    w.refused(&r, "RoleMissing");
    World::ok(&w.evaluate(evaluator(2), &id, BIDDER_B, 7));
    let r = w.award(OFFICER_2, &id, BIDDER_B, 7);
    World::ok(&r);
    let awarded = event_named(&r, "TenderAwarded");
    assert_eq!(&awarded[0][70..90], &w.addr(BIDDER_B));
    assert_eq!(&awarded[0][90..106], &400u128.to_le_bytes());
    assert_eq!(&awarded[0][106..138], &[7; 32]);
    assert_eq!(&awarded[0][138..170], &[60; 32]);
    assert_eq!(awarded[0][170], 2);
    let a = w.tender(&id);
    assert_eq!(
        (a.stage, a.winner, a.price),
        (AWARDED, Some(w.addr(BIDDER_B)), 400)
    );
    assert_eq!(a.agreement, Some([60; 32]));
    assert_eq!(w.status(&id), AWARDED);
    let r = w.evaluate(evaluator(0), &id, BIDDER_A, 7);
    w.refused(&r, "InvalidState");
    let r = w.award(OFFICER, &id, BIDDER_B, 7);
    w.refused(&r, "InvalidState");
}

#[test]
fn c05_tenders_fail_without_bids_or_award_and_officers_cancel_with_a_reason() {
    let mut w = world();
    // Nobody reveals: the tender fails when the reveal closes.
    let t = w.terms();
    let id = w.published(&t);
    w.wait_until(t.opens);
    World::ok(&w.commit(BIDDER_A, &id, 500));
    w.wait_until(t.reveal_closes);
    assert_eq!(w.status(&id), FAILED);
    let r = w.evaluate(evaluator(0), &id, BIDDER_A, 7);
    w.refused(&r, "InvalidState");
    let r = w.cancel(OFFICER, &id);
    World::ok(&r);
    let cancelled = event_named(&r, "TenderCancelled");
    assert_eq!(&cancelled[0][70..72], &FAILED.to_le_bytes());
    assert_eq!(&cancelled[0][72..104], &[70; 32]);
    assert_eq!(w.status(&id), WITHDRAWN);
    assert_eq!(w.tender(&id).reason, Some([70; 32]));

    // No award before evaluation ends: the tender fails.
    let t = w.terms();
    let id = w.through_bidding(&t, &[(BIDDER_A, 500)]);
    World::ok(&w.evaluate(evaluator(0), &id, BIDDER_A, 7));
    World::ok(&w.evaluate(evaluator(1), &id, BIDDER_A, 7));
    w.wait_until(t.evaluation_ends);
    assert_eq!(w.status(&id), FAILED);
    let r = w.award(OFFICER, &id, BIDDER_A, 7);
    w.refused(&r, "InvalidState");

    // A draft is cancelled by an officer, citing a reason, once.
    let t = w.terms();
    World::ok(&w.create(OFFICER, &t));
    let id = w.tender_id(&t);
    let r = w.cancel(OUTSIDER, &id);
    w.refused(&r, "RoleMissing");
    let mut blank = Encoder::new();
    blank.hash(&[0; 32]).text("").text("");
    let r = w.call(OFFICER, "cancelTender", cat(&[&id, &blank.finish()]));
    w.refused(&r, "InvalidInput");
    let r = w.cancel(OFFICER_2, &id);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "TenderCancelled")[0][70..72],
        &DRAFT.to_le_bytes()
    );
    let r = w.call(OFFICER, "publishTender", id.to_vec());
    w.refused(&r, "InvalidState");
    let r = w.cancel(OFFICER, &id);
    w.refused(&r, "InvalidState");

    // An award can be cancelled before its escrow is linked.
    let id = w.awarded();
    let r = w.cancel(OFFICER, &id);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "TenderCancelled")[0][70..72],
        &AWARDED.to_le_bytes()
    );
    let spec = w.escrow_spec(BIDDER_B, &[400]);
    let escrow = w.create_escrow(BUYER, &spec);
    let r = w.link(OFFICER, &id, &escrow);
    w.refused(&r, "InvalidState");
}

#[test]
fn c06_eligibility_needs_a_current_credential_at_registration_and_award() {
    let mut w = world();
    let mut t = w.terms();
    t.eligibility = true;
    t.credentials = Some(w.identity.to_bytes());
    World::ok(&w.create(OFFICER, &t));
    let id = w.tender_id(&t);
    let licence_a = w.licence();
    let r = w.register(&id, BIDDER_A, Some(licence_a));
    w.refused(&r, "InvalidState");
    World::ok(&w.call(OFFICER, "publishTender", id.to_vec()));

    let mut e = Encoder::new();
    e.hash(&id)
        .address(&w.addr(BIDDER_A))
        .hash(&[5; 32])
        .some()
        .hash(&licence_a);
    let r = w.call(OUTSIDER, "registerEligibility", e.finish());
    w.refused(&r, "RoleMissing");
    let r = w.register(&id, BUYER, Some(licence_a));
    w.refused(&r, "ConflictedBidder");
    let r = w.register(&id, evaluator(0), Some(licence_a));
    w.refused(&r, "ConflictedBidder");
    let mut e = Encoder::new();
    e.hash(&id).address(&[0; 20]).hash(&[5; 32]).nothing();
    let r = w.call(OFFICER, "registerEligibility", e.finish());
    w.refused(&r, "ZeroAddress");
    let mut e = Encoder::new();
    e.hash(&id)
        .address(&w.addr(BIDDER_A))
        .hash(&[0; 32])
        .nothing();
    let r = w.call(OFFICER, "registerEligibility", e.finish());
    w.refused(&r, "InvalidInput");
    let r = w.register(&id, BIDDER_A, None);
    w.refused(&r, "BidderNotEligible");
    let r = w.register(&id, BIDDER_A, Some([77; 32]));
    w.refused(&r, "BidderNotEligible");
    let r = w.register(&id, BIDDER_A, Some(licence_a));
    World::ok(&r);
    let registered = event_named(&r, "EligibilityRegistered");
    assert_eq!(&registered[0][70..90], &w.addr(BIDDER_A));
    assert_eq!(
        &registered[0][90..122],
        &blake3_text(&format!("business-{BIDDER_A}"))
    );
    let stored = w.view("eligibilityOf", cat(&[&id, &w.addr(BIDDER_A)]));
    assert_eq!(
        stored,
        cat(&[
            &blake3_text(&format!("business-{BIDDER_A}")),
            &[1],
            &licence_a
        ])
    );
    let licence_b = w.licence();
    World::ok(&w.register(&id, BIDDER_B, Some(licence_b)));

    w.wait_until(t.opens);
    let r = w.commit(BIDDER_C, &id, 300);
    w.refused(&r, "BidderNotEligible");
    World::ok(&w.commit(BIDDER_A, &id, 400));
    World::ok(&w.commit(BIDDER_B, &id, 450));
    w.wait_until(t.closes);
    let r = w.register(&id, BIDDER_C, Some(licence_b));
    w.refused(&r, "Expired");
    w.wait_until(t.reveal_opens);
    World::ok(&w.reveal(BIDDER_A, &id, 400));
    World::ok(&w.reveal(BIDDER_B, &id, 450));
    w.wait_until(t.reveal_closes);
    // A's licence is revoked before award: A can no longer be awarded.
    for k in 0..2 {
        World::ok(&w.evaluate(evaluator(k), &id, BIDDER_A, 7));
    }
    w.revoke_licence(&licence_a);
    let r = w.award(OFFICER, &id, BIDDER_A, 7);
    w.refused(&r, "BidderNotEligible");
    for k in 0..2 {
        World::ok(&w.evaluate(evaluator(k), &id, BIDDER_B, 8));
    }
    World::ok(&w.award(OFFICER, &id, BIDDER_B, 8));
    assert_eq!(w.tender(&id).credentials, Some(w.identity.to_bytes()));

    // A tender without eligibility takes no registrations; one without a register needs none.
    let open = w.terms();
    let open_id = w.published(&open);
    let r = w.register(&open_id, BIDDER_A, None);
    w.refused(&r, "InvalidState");
    let mut listed = w.terms();
    listed.eligibility = true;
    let listed_id = w.published(&listed);
    World::ok(&w.register(&listed_id, BIDDER_A, None));
    w.wait_until(listed.opens);
    World::ok(&w.commit(BIDDER_A, &listed_id, 10));
    let r = w.commit(BIDDER_B, &listed_id, 10);
    w.refused(&r, "BidderNotEligible");
}

#[test]
fn c07_the_award_is_paid_through_a_matching_escrow_and_milestones_complete_it() {
    let mut w = world();
    let id = w.awarded();
    let unknown = [3; 32];
    let r = w.link(OFFICER, &id, &unknown);
    w.refused(&r, "NotFound");
    // Every escrow that does not pay the awarded bidder the awarded price from the buyer.
    let a = w.addr(BIDDER_A);
    let outsider = w.addr(OUTSIDER);
    let mut wrong: Vec<EscrowSpec> = vec![
        w.escrow_spec(BIDDER_A, &[400]),
        w.escrow_spec(BIDDER_B, &[500]),
        w.escrow_spec(BIDDER_B, &[100, 200]),
    ];
    let mut other_buyer = w.escrow_spec(BIDDER_B, &[400]);
    other_buyer.buyer = outsider;
    wrong.push(other_buyer);
    let mut native = w.escrow_spec(BIDDER_B, &[400]);
    native.kind = ALNT;
    wrong.push(native);
    let mut redirected = w.escrow_spec(BIDDER_B, &[400]);
    redirected.beneficiary = Some(a);
    wrong.push(redirected);
    for spec in &wrong {
        let escrow = w.create_escrow(OUTSIDER, spec);
        let r = w.link(OFFICER, &id, &escrow);
        w.refused(&r, "EscrowMismatch");
    }
    // A cancelled escrow pays nobody.
    let spec = w.escrow_spec(BIDDER_B, &[150, 250]);
    let cancelled = w.create_escrow(BUYER, &spec);
    let at = w.escrow;
    World::ok(&support::call(
        &mut w.net,
        BUYER,
        at,
        "cancel",
        cat(&[&cancelled, &[1; 32]]),
    ));
    let r = w.link(OFFICER, &id, &cancelled);
    w.refused(&r, "EscrowMismatch");

    let escrow = w.create_escrow(BUYER, &spec);
    let r = w.link(OUTSIDER, &id, &escrow);
    w.refused(&r, "RoleMissing");
    let r = w.link(OFFICER, &id, &escrow);
    World::ok(&r);
    let linked = event_named(&r, "EscrowLinked");
    assert_eq!(&linked[0][70..102], &escrow);
    assert_eq!(linked[0][102], 2);
    let c = w.tender(&id);
    assert_eq!(
        (c.stage, c.escrow, c.milestones, c.recorded),
        (CONTRACTED, Some(escrow), 2, 0)
    );
    let r = w.link(OFFICER, &id, &escrow);
    w.refused(&r, "InvalidState");
    // One escrow pays one tender.
    let second = w.awarded();
    let r = w.link(OFFICER, &second, &escrow);
    w.refused(&r, "AlreadyExists");

    // Milestones are recorded in order, with evidence; the last one completes the tender.
    let r = w.milestone(OFFICER, &id, 1);
    w.refused(&r, "InvalidInput");
    let mut blank = Encoder::new();
    blank.hash(&[0; 32]).text("").text("");
    let r = w.call(
        OFFICER,
        "recordMilestone",
        cat(&[&id, &[0], &blank.finish()]),
    );
    w.refused(&r, "InvalidInput");
    let r = w.milestone(OUTSIDER, &id, 0);
    w.refused(&r, "RoleMissing");
    let r = w.milestone(OFFICER, &id, 0);
    World::ok(&r);
    let recorded = event_named(&r, "MilestoneRecorded");
    assert_eq!(recorded[0][70], 0);
    assert_eq!(&recorded[0][71..103], &[90; 32]);
    assert_eq!(&recorded[0][103..105], &IN_EXECUTION.to_le_bytes());
    let r = w.cancel(OFFICER, &id);
    w.refused(&r, "InvalidState");
    World::ok(&w.milestone(OFFICER_2, &id, 1));
    let d = w.tender(&id);
    assert_eq!((d.stage, d.recorded), (DELIVERED, 2));
    assert_eq!(w.status(&id), DELIVERED);
    let r = w.milestone(OFFICER, &id, 2);
    w.refused(&r, "InvalidState");
    // Nothing can be recorded before an escrow is linked.
    let r = w.milestone(OFFICER, &second, 0);
    w.refused(&r, "InvalidState");
}

#[test]
fn c08_random_bids_are_counted_revealed_and_awarded_as_the_model_predicts() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(18_018),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Per bidder: commits, commits a decoy first, reveal (none, true, false), price.
    let plan = (any::<bool>(), any::<bool>(), 0u8..3, 1u128..1_200_000);
    runner
        .run(&proptest::collection::vec(plan, 3), |plans| {
            let mut w = world();
            let t = w.terms();
            let id = w.published(&t);
            w.wait_until(t.opens);
            let bidders = [BIDDER_A, BIDDER_B, BIDDER_C];
            let mut committed = 0u32;
            for (k, (commits, decoy, _, price)) in plans.iter().enumerate() {
                if *commits {
                    if *decoy {
                        World::ok(&w.commit(bidders[k], &id, price + 1));
                    }
                    World::ok(&w.commit(bidders[k], &id, *price));
                    committed += 1;
                }
            }
            w.wait_until(t.reveal_opens);
            let mut valid: Vec<(usize, u128)> = Vec::new();
            for (k, (commits, _, reveal, price)) in plans.iter().enumerate() {
                let bidder = bidders[k];
                let r = match reveal {
                    1 => w.reveal(bidder, &id, *price),
                    2 => w.reveal(bidder, &id, price + 2),
                    _ => continue,
                };
                if !commits {
                    w.refused(&r, "NotFound");
                } else if *reveal == 2 {
                    w.refused(&r, "BidMismatch");
                } else if *price > MAX_PRICE {
                    w.refused(&r, "PriceAboveCeiling");
                } else {
                    World::ok(&r);
                    valid.push((bidder, *price));
                }
            }
            w.wait_until(t.reveal_closes);
            let after = w.tender(&id);
            prop_assert_eq!(after.bids, committed);
            prop_assert_eq!(after.revealed, u32::try_from(valid.len()).unwrap());
            for (k, (commits, _, _, price)) in plans.iter().enumerate() {
                if *commits {
                    let b = w.bid(&id, bidders[k]);
                    let wanted = valid.iter().any(|(who, _)| *who == bidders[k]);
                    prop_assert_eq!(b.revealed, wanted);
                    prop_assert_eq!(b.price, if wanted { *price } else { 0 });
                }
            }
            if valid.is_empty() {
                prop_assert_eq!(w.status(&id), FAILED);
                return Ok(());
            }
            prop_assert_eq!(w.status(&id), EVALUATION);
            // The committee supports the lowest valid price, the first on a tie.
            let (winner, price) = valid
                .iter()
                .copied()
                .fold(valid[0], |best, b| if b.1 < best.1 { b } else { best });
            for k in 0..2 {
                World::ok(&w.evaluate(evaluator(k), &id, winner, 3));
            }
            World::ok(&w.award(OFFICER, &id, winner, 3));
            let a = w.tender(&id);
            prop_assert_eq!(a.winner, Some(w.addr(winner)));
            prop_assert_eq!(a.price, price);
            prop_assert_eq!(a.stage, AWARDED);
            Ok(())
        })
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let mut t = w.terms();
    t.committee = (0..16).map(|k| w.addr(evaluator(k))).collect();
    t.threshold = 16;
    t.eligibility = true;
    t.credentials = Some(w.identity.to_bytes());
    let r = w.create(OFFICER, &t);
    World::ok(&r);
    let create_cost = r.eu_used;
    let id = w.tender_id(&t);
    let r = w.call(OFFICER, "publishTender", id.to_vec());
    World::ok(&r);
    let publish_cost = r.eu_used;
    let licence = w.licence();
    let r = w.register(&id, BIDDER_A, Some(licence));
    World::ok(&r);
    let register_cost = r.eu_used;
    w.wait_until(t.opens);
    let r = w.commit(BIDDER_A, &id, 900);
    World::ok(&r);
    let commit_cost = r.eu_used;
    w.wait_until(t.reveal_opens);
    let r = w.reveal(BIDDER_A, &id, 900);
    World::ok(&r);
    let reveal_cost = r.eu_used;
    w.wait_until(t.reveal_closes);
    let mut evaluate_cost = 0;
    for k in 0..16 {
        let r = w.evaluate(evaluator(k), &id, BIDDER_A, 7);
        World::ok(&r);
        evaluate_cost = evaluate_cost.max(r.eu_used);
    }
    // Sixteen supporters, every one re-checked, and the credential.
    let r = w.award(OFFICER, &id, BIDDER_A, 7);
    World::ok(&r);
    assert_eq!(event_named(&r, "TenderAwarded")[0][170], 16);
    let award_cost = r.eu_used;
    let spec = w.escrow_spec(BIDDER_A, &[300, 600]);
    let escrow = w.create_escrow(BUYER, &spec);
    let r = w.link(OFFICER, &id, &escrow);
    World::ok(&r);
    let link_cost = r.eu_used;
    let r = w.milestone(OFFICER, &id, 0);
    World::ok(&r);
    let milestone_cost = r.eu_used;
    let other = w.terms();
    World::ok(&w.create(OFFICER, &other));
    let r = w.cancel(OFFICER, &w.tender_id(&other));
    World::ok(&r);
    let cancel_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again =
        aletheia_abs::compile("contract.arno", &support::source(PROCUREMENT_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(create_cost <= 82_000, "createTender: {create_cost}");
    assert!(publish_cost <= 69_000, "publishTender: {publish_cost}");
    assert!(
        register_cost <= 91_000,
        "registerEligibility: {register_cost}"
    );
    assert!(commit_cost <= 59_000, "commitBid: {commit_cost}");
    assert!(reveal_cost <= 44_000, "revealBid: {reveal_cost}");
    assert!(evaluate_cost <= 74_000, "recordEvaluation: {evaluate_cost}");
    assert!(award_cost <= 614_000, "award, 16: {award_cost}");
    assert!(link_cost <= 101_000, "linkEscrow: {link_cost}");
    assert!(
        milestone_cost <= 71_000,
        "recordMilestone: {milestone_cost}"
    );
    assert!(cancel_cost <= 67_000, "cancelTender: {cancel_cost}");
}
