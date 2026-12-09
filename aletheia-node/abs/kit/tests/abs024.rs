//! ABS-024 Legislative and Voting, end to end: `Abs024Legislature.arno` with the body in an
//! `Abs014InstitutionalRegistry.arno` and its members and clerks in an
//! `Abs015AuthorityPermission.arno`, all compiled by the real compiler and driven by signed
//! transactions on a devnet running protocol version 4. Members, proposals and ballot keys are
//! synthetic. Test names map to the conformance requirements in
//! docs/abs/standards/ABS-024.md.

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
const CLERK: usize = 4;
const OUTSIDER: usize = 5;
/// Members are accounts MEMBER .. MEMBER + MEMBERS - 1.
const MEMBER: usize = 6;
const MEMBERS: usize = 7;
const ACCOUNTS: usize = 13;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;

const OPEN: u16 = 0;
const SECRET: u16 = 1;

const YES: u16 = 0;
const NO: u16 = 1;
const ABSTAIN: u16 = 2;

const SCHEDULED: u16 = 1;
const VOTING: u16 = 2;
const REVEALING: u16 = 3;
const CLOSABLE: u16 = 4;
const PASSED: u16 = 5;
const REJECTED: u16 = 6;
const INQUORATE: u16 = 7;
const WITHDRAWN: u16 = 8;

const INSTITUTIONAL: u16 = 0;

const LEGISLATURE_SOURCE: &str =
    "contracts/standards/abs-024-legislative-voting/Abs024Legislature.arno";
const ENGINE_SOURCE: &str =
    "contracts/standards/abs-015-authority-permission/Abs015AuthorityPermission.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";

fn member_role() -> [u8; 32] {
    blake3_text("abs.role.legislature.member")
}

fn clerk_role() -> [u8; 32] {
    blake3_text("abs.role.legislature.clerk")
}

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://parliament.example/{n}"))
        .text("abs.source/v1");
}

fn reference_of(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    cite(&mut e, n);
    e.finish()
}

/// A member's one-time ballot key for secret ballots. Synthetic seeds only.
fn ballot_key(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x90 + n; 32]))
}

fn public(n: u8) -> [u8; 32] {
    ballot_key(n).public_key().to_bytes()
}

fn leaf(key: &[u8; 32]) -> [u8; 32] {
    let mut e = Encoder::new();
    e.text("abs024.leaf").fixed(key);
    hash_of(&e.finish())
}

fn node(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    hash_of(&cat(&[left, right]))
}

/// A Merkle tree over `leaves`, padded with zero leaves to a power of two.
struct Tree {
    levels: Vec<Vec<[u8; 32]>>,
}

