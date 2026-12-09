//! ABS-020 Digital Agreement, end to end: `Abs020Agreement.arno` with payment escrows in an
//! `Abs007Escrow.arno`, both compiled by the real compiler and driven by signed transactions on
//! a devnet running protocol version 4. Parties, documents and keys are synthetic. Test names
//! map to the conformance requirements in docs/abs/standards/ABS-020.md.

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

/// Parties are accounts PARTY .. PARTY + 15; the first is the seller, the second the buyer.
const PARTY: usize = 1;
const RESOLVER: usize = 17;
const OUTSIDER: usize = 18;
const RELAYER: usize = 19;
const ACCOUNTS: usize = 20;

const SELLER: usize = PARTY;
const BUYER: usize = PARTY + 1;
/// A witness: a party whose signature is not required.
const WITNESS: usize = PARTY + 2;

const DAY_MS: u64 = 86_400_000;

const DRAFT: u16 = 0;
const PARTIALLY_SIGNED: u16 = 1;
const EXECUTED: u16 = 2;
const AMENDED: u16 = 3;
const TERMINATED: u16 = 4;
const ELAPSED: u16 = 5;

const MUTUAL: u16 = 0;
const RESOLUTION: u16 = 1;
const EITHER: u16 = 2;

const AGREEMENT_SOURCE: &str = "contracts/standards/abs-020-digital-agreement/Abs020Agreement.arno";
const ESCROW_SOURCE: &str = "contracts/standards/abs-007-universal-escrow/Abs007Escrow.arno";

fn party(k: usize) -> usize {
    PARTY + k
}

fn role(name: &str) -> [u8; 32] {
    blake3_text(&format!("abs.agreement.role.{name}"))
}

fn key(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x70 + n; 32]))
}

fn public(n: u8) -> [u8; 32] {
    key(n).public_key().to_bytes()
}

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

fn reference_of(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(&[n; 32])
        .text(&format!("https://agreements.example/{n}"))
        .text("abs.source/v1");
    e.finish()
}

// ---------------------------------------------------------------- encodings

