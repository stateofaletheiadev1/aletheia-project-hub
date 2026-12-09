//! Integration scenario S7, parliamentary vote (ABS-015, ABS-024): the parliament is an
//! institution in an `Abs014InstitutionalRegistry.arno`; its seats and its clerk are roles
//! granted in an `Abs015AuthorityPermission.arno`, the member role not delegable; an
//! `Abs024Legislature.arno` reads those roles when a vote is cast. The clerk tables a bill on an
//! open ballot and a motion on a secret ballot; members vote, the quorum is met and the result is
//! recorded; secret ballots are committed by eligible keys with nullifiers and revealed after
//! voting closes. A seat removed in the permission engine loses its vote at once and a seat
//! granted gains one. Every contract is compiled by the real compiler and driven by signed
//! transactions on a devnet running protocol version 4. Members and ballot keys are synthetic.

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
/// Members seated at the start are accounts MEMBER .. MEMBER + MEMBERS - 1.
const MEMBER: usize = 6;
const MEMBERS: usize = 7;
/// Elected at a by-election during the scenario.
const NEWCOMER: usize = 13;
const ACCOUNTS: usize = 14;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;

const OPEN: u16 = 0;
const SECRET: u16 = 1;

const YES: u16 = 0;
const NO: u16 = 1;
const ABSTAIN: u16 = 2;

const VOTING: u16 = 2;
const REVEALING: u16 = 3;
const CLOSABLE: u16 = 4;
const PASSED: u16 = 5;
const REJECTED: u16 = 6;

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

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://parliament.example/{n}"))
        .text("abs.source/v1");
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

/// The Merkle tree of the members' ballot keys, padded with zero leaves to a power of two.
struct Tree {
    levels: Vec<Vec<[u8; 32]>>,
}

impl Tree {
    fn of_keys(keys: &[u8]) -> Tree {
        let mut level: Vec<[u8; 32]> = keys.iter().map(|n| leaf(&public(*n))).collect();
        level.resize(level.len().next_power_of_two().max(2), [0; 32]);
        let mut levels = vec![level];
        while levels.last().unwrap().len() > 1 {
            let next = levels
                .last()
                .unwrap()
                .chunks(2)
                .map(|p| hash_of(&cat(&[&p[0], &p[1]])))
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

struct Terms {
    reference: [u8; 32],
    title: u8,
    proposer: [u8; 20],
    method: u16,
    quorum: u16,
    approval: u16,
    eligible: [u8; 32],
    opens: u64,
    closes: u64,
    reveal: u64,
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.reference);
        cite(&mut e, self.title);
        e.hash(&[self.title + 1; 32])
            .address(&self.proposer)
            .variant(self.method)
            .u16(self.quorum)
            .u16(self.approval)
            .hash(&self.eligible)
            .u32(7)
            .u64(self.opens)
            .u64(self.closes)
            .u64(self.reveal);
        e.finish()
    }
}

struct Ballot {
    key: [u8; 32],
    position: u32,
    path: Vec<[u8; 32]>,
    seal: [u8; 32],
    signature: [u8; 64],
}

impl Ballot {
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

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

struct World {
    net: Devnet,
    registry: Address,
    engine: Address,
    legislature: Address,
    package: Package,
    /// The parliament: an ABS-014 institution, the resource its roles are granted on.
    body: [u8; 32],
    reference: u64,
}

impl World {
    fn new() -> World {
        let mut net = support::upgraded(ACCOUNTS);
        let governors: Vec<[u8; 20]> = [G1, G2, G3]
            .iter()
            .map(|i| net.address(*i).to_bytes())
            .collect();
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
        let mut e = Encoder::new();
        e.count(governors.len());
        for g in &governors {
            e.address(g);
        }
        e.u8(2).u64(WINDOW).address(&registry.to_bytes());
        let (engine, _) =
            support::deploy(&mut net, &support::source(ENGINE_SOURCE), e.finish()).unwrap();
        let package = Package::from_bytes(
            &aletheia_abs::compile("contract.arno", &support::source(LEGISLATURE_SOURCE)).unwrap(),
        )
        .unwrap();
        let mut w = World {
            net,
            registry,
            engine,
            legislature: registry,
            package,
            body: [0; 32],
            reference: 0,
        };
        w.body = w.institution("PAR");
        w.define("abs.role.legislature.member");
        w.define("abs.role.legislature.clerk");
        World::ok(&w.grant(&clerk_role(), CLERK));
        for k in 0..MEMBERS {
            World::ok(&w.grant(&member_role(), MEMBER + k));
        }
        let mut args = Encoder::new();
        args.address(&w.engine.to_bytes()).hash(&w.body);
        let (legislature, package) = support::deploy(
            &mut w.net,
            &support::source(LEGISLATURE_SOURCE),
            args.finish(),
        )
        .unwrap();
        w.legislature = legislature;
        w.package = package;
        w
    }

    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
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

