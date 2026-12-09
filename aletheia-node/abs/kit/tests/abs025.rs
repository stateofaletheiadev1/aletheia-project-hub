//! ABS-025 National Election, end to end: `Abs025Election.arno` with the election authority and
//! an audit institution in an `Abs014InstitutionalRegistry.arno`, compiled by the real compiler
//! and driven by signed transactions on a devnet running protocol version 4. Elections, ballot
//! keys and choices are synthetic. The standard is not suitable for binding national elections
//! (see the spec). Test names map to the conformance requirements in
//! docs/abs/standards/ABS-025.md.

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
const OFFICER_2: usize = 5;
const AUDITOR: usize = 6;
/// Submits ballots for voters, who need no account of their own.
const RELAYER: usize = 7;
const OUTSIDER: usize = 8;
/// Trustees are accounts TRUSTEE .. TRUSTEE + 8.
const TRUSTEE: usize = 9;
const ACCOUNTS: usize = 18;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;

const CONFIGURED: u16 = 0;
const REGISTRATION_OPEN: u16 = 1;
const VOTING_OPEN: u16 = 2;
const VOTING_CLOSED: u16 = 3;
const TALLYING: u16 = 4;
const CERTIFIED: u16 = 5;
const PUBLISHED: u16 = 6;
const AUDITED: u16 = 7;
const SUSPENDED: u16 = 8;

const ELECTION_SOURCE: &str = "contracts/standards/abs-025-national-election/Abs025Election.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";

fn officer_role() -> [u8; 32] {
    blake3_text("abs.role.election.officer")
}

fn auditor_role() -> [u8; 32] {
    blake3_text("abs.role.election.auditor")
}

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://elections.example/{n}"))
        .text("abs.source/v1");
}

fn reference_of(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    cite(&mut e, n);
    e.finish()
}

/// A registered voter's one-time ballot key. Synthetic seeds only.
fn ballot_key(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0xB0 ^ n; 32]))
}

fn public(n: u8) -> [u8; 32] {
    ballot_key(n).public_key().to_bytes()
}

fn leaf(key: &[u8; 32]) -> [u8; 32] {
    let mut e = Encoder::new();
    e.text("abs025.leaf").fixed(key);
    hash_of(&e.finish())
}

fn node(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    hash_of(&cat(&[left, right]))
}

struct Tree {
    levels: Vec<Vec<[u8; 32]>>,
}

impl Tree {
    /// A Merkle tree over the leaves of keys `keys`, padded with zero leaves.
    fn of(keys: &[u8]) -> Tree {
        let mut level: Vec<[u8; 32]> = keys.iter().map(|n| leaf(&public(*n))).collect();
        let size = level.len().next_power_of_two().max(2);
        level.resize(size, [0; 32]);
        let mut levels = vec![level];
        while levels.last().unwrap().len() > 1 {
            let next = levels
                .last()
                .unwrap()
                .chunks(2)
                .map(|p| node(&p[0], &p[1]))
                .collect();
            levels.push(next);
        }
        Tree { levels }
    }
    fn root(&self) -> [u8; 32] {
        self.levels.last().unwrap()[0]
    }
    fn path(&self, index: usize) -> Vec<[u8; 32]> {
        let mut at = index;
        let mut path = Vec::new();
        for level in &self.levels[..self.levels.len() - 1] {
            path.push(level[at ^ 1]);
            at /= 2;
        }
        path
    }
}

// ---------------------------------------------------------------- encodings

#[derive(Clone, Copy, Debug, PartialEq)]
struct Timeline {
    registration: u64,
    opens: u64,
    closes: u64,
    reveal: u64,
}

impl Timeline {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.u64(self.registration)
            .u64(self.opens)
            .u64(self.closes)
            .u64(self.reveal);
        e.finish()
    }
}

#[derive(Clone, Debug)]
struct Terms {
    reference: [u8; 32],
    title: u8,
    contests: Vec<([u8; 32], u8)>,
    timeline: Timeline,
    trustees: Vec<[u8; 20]>,
    threshold: u8,
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.reference);
        cite(&mut e, self.title);
        e.count(self.contests.len());
        for (title, options) in &self.contests {
            e.hash(title).u8(*options);
        }
        e.fixed(&self.timeline.encode());
        e.count(self.trustees.len());
        for t in &self.trustees {
            e.address(t);
        }
        e.u8(self.threshold);
        e.finish()
    }
}

struct BallotTerms {
    key: [u8; 32],
    position: u32,
    path: Vec<[u8; 32]>,
    seal: [u8; 32],
    signature: [u8; 64],
}

impl BallotTerms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.fixed(&self.key).u32(self.position).count(self.path.len());
        for h in &self.path {
            e.hash(h);
        }
        e.hash(&self.seal).fixed(&self.signature);
        e.finish()
    }
}

fn choices(list: &[u8]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(list.len());
    for c in list {
        e.u8(*c);
    }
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
    fn hash(&mut self) -> [u8; 32] {
        self.take(32).try_into().unwrap()
    }
    fn address(&mut self) -> [u8; 20] {
        self.take(20).try_into().unwrap()
    }
    fn done(&self) {
        assert_eq!(self.at, self.b.len());
    }
}