impl Tree {
    fn new(leaves: &[[u8; 32]]) -> Tree {
        let mut level = leaves.to_vec();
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

#[derive(Clone, Debug)]
struct Terms {
    reference: [u8; 32],
    title: u8,
    text: [u8; 32],
    proposer: [u8; 20],
    method: u16,
    quorum: u16,
    approval: u16,
    eligible: [u8; 32],
    count: u32,
    opens: u64,
    closes: u64,
    reveal: u64,
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.reference);
        cite(&mut e, self.title);
        e.hash(&self.text)
            .address(&self.proposer)
            .variant(self.method)
            .u16(self.quorum)
            .u16(self.approval)
            .hash(&self.eligible)
            .u32(self.count)
            .u64(self.opens)
            .u64(self.closes)
            .u64(self.reveal);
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

#[derive(Debug, PartialEq)]
struct Tally {
    yes: u32,
    no: u32,
    abstain: u32,
    counted: u32,
    committed: u32,
    quorum_met: bool,
    approved: bool,
}

fn read_tally(r: &mut Reader<'_>) -> Tally {
    Tally {
        yes: r.u32(),
        no: r.u32(),
        abstain: r.u32(),
        counted: r.u32(),
        committed: r.u32(),
        quorum_met: r.u8() == 1,
        approved: r.u8() == 1,
    }
}

#[derive(Debug)]
struct Proposal {
    title: [u8; 32],
    proposer: [u8; 20],
    clerk: [u8; 20],
    method: u16,
    count: u32,
    votes: (u32, u32, u32),
    committed: u32,
    status: u16,
}

fn proposal(b: &[u8]) -> Proposal {
    let mut r = Reader { b, at: 0 };
    r.hash();
    let title = r.hash();
    r.hash();
    let proposer = r.address();
    let clerk = r.address();
    let method = r.u16();
    r.u16();
    r.u16();
    r.hash();
    let count = r.u32();
    r.u64();
    r.u64();
    r.u64();
    let votes = (r.u32(), r.u32(), r.u32());
    let committed = r.u32();
    let status = r.u16();
    r.u64();
    r.u64();
    r.done();
    Proposal {
        title,
        proposer,
        clerk,
        method,
        count,
        votes,
        committed,
        status,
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
    legislature: Address,
    package: Package,
    registry: Address,
    engine: Address,
    /// The body: an ABS-014 institution.
    body: [u8; 32],
    reference: u64,
}

fn legislature_args(engine: &[u8; 20], body: &[u8; 32]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.address(engine).hash(body);
    e.finish()
}

fn engine_args(governors: &[[u8; 20]], registry: &[u8; 20]) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(governors.len());
    for g in governors {
        e.address(g);
    }
    e.u8(2).u64(WINDOW).address(registry);
    e.finish()
}

fn role_definition(name: &str, delegable: bool) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text(name)
        .variant(INSTITUTIONAL)
        .hash(&[0; 32])
        .boolean(false)
        .boolean(delegable)
        .boolean(false);
    cite(&mut e, 90);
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
    let (engine, _) = support::deploy(
        &mut net,
        &support::source(ENGINE_SOURCE),
        engine_args(&governors, &registry.to_bytes()),
    )
    .unwrap();
    let mut w = World {
        net,
        legislature: registry,
        package: Package::from_bytes(
            &aletheia_abs::compile("contract.arno", &support::source(LEGISLATURE_SOURCE)).unwrap(),
        )
        .unwrap(),
        registry,
        engine,
        body: [0; 32],
        reference: 0,
    };
    w.body = w.institution("PAR");
    let engine = w.engine;
    w.define(engine, "abs.role.legislature.member", false);
    w.define(engine, "abs.role.legislature.clerk", false);
    let (body, clerk) = (w.body, w.addr(CLERK));
    World::ok(&w.grant(engine, &clerk_role(), &body, &clerk));
    for k in 0..MEMBERS {
        let m = w.addr(MEMBER + k);
        World::ok(&w.grant(engine, &member_role(), &body, &m));
    }
    let args = legislature_args(&w.engine.to_bytes(), &w.body);
    let (legislature, package) =
        support::deploy(&mut w.net, &support::source(LEGISLATURE_SOURCE), args).unwrap();
    w.legislature = legislature;
    w.package = package;
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.legislature;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.legislature, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.legislature, routine, args);
        support::error_name(&self.package, Some(&self.legislature), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.legislature), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x6D; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    /// An ABS-015 governor action on `engine`: G1 and G2 approve, G3 carries it out.
    fn governed(&mut self, engine: Address, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let reference = self.next_reference();
        let epoch = u64::from_le_bytes(
            support::view(&self.net, engine, "governorEpoch", Vec::new())
                .try_into()
                .unwrap(),
        );
        let mut a = Encoder::new();
        a.text(kind)
            .u32(CHAIN_ID)
            .address(&engine.to_bytes())
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(&reference);
        let action = hash_of(&a.finish());
        for who in [G1, G2] {
            World::ok(&support::call(
                &mut self.net,
                who,
                engine,
                "approve",
                action.to_vec(),
            ));
        }
        support::call(
            &mut self.net,
            G3,
            engine,
            routine,
            cat(&[params, &reference]),
        )
    }

    fn define(&mut self, engine: Address, name: &str, delegable: bool) {
        let d = role_definition(name, delegable);
        World::ok(&self.governed(engine, "abs015.defineRole", "defineRole", &d));
    }

    fn grant(
        &mut self,
        engine: Address,
        role: &[u8; 32],
        resource: &[u8; 32],
        holder: &[u8; 20],
    ) -> Receipt {
        let mut e = Encoder::new();
        e.hash(role).hash(resource).address(holder).nothing();
        let params = e.finish();
        self.governed(engine, "abs015.grant", "grantRoot", &params)
    }

    fn revoke(&mut self, role: &[u8; 32], holder: usize) {
        let params = cat(&[role, &self.body, &self.addr(holder)]);
        let engine = self.engine;
        World::ok(&self.governed(engine, "abs015.revoke", "revokeRoot", &params));
    }