#[derive(Clone, Debug)]
struct Terms {
    reference: [u8; 32],
    document: [u8; 32],
    parties: Vec<([u8; 20], [u8; 32], bool)>,
    sign_by: u64,
    effective: u64,
    expires: Option<u64>,
    termination: u16,
    resolver: Option<[u8; 20]>,
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.reference)
            .hash(&self.document)
            .text("https://agreements.example/document")
            .text("abs.agreement/v1");
        e.count(self.parties.len());
        for (account, r, required) in &self.parties {
            e.address(account).hash(r).boolean(*required);
        }
        e.u64(self.sign_by).u64(self.effective);
        match self.expires {
            Some(x) => e.some().u64(x),
            None => e.nothing(),
        };
        e.variant(self.termination);
        match self.resolver {
            Some(r) => e.some().address(&r),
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
    fn address(&mut self) -> [u8; 20] {
        self.take(20).try_into().unwrap()
    }
    fn hash(&mut self) -> [u8; 32] {
        self.take(32).try_into().unwrap()
    }
    fn present(&mut self) -> bool {
        self.u8() == 1
    }
    fn optional_u64(&mut self) -> Option<u64> {
        if self.present() {
            Some(self.u64())
        } else {
            None
        }
    }
    fn optional_address(&mut self) -> Option<[u8; 20]> {
        if self.present() {
            Some(self.address())
        } else {
            None
        }
    }
    fn optional_hash(&mut self) -> Option<[u8; 32]> {
        if self.present() {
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
struct Agreement {
    proposer: [u8; 20],
    document: [u8; 32],
    parties: Vec<([u8; 20], [u8; 32], bool)>,
    required_signers: u8,
    required_signed: u8,
    signatures: u8,
    sign_by: u64,
    expires: Option<u64>,
    executed_at: Option<u64>,
    termination: u16,
    resolver: Option<[u8; 20]>,
    amends: Option<[u8; 32]>,
    amended_by: Option<[u8; 32]>,
    escrow: Option<([u8; 20], [u8; 32])>,
    dispute: Option<[u8; 32]>,
    reason: Option<[u8; 32]>,
    stage: u16,
}

fn agreement(b: &[u8]) -> Agreement {
    let mut r = Reader { b, at: 0 };
    let proposer = r.address();
    r.hash();
    let document = r.hash();
    let n = r.u32();
    let parties = (0..n)
        .map(|_| (r.address(), r.hash(), r.u8() == 1))
        .collect();
    let required_signers = r.u8();
    let required_signed = r.u8();
    let signatures = r.u8();
    r.u64();
    let sign_by = r.u64();
    r.u64();
    let expires = r.optional_u64();
    let executed_at = r.optional_u64();
    let termination = r.u16();
    let resolver = r.optional_address();
    let amends = r.optional_hash();
    let amended_by = r.optional_hash();
    let escrow = if r.present() {
        Some((r.address(), r.hash()))
    } else {
        None
    };
    let dispute = r.optional_hash();
    let reason = r.optional_hash();
    let stage = r.u16();
    r.done();
    Agreement {
        proposer,
        document,
        parties,
        required_signers,
        required_signed,
        signatures,
        sign_by,
        expires,
        executed_at,
        termination,
        resolver,
        amends,
        amended_by,
        escrow,
        dispute,
        reason,
        stage,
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
    agreements: Address,
    package: Package,
    escrow: Address,
    reference: u64,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let (agreements, package) =
        support::deploy(&mut net, &support::source(AGREEMENT_SOURCE), Vec::new()).unwrap();
    let (escrow, _) =
        support::deploy(&mut net, &support::source(ESCROW_SOURCE), Vec::new()).unwrap();
    World {
        net,
        agreements,
        package,
        escrow,
        reference: 0,
    }
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.agreements;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.agreements, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.agreements, routine, args);
        support::error_name(&self.package, Some(&self.agreements), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.agreements), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x2A; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    /// A sale between the seller and the buyer, witnessed, signed within a week, in force
    /// from now for a year, ended only by mutual consent.
    fn terms(&mut self) -> Terms {
        let now = next_block_ms(&self.net);
        Terms {
            reference: self.next_reference(),
            document: [40; 32],
            parties: vec![
                (self.addr(SELLER), role("seller"), true),
                (self.addr(BUYER), role("buyer"), true),
                (self.addr(WITNESS), role("witness"), false),
            ],
            sign_by: now + 7 * DAY_MS,
            effective: now,
            expires: Some(now + 365 * DAY_MS),
            termination: MUTUAL,
            resolver: None,
        }
    }

    /// The sale, ended as `termination` allows with `resolver`.
    fn terms_with(&mut self, termination: u16, resolver: [u8; 20]) -> Terms {
        let mut t = self.terms();
        t.termination = termination;
        t.resolver = Some(resolver);
        t
    }

    /// The parties PARTY .. PARTY + n, all required.
    fn terms_of(&mut self, n: usize) -> Terms {
        let mut t = self.terms();
        t.parties = (0..n)
            .map(|k| (self.addr(party(k)), role("party"), true))
            .collect();
        t
    }

    fn id_of(&self, proposer: usize, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs020.agreement")
            .u32(CHAIN_ID)
            .address(&self.agreements.to_bytes())
            .address(&self.addr(proposer))
            .hash(reference);
        hash_of(&e.finish())
    }

    fn propose(&mut self, from: usize, t: &Terms) -> Receipt {
        self.call(from, "propose", t.encode())
    }

    fn proposed(&mut self, t: &Terms) -> [u8; 32] {
        let from = self.proposer_of(t);
        World::ok(&self.propose(from, t));
        self.id_of(from, &t.reference)
    }

    /// The first party's account index.
    fn proposer_of(&self, t: &Terms) -> usize {
        (0..ACCOUNTS)
            .find(|i| self.addr(*i) == t.parties[0].0)
            .unwrap()
    }

    fn sign(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "sign", id.to_vec())
    }

    /// Proposes `t` and has every required party sign.
    fn executed(&mut self, t: &Terms) -> [u8; 32] {
        let id = self.proposed(t);
        for (account, _, required) in t.parties.clone() {
            if required {
                let who = (0..ACCOUNTS).find(|i| self.addr(*i) == account).unwrap();
                World::ok(&self.sign(who, &id));
            }
        }
        assert_eq!(self.status(&id), EXECUTED);
        id
    }

    fn agreement(&self, id: &[u8; 32]) -> Agreement {
        agreement(&self.view("agreementOf", id.to_vec()))
    }

    fn status(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(self.view("statusOf", id.to_vec()).try_into().unwrap())
    }

    /// (matches, status, in force).
    fn verify(&self, id: &[u8; 32], document: &[u8; 32]) -> (bool, u16, bool) {
        let b = self.view("verify", cat(&[id, document]));
        let mut r = Reader { b: &b, at: 0 };
        let v = (r.u8() == 1, r.u16(), r.u8() == 1);
        r.done();
        v
    }

    fn digest(&self, id: &[u8; 32], document: &[u8; 32], who: usize) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs020.sign")
            .u32(CHAIN_ID)
            .address(&self.agreements.to_bytes())
            .hash(id)
            .hash(document)
            .address(&self.addr(who));
        hash_of(&e.finish())
    }

    fn set_key(&mut self, who: usize, n: u8) -> Receipt {
        self.call(who, "setSigningKey", public(n).to_vec())
    }

    /// `who`'s signature over the agreement with key `n`, submitted by `from`.
    fn sign_by_key(
        &mut self,
        from: usize,
        id: &[u8; 32],
        document: &[u8; 32],
        who: usize,
        n: u8,
    ) -> Receipt {
        let digest = self.digest(id, document, who);
        let signature = key(n).sign(&Hash32::from_bytes(digest)).to_bytes();
        let args = cat(&[id, &self.addr(who), &signature]);
        self.call(from, "signWithSignature", args)
    }

    fn terminate(&mut self, from: usize, id: &[u8; 32], reason: u8) -> Receipt {
        self.call(from, "terminate", cat(&[id, &reference_of(reason)]))
    }

    fn amend(&mut self, from: usize, original: &[u8; 32], t: &Terms) -> Receipt {
        self.call(from, "amend", cat(&[original, &t.encode()]))
    }

    /// An ABS-007 escrow from `buyer` to `seller`, naming `agreement` if given.
    fn create_escrow(
        &mut self,
        buyer: usize,
        seller: usize,
        agreement: Option<[u8; 32]>,
    ) -> [u8; 32] {
        let now = next_block_ms(&self.net);
        let mut e = Encoder::new();
        e.address(&self.addr(buyer)).address(&self.addr(seller));
        e.nothing().nothing().nothing();
        e.variant(0).address(&[0; 20]);
        e.count(1).u128(100).nothing().nothing();
        e.u64(now + 30 * DAY_MS)
            .u64(now + 365 * DAY_MS)
            .boolean(false)
            .boolean(false)
            .variant(0);
        match agreement {
            Some(a) => e
                .some()
                .hash(&a)
                .text("https://agreements.example/escrow")
                .text("abs.agreement/v1"),
            None => e.nothing(),
        };
        let at = self.escrow;
        World::ok(&support::call(
            &mut self.net,
            buyer,
            at,
            "createEscrow",
            e.finish(),
        ));
        let who = self.addr(buyer);
        let count = support::view(&self.net, at, "escrowCountOf", who.to_vec());
        support::view(&self.net, at, "escrowIdOf", cat(&[&who, &count]))
            .try_into()
            .unwrap()
    }

    fn link(
        &mut self,
        from: usize,
        id: &[u8; 32],
        escrow_contract: &[u8; 20],
        escrow: &[u8; 32],
    ) -> Receipt {
        self.call(from, "linkEscrow", cat(&[id, escrow_contract, escrow]))
    }
}

type TermsEdit = Box<dyn Fn(&mut Terms)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 20, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(20)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 20, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    let core = interface::core_id();
    assert_eq!(w.view("supportsInterface", core.to_vec()), vec![1]);
    assert_eq!(w.view("supportsInterface", vec![3; 32]), vec![0]);
    let reference = [9; 32];
    assert_eq!(
        w.view("agreementIdOf", cat(&[&w.addr(SELLER), &reference])),
        w.id_of(SELLER, &reference).to_vec()
    );
    let t = w.terms();
    let id = w.proposed(&t);
    assert_eq!(
        w.view("signDigestOf", cat(&[&id, &w.addr(BUYER)])),
        w.digest(&id, &t.document, BUYER).to_vec()
    );
    assert_eq!(w.view("signingKeyOf", w.addr(BUYER).to_vec()), vec![0]);
    for routine in ["agreementOf", "statusOf"] {
        assert_eq!(w.view_error(routine, vec![1; 32]), "NotFound");
    }
    assert_eq!(
        w.view_error("verify", cat(&[&[1; 32], &[40; 32]])),
        "NotFound"
    );
    assert_eq!(
        w.view_error("signedAtOf", cat(&[&id, &w.addr(BUYER)])),
        "NotFound"
    );
    assert_eq!(
        w.view_error("consentOf", cat(&[&id, &w.addr(BUYER)])),
        "NotFound"
    );
    // A second deployment is independent: its ids differ for the same proposer and reference.
    let (other, _) =
        support::deploy(&mut w.net, &support::source(AGREEMENT_SOURCE), Vec::new()).unwrap();
    let theirs = support::view(
        &w.net,
        other,
        "agreementIdOf",
        cat(&[&w.addr(SELLER), &reference]),
    );
    assert_ne!(theirs, w.id_of(SELLER, &reference).to_vec());
}