#[derive(Debug)]
struct Election {
    contests: Vec<([u8; 32], u8)>,
    timeline: Timeline,
    trustees: Vec<[u8; 20]>,
    threshold: u8,
    root: [u8; 32],
    eligible: u32,
    committed: u32,
    revealed: u32,
    phase: u16,
    suspensions: u32,
    reason: [u8; 32],
    certified: [u8; 32],
    declaration: [u8; 32],
    audit: [u8; 32],
}

fn election(b: &[u8]) -> Election {
    let mut r = Reader { b, at: 0 };
    r.hash();
    r.hash();
    let n = r.u32();
    let contests = (0..n).map(|_| (r.hash(), r.u8())).collect();
    let timeline = Timeline {
        registration: r.u64(),
        opens: r.u64(),
        closes: r.u64(),
        reveal: r.u64(),
    };
    let n = r.u32();
    let trustees = (0..n).map(|_| r.address()).collect();
    let threshold = r.u8();
    let root = r.hash();
    let eligible = r.u32();
    let committed = r.u32();
    let revealed = r.u32();
    let phase = r.u16();
    let suspensions = r.u32();
    r.u64();
    let reason = r.hash();
    let certified = r.hash();
    let declaration = r.hash();
    let audit = r.hash();
    r.done();
    Election {
        contests,
        timeline,
        trustees,
        threshold,
        root,
        eligible,
        committed,
        revealed,
        phase,
        suspensions,
        reason,
        certified,
        declaration,
        audit,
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
    elections: Address,
    package: Package,
    registry: Address,
    /// The election authority: OFFICER and OFFICER_2.
    ela: [u8; 32],
    /// The audit institution: AUDITOR.
    aud: [u8; 32],
    reference: u64,
}

fn election_args(registry: &[u8; 20], authority: &[u8; 32], auditor: &[u8; 32]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(registry).hash(authority).hash(auditor);
    e.finish()
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors: Vec<[u8; 20]> = [G1, G2, G3].iter().map(|i| addr(&net, *i)).collect();
    let mut registrars = Encoder::new();
    registrars.count(3);
    for g in &governors {
        registrars.address(g);
    }
    registrars.u8(2).u64(WINDOW).u64(12);
    let (registry, _) = support::deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        registrars.finish(),
    )
    .unwrap();
    let mut w = World {
        net,
        elections: registry,
        package: Package::from_bytes(
            &aletheia_abs::compile("contract.arno", &support::source(ELECTION_SOURCE)).unwrap(),
        )
        .unwrap(),
        registry,
        ela: [0; 32],
        aud: [0; 32],
        reference: 0,
    };
    w.ela = w.institution(
        "ELA",
        &[[71; 32]],
        &[(OFFICER, officer_role()), (OFFICER_2, officer_role())],
    );
    w.aud = w.institution("AUD", &[[72; 32]], &[(AUDITOR, auditor_role())]);
    let args = election_args(&w.registry.to_bytes(), &w.ela, &w.aud);
    let (elections, package) =
        support::deploy(&mut w.net, &support::source(ELECTION_SOURCE), args).unwrap();
    w.elections = elections;
    w.package = package;
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.elections;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.elections, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.elections, routine, args);
        support::error_name(&self.package, Some(&self.elections), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.elections), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x7E; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    /// An ABS-014 change through its registrars (the three governors).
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

    fn election_id(&self, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs025.election")
            .u32(CHAIN_ID)
            .address(&self.elections.to_bytes())
            .hash(reference);
        hash_of(&e.finish())
    }

    fn nullifier(&self, id: &[u8; 32], key: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs025.nullifier")
            .u32(CHAIN_ID)
            .address(&self.elections.to_bytes())
            .hash(id)
            .fixed(key);
        hash_of(&e.finish())
    }

    fn seal(&self, id: &[u8; 32], nullifier: &[u8; 32], picks: &[u8], salt: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs025.seal")
            .u32(CHAIN_ID)
            .address(&self.elections.to_bytes())
            .hash(id)
            .hash(nullifier)
            .fixed(&choices(picks))
            .hash(salt);
        hash_of(&e.finish())
    }

    fn cast_digest(&self, id: &[u8; 32], seal: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs025.cast")
            .u32(CHAIN_ID)
            .address(&self.elections.to_bytes())
            .hash(id)
            .hash(seal);
        hash_of(&e.finish())
    }

    fn resume_id(&self, id: &[u8; 32], suspension: u32, t: &Timeline) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs025.resume")
            .hash(id)
            .u32(suspension)
            .hash(&hash_of(&t.encode()));
        hash_of(&e.finish())
    }

    fn result_hash(&self, id: &[u8; 32]) -> [u8; 32] {
        let e = self.get(id);
        let mut d = Encoder::new();
        d.text("abs025.result")
            .u32(CHAIN_ID)
            .address(&self.elections.to_bytes())
            .hash(id)
            .u32(e.committed)
            .u32(e.revealed);
        let counts: Vec<u32> = (0..e.contests.len())
            .flat_map(|c| self.tally(id, u8::try_from(c).unwrap()))
            .collect();
        d.count(counts.len());
        for c in counts {
            d.u32(c);
        }
        hash_of(&d.finish())
    }

    fn timeline(&self) -> Timeline {
        let registration = next_block_ms(&self.net) + 10 * SLOT_MS;
        Timeline {
            registration,
            opens: registration + DAY_MS,
            closes: registration + 2 * DAY_MS,
            reveal: registration + 3 * DAY_MS,
        }
    }

    /// Two contests, of three and two options; trustees 0..3, two to certify.
    fn terms(&mut self) -> Terms {
        Terms {
            reference: self.next_reference(),
            title: 20,
            contests: vec![([21; 32], 3), ([22; 32], 2)],
            timeline: self.timeline(),
            trustees: (0..3).map(|k| self.addr(TRUSTEE + k)).collect(),
            threshold: 2,
        }
    }

    fn configure(&mut self, t: &Terms) -> [u8; 32] {
        World::ok(&self.call(OFFICER, "configure", t.encode()));
        self.election_id(&t.reference)
    }

    fn get(&self, id: &[u8; 32]) -> Election {
        election(&self.view("electionOf", id.to_vec()))
    }

    fn phase(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(self.view("phaseOf", id.to_vec()).try_into().unwrap())
    }

    fn tally(&self, id: &[u8; 32], contest: u8) -> Vec<u32> {
        let b = self.view("tallyOf", cat(&[id, &[contest]]));
        let mut r = Reader { b: &b, at: 0 };
        let n = r.u32();
        let out = (0..n).map(|_| r.u32()).collect();
        r.done();
        out
    }

    fn set_eligibility(&mut self, who: usize, id: &[u8; 32], root: &[u8; 32], n: u32) -> Receipt {
        self.call(who, "setEligibility", cat(&[id, root, &n.to_le_bytes()]))
    }

    /// Configures an election with eligible keys `keys`, sets its root, and waits for voting.
    fn voting(&mut self, keys: &[u8]) -> ([u8; 32], Terms, Tree) {
        let t = self.terms();
        let id = self.configure(&t);
        self.wait_until(t.timeline.registration);
        let tree = Tree::of(keys);
        let n = u32::try_from(keys.len()).unwrap();
        World::ok(&self.set_eligibility(OFFICER, &id, &tree.root(), n));
        self.wait_until(t.timeline.opens);
        (id, t, tree)
    }

    fn ballot(
        &self,
        id: &[u8; 32],
        n: u8,
        tree: &Tree,
        position: usize,
        picks: &[u8],
        salt: &[u8; 32],
    ) -> BallotTerms {
        let key = public(n);
        let seal = self.seal(id, &self.nullifier(id, &key), picks, salt);
        let digest = self.cast_digest(id, &seal);
        BallotTerms {
            key,
            position: u32::try_from(position).unwrap(),
            path: tree.path(position),
            seal,
            signature: ballot_key(n).sign(&Hash32::from_bytes(digest)).to_bytes(),
        }
    }

    fn cast(&mut self, id: &[u8; 32], b: &BallotTerms) -> Receipt {
        self.call(RELAYER, "castBallot", cat(&[id, &b.encode()]))
    }

    fn open(&mut self, id: &[u8; 32], n: u8, picks: &[u8], salt: &[u8; 32]) -> Receipt {
        let nullifier = self.nullifier(id, &public(n));
        self.call(
            RELAYER,
            "openBallot",
            cat(&[id, &nullifier, &choices(picks), salt]),
        )
    }

    fn approve_result(&mut self, who: usize, id: &[u8; 32], result: &[u8; 32]) -> Receipt {
        self.call(who, "approveResult", cat(&[id, result]))
    }

    fn with_reference(&mut self, who: usize, routine: &str, id: &[u8; 32], n: u8) -> Receipt {
        self.call(who, routine, cat(&[id, &reference_of(n)]))
    }
}