    fn institution(&mut self, code: &str) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(&format!("Office {code}"))
            .text(code)
            .variant(0)
            .nothing();
        cite(&mut e, 80);
        e.count(1).fixed(&[7; 32]).u8(1).count(1);
        e.address(&self.addr(G1))
            .hash(&blake3_text("abs.role.institution.keys"))
            .u64(0)
            .nothing();
        let params = e.finish();
        let reference = self.next_reference();
        let mut a = Encoder::new();
        a.text("abs014.register")
            .u32(CHAIN_ID)
            .address(&self.registry.to_bytes())
            .u64(1)
            .hash(&hash_of(&params))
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
            "register",
            cat(&[&params, &reference]),
        ));
        support::view(
            &self.net,
            registry,
            "institutionId",
            Encoder::new().text(code).finish(),
        )
        .try_into()
        .unwrap()
    }

    fn proposal_id(&self, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs024.proposal")
            .u32(CHAIN_ID)
            .address(&self.legislature.to_bytes())
            .hash(reference);
        hash_of(&e.finish())
    }

    fn nullifier(&self, id: &[u8; 32], key: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs024.nullifier")
            .u32(CHAIN_ID)
            .address(&self.legislature.to_bytes())
            .hash(id)
            .fixed(key);
        hash_of(&e.finish())
    }

    fn seal(&self, id: &[u8; 32], nullifier: &[u8; 32], choice: u16, salt: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs024.seal")
            .u32(CHAIN_ID)
            .address(&self.legislature.to_bytes())
            .hash(id)
            .hash(nullifier)
            .variant(choice)
            .hash(salt);
        hash_of(&e.finish())
    }

    fn commit_digest(&self, id: &[u8; 32], seal: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs024.commit")
            .u32(CHAIN_ID)
            .address(&self.legislature.to_bytes())
            .hash(id)
            .hash(seal);
        hash_of(&e.finish())
    }

    /// Open-ballot terms opening in ten slots for a day, simple majority, quorum half of
    /// seven members.
    fn terms(&mut self, method: u16) -> Terms {
        let opens = next_block_ms(&self.net) + 10 * SLOT_MS;
        Terms {
            reference: self.next_reference(),
            title: 20,
            text: [21; 32],
            proposer: self.addr(MEMBER),
            method,
            quorum: 5_000,
            approval: 5_000,
            eligible: [22; 32],
            count: 7,
            opens,
            closes: opens + DAY_MS,
            reveal: if method == SECRET {
                opens + 2 * DAY_MS
            } else {
                0
            },
        }
    }

    fn create(&mut self, t: &Terms) -> [u8; 32] {
        World::ok(&self.call(CLERK, "createProposal", t.encode()));
        self.proposal_id(&t.reference)
    }

    fn cast(&mut self, who: usize, id: &[u8; 32], choice: u16) -> Receipt {
        self.call(who, "castVote", cat(&[id, &choice.to_le_bytes()]))
    }

    fn close(&mut self, who: usize, id: &[u8; 32]) -> Receipt {
        self.call(who, "close", id.to_vec())
    }

    fn get(&self, id: &[u8; 32]) -> Proposal {
        proposal(&self.view("proposalOf", id.to_vec()))
    }

    fn status(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(self.view("statusOf", id.to_vec()).try_into().unwrap())
    }

    fn tally(&self, id: &[u8; 32]) -> Tally {
        let b = self.view("tally", id.to_vec());
        let mut r = Reader { b: &b, at: 0 };
        let t = read_tally(&mut r);
        r.done();
        t
    }

    fn result(&self, id: &[u8; 32]) -> (u16, Tally) {
        let b = self.view("result", id.to_vec());
        let mut r = Reader { b: &b, at: 0 };
        let status = r.u16();
        let t = read_tally(&mut r);
        r.done();
        (status, t)
    }

    /// A signed, sealed ballot from key `n` at `position` of `tree`.
    fn ballot(
        &self,
        id: &[u8; 32],
        n: u8,
        tree: &Tree,
        position: usize,
        choice: u16,
        salt: &[u8; 32],
    ) -> BallotTerms {
        let key = public(n);
        let seal = self.seal(id, &self.nullifier(id, &key), choice, salt);
        let digest = self.commit_digest(id, &seal);
        BallotTerms {
            key,
            position: u32::try_from(position).unwrap(),
            path: tree.path(position),
            seal,
            signature: ballot_key(n).sign(&Hash32::from_bytes(digest)).to_bytes(),
        }
    }

    fn commit(&mut self, from: usize, id: &[u8; 32], b: &BallotTerms) -> Receipt {
        self.call(from, "commitVote", cat(&[id, &b.encode()]))
    }

    fn reveal(
        &mut self,
        from: usize,
        id: &[u8; 32],
        key: &[u8; 32],
        choice: u16,
        salt: &[u8; 32],
    ) -> Receipt {
        let nullifier = self.nullifier(id, key);
        self.call(
            from,
            "revealVote",
            cat(&[id, &nullifier, &choice.to_le_bytes(), salt]),
        )
    }

    fn history(&self, cursor: u32) -> (Vec<[u8; 32]>, u32) {
        let b = self.view("history", cursor.to_le_bytes().to_vec());
        let mut r = Reader { b: &b, at: 0 };
        let n = r.u32();
        let items = (0..n).map(|_| r.hash()).collect();
        let next = r.u32();
        r.done();
        (items, next)
    }
}

/// Ballot keys 1..=7, one per member, in a tree of eight leaves.
fn member_tree() -> Tree {
    let leaves: Vec<[u8; 32]> = (1..=7).map(|n| leaf(&public(n))).collect();
    Tree::new(&leaves)
}