#[test]
fn c02_a_party_proposes_an_agreement_with_valid_terms() {
    let mut w = world();
    let good = w.terms();
    let here = w.agreements.to_bytes();
    let seller = w.addr(SELLER);
    let resolver = w.addr(RESOLVER);
    let cases: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t| t.reference = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.document = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.parties.truncate(1)), "InvalidInput"),
        (Box::new(|t| t.parties[1].0 = [0; 20]), "ZeroAddress"),
        (Box::new(move |t| t.parties[1].0 = here), "InvalidInput"),
        (Box::new(|t| t.parties[1].1 = [0; 32]), "InvalidInput"),
        (Box::new(move |t| t.parties[2].0 = seller), "AlreadyExists"),
        (
            Box::new(|t| {
                for p in &mut t.parties {
                    p.2 = false;
                }
            }),
            "InvalidInput",
        ),
        (Box::new(|t| t.sign_by = 1), "InvalidInput"),
        (Box::new(|t| t.sign_by += 400 * DAY_MS), "InvalidInput"),
        (
            Box::new(|t| t.expires = Some(t.sign_by - 1)),
            "InvalidInput",
        ),
        (
            Box::new(|t| {
                t.effective = t.sign_by + 10;
                t.expires = Some(t.sign_by + 10);
            }),
            "InvalidInput",
        ),
        (
            Box::new(move |t| t.resolver = Some(resolver)),
            "InvalidInput",
        ),
        (Box::new(|t| t.termination = RESOLUTION), "InvalidInput"),
        (
            Box::new(|t| {
                t.termination = EITHER;
                t.resolver = Some([0; 20]);
            }),
            "ZeroAddress",
        ),
        (
            Box::new(move |t| {
                t.termination = RESOLUTION;
                t.resolver = Some(here);
            }),
            "InvalidInput",
        ),
        (
            Box::new(move |t| {
                t.termination = RESOLUTION;
                t.resolver = Some(seller);
            }),
            "InvalidInput",
        ),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.propose(SELLER, &t);
        w.refused(&r, wanted);
    }
    // Only a party proposes.
    let r = w.propose(OUTSIDER, &good);
    w.refused(&r, "NotAParty");
    let r = w.propose(SELLER, &good);
    World::ok(&r);
    let id = w.id_of(SELLER, &good.reference);
    let proposed = event_named(&r, "AgreementProposed");
    assert_eq!(&proposed[0][10..42], &id);
    assert_eq!(&proposed[0][42..62], &w.addr(SELLER));
    assert_eq!(&proposed[0][70..102], &[40; 32]);
    assert_eq!(&proposed[0][102..134], &[0; 32]);
    assert_eq!(&proposed[0][134..136], &[3, 2]);
    let a = w.agreement(&id);
    assert_eq!((a.proposer, a.document), (w.addr(SELLER), [40; 32]));
    assert_eq!(a.parties, good.parties);
    assert_eq!(
        (a.required_signers, a.required_signed, a.signatures),
        (2, 0, 0)
    );
    assert_eq!((a.sign_by, a.expires), (good.sign_by, good.expires));
    assert_eq!((a.termination, a.resolver, a.amends), (MUTUAL, None, None));
    assert_eq!((a.executed_at, a.stage), (None, DRAFT));
    assert_eq!(w.status(&id), DRAFT);
    let r = w.propose(SELLER, &good);
    w.refused(&r, "AlreadyExists");
    // The same reference from another party is another agreement.
    World::ok(&w.propose(BUYER, &good));
    // An agreement without an expiry, ended by a resolver.
    let mut open_ended = w.terms();
    open_ended.expires = None;
    open_ended.termination = RESOLUTION;
    open_ended.resolver = Some(resolver);
    let id = w.proposed(&open_ended);
    let a = w.agreement(&id);
    assert_eq!(
        (a.expires, a.termination, a.resolver),
        (None, RESOLUTION, Some(resolver))
    );
}