type TermsEdit = Box<dyn Fn(&mut Terms)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 25, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(25)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 25, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(w.view("officerRole", Vec::new()), officer_role());
    assert_eq!(w.view("auditorRole", Vec::new()), auditor_role());
    assert_eq!(w.view("electionAuthority", Vec::new()), w.ela);
    assert_eq!(w.view("auditInstitution", Vec::new()), w.aud);
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes()
    );
    let (id, key, salt) = ([5; 32], public(1), [6; 32]);
    assert_eq!(
        w.view("electionIdOf", id.to_vec()),
        w.election_id(&id).to_vec()
    );
    assert_eq!(w.view("leafOf", key.to_vec()), leaf(&key).to_vec());
    let nullifier = w.nullifier(&id, &key);
    assert_eq!(w.view("nullifierOf", cat(&[&id, &key])), nullifier.to_vec());
    assert_eq!(
        w.view("sealOf", cat(&[&id, &nullifier, &choices(&[2, 0]), &salt])),
        w.seal(&id, &nullifier, &[2, 0], &salt).to_vec()
    );
    assert_eq!(
        w.view("castDigestOf", cat(&[&id, &salt])),
        w.cast_digest(&id, &salt).to_vec()
    );
    for routine in ["electionOf", "phaseOf", "resultHashOf"] {
        assert_eq!(w.view_error(routine, vec![1; 32]), "NotFound");
    }
    assert_eq!(
        w.view_error("ballotOf", cat(&[&[1; 32], &[2; 32]])),
        "NotFound"
    );
    let (registry, ela, aud) = (w.registry.to_bytes(), w.ela, w.aud);
    for (args, wanted) in [
        (election_args(&[0; 20], &ela, &aud), "ZeroAddress"),
        (election_args(&registry, &[0; 32], &aud), "InvalidInput"),
        (election_args(&registry, &ela, &[0; 32]), "InvalidInput"),
        (election_args(&registry, &ela, &ela), "InvalidInput"),
    ] {
        let r = support::deploy(&mut w.net, &support::source(ELECTION_SOURCE), args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

#[test]
fn c02_officers_configure_elections_with_valid_contests_timelines_and_independent_trustees() {
    let mut w = world();
    let mut good = w.terms();
    // Far enough ahead to outlast the refused attempts below.
    good.timeline.registration += 200 * SLOT_MS;
    good.timeline.opens += 200 * SLOT_MS;
    good.timeline.closes += 200 * SLOT_MS;
    good.timeline.reveal += 200 * SLOT_MS;
    let officer = w.addr(OFFICER_2);
    let t0 = w.addr(TRUSTEE);
    let cases: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t| t.reference = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.title = 0), "InvalidInput"),
        (Box::new(|t| t.contests.clear()), "InvalidInput"),
        (Box::new(|t| t.contests[1].0 = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.contests[1].1 = 0), "InvalidInput"),
        (Box::new(|t| t.contests[1].1 = 33), "InvalidInput"),
        (Box::new(|t| t.timeline.registration = 1), "TimelineInvalid"),
        (
            Box::new(|t| t.timeline.opens = t.timeline.registration),
            "TimelineInvalid",
        ),
        (
            Box::new(|t| t.timeline.registration = t.timeline.opens - 180 * DAY_MS - 1),
            "TimelineInvalid",
        ),
        (
            Box::new(|t| t.timeline.closes = t.timeline.opens),
            "TimelineInvalid",
        ),
        (
            Box::new(|t| {
                t.timeline.closes = t.timeline.opens + 30 * DAY_MS + 1;
                t.timeline.reveal = t.timeline.closes + 1;
            }),
            "TimelineInvalid",
        ),
        (
            Box::new(|t| t.timeline.reveal = t.timeline.closes),
            "TimelineInvalid",
        ),
        (
            Box::new(|t| t.timeline.reveal = t.timeline.closes + 30 * DAY_MS + 1),
            "TimelineInvalid",
        ),
        (Box::new(|t| t.trustees.clear()), "InvalidInput"),
        (Box::new(|t| t.threshold = 0), "InvalidInput"),
        (Box::new(|t| t.threshold = 4), "InvalidInput"),
        (Box::new(|t| t.trustees[1] = [0; 20]), "ZeroAddress"),
        (Box::new(move |t| t.trustees[1] = t0), "AlreadyExists"),
        (
            Box::new(move |t| t.trustees[1] = officer),
            "TrusteeConflicted",
        ),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.call(OFFICER, "configure", t.encode());
        w.refused(&r, wanted);
    }
    for who in [OUTSIDER, AUDITOR, TRUSTEE] {
        let r = w.call(who, "configure", good.encode());
        w.refused(&r, "RoleMissing");
    }
    let r = w.call(OFFICER, "configure", good.encode());
    World::ok(&r);
    let id = w.election_id(&good.reference);
    let configured = event_named(&r, "ElectionConfigured");
    assert_eq!(&configured[0][10..42], &id);
    assert_eq!(&configured[0][70..102], &[20; 32]);
    assert_eq!(configured[0][102], 2);
    assert_eq!((configured[0][135], configured[0][136]), (3, 2));
    let e = w.get(&id);
    assert_eq!(e.contests, good.contests);
    assert_eq!(e.timeline, good.timeline);
    assert_eq!((e.trustees.len(), e.threshold), (3, 2));
    assert_eq!(
        (e.root, e.eligible, e.phase, e.suspensions),
        ([0; 32], 0, CONFIGURED, 0)
    );
    assert_eq!(w.phase(&id), CONFIGURED);
    let r = w.call(OFFICER, "configure", good.encode());
    w.refused(&r, "AlreadyExists");
}