type TermsEdit = Box<dyn Fn(&mut Terms)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 24, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(24)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 24, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(w.view("memberRole", Vec::new()), member_role());
    assert_eq!(w.view("clerkRole", Vec::new()), clerk_role());
    assert_eq!(w.view("legislativeBody", Vec::new()), w.body);
    assert_eq!(w.view("permissionEngine", Vec::new()), w.engine.to_bytes());
    let (id, key, salt) = ([5; 32], public(1), [6; 32]);
    assert_eq!(
        w.view("proposalIdOf", id.to_vec()),
        w.proposal_id(&id).to_vec()
    );
    assert_eq!(w.view("leafOf", key.to_vec()), leaf(&key).to_vec());
    let nullifier = w.nullifier(&id, &key);
    assert_eq!(w.view("nullifierOf", cat(&[&id, &key])), nullifier.to_vec());
    assert_eq!(
        w.view("sealOf", cat(&[&id, &nullifier, &NO.to_le_bytes(), &salt])),
        w.seal(&id, &nullifier, NO, &salt).to_vec()
    );
    assert_eq!(
        w.view("commitDigestOf", cat(&[&id, &salt])),
        w.commit_digest(&id, &salt).to_vec()
    );
    for routine in ["proposalOf", "statusOf", "tally", "result"] {
        assert_eq!(w.view_error(routine, vec![1; 32]), "NotFound");
    }
    assert_eq!(
        w.view_error("voteOf", cat(&[&[1; 32], &w.addr(MEMBER)])),
        "NotFound"
    );
    assert_eq!(w.history(1), (Vec::new(), 0));
    assert_eq!(
        w.view_error("history", 0u32.to_le_bytes().to_vec()),
        "InvalidInput"
    );
    let (engine, body) = (w.engine.to_bytes(), w.body);
    for (args, wanted) in [
        (legislature_args(&[0; 20], &body), "ZeroAddress"),
        (legislature_args(&engine, &[0; 32]), "InvalidInput"),
    ] {
        let r =
            support::deploy(&mut w.net, &support::source(LEGISLATURE_SOURCE), args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

#[test]
fn c02_clerks_table_proposals_with_a_valid_rule_and_window() {
    let mut w = world();
    let mut good = w.terms(OPEN);
    // Far enough ahead to outlast the refused attempts below.
    good.opens += 200 * SLOT_MS;
    good.closes += 200 * SLOT_MS;
    let outsider = w.addr(OUTSIDER);
    let cases: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t| t.reference = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.title = 0), "InvalidInput"),
        (Box::new(|t| t.text = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.proposer = [0; 20]), "ZeroAddress"),
        (Box::new(move |t| t.proposer = outsider), "NotAMember"),
        (Box::new(|t| t.quorum = 0), "InvalidInput"),
        (Box::new(|t| t.quorum = 10_001), "InvalidInput"),
        (Box::new(|t| t.approval = 0), "InvalidInput"),
        (Box::new(|t| t.approval = 10_000), "InvalidInput"),
        (Box::new(|t| t.eligible = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.count = 0), "InvalidInput"),
        (Box::new(|t| t.opens = 1), "InvalidInput"),
        (Box::new(|t| t.closes = t.opens), "InvalidInput"),
        (
            Box::new(|t| t.closes = t.opens + 90 * DAY_MS + 1),
            "InvalidInput",
        ),
        (Box::new(|t| t.reveal = t.closes + 1), "InvalidInput"),
        (
            Box::new(|t| {
                t.method = SECRET;
                t.reveal = t.closes;
            }),
            "InvalidInput",
        ),
        (
            Box::new(|t| {
                t.method = SECRET;
                t.reveal = t.closes + 30 * DAY_MS + 1;
            }),
            "InvalidInput",
        ),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.call(CLERK, "createProposal", t.encode());
        w.refused(&r, wanted);
    }
    for who in [OUTSIDER, MEMBER, G1] {
        let r = w.call(who, "createProposal", good.encode());
        w.refused(&r, "RoleMissing");
    }
    let r = w.call(CLERK, "createProposal", good.encode());
    World::ok(&r);
    let id = w.proposal_id(&good.reference);
    let created = event_named(&r, "ProposalCreated");
    assert_eq!(&created[0][10..42], &id);
    assert_eq!(&created[0][70..90], &w.addr(MEMBER));
    assert_eq!(&created[0][90..122], &[20; 32]);
    assert_eq!(&created[0][154..156], &OPEN.to_le_bytes());
    let p = w.get(&id);
    assert_eq!(
        (p.title, p.proposer, p.clerk, p.method, p.count, p.status),
        ([20; 32], w.addr(MEMBER), w.addr(CLERK), OPEN, 7, 0)
    );
    assert_eq!(w.status(&id), SCHEDULED);
    let r = w.call(CLERK, "createProposal", good.encode());
    w.refused(&r, "AlreadyExists");
    // Withdrawn only before voting opens, by a clerk, with a reason.
    let withdraw = |w: &mut World, who: usize, id: &[u8; 32], n: u8| {
        w.call(who, "withdraw", cat(&[id, &reference_of(n)]))
    };
    let r = withdraw(&mut w, MEMBER, &id, 23);
    w.refused(&r, "RoleMissing");
    let r = w.call(
        CLERK,
        "withdraw",
        cat(&[&id, &[0; 32], &reference_of(23)[32..]]),
    );
    w.refused(&r, "InvalidInput");
    let second = w.terms(OPEN);
    let other = w.create(&second);
    let r = withdraw(&mut w, CLERK, &id, 23);
    World::ok(&r);
    assert_eq!(&event_named(&r, "ProposalWithdrawn")[0][70..102], &[23; 32]);
    assert_eq!(w.status(&id), WITHDRAWN);
    let r = withdraw(&mut w, CLERK, &id, 23);
    w.refused(&r, "InvalidState");
    w.wait_until(second.opens);
    let r = withdraw(&mut w, CLERK, &other, 24);
    w.refused(&r, "InvalidState");
    let r = w.cast(MEMBER, &id, YES);
    w.refused(&r, "VotingNotOpen");
    w.wait_until(good.closes);
    let r = w.close(OUTSIDER, &id);
    w.refused(&r, "InvalidState");
    assert_eq!(w.history(1), (vec![id, other], 0));
}