#[test]
fn c03_the_agreement_is_executed_when_every_required_party_has_signed_in_time() {
    let mut w = world();
    let mut t = w.terms();
    t.effective = next_block_ms(&w.net) + 10 * DAY_MS;
    let id = w.proposed(&t);
    let r = w.sign(OUTSIDER, &id);
    w.refused(&r, "NotAParty");
    let r = w.sign(SELLER, &[1; 32]);
    w.refused(&r, "NotFound");
    // The witness's signature is recorded but does not count towards execution.
    let r = w.sign(WITNESS, &id);
    World::ok(&r);
    let signed = event_named(&r, "AgreementSigned");
    assert_eq!(&signed[0][70..90], &w.addr(WITNESS));
    assert_eq!(&signed[0][90..92], &[0, 0]);
    assert_eq!(w.status(&id), PARTIALLY_SIGNED);
    let r = w.sign(SELLER, &id);
    World::ok(&r);
    assert!(event_named(&r, "AgreementExecuted").is_empty());
    assert_eq!(w.status(&id), PARTIALLY_SIGNED);
    let r = w.sign(SELLER, &id);
    w.refused(&r, "AlreadySigned");
    assert_eq!(w.verify(&id, &[40; 32]), (true, PARTIALLY_SIGNED, false));
    let r = w.sign(BUYER, &id);
    World::ok(&r);
    let executed = event_named(&r, "AgreementExecuted");
    assert_eq!(&executed[0][70..102], &[40; 32]);
    assert_eq!(&executed[0][102..110], &t.effective.to_le_bytes());
    let a = w.agreement(&id);
    assert_eq!((a.required_signed, a.signatures, a.stage), (2, 3, EXECUTED));
    let at = a.executed_at.unwrap();
    assert_eq!(
        w.view("signedAtOf", cat(&[&id, &w.addr(BUYER)])),
        at.to_le_bytes()
    );
    // Executed but not yet effective; then in force; never for another document.
    assert_eq!(w.verify(&id, &[40; 32]), (true, EXECUTED, false));
    assert_eq!(w.verify(&id, &[41; 32]), (false, EXECUTED, false));
    w.wait_until(t.effective);
    assert_eq!(w.verify(&id, &[40; 32]), (true, EXECUTED, true));
    // A signature after execution changes nothing.
    let r = w.sign(WITNESS, &id);
    w.refused(&r, "InvalidState");
    // At its expiry the agreement elapses.
    w.wait_until(t.expires.unwrap());
    assert_eq!(w.status(&id), ELAPSED);
    assert_eq!(w.verify(&id, &[40; 32]), (true, ELAPSED, false));
    assert_eq!(w.agreement(&id).stage, EXECUTED);

    // A draft not executed by its signing deadline elapses and takes no more signatures.
    let t = w.terms();
    let id = w.proposed(&t);
    World::ok(&w.sign(SELLER, &id));
    w.wait_until(t.sign_by);
    assert_eq!(w.status(&id), ELAPSED);
    let r = w.sign(BUYER, &id);
    w.refused(&r, "Expired");
    let r = w.terminate(SELLER, &id, 1);
    w.refused(&r, "InvalidState");
}