#[test]
fn c03_the_timeline_drives_the_phases_and_eligibility_is_set_only_during_registration() {
    let mut w = world();
    let t = w.terms();
    let id = w.configure(&t);
    let tree = Tree::of(&[1, 2, 3]);
    let r = w.set_eligibility(OFFICER, &id, &tree.root(), 3);
    w.refused(&r, "WrongPhase");
    w.wait_until(t.timeline.registration);
    assert_eq!(w.phase(&id), REGISTRATION_OPEN);
    let r = w.set_eligibility(OUTSIDER, &id, &tree.root(), 3);
    w.refused(&r, "RoleMissing");
    let r = w.set_eligibility(OFFICER, &id, &[0; 32], 3);
    w.refused(&r, "InvalidInput");
    let r = w.set_eligibility(OFFICER, &id, &tree.root(), 0);
    w.refused(&r, "InvalidInput");
    World::ok(&w.set_eligibility(OFFICER, &id, &[9; 32], 1));
    // Replaced while registration is open.
    let r = w.set_eligibility(OFFICER_2, &id, &tree.root(), 3);
    World::ok(&r);
    let set = event_named(&r, "EligibilitySet");
    assert_eq!(&set[0][70..102], &tree.root());
    assert_eq!(&set[0][102..106], &3u32.to_le_bytes());
    let e = w.get(&id);
    assert_eq!((e.root, e.eligible), (tree.root(), 3));
    w.wait_until(t.timeline.opens);
    assert_eq!(w.phase(&id), VOTING_OPEN);
    let r = w.set_eligibility(OFFICER, &id, &[9; 32], 1);
    w.refused(&r, "WrongPhase");
    w.wait_until(t.timeline.closes);
    assert_eq!(w.phase(&id), VOTING_CLOSED);
    w.wait_until(t.timeline.reveal);
    assert_eq!(w.phase(&id), TALLYING);
}