    /// A two-of-three governor action on `at`: G1 and G2 approve, G3 carries it out.
    fn governed(
        &mut self,
        at: Address,
        epoch: u64,
        kind: &str,
        routine: &str,
        params: &[u8],
    ) -> Receipt {
        let reference = self.next_reference();
        let mut a = Encoder::new();
        a.text(kind)
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(&reference);
        let action = hash_of(&a.finish());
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

    fn engine_epoch(&self) -> u64 {
        u64::from_le_bytes(
            support::view(&self.net, self.engine, "governorEpoch", Vec::new())
                .try_into()
                .unwrap(),
        )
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
        // The registry keeps its registrars at epoch 1.
        let registry = self.registry;
        World::ok(&self.governed(registry, 1, "abs014.register", "register", &params));
        support::view(
            &self.net,
            registry,
            "institutionId",
            Encoder::new().text(code).finish(),
        )
        .try_into()
        .unwrap()
    }

    fn define(&mut self, name: &str) {
        let mut e = Encoder::new();
        e.text(name)
            .variant(INSTITUTIONAL)
            .hash(&[0; 32])
            .boolean(false)
            .boolean(false)
            .boolean(false);
        cite(&mut e, 90);
        let (engine, epoch) = (self.engine, self.engine_epoch());
        World::ok(&self.governed(
            engine,
            epoch,
            "abs015.defineRole",
            "defineRole",
            &e.finish(),
        ));
    }

    fn grant(&mut self, role: &[u8; 32], holder: usize) -> Receipt {
        let mut e = Encoder::new();
        e.hash(role)
            .hash(&self.body)
            .address(&self.addr(holder))
            .nothing();
        let (engine, epoch) = (self.engine, self.engine_epoch());
        self.governed(engine, epoch, "abs015.grant", "grantRoot", &e.finish())
    }

    fn revoke(&mut self, role: &[u8; 32], holder: usize) -> Receipt {
        let params = cat(&[role, &self.body, &self.addr(holder)]);
        let (engine, epoch) = (self.engine, self.engine_epoch());
        self.governed(engine, epoch, "abs015.revoke", "revokeRoot", &params)
    }

    /// Whether the permission engine holds `role` on the parliament for `who`.
    fn seated(&self, role: &[u8; 32], who: usize) -> bool {
        let args = cat(&[&self.addr(who), role, &self.body]);
        support::view(&self.net, self.engine, "hasPermission", args) == [1]
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.legislature;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn terms(&mut self, method: u16, title: u8) -> Terms {
        let opens = next_block_ms(&self.net) + 10 * SLOT_MS;
        Terms {
            reference: self.next_reference(),
            title,
            proposer: self.addr(MEMBER),
            method,
            quorum: 5_000,
            approval: 5_000,
            eligible: [22; 32],
            opens,
            closes: opens + DAY_MS,
            reveal: if method == SECRET {
                opens + 2 * DAY_MS
            } else {
                0
            },
        }
    }

    fn proposal_id(&self, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs024.proposal")
            .u32(CHAIN_ID)
            .address(&self.legislature.to_bytes())
            .hash(reference);
        hash_of(&e.finish())
    }

    fn table(&mut self, t: &Terms) -> [u8; 32] {
        World::ok(&self.call(CLERK, "createProposal", t.encode()));
        self.proposal_id(&t.reference)
    }

    fn cast(&mut self, who: usize, id: &[u8; 32], choice: u16) -> Receipt {
        self.call(who, "castVote", cat(&[id, &choice.to_le_bytes()]))
    }

    fn close(&mut self, id: &[u8; 32]) -> Receipt {
        self.call(OUTSIDER, "close", id.to_vec())
    }

    fn status(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(
            support::view(&self.net, self.legislature, "statusOf", id.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn result(&self, id: &[u8; 32]) -> (u16, Tally) {
        let b = support::view(&self.net, self.legislature, "result", id.to_vec());
        assert_eq!(b.len(), 24);
        let status = u16::from_le_bytes([b[0], b[1]]);
        let tally = Tally {
            yes: u32_at(&b, 2),
            no: u32_at(&b, 6),
            abstain: u32_at(&b, 10),
            counted: u32_at(&b, 14),
            committed: u32_at(&b, 18),
            quorum_met: b[22] == 1,
            approved: b[23] == 1,
        };
        (status, tally)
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

    /// A sealed ballot for `choice`, signed by key `n` at `position` of `tree`.
    fn ballot(
        &self,
        id: &[u8; 32],
        n: u8,
        tree: &Tree,
        position: usize,
        choice: u16,
        salt: &[u8; 32],
    ) -> Ballot {
        let key = public(n);
        let seal = self.seal(id, &self.nullifier(id, &key), choice, salt);
        let mut e = Encoder::new();
        e.text("abs024.commit")
            .u32(CHAIN_ID)
            .address(&self.legislature.to_bytes())
            .hash(id)
            .hash(&seal);
        let digest = hash_of(&e.finish());
        Ballot {
            key,
            position: u32::try_from(position).unwrap(),
            path: tree.path(position),
            seal,
            signature: ballot_key(n).sign(&Hash32::from_bytes(digest)).to_bytes(),
        }
    }

    fn commit(&mut self, from: usize, id: &[u8; 32], b: &Ballot) -> Receipt {
        self.call(from, "commitVote", cat(&[id, &b.encode()]))
    }

    fn reveal(
        &mut self,
        from: usize,
        id: &[u8; 32],
        n: u8,
        choice: u16,
        salt: &[u8; 32],
    ) -> Receipt {
        let nullifier = self.nullifier(id, &public(n));
        self.call(
            from,
            "revealVote",
            cat(&[id, &nullifier, &choice.to_le_bytes(), salt]),
        )
    }
}

fn salt(n: u8) -> [u8; 32] {
    [0xA0 + n; 32]
}

#[test]
fn s7_a_bill_passes_on_an_open_vote_and_a_motion_fails_on_a_secret_ballot() {
    let mut w = World::new();
    // The seats live in the permission engine: seven members, one clerk, nobody else.
    for k in 0..MEMBERS {
        assert!(w.seated(&member_role(), MEMBER + k));
    }
    assert!(w.seated(&clerk_role(), CLERK));
    assert!(!w.seated(&member_role(), OUTSIDER));
    assert!(!w.seated(&member_role(), CLERK));

    // The bill: only the clerk may table it.
    let bill = w.terms(OPEN, 20);
    let r = w.call(OUTSIDER, "createProposal", bill.encode());
    w.refused(&r, "RoleMissing");
    let bill_id = w.table(&bill);
    // The motion, on a secret ballot over the members' ballot keys.
    let tree = Tree::of_keys(&[1, 2, 3, 4, 5, 6, 7]);
    let mut motion = w.terms(SECRET, 40);
    motion.eligible = tree.root();
    let motion_id = w.table(&motion);

    w.wait_until(motion.opens);
    assert_eq!(w.status(&bill_id), VOTING);
    assert_eq!(w.status(&motion_id), VOTING);

    // Open ballot: five of seven vote.
    for (k, choice) in [YES, YES, YES, NO, ABSTAIN].into_iter().enumerate() {
        World::ok(&w.cast(MEMBER + k, &bill_id, choice));
    }
    // A non-member, and the clerk, cannot vote; a member votes once.
    let r = w.cast(OUTSIDER, &bill_id, YES);
    w.refused(&r, "NotAMember");
    let r = w.cast(CLERK, &bill_id, YES);
    w.refused(&r, "NotAMember");
    let r = w.cast(MEMBER + 3, &bill_id, YES);
    w.refused(&r, "AlreadyVoted");
    // The secret ballot takes no open votes.
    let r = w.cast(MEMBER, &motion_id, YES);
    w.refused(&r, "MethodMismatch");

    // Secret ballot: five keys commit, each submitted by its member's own account.
    let choices = [(1u8, NO), (2, NO), (3, NO), (4, YES), (5, ABSTAIN)];
    for (n, choice) in choices {
        let b = w.ballot(&motion_id, n, &tree, usize::from(n - 1), choice, &salt(n));
        World::ok(&w.commit(MEMBER + usize::from(n - 1), &motion_id, &b));
    }
    // The same key again, with another choice and salt, reuses its nullifier.
    let again = w.ballot(&motion_id, 1, &tree, 0, YES, &salt(9));
    let r = w.commit(MEMBER, &motion_id, &again);
    w.refused(&r, "AlreadyVoted");
    // A key outside the members' tree has no membership proof.
    let stranger = w.ballot(&motion_id, 30, &tree, 6, YES, &salt(30));
    let r = w.commit(OUTSIDER, &motion_id, &stranger);
    w.refused(&r, "MembershipProofInvalid");
    // Nothing is revealed while voting is open.
    let r = w.reveal(MEMBER, &motion_id, 1, NO, &salt(1));
    w.refused(&r, "VotingNotOpen");

    w.wait_until(motion.closes);
    assert_eq!(w.status(&bill_id), CLOSABLE);
    assert_eq!(w.status(&motion_id), REVEALING);
    // After close: no open votes, no new commits.
    let r = w.cast(MEMBER + 5, &bill_id, YES);
    w.refused(&r, "VotingNotOpen");
    let late = w.ballot(&motion_id, 6, &tree, 5, YES, &salt(6));
    let r = w.commit(MEMBER + 5, &motion_id, &late);
    w.refused(&r, "VotingNotOpen");

    // The bill: 5 of 7 meet the quorum, 3 yes against 1 no is a majority.
    World::ok(&w.close(&bill_id));
    assert_eq!(
        w.result(&bill_id),
        (
            PASSED,
            Tally {
                yes: 3,
                no: 1,
                abstain: 1,
                counted: 5,
                committed: 0,
                quorum_met: true,
                approved: true
            }
        )
    );
    let r = w.close(&bill_id);
    w.refused(&r, "InvalidState");

    // The motion: a reveal that does not open its seal is refused, by choice or by salt.
    let r = w.reveal(MEMBER, &motion_id, 1, YES, &salt(1));
    w.refused(&r, "RevealMismatch");
    let r = w.reveal(MEMBER, &motion_id, 1, NO, &salt(2));
    w.refused(&r, "RevealMismatch");
    for (n, choice) in choices {
        World::ok(&w.reveal(MEMBER + usize::from(n - 1), &motion_id, n, choice, &salt(n)));
    }
    let r = w.reveal(MEMBER, &motion_id, 1, NO, &salt(1));
    w.refused(&r, "AlreadyExists");
    let r = w.close(&motion_id);
    w.refused(&r, "InvalidState");
    w.wait_until(motion.reveal);
    World::ok(&w.close(&motion_id));
    assert_eq!(
        w.result(&motion_id),
        (
            REJECTED,
            Tally {
                yes: 1,
                no: 3,
                abstain: 1,
                counted: 5,
                committed: 5,
                quorum_met: true,
                approved: false
            }
        )
    );
}

#[test]
fn s7_a_seat_changed_in_the_permission_engine_changes_the_vote_at_once() {
    let mut w = World::new();
    let bill = w.terms(OPEN, 60);
    let id = w.table(&bill);
    w.wait_until(bill.opens);
    World::ok(&w.cast(MEMBER, &id, YES));
    World::ok(&w.cast(MEMBER + 1, &id, NO));

    // A member unseated mid-vote cannot vote; the vote already cast by another stands.
    World::ok(&w.revoke(&member_role(), MEMBER + 2));
    assert!(!w.seated(&member_role(), MEMBER + 2));
    let r = w.cast(MEMBER + 2, &id, YES);
    w.refused(&r, "NotAMember");

    // A member elected at a by-election votes as soon as the seat is granted.
    let r = w.cast(NEWCOMER, &id, YES);
    w.refused(&r, "NotAMember");
    World::ok(&w.grant(&member_role(), NEWCOMER));
    assert!(w.seated(&member_role(), NEWCOMER));
    World::ok(&w.cast(NEWCOMER, &id, YES));
    World::ok(&w.cast(MEMBER + 3, &id, YES));

    w.wait_until(bill.closes);
    World::ok(&w.close(&id));
    // 4 of the 7 seats declared at tabling vote: quorum met, 3 to 1.
    assert_eq!(
        w.result(&id),
        (
            PASSED,
            Tally {
                yes: 3,
                no: 1,
                abstain: 0,
                counted: 4,
                committed: 0,
                quorum_met: true,
                approved: true
            }
        )
    );
}