#[test]
fn c04_a_party_may_sign_by_a_registered_key_submitted_by_anyone() {
    let mut w = world();
    let t = w.terms();
    let id = w.proposed(&t);
    let r = w.sign_by_key(RELAYER, &id, &t.document, BUYER, 2);
    w.refused(&r, "SigningKeyMissing");
    let r = w.call(BUYER, "setSigningKey", vec![0; 32]);
    w.refused(&r, "InvalidInput");
    let r = w.set_key(BUYER, 2);
    World::ok(&r);
    let set = event_named(&r, "SigningKeySet");
    assert_eq!(&set[0][70..102], &public(2));
    assert_eq!(set[0][102], 1);
    assert_eq!(
        w.view("signingKeyOf", w.addr(BUYER).to_vec()),
        cat(&[&[1], &public(2)])
    );
    // A signature by another key, over another document, or for another party does not verify.
    let r = w.sign_by_key(RELAYER, &id, &t.document, BUYER, 3);
    w.refused(&r, "InvalidSignature");
    let r = w.sign_by_key(RELAYER, &id, &[41; 32], BUYER, 2);
    w.refused(&r, "InvalidSignature");
    World::ok(&w.set_key(SELLER, 4));
    let digest = w.digest(&id, &t.document, BUYER);
    let signature = key(2).sign(&Hash32::from_bytes(digest)).to_bytes();
    let r = w.call(
        RELAYER,
        "signWithSignature",
        cat(&[&id, &w.addr(SELLER), &signature]),
    );
    w.refused(&r, "InvalidSignature");
    // Nor does a signature over another agreement with the same document.
    let other = w.terms();
    let other_id = w.proposed(&other);
    let digest = w.digest(&other_id, &t.document, BUYER);
    let signature = key(2).sign(&Hash32::from_bytes(digest)).to_bytes();
    let r = w.call(
        RELAYER,
        "signWithSignature",
        cat(&[&id, &w.addr(BUYER), &signature]),
    );
    w.refused(&r, "InvalidSignature");
    let r = w.sign_by_key(RELAYER, &id, &t.document, BUYER, 2);
    World::ok(&r);
    let signed = event_named(&r, "AgreementSigned");
    assert_eq!(&signed[0][42..62], &w.addr(RELAYER));
    assert_eq!(&signed[0][70..90], &w.addr(BUYER));
    assert_eq!(signed[0][90], 1);
    let r = w.sign_by_key(RELAYER, &id, &t.document, BUYER, 2);
    w.refused(&r, "AlreadySigned");
    let r = w.sign(BUYER, &id);
    w.refused(&r, "AlreadySigned");
    // A key registered by an outsider does not make it a party.
    World::ok(&w.set_key(OUTSIDER, 5));
    let r = w.sign_by_key(RELAYER, &id, &t.document, OUTSIDER, 5);
    w.refused(&r, "NotAParty");
    // Replacing a key voids signatures made with the old one.
    World::ok(&w.set_key(SELLER, 6));
    let r = w.sign_by_key(RELAYER, &id, &t.document, SELLER, 4);
    w.refused(&r, "InvalidSignature");
    World::ok(&w.sign_by_key(RELAYER, &id, &t.document, SELLER, 6));
    assert_eq!(w.status(&id), EXECUTED);
    // Removing a key.
    let r = w.call(SELLER, "removeSigningKey", Vec::new());
    World::ok(&r);
    assert_eq!(event_named(&r, "SigningKeySet")[0][102], 0);
    assert_eq!(w.view("signingKeyOf", w.addr(SELLER).to_vec()), vec![0]);
    let r = w.call(SELLER, "removeSigningKey", Vec::new());
    w.refused(&r, "NotFound");
    let r = w.sign_by_key(RELAYER, &other_id, &other.document, SELLER, 6);
    w.refused(&r, "SigningKeyMissing");
}

#[test]
fn c05_an_amendment_signed_by_every_original_party_supersedes_the_original() {
    let mut w = world();
    let t = w.terms();
    let draft = w.proposed(&t);
    let mut change = w.terms();
    change.document = [42; 32];
    let r = w.amend(SELLER, &draft, &change);
    w.refused(&r, "InvalidState");
    let sale = w.terms();
    let original = w.executed(&sale);
    let r = w.amend(OUTSIDER, &original, &change);
    w.refused(&r, "NotAParty");
    let r = w.amend(SELLER, &[1; 32], &change);
    w.refused(&r, "NotFound");
    // Every original party, the witness included, must be a required party of the amendment.
    let mut omitted = change.clone();
    omitted.parties.truncate(2);
    let r = w.amend(SELLER, &original, &omitted);
    w.refused(&r, "OriginalPartyOmitted");
    let r = w.amend(SELLER, &original, &change);
    w.refused(&r, "OriginalPartyOmitted");
    change.parties[2].2 = true;
    // An amendment may add a party.
    change
        .parties
        .push((w.addr(party(3)), role("guarantor"), true));
    let r = w.amend(BUYER, &original, &change);
    World::ok(&r);
    let amendment = w.id_of(BUYER, &change.reference);
    assert_eq!(
        &event_named(&r, "AgreementProposed")[0][102..134],
        &original
    );
    // A competing amendment by the seller.
    let mut rival = change.clone();
    rival.reference = w.next_reference();
    rival.document = [43; 32];
    World::ok(&w.amend(SELLER, &original, &rival));
    let rival_id = w.id_of(SELLER, &rival.reference);
    let a = w.agreement(&amendment);
    assert_eq!(
        (a.amends, a.stage, a.required_signers),
        (Some(original), DRAFT, 4)
    );
    for who in [SELLER, BUYER, WITNESS] {
        World::ok(&w.sign(who, &amendment));
        World::ok(&w.sign(who, &rival_id));
    }
    assert_eq!(w.status(&original), EXECUTED);
    let r = w.sign(party(3), &amendment);
    World::ok(&r);
    let amended = event_named(&r, "AgreementAmended");
    assert_eq!(&amended[0][10..42], &original);
    assert_eq!(&amended[0][70..102], &amendment);
    assert_eq!(event_named(&r, "AgreementExecuted").len(), 1);
    let o = w.agreement(&original);
    assert_eq!((o.stage, o.amended_by), (AMENDED, Some(amendment)));
    assert_eq!(w.status(&amendment), EXECUTED);
    assert_eq!(w.verify(&original, &[40; 32]), (true, AMENDED, false));
    // The rival can no longer be executed: its original is no longer executed.
    let r = w.sign(party(3), &rival_id);
    w.refused(&r, "InvalidState");
    assert_eq!(w.status(&rival_id), PARTIALLY_SIGNED);
    // Nor can the amended original be amended or terminated again.
    let mut again = change.clone();
    again.reference = w.next_reference();
    let r = w.amend(SELLER, &original, &again);
    w.refused(&r, "InvalidState");
    let r = w.terminate(SELLER, &original, 1);
    w.refused(&r, "InvalidState");
}