#[test]
fn c03_a_delegable_or_undefined_member_role_is_refused() {
    let mut w = world();
    let governors: Vec<[u8; 20]> = [G1, G2, G3].iter().map(|i| w.addr(*i)).collect();
    let registry = w.registry.to_bytes();
    for delegable in [None, Some(true)] {
        let (engine, _) = support::deploy(
            &mut w.net,
            &support::source(ENGINE_SOURCE),
            engine_args(&governors, &registry),
        )
        .unwrap();
        w.define(engine, "abs.role.legislature.clerk", false);
        if let Some(d) = delegable {
            w.define(engine, "abs.role.legislature.member", d);
            let (body, proposer) = (w.body, w.addr(MEMBER));
            World::ok(&w.grant(engine, &member_role(), &body, &proposer));
        }
        let (body, clerk) = (w.body, w.addr(CLERK));
        World::ok(&w.grant(engine, &clerk_role(), &body, &clerk));
        let (other, package) = support::deploy(
            &mut w.net,
            &support::source(LEGISLATURE_SOURCE),
            legislature_args(&engine.to_bytes(), &body),
        )
        .unwrap();
        let t = w.terms(OPEN);
        let r = support::call(&mut w.net, CLERK, other, "createProposal", t.encode());
        assert_eq!(
            support::error_name(&package, Some(&other), &r),
            "MemberRoleDelegable"
        );
    }
}

#[test]
fn c04_members_cast_one_recorded_vote_each_while_voting_is_open() {
    let mut w = world();
    let t = w.terms(OPEN);
    let id = w.create(&t);
    let r = w.cast(MEMBER, &id, YES);
    w.refused(&r, "VotingNotOpen");
    w.wait_until(t.opens);
    assert_eq!(w.status(&id), VOTING);
    let r = w.cast(OUTSIDER, &id, YES);
    w.refused(&r, "NotAMember");
    let r = w.cast(CLERK, &id, YES);
    w.refused(&r, "NotAMember");
    let r = w.cast(MEMBER, &id, YES);
    World::ok(&r);
    let cast = event_named(&r, "VoteCast");
    assert_eq!(&cast[0][42..62], &w.addr(MEMBER));
    assert_eq!(&cast[0][70..72], &YES.to_le_bytes());
    let r = w.cast(MEMBER, &id, NO);
    w.refused(&r, "AlreadyVoted");
    assert_eq!(
        w.view("voteOf", cat(&[&id, &w.addr(MEMBER)])),
        YES.to_le_bytes()
    );
    World::ok(&w.cast(MEMBER + 1, &id, NO));
    World::ok(&w.cast(MEMBER + 2, &id, ABSTAIN));
    // Membership is checked when voting: a member removed meanwhile cannot vote.
    w.revoke(&member_role(), MEMBER + 3);
    let r = w.cast(MEMBER + 3, &id, YES);
    w.refused(&r, "NotAMember");
    World::ok(&w.cast(MEMBER + 4, &id, YES));
    let tree = member_tree();
    let b = w.ballot(&id, 1, &tree, 0, YES, &[1; 32]);
    let r = w.commit(OUTSIDER, &id, &b);
    w.refused(&r, "MethodMismatch");
    let r = w.close(OUTSIDER, &id);
    w.refused(&r, "InvalidState");
    w.wait_until(t.closes);
    assert_eq!(w.status(&id), CLOSABLE);
    let r = w.cast(MEMBER + 5, &id, YES);
    w.refused(&r, "VotingNotOpen");
    let r = w.close(OUTSIDER, &id);
    World::ok(&r);
    let closed = event_named(&r, "ProposalClosed");
    assert_eq!(&closed[0][70..72], &PASSED.to_le_bytes());
    assert_eq!(&closed[0][72..76], &2u32.to_le_bytes());
    let (status, tally) = w.result(&id);
    assert_eq!(status, PASSED);
    assert_eq!(
        tally,
        Tally {
            yes: 2,
            no: 1,
            abstain: 1,
            counted: 4,
            committed: 0,
            quorum_met: true,
            approved: true
        }
    );
    let p = w.get(&id);
    assert_eq!((p.votes, p.committed, p.status), ((2, 1, 1), 0, PASSED));
    let r = w.close(OUTSIDER, &id);
    w.refused(&r, "InvalidState");
}