#[test]
fn c04_ballots_need_an_eligible_key_its_signature_and_an_unused_nullifier() {
    let mut w = world();
    let t = w.terms();
    let id = w.configure(&t);
    let tree = Tree::of(&[1, 2, 3, 4, 5]);
    let early = w.ballot(&id, 1, &tree, 0, &[1, 2], &[1; 32]);
    let r = w.cast(&id, &early);
    w.refused(&r, "WrongPhase");
    // Voting with no eligibility root admits nobody.
    let unset = w.terms();
    let unset_id = w.configure(&unset);
    w.wait_until(t.timeline.registration);
    World::ok(&w.set_eligibility(OFFICER, &id, &tree.root(), 5));
    w.wait_until(unset.timeline.opens);
    let b = w.ballot(&unset_id, 1, &tree, 0, &[1, 2], &[1; 32]);
    let r = w.cast(&unset_id, &b);
    w.refused(&r, "BallotKeyIneligible");
    // A relayer submits; the event names the relayer and the nullifier, never the voter.
    let b = w.ballot(&id, 1, &tree, 0, &[1, 2], &[1; 32]);
    let r = w.cast(&id, &b);
    World::ok(&r);
    let cast = event_named(&r, "BallotCast");
    assert_eq!(&cast[0][42..62], &w.addr(RELAYER));
    assert_eq!(&cast[0][70..102], &w.nullifier(&id, &public(1)));
    assert_eq!(&cast[0][102..134], &b.seal);
    let r = w.cast(&id, &b);
    w.refused(&r, "BallotAlreadyCast");
    let other = w.ballot(&id, 1, &tree, 0, &[3, 1], &[2; 32]);
    let r = w.cast(&id, &other);
    w.refused(&r, "BallotAlreadyCast");
    // Proofs.
    let mut wrong = w.ballot(&id, 2, &tree, 1, &[1, 1], &[3; 32]);
    wrong.position = 3;
    let r = w.cast(&id, &wrong);
    w.refused(&r, "BallotKeyIneligible");
    let mut wrong = w.ballot(&id, 2, &tree, 1, &[1, 1], &[3; 32]);
    wrong.path[2] = [7; 32];
    let r = w.cast(&id, &wrong);
    w.refused(&r, "BallotKeyIneligible");
    let mut wrong = w.ballot(&id, 2, &tree, 1, &[1, 1], &[3; 32]);
    wrong.position = 9;
    let r = w.cast(&id, &wrong);
    w.refused(&r, "BallotKeyIneligible");
    let stranger = w.ballot(&id, 40, &tree, 1, &[1, 1], &[3; 32]);
    let r = w.cast(&id, &stranger);
    w.refused(&r, "BallotKeyIneligible");
    // Signatures.
    let mut forged = w.ballot(&id, 2, &tree, 1, &[1, 1], &[3; 32]);
    forged.signature = w.ballot(&id, 3, &tree, 2, &[1, 1], &[3; 32]).signature;
    let r = w.cast(&id, &forged);
    w.refused(&r, "BallotUnsigned");
    let mut swapped = w.ballot(&id, 2, &tree, 1, &[1, 1], &[3; 32]);
    swapped.seal = [8; 32];
    let r = w.cast(&id, &swapped);
    w.refused(&r, "BallotUnsigned");
    let mut blank = w.ballot(&id, 2, &tree, 1, &[1, 1], &[3; 32]);
    blank.seal = [0; 32];
    let r = w.cast(&id, &blank);
    w.refused(&r, "InvalidInput");
    World::ok(&w.cast(&id, &w.ballot(&id, 2, &tree, 1, &[1, 1], &[3; 32])));
    assert_eq!(w.get(&id).committed, 2);
    w.wait_until(t.timeline.closes);
    let late = w.ballot(&id, 3, &tree, 2, &[1, 1], &[4; 32]);
    let r = w.cast(&id, &late);
    w.refused(&r, "WrongPhase");
}