#[test]
fn c06_termination_follows_the_agreements_rule() {
    let mut w = world();
    let resolver = w.addr(RESOLVER);
    // Mutual: every required party consents to the same reason; a witness has no say.
    let t = w.terms();
    let id = w.executed(&t);
    let r = w.terminate(OUTSIDER, &id, 1);
    w.refused(&r, "NotAParty");
    let r = w.terminate(WITNESS, &id, 1);
    w.refused(&r, "TerminationNotAllowed");
    let r = w.terminate(RESOLVER, &id, 1);
    w.refused(&r, "NotAParty");
    let r = w.call(
        SELLER,
        "terminate",
        cat(&[&id, &[0; 32], &reference_of(1)[32..]]),
    );
    w.refused(&r, "InvalidInput");
    let r = w.terminate(SELLER, &id, 1);
    World::ok(&r);
    let consented = event_named(&r, "TerminationConsented");
    assert_eq!(&consented[0][70..102], &[1; 32]);
    assert_eq!(consented[0][102], 1);
    assert!(event_named(&r, "AgreementTerminated").is_empty());
    assert_eq!(
        w.view("consentOf", cat(&[&id, &w.addr(SELLER)])),
        [1; 32].to_vec()
    );
    // A consent to another reason does not end it.
    let r = w.terminate(BUYER, &id, 2);
    World::ok(&r);
    assert!(event_named(&r, "AgreementTerminated").is_empty());
    assert_eq!(w.status(&id), EXECUTED);
    let r = w.call(BUYER, "withdrawConsent", id.to_vec());
    World::ok(&r);
    assert_eq!(event_named(&r, "TerminationConsented")[0][102], 0);
    let r = w.call(BUYER, "withdrawConsent", id.to_vec());
    w.refused(&r, "NotFound");
    let r = w.terminate(BUYER, &id, 1);
    World::ok(&r);
    let ended = event_named(&r, "AgreementTerminated");
    assert_eq!(&ended[0][70..102], &[1; 32]);
    assert_eq!(ended[0][102], 0);
    let a = w.agreement(&id);
    assert_eq!((a.stage, a.reason), (TERMINATED, Some([1; 32])));
    assert_eq!(w.verify(&id, &[40; 32]), (true, TERMINATED, false));
    let r = w.terminate(SELLER, &id, 1);
    w.refused(&r, "InvalidState");
    let r = w.call(SELLER, "withdrawConsent", id.to_vec());
    w.refused(&r, "InvalidState");

    // Resolution: only the resolver, and it may link the dispute it hears.
    let mut t = w.terms();
    t.termination = RESOLUTION;
    t.resolver = Some(resolver);
    let id = w.proposed(&t);
    let r = w.call(RESOLVER, "linkDispute", cat(&[&id, &[7; 32]]));
    w.refused(&r, "InvalidState");
    let r = w.terminate(RESOLVER, &id, 3);
    w.refused(&r, "InvalidState");
    for who in [SELLER, BUYER] {
        World::ok(&w.sign(who, &id));
    }
    let r = w.terminate(SELLER, &id, 3);
    w.refused(&r, "TerminationNotAllowed");
    let r = w.call(SELLER, "linkDispute", cat(&[&id, &[7; 32]]));
    w.refused(&r, "Unauthorized");
    let r = w.call(RESOLVER, "linkDispute", cat(&[&id, &[0; 32]]));
    w.refused(&r, "InvalidInput");
    let r = w.call(RESOLVER, "linkDispute", cat(&[&id, &[7; 32]]));
    World::ok(&r);
    assert_eq!(&event_named(&r, "DisputeLinked")[0][70..102], &[7; 32]);
    let r = w.terminate(RESOLVER, &id, 3);
    World::ok(&r);
    assert_eq!(event_named(&r, "AgreementTerminated")[0][102], 1);
    let a = w.agreement(&id);
    assert_eq!(
        (a.stage, a.dispute, a.reason),
        (TERMINATED, Some([7; 32]), Some([3; 32]))
    );
    // A dispute may still be linked after termination.
    World::ok(&w.call(RESOLVER, "linkDispute", cat(&[&id, &[8; 32]])));
    assert_eq!(w.agreement(&id).dispute, Some([8; 32]));

    // Either: the parties together, or the resolver alone.
    let mut t = w.terms();
    t.termination = EITHER;
    t.resolver = Some(resolver);
    let id = w.executed(&t);
    World::ok(&w.terminate(SELLER, &id, 4));
    World::ok(&w.terminate(BUYER, &id, 4));
    assert_eq!(w.status(&id), TERMINATED);
    let either = w.terms_with(EITHER, resolver);
    let id = w.executed(&either);
    World::ok(&w.terminate(RESOLVER, &id, 5));
    assert_eq!(w.status(&id), TERMINATED);
    // A mutual agreement has no resolver to link disputes.
    let mutual = w.terms();
    let id = w.executed(&mutual);
    let r = w.call(RESOLVER, "linkDispute", cat(&[&id, &[7; 32]]));
    w.refused(&r, "Unauthorized");
}