#[test]
fn c05_the_result_follows_quorum_and_approval_exactly() {
    let mut w = world();
    // (quorum, approval, votes, result)
    let cases: Vec<(u16, u16, Vec<u16>, u16)> = vec![
        // 3 of 7 is below a half.
        (5_000, 5_000, vec![YES, YES, YES], INQUORATE),
        // 4 of 7 meets it; abstentions count to quorum only.
        (5_000, 5_000, vec![YES, ABSTAIN, ABSTAIN, ABSTAIN], PASSED),
        // A tie is not more than half.
        (5_000, 5_000, vec![YES, YES, NO, NO], REJECTED),
        // 2 of 3 is more than 66.66 %.
        (1, 6_666, vec![YES, YES, NO], PASSED),
        // But not more than 66.67 %.
        (1, 6_667, vec![YES, YES, NO], REJECTED),
        // Only abstentions: nothing approved.
        (1, 5_000, vec![ABSTAIN], REJECTED),
        // Nobody votes.
        (1, 5_000, vec![], INQUORATE),
        // Everyone must vote.
        (
            10_000,
            5_000,
            vec![YES, YES, YES, YES, YES, YES, NO],
            PASSED,
        ),
    ];
    let mut proposals = Vec::new();
    for (quorum, approval, votes, wanted) in cases {
        let mut t = w.terms(OPEN);
        t.quorum = quorum;
        t.approval = approval;
        let id = w.create(&t);
        proposals.push((id, t, votes, wanted));
    }
    w.wait_until(proposals.last().unwrap().1.opens);
    for (id, _, votes, _) in &proposals {
        for (k, choice) in votes.iter().enumerate() {
            World::ok(&w.cast(MEMBER + k, id, *choice));
        }
    }
    w.wait_until(proposals.last().unwrap().1.closes);
    for (id, _, _, wanted) in &proposals {
        World::ok(&w.close(G1, id));
        assert_eq!(w.status(id), *wanted);
    }
}