#[test]
fn c05_ballots_are_opened_after_voting_and_counted_contest_by_contest() {
    let mut w = world();
    let (id, t, tree) = w.voting(&[1, 2, 3, 4, 5, 6]);
    let votes: [(u8, [u8; 2]); 5] = [
        (1, [1, 2]),
        (2, [1, 0]),
        (3, [3, 2]),
        (4, [0, 1]),
        (5, [1, 2]),
    ];
    for (n, picks) in &votes {
        let b = w.ballot(&id, *n, &tree, usize::from(*n - 1), picks, &[*n; 32]);
        World::ok(&w.cast(&id, &b));
    }
    // Sealed with a choice out of range, and with too few choices.
    let b = w.ballot(&id, 6, &tree, 5, &[4, 1], &[6; 32]);
    World::ok(&w.cast(&id, &b));
    let r = w.open(&id, 1, &[1, 2], &[1; 32]);
    w.refused(&r, "WrongPhase");
    w.wait_until(t.timeline.closes);
    let r = w.open(&id, 1, &[1, 2], &[9; 32]);
    w.refused(&r, "SealMismatch");
    let r = w.open(&id, 1, &[2, 2], &[1; 32]);
    w.refused(&r, "SealMismatch");
    let r = w.open(&id, 6, &[4, 1], &[6; 32]);
    w.refused(&r, "ChoiceOutOfRange");
    let r = w.open(&id, 7, &[1, 1], &[7; 32]);
    w.refused(&r, "NotFound");
    let r = w.open(&id, 1, &[1, 2], &[1; 32]);
    World::ok(&r);
    let opened = event_named(&r, "BallotOpened");
    assert_eq!(&opened[0][70..102], &w.nullifier(&id, &public(1)));
    assert_eq!(&opened[0][102..], &choices(&[1, 2])[..]);
    let r = w.open(&id, 1, &[1, 2], &[1; 32]);
    w.refused(&r, "AlreadyExists");
    let nullifier = w.nullifier(&id, &public(1));
    assert_eq!(w.view("ballotOf", cat(&[&id, &nullifier]))[32], 1);
    for (n, picks) in &votes[1..4] {
        World::ok(&w.open(&id, *n, picks, &[*n; 32]));
    }
    w.wait_until(t.timeline.reveal);
    let r = w.open(&id, 5, &[1, 2], &[5; 32]);
    w.refused(&r, "WrongPhase");
    // Ballots 1..4 opened; 5 never opened; 6 unopenable.
    assert_eq!(w.tally(&id, 0), vec![1, 2, 0, 1]);
    assert_eq!(w.tally(&id, 1), vec![1, 1, 2]);
    assert_eq!(w.view_error("tallyOf", cat(&[&id, &[2]])), "InvalidInput");
    let e = w.get(&id);
    assert_eq!((e.committed, e.revealed, e.eligible), (6, 4, 6));
    assert_eq!(
        w.view("resultHashOf", id.to_vec()),
        w.result_hash(&id).to_vec()
    );
}

#[test]
fn c06_trustees_certify_the_exact_result_then_it_is_published_and_audited() {
    let mut w = world();
    let (id, t, tree) = w.voting(&[1, 2, 3]);
    let b = w.ballot(&id, 1, &tree, 0, &[2, 1], &[1; 32]);
    World::ok(&w.cast(&id, &b));
    w.wait_until(t.timeline.closes);
    let result = w.result_hash(&id);
    let r = w.approve_result(TRUSTEE, &id, &result);
    w.refused(&r, "WrongPhase");
    World::ok(&w.open(&id, 1, &[2, 1], &[1; 32]));
    w.wait_until(t.timeline.reveal);
    let result = w.result_hash(&id);
    let r = w.approve_result(OUTSIDER, &id, &result);
    w.refused(&r, "NotATrustee");
    let r = w.approve_result(TRUSTEE, &id, &[3; 32]);
    w.refused(&r, "ResultMismatch");
    let r = w.approve_result(TRUSTEE, &id, &result);
    World::ok(&r);
    let approved = event_named(&r, "TrusteeApproved");
    assert_eq!((&approved[0][70..102], approved[0][102]), (&result[..], 1));
    assert!(event_named(&r, "ResultCertified").is_empty());
    let r = w.approve_result(TRUSTEE, &id, &result);
    w.refused(&r, "AlreadyExists");
    // Publishing and auditing wait for certification.
    let r = w.with_reference(OFFICER, "publish", &id, 30);
    w.refused(&r, "WrongPhase");
    let r = w.approve_result(TRUSTEE + 2, &id, &result);
    World::ok(&r);
    let certified = event_named(&r, "ResultCertified");
    assert_eq!(&certified[0][70..102], &result);
    assert_eq!(
        &certified[0][102..110],
        &cat(&[&1u32.to_le_bytes(), &1u32.to_le_bytes()])
    );
    assert_eq!(w.phase(&id), CERTIFIED);
    assert_eq!(w.get(&id).certified, result);
    let r = w.approve_result(TRUSTEE + 1, &id, &result);
    w.refused(&r, "WrongPhase");
    let r = w.with_reference(OFFICER, "suspend", &id, 31);
    w.refused(&r, "WrongPhase");
    let r = w.with_reference(AUDITOR, "recordAudit", &id, 32);
    w.refused(&r, "WrongPhase");
    let r = w.with_reference(OUTSIDER, "publish", &id, 30);
    w.refused(&r, "RoleMissing");
    let r = w.call(
        OFFICER,
        "publish",
        cat(&[&id, &[0; 32], &reference_of(30)[32..]]),
    );
    w.refused(&r, "InvalidInput");
    let r = w.with_reference(OFFICER, "publish", &id, 30);
    World::ok(&r);
    assert_eq!(&event_named(&r, "ResultPublished")[0][70..102], &[30; 32]);
    assert_eq!(w.phase(&id), PUBLISHED);
    let r = w.with_reference(OFFICER_2, "publish", &id, 30);
    w.refused(&r, "WrongPhase");
    for who in [OFFICER, OUTSIDER, TRUSTEE] {
        let r = w.with_reference(who, "recordAudit", &id, 32);
        w.refused(&r, "RoleMissing");
    }
    let r = w.with_reference(AUDITOR, "recordAudit", &id, 32);
    World::ok(&r);
    assert_eq!(&event_named(&r, "AuditRecorded")[0][70..102], &[32; 32]);
    let e = w.get(&id);
    assert_eq!(
        (e.phase, e.declaration, e.audit),
        (AUDITED, [30; 32], [32; 32])
    );
    let r = w.with_reference(AUDITOR, "recordAudit", &id, 33);
    w.refused(&r, "WrongPhase");
}