#[test]
fn c07_a_party_links_the_escrow_that_names_the_agreement() {
    let mut w = world();
    let escrow_contract = w.escrow.to_bytes();
    let t = w.terms();
    let draft = w.proposed(&t);
    let early = w.create_escrow(BUYER, SELLER, Some(draft));
    let r = w.link(SELLER, &draft, &escrow_contract, &early);
    w.refused(&r, "InvalidState");
    let sale = w.terms();
    let id = w.executed(&sale);
    let unnamed = w.create_escrow(BUYER, SELLER, None);
    let other = w.create_escrow(BUYER, SELLER, Some(draft));
    let stranger = w.create_escrow(OUTSIDER, SELLER, Some(id));
    let good = w.create_escrow(BUYER, SELLER, Some(id));
    let here = w.agreements.to_bytes();
    let r = w.link(OUTSIDER, &id, &escrow_contract, &good);
    w.refused(&r, "NotAParty");
    let r = w.link(SELLER, &id, &[0; 20], &good);
    w.refused(&r, "ZeroAddress");
    let r = w.link(SELLER, &id, &here, &good);
    w.refused(&r, "InvalidInput");
    let r = w.link(SELLER, &id, &escrow_contract, &[1; 32]);
    w.refused(&r, "NotFound");
    // A contract that is not an escrow answers nothing.
    let (plain, _) =
        support::deploy(&mut w.net, &support::source(AGREEMENT_SOURCE), Vec::new()).unwrap();
    let r = w.link(SELLER, &id, &plain.to_bytes(), &good);
    w.refused(&r, "NotFound");
    for wrong in [unnamed, other, stranger] {
        let r = w.link(SELLER, &id, &escrow_contract, &wrong);
        w.refused(&r, "EscrowNotForAgreement");
    }
    let r = w.link(WITNESS, &id, &escrow_contract, &good);
    World::ok(&r);
    let linked = event_named(&r, "AgreementEscrowLinked");
    assert_eq!(&linked[0][70..90], &escrow_contract);
    assert_eq!(&linked[0][90..122], &good);
    assert_eq!(w.agreement(&id).escrow, Some((escrow_contract, good)));
    let second = w.create_escrow(BUYER, SELLER, Some(id));
    let r = w.link(SELLER, &id, &escrow_contract, &second);
    w.refused(&r, "AlreadyExists");
}