#[test]
fn c06_secret_ballots_are_committed_by_eligible_keys_and_counted_when_revealed() {
    let mut w = world();
    let tree = member_tree();
    let mut t = w.terms(SECRET);
    t.eligible = tree.root();
    t.quorum = 4_000;
    let id = w.create(&t);
    let salt = |n: u8| [0xA0 + n; 32];
    let early = w.ballot(&id, 1, &tree, 0, YES, &salt(1));
    let r = w.commit(OUTSIDER, &id, &early);
    w.refused(&r, "VotingNotOpen");
    w.wait_until(t.opens);
    let r = w.cast(MEMBER, &id, YES);
    w.refused(&r, "MethodMismatch");
    // Any account may submit a ballot: the key's signature authorises it.
    let r = w.commit(OUTSIDER, &id, &early);
    World::ok(&r);
    let nullifier = w.nullifier(&id, &public(1));
    let committed = event_named(&r, "BallotCommitted");
    assert_eq!(&committed[0][70..102], &nullifier);
    assert_eq!(&committed[0][102..134], &early.seal);
    let r = w.commit(G1, &id, &early);
    w.refused(&r, "AlreadyVoted");
    // A second ballot from the same key, with another seal, is refused too.
    let again = w.ballot(&id, 1, &tree, 0, NO, &salt(9));
    let r = w.commit(G1, &id, &again);
    w.refused(&r, "AlreadyVoted");
    // Proofs: wrong position, wrong path, a key not in the set, a short path.
    let mut wrong = w.ballot(&id, 2, &tree, 1, NO, &salt(2));
    wrong.position = 2;
    let r = w.commit(OUTSIDER, &id, &wrong);
    w.refused(&r, "MembershipProofInvalid");
    let mut wrong = w.ballot(&id, 2, &tree, 1, NO, &salt(2));
    wrong.path[1] = [9; 32];
    let r = w.commit(OUTSIDER, &id, &wrong);
    w.refused(&r, "MembershipProofInvalid");
    let stranger = w.ballot(&id, 30, &tree, 1, NO, &salt(2));
    let r = w.commit(OUTSIDER, &id, &stranger);
    w.refused(&r, "MembershipProofInvalid");
    let mut wrong = w.ballot(&id, 2, &tree, 1, NO, &salt(2));
    wrong.position = 9;
    let r = w.commit(OUTSIDER, &id, &wrong);
    w.refused(&r, "MembershipProofInvalid");
    // Signatures: by another key, or over another seal.
    let mut forged = w.ballot(&id, 2, &tree, 1, NO, &salt(2));
    forged.signature = w.ballot(&id, 3, &tree, 2, NO, &salt(2)).signature;
    let r = w.commit(OUTSIDER, &id, &forged);
    w.refused(&r, "BallotSignatureInvalid");
    let mut swapped = w.ballot(&id, 2, &tree, 1, NO, &salt(2));
    swapped.seal = w.seal(&id, &w.nullifier(&id, &public(2)), YES, &salt(2));
    let r = w.commit(OUTSIDER, &id, &swapped);
    w.refused(&r, "BallotSignatureInvalid");
    let mut blank = w.ballot(&id, 2, &tree, 1, NO, &salt(2));
    blank.seal = [0; 32];
    let r = w.commit(OUTSIDER, &id, &blank);
    w.refused(&r, "InvalidInput");
    // Three more ballots; key 4 never reveals.
    for (n, choice) in [(2u8, NO), (3, YES), (4, YES)] {
        let b = w.ballot(&id, n, &tree, usize::from(n - 1), choice, &salt(n));
        World::ok(&w.commit(G2, &id, &b));
    }
    assert_eq!(w.tally(&id).committed, 4);
    assert_eq!(w.tally(&id).counted, 0);
    let r = w.reveal(OUTSIDER, &id, &public(1), YES, &salt(1));
    w.refused(&r, "VotingNotOpen");
    w.wait_until(t.closes);
    assert_eq!(w.status(&id), REVEALING);
    let late = w.ballot(&id, 5, &tree, 4, YES, &salt(5));
    let r = w.commit(OUTSIDER, &id, &late);
    w.refused(&r, "VotingNotOpen");
    let r = w.reveal(OUTSIDER, &id, &public(1), NO, &salt(1));
    w.refused(&r, "RevealMismatch");
    let r = w.reveal(OUTSIDER, &id, &public(1), YES, &salt(2));
    w.refused(&r, "RevealMismatch");
    let r = w.reveal(OUTSIDER, &id, &public(5), YES, &salt(5));
    w.refused(&r, "NotFound");
    let r = w.reveal(OUTSIDER, &id, &public(1), YES, &salt(1));
    World::ok(&r);
    let revealed = event_named(&r, "BallotRevealed");
    assert_eq!(&revealed[0][70..102], &nullifier);
    assert_eq!(&revealed[0][102..104], &YES.to_le_bytes());
    let r = w.reveal(OUTSIDER, &id, &public(1), YES, &salt(1));
    w.refused(&r, "AlreadyExists");
    let b = w.view("ballotOf", cat(&[&id, &nullifier]));
    assert_eq!(b, cat(&[&early.seal, &[1], &YES.to_le_bytes()]));
    World::ok(&w.reveal(G3, &id, &public(2), NO, &salt(2)));
    World::ok(&w.reveal(G3, &id, &public(3), YES, &salt(3)));
    let r = w.close(OUTSIDER, &id);
    w.refused(&r, "InvalidState");
    w.wait_until(t.reveal);
    let r = w.reveal(OUTSIDER, &id, &public(4), YES, &salt(4));
    w.refused(&r, "VotingNotOpen");
    World::ok(&w.close(OUTSIDER, &id));
    // Three revealed ballots of seven meet a 40 % quorum; key 4's ballot is not counted.
    let (status, tally) = w.result(&id);
    assert_eq!(status, PASSED);
    assert_eq!(
        tally,
        Tally {
            yes: 2,
            no: 1,
            abstain: 0,
            counted: 3,
            committed: 4,
            quorum_met: true,
            approved: true
        }
    );
}

#[test]
fn c07_history_lists_every_proposal_in_tabling_order() {
    let mut w = world();
    let mut ids = Vec::new();
    for _ in 0..17 {
        let t = w.terms(OPEN);
        ids.push(w.create(&t));
    }
    let (first, next) = w.history(1);
    assert_eq!((first.as_slice(), next), (&ids[..16], 17));
    let (second, next) = w.history(17);
    assert_eq!((second, next), (vec![ids[16]], 0));
    assert_eq!(w.history(18), (Vec::new(), 0));
}