#[test]
fn c07_suspension_needs_a_reason_and_resumption_needs_the_trustees() {
    let mut w = world();
    let (id, t, tree) = w.voting(&[1, 2, 3]);
    let b = w.ballot(&id, 1, &tree, 0, &[1, 1], &[1; 32]);
    World::ok(&w.cast(&id, &b));
    let r = w.with_reference(OUTSIDER, "suspend", &id, 40);
    w.refused(&r, "RoleMissing");
    let r = w.call(
        OFFICER,
        "suspend",
        cat(&[&id, &[0; 32], &reference_of(40)[32..]]),
    );
    w.refused(&r, "InvalidInput");
    let r = w.with_reference(OFFICER, "suspend", &id, 40);
    World::ok(&r);
    let suspended = event_named(&r, "SuspensionRecorded");
    assert_eq!(&suspended[0][70..72], &VOTING_OPEN.to_le_bytes());
    assert_eq!(&suspended[0][72..104], &[40; 32]);
    let e = w.get(&id);
    assert_eq!((e.phase, e.suspensions, e.reason), (SUSPENDED, 1, [40; 32]));
    let b2 = w.ballot(&id, 2, &tree, 1, &[1, 1], &[2; 32]);
    let r = w.cast(&id, &b2);
    w.refused(&r, "WrongPhase");
    let r = w.with_reference(OFFICER_2, "suspend", &id, 41);
    w.refused(&r, "WrongPhase");
    // A new timeline: past dates kept, the rest moved ahead.
    let now = next_block_ms(&w.net);
    let resumed = Timeline {
        registration: t.timeline.registration,
        opens: t.timeline.opens,
        closes: now + 2 * DAY_MS,
        reveal: now + 3 * DAY_MS,
    };
    let encoded = resumed.encode();
    let r = w.call(OFFICER, "resume", cat(&[&id, &encoded]));
    w.refused(&r, "ThresholdNotMet");
    let mut moved_past = resumed;
    moved_past.opens += SLOT_MS;
    let r = w.call(TRUSTEE, "approveResume", cat(&[&id, &moved_past.encode()]));
    w.refused(&r, "TimelineInvalid");
    let mut too_soon = resumed;
    too_soon.closes = t.timeline.opens + 1;
    let r = w.call(TRUSTEE, "approveResume", cat(&[&id, &too_soon.encode()]));
    w.refused(&r, "TimelineInvalid");
    let r = w.call(OUTSIDER, "approveResume", cat(&[&id, &encoded]));
    w.refused(&r, "NotATrustee");
    let r = w.call(TRUSTEE, "approveResume", cat(&[&id, &encoded]));
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "TrusteeApproved")[0][70..102],
        &w.resume_id(&id, 1, &resumed)
    );
    assert_eq!(
        w.view("resumeIdOf", cat(&[&id, &encoded])),
        w.resume_id(&id, 1, &resumed).to_vec()
    );
    let r = w.call(OFFICER, "resume", cat(&[&id, &encoded]));
    w.refused(&r, "ThresholdNotMet");
    World::ok(&w.call(TRUSTEE + 1, "approveResume", cat(&[&id, &encoded])));
    let r = w.call(OUTSIDER, "resume", cat(&[&id, &encoded]));
    w.refused(&r, "RoleMissing");
    let r = w.call(OFFICER_2, "resume", cat(&[&id, &encoded]));
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "ElectionResumed")[0][78..86],
        &resumed.closes.to_le_bytes()
    );
    assert_eq!(w.phase(&id), VOTING_OPEN);
    assert_eq!(w.get(&id).timeline, resumed);
    // Ballots cast before the suspension stand.
    let r = w.cast(&id, &b);
    w.refused(&r, "BallotAlreadyCast");
    World::ok(&w.cast(&id, &b2));
    // A second suspension needs fresh approvals, even for the same timeline.
    World::ok(&w.with_reference(OFFICER, "suspend", &id, 42));
    let r = w.call(OFFICER, "resume", cat(&[&id, &encoded]));
    w.refused(&r, "ThresholdNotMet");
    // Before voting opens, an election is suspended from its registration phase.
    let early = w.terms();
    let early_id = w.configure(&early);
    let r = w.with_reference(OFFICER, "suspend", &early_id, 43);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "SuspensionRecorded")[0][70..72],
        &CONFIGURED.to_le_bytes()
    );
}