#[test]
fn c08_random_signing_executes_exactly_when_the_model_says() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(20_020),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Required flags of up to five parties (the first always required), up to ten signing
    // attempts (party k, or the outsider at k = n; by key or not), and the attempt before
    // which the signing deadline passes, if any.
    let plan = (
        proptest::collection::vec(any::<bool>(), 1..5),
        proptest::collection::vec((0usize..6, any::<bool>()), 1..10),
        proptest::option::of(0usize..10),
    );
    runner
        .run(&plan, |(flags, attempts, lapse_at)| {
            let mut w = world();
            let n = flags.len() + 1;
            let mut required = vec![true];
            required.extend(flags.iter().copied());
            let mut t = w.terms_of(n);
            for (k, r) in required.iter().enumerate() {
                t.parties[k].2 = *r;
            }
            let id = w.proposed(&t);
            for k in 0..n {
                World::ok(&w.set_key(party(k), u8::try_from(k).unwrap()));
            }
            let need = required.iter().filter(|r| **r).count();
            let mut signed = vec![false; n];
            let mut executed = false;
            let mut lapsed = false;
            for (step, (who, by_key)) in attempts.iter().enumerate() {
                if lapse_at == Some(step) && !lapsed {
                    w.wait_until(t.sign_by);
                    lapsed = true;
                }
                let k = (*who).min(n);
                let outsider = k == n;
                let account = if outsider { OUTSIDER } else { party(k) };
                let r = if *by_key {
                    w.sign_by_key(RELAYER, &id, &t.document, account, u8::try_from(k).unwrap())
                } else {
                    w.sign(account, &id)
                };
                let wanted = if outsider && *by_key {
                    Some("SigningKeyMissing")
                } else if executed {
                    Some("InvalidState")
                } else if lapsed {
                    Some("Expired")
                } else if outsider {
                    Some("NotAParty")
                } else if signed[k] {
                    Some("AlreadySigned")
                } else {
                    None
                };
                match wanted {
                    Some(e) => w.refused(&r, e),
                    None => {
                        World::ok(&r);
                        signed[k] = true;
                        let done = (0..n).filter(|i| signed[*i] && required[*i]).count();
                        executed = done == need;
                        prop_assert_eq!(
                            event_named(&r, "AgreementExecuted").len(),
                            usize::from(executed)
                        );
                    }
                }
            }
            let a = w.agreement(&id);
            let count = signed.iter().filter(|s| **s).count();
            let done = (0..n).filter(|i| signed[*i] && required[*i]).count();
            prop_assert_eq!(usize::from(a.signatures), count);
            prop_assert_eq!(usize::from(a.required_signed), done);
            prop_assert_eq!(usize::from(a.required_signers), need);
            let stage = if executed {
                EXECUTED
            } else if count > 0 {
                PARTIALLY_SIGNED
            } else {
                DRAFT
            };
            prop_assert_eq!(a.stage, stage);
            let status = if !executed && lapsed { ELAPSED } else { stage };
            prop_assert_eq!(w.status(&id), status);
            for (k, wanted) in signed.iter().enumerate() {
                let found = support::simulate(
                    &w.net,
                    w.agreements,
                    "signedAtOf",
                    cat(&[&id, &w.addr(party(k))]),
                )
                .status
                    == ReceiptStatus::Success;
                prop_assert_eq!(found, *wanted);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let mut t = w.terms_of(16);
    t.termination = EITHER;
    t.resolver = Some(w.addr(RESOLVER));
    let r = w.propose(party(0), &t);
    World::ok(&r);
    let propose_cost = r.eu_used;
    let id = w.id_of(party(0), &t.reference);
    let r = w.set_key(party(1), 1);
    World::ok(&r);
    let key_cost = r.eu_used;
    let r = w.sign_by_key(RELAYER, &id, &t.document, party(1), 1);
    World::ok(&r);
    let key_sign_cost = r.eu_used;
    let mut sign_cost = 0;
    for k in 2..16 {
        let r = w.sign(party(k), &id);
        World::ok(&r);
        sign_cost = sign_cost.max(r.eu_used);
    }
    // The last of sixteen required signatures executes the agreement.
    let r = w.sign(party(0), &id);
    World::ok(&r);
    let execute_cost = r.eu_used;
    let escrow = w.create_escrow(party(1), party(0), Some(id));
    let escrow_contract = w.escrow.to_bytes();
    let r = w.link(party(0), &id, &escrow_contract, &escrow);
    World::ok(&r);
    let link_cost = r.eu_used;
    let r = w.call(RESOLVER, "linkDispute", cat(&[&id, &[7; 32]]));
    World::ok(&r);
    let dispute_cost = r.eu_used;
    // An amendment by all sixteen, the last signature also marking the original amended.
    let mut change = w.terms_of(16);
    change.termination = EITHER;
    change.resolver = Some(w.addr(RESOLVER));
    change.document = [44; 32];
    let r = w.amend(party(0), &id, &change);
    World::ok(&r);
    let amend_cost = r.eu_used;
    let amendment = w.id_of(party(0), &change.reference);
    for k in 1..16 {
        World::ok(&w.sign(party(k), &amendment));
    }
    let r = w.sign(party(0), &amendment);
    World::ok(&r);
    assert_eq!(event_named(&r, "AgreementAmended").len(), 1);
    let amend_execute_cost = r.eu_used;
    // Sixteen consents to the same reason; the last ends the agreement.
    let mut consent_cost = 0;
    for k in 1..16 {
        let r = w.terminate(party(k), &amendment, 9);
        World::ok(&r);
        consent_cost = consent_cost.max(r.eu_used);
    }
    let r = w.terminate(party(0), &amendment, 9);
    World::ok(&r);
    assert_eq!(event_named(&r, "AgreementTerminated").len(), 1);
    let terminate_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(AGREEMENT_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(propose_cost <= 65_000, "propose, 16: {propose_cost}");
    assert!(key_cost <= 29_000, "setSigningKey: {key_cost}");
    assert!(
        key_sign_cost <= 63_000,
        "signWithSignature: {key_sign_cost}"
    );
    assert!(sign_cost <= 55_000, "sign: {sign_cost}");
    assert!(execute_cost <= 59_000, "sign, executing 16: {execute_cost}");
    assert!(link_cost <= 71_000, "linkEscrow: {link_cost}");
    assert!(dispute_cost <= 42_000, "linkDispute: {dispute_cost}");
    assert!(amend_cost <= 90_000, "amend, 16: {amend_cost}");
    assert!(
        amend_execute_cost <= 87_000,
        "sign, executing an amendment: {amend_execute_cost}"
    );
    assert!(consent_cost <= 41_000, "terminate, consent: {consent_cost}");
    assert!(
        terminate_cost <= 85_000,
        "terminate, 16th consent: {terminate_cost}"
    );
}