#[test]
fn c08_random_ballots_count_one_per_voter_and_decide_as_the_model_says() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(24_024),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Per voter of eight (seven members, then an outsider): whether it tries to vote twice,
    // its choice, and for secret ballots whether it reveals. Then the method, quorum and
    // approval.
    let voter = (0u8..4, 0u16..3, any::<bool>());
    let rule = (0u16..2, 1u16..=10_000, 1u16..10_000);
    runner
        .run(
            &(proptest::collection::vec(voter, 8), rule),
            |(voters, (method, quorum, approval))| {
                let mut w = world();
                let tree = member_tree();
                let mut t = w.terms(method);
                t.quorum = quorum;
                t.approval = approval;
                if method == SECRET {
                    t.eligible = tree.root();
                }
                let id = w.create(&t);
                w.wait_until(t.opens);
                let (mut yes, mut no, mut abstain) = (0u32, 0u32, 0u32);
                let mut to_reveal = Vec::new();
                for (k, (tries, choice, reveals)) in voters.iter().enumerate() {
                    if *tries == 0 {
                        continue;
                    }
                    let member = k < MEMBERS;
                    let account = if member { MEMBER + k } else { OUTSIDER };
                    let n = u8::try_from(k + 1).unwrap();
                    let salt = [n; 32];
                    let first = if method == OPEN {
                        w.cast(account, &id, *choice)
                    } else {
                        let b = w.ballot(&id, n, &tree, k, *choice, &salt);
                        w.commit(OUTSIDER, &id, &b)
                    };
                    if member {
                        World::ok(&first);
                        if method == OPEN || *reveals {
                            match *choice {
                                YES => yes += 1,
                                NO => no += 1,
                                _ => abstain += 1,
                            }
                        }
                        if method == SECRET && *reveals {
                            to_reveal.push((n, *choice, salt));
                        }
                    } else if method == OPEN {
                        w.refused(&first, "NotAMember");
                    } else {
                        w.refused(&first, "MembershipProofInvalid");
                    }
                    if *tries > 1 && member {
                        let again = if method == OPEN {
                            w.cast(account, &id, (*choice + 1) % 3)
                        } else {
                            let b = w.ballot(&id, n, &tree, k, (*choice + 1) % 3, &[0xEE; 32]);
                            w.commit(OUTSIDER, &id, &b)
                        };
                        w.refused(&again, "AlreadyVoted");
                    }
                }
                w.wait_until(t.closes);
                for (n, choice, salt) in &to_reveal {
                    World::ok(&w.reveal(OUTSIDER, &id, &public(*n), *choice, salt));
                }
                if method == SECRET {
                    w.wait_until(t.reveal);
                }
                World::ok(&w.close(OUTSIDER, &id));
                let counted = yes + no + abstain;
                let quorum_met = u64::from(counted) * 10_000 >= u64::from(quorum) * 7;
                let approved = u64::from(yes) * 10_000
                    > u64::from(approval) * (u64::from(yes) + u64::from(no));
                let wanted = if !quorum_met {
                    INQUORATE
                } else if approved {
                    PASSED
                } else {
                    REJECTED
                };
                let (status, tally) = w.result(&id);
                prop_assert_eq!(status, wanted);
                prop_assert_eq!((tally.yes, tally.no, tally.abstain), (yes, no, abstain));
                prop_assert!(tally.counted <= 7);
                Ok(())
            },
        )
        .unwrap();
}

#[test]
fn c09_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    // A secret ballot whose key sits at the last position of a twenty-level tree.
    let key = public(1);
    let path: Vec<[u8; 32]> = (0..20u8).map(|n| [0x30 + n; 32]).collect();
    let position: u32 = (1 << 20) - 1;
    let mut root = leaf(&key);
    for sibling in &path {
        root = node(sibling, &root);
    }
    let mut t = w.terms(SECRET);
    t.eligible = root;
    t.count = 10_000;
    t.quorum = 1;
    let r = w.call(CLERK, "createProposal", t.encode());
    World::ok(&r);
    let create_cost = r.eu_used;
    let id = w.proposal_id(&t.reference);
    let mut open = w.terms(OPEN);
    open.opens = t.opens;
    open.closes = t.closes;
    let open_id = w.create(&open);
    w.wait_until(t.opens);
    let r = w.cast(MEMBER, &open_id, YES);
    World::ok(&r);
    let cast_cost = r.eu_used;
    let salt = [0x44; 32];
    let seal = w.seal(&id, &w.nullifier(&id, &key), YES, &salt);
    let digest = w.commit_digest(&id, &seal);
    let b = BallotTerms {
        key,
        position,
        path,
        seal,
        signature: ballot_key(1).sign(&Hash32::from_bytes(digest)).to_bytes(),
    };
    let r = w.commit(OUTSIDER, &id, &b);
    World::ok(&r);
    let commit_cost = r.eu_used;
    w.wait_until(t.closes);
    let r = w.reveal(OUTSIDER, &id, &key, YES, &salt);
    World::ok(&r);
    let reveal_cost = r.eu_used;
    w.wait_until(t.reveal);
    let r = w.close(OUTSIDER, &id);
    World::ok(&r);
    let close_cost = r.eu_used;
    assert_eq!(w.status(&id), PASSED);
    // Two compilations of the same source give the same code.
    let again =
        aletheia_abs::compile("contract.arno", &support::source(LEGISLATURE_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(create_cost <= 138_000, "createProposal: {create_cost}");
    assert!(cast_cost <= 71_000, "castVote: {cast_cost}");
    assert!(
        commit_cost <= 49_000,
        "commitVote, 20-level path: {commit_cost}"
    );
    assert!(reveal_cost <= 35_000, "revealVote: {reveal_cost}");
    assert!(close_cost <= 30_000, "close: {close_cost}");
}