#[test]
fn c08_random_ballots_count_at_most_once_per_key_and_contest() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(25_025),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Per key of eight (six eligible, two not): how often it tries to cast (0..3), its
    // choices in the two contests (up to one beyond the options), and whether it opens.
    let voter = (0u8..3, 0u8..5, 0u8..4, any::<bool>());
    runner
        .run(&proptest::collection::vec(voter, 8), |voters| {
            let mut w = world();
            let (id, t, tree) = w.voting(&[1, 2, 3, 4, 5, 6]);
            let mut first = vec![0u32; 4];
            let mut second = vec![0u32; 3];
            let (mut committed, mut revealed) = (0u32, 0u32);
            let mut to_open = Vec::new();
            for (k, (tries, a, b, opens)) in voters.iter().enumerate() {
                let n = u8::try_from(k + 1).unwrap();
                let eligible = k < 6;
                let position = if eligible { k } else { 0 };
                for attempt in 0..*tries {
                    let ballot = w.ballot(&id, n, &tree, position, &[*a, *b], &[n ^ attempt; 32]);
                    let r = w.cast(&id, &ballot);
                    if !eligible {
                        w.refused(&r, "BallotKeyIneligible");
                    } else if attempt > 0 {
                        w.refused(&r, "BallotAlreadyCast");
                    } else {
                        World::ok(&r);
                        committed += 1;
                        if *opens {
                            to_open.push((n, *a, *b));
                        }
                    }
                }
            }
            w.wait_until(t.timeline.closes);
            for (n, a, b) in &to_open {
                let r = w.open(&id, *n, &[*a, *b], &[*n; 32]);
                if *a > 3 || *b > 2 {
                    w.refused(&r, "ChoiceOutOfRange");
                } else {
                    World::ok(&r);
                    first[usize::from(*a)] += 1;
                    second[usize::from(*b)] += 1;
                    revealed += 1;
                }
            }
            w.wait_until(t.timeline.reveal);
            prop_assert_eq!(w.tally(&id, 0), first);
            prop_assert_eq!(w.tally(&id, 1), second);
            let e = w.get(&id);
            prop_assert_eq!((e.committed, e.revealed), (committed, revealed));
            prop_assert!(revealed <= committed && committed <= 6);
            let result = w.result_hash(&id);
            World::ok(&w.approve_result(TRUSTEE, &id, &result));
            World::ok(&w.approve_result(TRUSTEE + 1, &id, &result));
            prop_assert_eq!(w.phase(&id), CERTIFIED);
            Ok(())
        })
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let mut t = w.terms();
    t.contests = (0..8u8).map(|c| ([0x40 + c; 32], 32)).collect();
    t.trustees = (0..9).map(|k| w.addr(TRUSTEE + k)).collect();
    t.threshold = 9;
    let r = w.call(OFFICER, "configure", t.encode());
    World::ok(&r);
    let configure_cost = r.eu_used;
    let id = w.election_id(&t.reference);
    // One key at the last position of a 24-level tree.
    let key = public(1);
    let path: Vec<[u8; 32]> = (0..24u8).map(|n| [0x30 + n; 32]).collect();
    let position: u32 = (1 << 24) - 1;
    let mut root = leaf(&key);
    for sibling in &path {
        root = node(sibling, &root);
    }
    w.wait_until(t.timeline.registration);
    let r = w.set_eligibility(OFFICER, &id, &root, 16_000_000);
    World::ok(&r);
    let eligibility_cost = r.eu_used;
    w.wait_until(t.timeline.opens);
    let picks = [32u8; 8];
    let salt = [0x55; 32];
    let seal = w.seal(&id, &w.nullifier(&id, &key), &picks, &salt);
    let digest = w.cast_digest(&id, &seal);
    let b = BallotTerms {
        key,
        position,
        path,
        seal,
        signature: ballot_key(1).sign(&Hash32::from_bytes(digest)).to_bytes(),
    };
    let r = w.cast(&id, &b);
    World::ok(&r);
    let cast_cost = r.eu_used;
    w.wait_until(t.timeline.closes);
    let r = w.open(&id, 1, &picks, &salt);
    World::ok(&r);
    let open_cost = r.eu_used;
    w.wait_until(t.timeline.reveal);
    let result = w.result_hash(&id);
    let mut approve_cost = 0;
    for k in 0..9 {
        let r = w.approve_result(TRUSTEE + k, &id, &result);
        World::ok(&r);
        approve_cost = approve_cost.max(r.eu_used);
    }
    assert_eq!(w.phase(&id), CERTIFIED);
    let r = w.with_reference(OFFICER, "publish", &id, 30);
    World::ok(&r);
    let publish_cost = r.eu_used;
    let r = w.with_reference(AUDITOR, "recordAudit", &id, 31);
    World::ok(&r);
    let audit_cost = r.eu_used;
    let other = w.terms();
    let other_id = w.configure(&other);
    let r = w.with_reference(OFFICER, "suspend", &other_id, 32);
    World::ok(&r);
    let suspend_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(ELECTION_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(configure_cost <= 328_000, "configure: {configure_cost}");
    assert!(
        eligibility_cost <= 71_000,
        "setEligibility: {eligibility_cost}"
    );
    assert!(cast_cost <= 61_000, "castBallot: {cast_cost}");
    assert!(open_cost <= 115_000, "openBallot: {open_cost}");
    assert!(approve_cost <= 774_000, "approveResult: {approve_cost}");
    assert!(publish_cost <= 70_000, "publish: {publish_cost}");
    assert!(audit_cost <= 68_000, "recordAudit: {audit_cost}");
    assert!(suspend_cost <= 66_000, "suspend: {suspend_cost}");
}
