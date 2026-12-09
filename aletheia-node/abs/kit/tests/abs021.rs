//! ABS-021 Dispute Resolution, end to end: `Abs021Disputes.arno` with its forums and roles in
//! an `Abs014InstitutionalRegistry.arno`, settling through an `Abs007Escrow.arno`, an
//! `Abs020Agreement.arno` and an `Abs011Refunds.arno` over `Abs006Payments.arno`, all compiled
//! by the real compiler and driven by signed transactions on a devnet running protocol version
//! 4. Forums, parties, claims and decisions are synthetic. Test names map to the conformance
//! requirements in docs/abs/standards/ABS-021.md.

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
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
/// Registrar of the court of first instance.
const REGISTRAR: usize = 4;
/// Registrar of the court of appeal.
const REGISTRAR_2: usize = 5;
/// The claimant: an escrow's buyer, a payer, an agreement's party.
const CLAIMANT: usize = 6;
/// The respondent: the seller, the payee, the other party.
const RESPONDENT: usize = 7;
const OUTSIDER: usize = 8;
const COLLECTOR: usize = 9;
/// Arbitrators of the court are accounts ARB .. ARB + 8.
const ARB: usize = 10;
/// Arbitrators of the court of appeal are accounts APPEAL_ARB .. APPEAL_ARB + 2.
const APPEAL_ARB: usize = 19;
/// Further respondents are accounts MORE .. MORE + 6.
const MORE: usize = 22;
const ACCOUNTS: usize = 29;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const APPEAL_WINDOW: u64 = 7 * DAY_MS;

const FILED: u16 = 0;
const ACCEPTED: u16 = 1;
const UNDER_REVIEW: u16 = 2;
const DECIDED: u16 = 3;
const APPEALED: u16 = 4;
const SETTLED: u16 = 5;
const CLOSED: u16 = 6;

const AGREEMENT: u16 = 0;
const ESCROW: u16 = 1;
const PAYMENT: u16 = 2;
const OTHER: u16 = 4;

const NO_INSTRUCTION: u16 = 0;
const ESCROW_DIVISION: u16 = 1;
const REFUND_APPROVAL: u16 = 2;
const AGREEMENT_TERMINATION: u16 = 3;

const DISPUTES_SOURCE: &str = "contracts/standards/abs-021-dispute-resolution/Abs021Disputes.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const ESCROW_SOURCE: &str = "contracts/standards/abs-007-universal-escrow/Abs007Escrow.arno";
const AGREEMENT_SOURCE: &str = "contracts/standards/abs-020-digital-agreement/Abs020Agreement.arno";
const PAYMENTS_SOURCE: &str = "contracts/standards/abs-006-universal-payment/Abs006Payments.arno";
const REFUNDS_SOURCE: &str = "contracts/standards/abs-011-refund/Abs011Refunds.arno";

fn arb(k: usize) -> usize {
    ARB + k
}

fn appeal_arb(k: usize) -> usize {
    APPEAL_ARB + k
}

fn role(name: &str) -> [u8; 32] {
    blake3_text(&format!("abs.role.dispute.{name}"))
}

fn addr(net: &Devnet, i: usize) -> [u8; 20] {
    net.address(i).to_bytes()
}

fn members(e: &mut Encoder, set: &[[u8; 20]]) {
    e.count(set.len());
    for m in set {
        e.address(m);
    }
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://courts.example/{n}"))
        .text("abs.source/v1");
}

fn reference_of(n: u8) -> Vec<u8> {
    let mut e = Encoder::new();
    cite(&mut e, n);
    e.finish()
}

// ---------------------------------------------------------------- encodings

#[derive(Clone, Debug)]
struct Terms {
    reference: [u8; 32],
    respondents: Vec<[u8; 20]>,
    kind: u16,
    subject_contract: [u8; 20],
    subject_id: [u8; 32],
    amount: u128,
    claim: [u8; 32],
    forum: [u8; 32],
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.reference);
        members(&mut e, &self.respondents);
        e.variant(self.kind)
            .address(&self.subject_contract)
            .hash(&self.subject_id)
            .u128(self.amount)
            .hash(&self.claim)
            .text("https://courts.example/claims/1")
            .text("abs.claim/v1")
            .hash(&self.forum);
        e.finish()
    }
}

#[derive(Clone, Debug)]
struct Decision {
    outcome: u16,
    document: u8,
    uri: &'static str,
    action: u16,
    to_beneficiary: u128,
    to_buyer: u128,
    refund_contract: [u8; 20],
    refund: [u8; 32],
}

impl Decision {
    fn plain(document: u8) -> Decision {
        Decision {
            outcome: 1,
            document,
            uri: "https://courts.example/decisions/1",
            action: NO_INSTRUCTION,
            to_beneficiary: 0,
            to_buyer: 0,
            refund_contract: [0; 20],
            refund: [0; 32],
        }
    }

    fn division(document: u8, to_beneficiary: u128, to_buyer: u128) -> Decision {
        Decision {
            action: ESCROW_DIVISION,
            to_beneficiary,
            to_buyer,
            ..Decision::plain(document)
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.u16(self.outcome)
            .hash(&[self.document; 32])
            .text(self.uri)
            .text("abs.decision/v1")
            .variant(self.action)
            .u128(self.to_beneficiary)
            .u128(self.to_buyer)
            .address(&self.refund_contract)
            .hash(&self.refund);
        e.finish()
    }

    fn key(&self) -> [u8; 32] {
        hash_of(&self.encode())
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
    fn text(&mut self) {
        let n = usize::try_from(self.u32()).unwrap();
        self.take(n);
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

#[derive(Debug, PartialEq)]
struct Stored {
    key: [u8; 32],
    outcome: u16,
    document: [u8; 32],
    action: u16,
    forum: [u8; 32],
    votes: u8,
    decided_at: u64,
}

#[derive(Debug)]
struct Dispute {
    claimant: [u8; 20],
    respondents: Vec<[u8; 20]>,
    kind: u16,
    amount: u128,
    forum: [u8; 32],
    arbitrators: Vec<[u8; 20]>,
    quorum: u8,
    round: u32,
    evidence: u8,
    evidence_closes: Option<u64>,
    appeals: u8,
    decision: Option<Stored>,
    appealed: Option<[u8; 32]>,
    appeal_closes: Option<u64>,
    reason: Option<[u8; 32]>,
    status: u16,
}

fn dispute(b: &[u8]) -> Dispute {
    let mut r = Reader { b, at: 0 };
    let claimant = r.address();
    let n = r.u32();
    let respondents = (0..n).map(|_| r.address()).collect();
    let kind = r.u16();
    r.address();
    r.hash();
    let amount = r.u128();
    r.hash();
    let forum = r.hash();
    let n = r.u32();
    let arbitrators = (0..n).map(|_| r.address()).collect();
    let quorum = r.u8();
    let round = r.u32();
    let evidence = r.u8();
    let evidence_closes = r.optional_u64();
    let appeals = r.u8();
    let decision = if r.present() {
        let key = r.hash();
        let outcome = r.u16();
        let document = r.hash();
        r.text();
        r.text();
        let action = r.u16();
        r.u128();
        r.u128();
        r.address();
        r.hash();
        let forum = r.hash();
        let votes = r.u8();
        let decided_at = r.u64();
        Some(Stored {
            key,
            outcome,
            document,
            action,
            forum,
            votes,
            decided_at,
        })
    } else {
        None
    };
    let appealed = r.optional_hash();
    let appeal_closes = r.optional_u64();
    let reason = r.optional_hash();
    r.u64();
    let status = r.u16();
    r.done();
    Dispute {
        claimant,
        respondents,
        kind,
        amount,
        forum,
        arbitrators,
        quorum,
        round,
        evidence,
        evidence_closes,
        appeals,
        decision,
        appealed,
        appeal_closes,
        reason,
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

fn last_u16(b: &[u8]) -> u16 {
    u16::from_le_bytes(b[b.len() - 2..].try_into().unwrap())
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    disputes: Address,
    package: Package,
    registry: Address,
    escrow: Address,
    escrow_package: Package,
    agreements: Address,
    payments: Address,
    refunds: Address,
    /// The court of first instance; its appeals go to `appeal`.
    court: [u8; 32],
    appeal: [u8; 32],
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
    let (disputes, package) = support::deploy(
        &mut net,
        &support::source(DISPUTES_SOURCE),
        disputes_args(&governors, 2, WINDOW, &registry.to_bytes()),
    )
    .unwrap();
    let (escrow, escrow_package) =
        support::deploy(&mut net, &support::source(ESCROW_SOURCE), Vec::new()).unwrap();
    let (agreements, _) =
        support::deploy(&mut net, &support::source(AGREEMENT_SOURCE), Vec::new()).unwrap();
    let mut settings = Encoder::new();
    settings
        .text("Aletheia Pay")
        .u16(50)
        .address(&addr(&net, COLLECTOR));
    let (payments, _) = support::deploy(
        &mut net,
        &support::source(PAYMENTS_SOURCE),
        settings.finish(),
    )
    .unwrap();
    let mut refund_settings = Encoder::new();
    refund_settings.text("Aletheia Refunds");
    members(&mut refund_settings, &[payments.to_bytes()]);
    members(&mut refund_settings, &[disputes.to_bytes()]);
    let (refunds, _) = support::deploy(
        &mut net,
        &support::source(REFUNDS_SOURCE),
        refund_settings.finish(),
    )
    .unwrap();
    let mut w = World {
        net,
        disputes,
        package,
        registry,
        escrow,
        escrow_package,
        agreements,
        payments,
        refunds,
        court: [0; 32],
        appeal: [0; 32],
        reference: 0,
    };
    let mut reps = vec![(REGISTRAR, role("registrar"))];
    for k in 0..9 {
        reps.push((arb(k), role("arbitrator")));
    }
    w.court = w.institution("CFI", &[[41; 32]], &reps);
    let mut reps = vec![(REGISTRAR_2, role("registrar"))];
    for k in 0..3 {
        reps.push((appeal_arb(k), role("arbitrator")));
    }
    w.appeal = w.institution("CAP", &[[42; 32]], &reps);
    let appeal = w.appeal;
    let court = w.court;
    World::ok(&w.configure(&appeal, None, 0, true));
    World::ok(&w.configure(&court, Some(appeal), APPEAL_WINDOW, true));
    w
}

fn disputes_args(
    governors: &[[u8; 20]],
    threshold: u8,
    window: u64,
    registry: &[u8; 20],
) -> Vec<u8> {
    let mut e = Encoder::new();
    members(&mut e, governors);
    e.u8(threshold).u64(window).address(registry);
    e.finish()
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.disputes;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.disputes, routine, args)
    }

    fn view_error(&self, routine: &str, args: Vec<u8>) -> String {
        let r = support::simulate(&self.net, self.disputes, routine, args);
        support::error_name(&self.package, Some(&self.disputes), &r)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.disputes), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    /// A refusal by a contract this one called, surfacing as the call's failure (ADR-081).
    fn refused_by(r: &Receipt, at: Address, package: &Package, error: &str) {
        assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
        let refusal = Refusal::decode(&r.return_data).unwrap();
        assert_eq!(refusal.contract, at.to_bytes());
        assert_eq!(refusal.error(package).unwrap().name, error);
        assert!(r.events.is_empty());
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x3C; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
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

    fn forum_config(
        forum: &[u8; 32],
        higher: Option<[u8; 32]>,
        window: u64,
        active: bool,
    ) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(forum);
        match higher {
            Some(h) => e.some().hash(&h),
            None => e.nothing(),
        };
        e.u64(window).boolean(active);
        cite(&mut e, 90);
        e.finish()
    }

    fn configure(
        &mut self,
        forum: &[u8; 32],
        higher: Option<[u8; 32]>,
        window: u64,
        active: bool,
    ) -> Receipt {
        let params = World::forum_config(forum, higher, window, active);
        let at = self.disputes;
        self.governed_at(at, "abs021.configureForum", "configureForum", &params)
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
        e.text(&format!("Court {short}"))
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

    /// Removes an arbitrator from the court in ABS-014.
    fn dismiss(&mut self, who: usize) {
        let mut e = Encoder::new();
        e.hash(&self.court)
            .address(&self.addr(who))
            .hash(&role("arbitrator"));
        cite(&mut e, 83);
        self.registrars(
            "abs014.removeRepresentative",
            "removeRepresentative",
            &e.finish(),
        );
    }

    fn terms(
        &mut self,
        kind: u16,
        subject_contract: [u8; 20],
        subject_id: [u8; 32],
        amount: u128,
    ) -> Terms {
        Terms {
            reference: self.next_reference(),
            respondents: vec![self.addr(RESPONDENT)],
            kind,
            subject_contract,
            subject_id,
            amount,
            claim: [60; 32],
            forum: self.court,
        }
    }

    /// A claim about another matter, before the court.
    fn other_terms(&mut self) -> Terms {
        self.terms(OTHER, [0; 20], [61; 32], 0)
    }

    fn id_of(&self, claimant: usize, reference: &[u8; 32]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs021.dispute")
            .u32(CHAIN_ID)
            .address(&self.disputes.to_bytes())
            .address(&self.addr(claimant))
            .hash(reference);
        hash_of(&e.finish())
    }

    fn file(&mut self, from: usize, t: &Terms) -> Receipt {
        self.call(from, "file", t.encode())
    }

    fn filed(&mut self, t: &Terms) -> [u8; 32] {
        World::ok(&self.file(CLAIMANT, t));
        self.id_of(CLAIMANT, &t.reference)
    }

    fn accept(&mut self, from: usize, id: &[u8; 32], closes: u64) -> Receipt {
        self.call(from, "acceptCase", cat(&[id, &closes.to_le_bytes()]))
    }

    fn assign(&mut self, from: usize, id: &[u8; 32], who: &[usize], quorum: u8) -> Receipt {
        let list: Vec<[u8; 20]> = who.iter().map(|i| self.addr(*i)).collect();
        self.assign_addresses(from, id, &list, quorum)
    }

    fn assign_addresses(
        &mut self,
        from: usize,
        id: &[u8; 32],
        list: &[[u8; 20]],
        quorum: u8,
    ) -> Receipt {
        let mut e = Encoder::new();
        e.hash(id);
        members(&mut e, list);
        e.u8(quorum);
        self.call(from, "assignArbitrators", e.finish())
    }

    fn vote(&mut self, from: usize, id: &[u8; 32], d: &Decision) -> Receipt {
        self.call(from, "submitDecision", cat(&[id, &d.encode()]))
    }

    fn evidence(&mut self, from: usize, id: &[u8; 32], n: u8) -> Receipt {
        self.call(from, "submitEvidence", cat(&[id, &reference_of(n)]))
    }

    fn dispute(&self, id: &[u8; 32]) -> Dispute {
        dispute(&self.view("disputeOf", id.to_vec()))
    }

    fn status(&self, id: &[u8; 32]) -> u16 {
        self.dispute(id).status
    }

    /// Files `t`, the court accepts it with a 30-day evidence window and assigns `who`.
    fn under_review(&mut self, t: &Terms, who: &[usize], quorum: u8) -> [u8; 32] {
        let id = self.filed(t);
        let closes = next_block_ms(&self.net) + 30 * DAY_MS;
        World::ok(&self.accept(REGISTRAR, &id, closes));
        World::ok(&self.assign(REGISTRAR, &id, who, quorum));
        id
    }

    /// Two of three court arbitrators decide `d`.
    fn decided(&mut self, t: &Terms, d: &Decision) -> [u8; 32] {
        let id = self.under_review(t, &[arb(0), arb(1), arb(2)], 2);
        World::ok(&self.vote(arb(0), &id, d));
        World::ok(&self.vote(arb(1), &id, d));
        assert_eq!(self.status(&id), DECIDED);
        id
    }

    fn after_appeal_window(&mut self, id: &[u8; 32]) {
        let closes = self.dispute(id).appeal_closes.unwrap();
        self.wait_until(closes);
    }

    fn execute(&mut self, from: usize, id: &[u8; 32]) -> Receipt {
        self.call(from, "executeSettlement", id.to_vec())
    }

    fn close(&mut self, from: usize, id: &[u8; 32], n: u8) -> Receipt {
        self.call(from, "close", cat(&[id, &reference_of(n)]))
    }

    fn native(
        &mut self,
        from: usize,
        at: Address,
        routine: &str,
        args: Vec<u8>,
        amount: u128,
    ) -> Receipt {
        support::submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: at,
                routine: routine.to_owned(),
                args,
                attach: Some(Attachment {
                    asset: AssetId::AEY,
                    amount,
                }),
            })),
        )
    }

    /// A funded ABS-007 escrow of `amount` AEY units from the claimant to the respondent,
    /// arbitrated by `arbiter`, which the claimant has disputed.
    fn disputed_escrow(&mut self, amount: u128, arbiter: [u8; 20]) -> [u8; 32] {
        let now = next_block_ms(&self.net);
        let mut e = Encoder::new();
        e.address(&self.addr(CLAIMANT))
            .address(&self.addr(RESPONDENT));
        e.nothing().nothing().some().address(&arbiter);
        e.variant(0).address(&[0; 20]);
        e.count(1).u128(amount).nothing().nothing();
        e.u64(now + 30 * DAY_MS)
            .u64(now + 365 * DAY_MS)
            .boolean(false)
            .boolean(false)
            .variant(0)
            .nothing();
        let at = self.escrow;
        World::ok(&support::call(
            &mut self.net,
            CLAIMANT,
            at,
            "createEscrow",
            e.finish(),
        ));
        let who = self.addr(CLAIMANT);
        let count = support::view(&self.net, at, "escrowCountOf", who.to_vec());
        let id: [u8; 32] = support::view(&self.net, at, "escrowIdOf", cat(&[&who, &count]))
            .try_into()
            .unwrap();
        World::ok(&self.native(CLAIMANT, at, "fundAey", id.to_vec(), amount));
        World::ok(&support::call(
            &mut self.net,
            CLAIMANT,
            at,
            "openDispute",
            cat(&[&id, &reference_of(30)]),
        ));
        id
    }

    fn owed(&self, who: usize) -> u128 {
        let mut asset = vec![0, 0];
        asset.extend_from_slice(&[0; 20]);
        u128::from_le_bytes(
            support::view(
                &self.net,
                self.escrow,
                "owedOf",
                cat(&[&self.addr(who), &asset]),
            )
            .try_into()
            .unwrap(),
        )
    }

    /// An ABS-020 agreement between claimant and respondent, executed, that this contract
    /// may terminate by resolution.
    fn executed_agreement(&mut self) -> [u8; 32] {
        let now = next_block_ms(&self.net);
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.hash(&reference)
            .hash(&[70; 32])
            .text("https://agreements.example/sale")
            .text("abs.agreement/v1");
        e.count(2);
        for (who, name) in [(CLAIMANT, "buyer"), (RESPONDENT, "seller")] {
            e.address(&self.addr(who))
                .hash(&blake3_text(&format!("abs.agreement.role.{name}")))
                .boolean(true);
        }
        e.u64(now + 7 * DAY_MS)
            .u64(now)
            .nothing()
            .variant(1)
            .some()
            .address(&self.disputes.to_bytes());
        let at = self.agreements;
        World::ok(&support::call(
            &mut self.net,
            CLAIMANT,
            at,
            "propose",
            e.finish(),
        ));
        let mut k = Encoder::new();
        k.text("abs020.agreement")
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .address(&self.addr(CLAIMANT))
            .hash(&reference);
        let id = hash_of(&k.finish());
        for who in [CLAIMANT, RESPONDENT] {
            World::ok(&support::call(&mut self.net, who, at, "sign", id.to_vec()));
        }
        id
    }

    fn agreement_status(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(
            support::view(&self.net, self.agreements, "statusOf", id.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    /// The claimant pays the respondent `amount` AEY units through ABS-006; returns the id.
    fn paid(&mut self, amount: u128) -> [u8; 32] {
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.address(&self.addr(RESPONDENT))
            .variant(0)
            .address(&[0; 20])
            .hash(&[0; 32])
            .u128(amount)
            .hash(&reference)
            .nothing()
            .boolean(false);
        let at = self.payments;
        World::ok(&self.native(CLAIMANT, at, "payAey", e.finish(), amount));
        let mut k = Encoder::new();
        k.text("abs006.payment")
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .address(&self.addr(CLAIMANT))
            .hash(&reference);
        hash_of(&k.finish())
    }

    /// The claimant asks ABS-011 to refund `amount` of `payment`; returns the refund id.
    fn requested(&mut self, payment: &[u8; 32], amount: u128) -> [u8; 32] {
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.address(&self.payments.to_bytes())
            .hash(payment)
            .u128(amount)
            .u16(1)
            .hash(&reference)
            .nothing()
            .hash(&[0; 32]);
        let at = self.refunds;
        World::ok(&support::call(
            &mut self.net,
            CLAIMANT,
            at,
            "requestRefund",
            e.finish(),
        ));
        let mut k = Encoder::new();
        k.text("abs011.refund")
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .address(&self.addr(CLAIMANT))
            .hash(&reference);
        hash_of(&k.finish())
    }

    fn refund_view(&self, id: &[u8; 32]) -> Vec<u8> {
        support::view(&self.net, self.refunds, "refundOf", id.to_vec())
    }
}

type TermsEdit = Box<dyn Fn(&mut Terms)>;

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let mut w = world();
    assert!(conventions::check(&w.package, 21, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(21)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 21, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(w.view("registrarRole", Vec::new()), role("registrar"));
    assert_eq!(w.view("arbitratorRole", Vec::new()), role("arbitrator"));
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes()
    );
    assert_eq!(w.view("governorThreshold", Vec::new()), vec![2]);
    assert_eq!(w.view("isGovernor", w.addr(G1).to_vec()), vec![1]);
    assert_eq!(w.view("isGovernor", w.addr(OUTSIDER).to_vec()), vec![0]);
    let reference = [9; 32];
    assert_eq!(
        w.view("disputeIdOf", cat(&[&w.addr(CLAIMANT), &reference])),
        w.id_of(CLAIMANT, &reference).to_vec()
    );
    for routine in ["disputeOf", "forumOf", "proposalOf"] {
        assert_eq!(w.view_error(routine, vec![1; 32]), "NotFound");
    }
    assert_eq!(
        w.view_error("evidenceOf", cat(&[&[1; 32], &[1]])),
        "NotFound"
    );
    let governors: Vec<[u8; 20]> = [G1, G2, G3].iter().map(|i| w.addr(*i)).collect();
    let registry = w.registry.to_bytes();
    for (args, wanted) in [
        (
            disputes_args(&governors, 2, WINDOW, &[0; 20]),
            "ZeroAddress",
        ),
        (disputes_args(&governors, 2, 5, &registry), "InvalidInput"),
        (
            disputes_args(&governors, 4, WINDOW, &registry),
            "InvalidInput",
        ),
        (disputes_args(&[], 1, WINDOW, &registry), "InvalidInput"),
    ] {
        let r = support::deploy(&mut w.net, &support::source(DISPUTES_SOURCE), args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

#[test]
fn c02_the_governors_configure_forums_and_their_appeals() {
    let mut w = world();
    let court = w.court;
    let appeal = w.appeal;
    let forum = w.view("forumOf", court.to_vec());
    let mut r = Reader { b: &forum, at: 0 };
    assert_eq!(r.optional_hash(), Some(appeal));
    assert_eq!(r.u64(), APPEAL_WINDOW);
    assert_eq!(r.u8(), 1);
    assert_eq!(r.hash(), [90; 32]);
    r.done();
    let new_forum = [77; 32];
    for (higher, window, wanted) in [
        (Some([78; 32]), APPEAL_WINDOW, "ForumNotActive"),
        (Some(new_forum), APPEAL_WINDOW, "InvalidInput"),
        (Some(appeal), 0, "InvalidInput"),
        (Some(appeal), 91 * DAY_MS, "InvalidInput"),
        (None, DAY_MS, "InvalidInput"),
    ] {
        let r = w.configure(&new_forum, higher, window, true);
        w.refused(&r, wanted);
    }
    let r = w.configure(&[0; 32], None, 0, true);
    w.refused(&r, "InvalidInput");
    // One governor's approval is not enough; a non-governor cannot carry out.
    let params = World::forum_config(&new_forum, None, 0, true);
    let reference = w.next_reference();
    let action = w.action_at(w.disputes, "abs021.configureForum", &params, &reference);
    World::ok(&w.call(G1, "approve", action.to_vec()));
    let r = w.call(G3, "configureForum", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(OUTSIDER, "approve", action.to_vec());
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(G2, "approve", action.to_vec()));
    let r = w.call(OUTSIDER, "configureForum", cat(&[&params, &reference]));
    w.refused(&r, "Unauthorized");
    let r = w.call(G3, "configureForum", cat(&[&params, &reference]));
    World::ok(&r);
    let configured = event_named(&r, "ForumConfigured");
    assert_eq!(&configured[0][10..42], &new_forum);
    assert_eq!(&configured[0][70..102], &[0; 32]);
    let r = w.call(G3, "configureForum", cat(&[&params, &reference]));
    w.refused(&r, "Replay");
    let r = w.call(G1, "approve", action.to_vec());
    w.refused(&r, "Replay");
    // A deactivated forum takes no new disputes but finishes those it holds.
    let t = w.other_terms();
    let held = w.filed(&t);
    World::ok(&w.configure(&court, Some(appeal), APPEAL_WINDOW, false));
    let t = w.other_terms();
    let r = w.file(CLAIMANT, &t);
    w.refused(&r, "ForumNotActive");
    let closes = next_block_ms(&w.net) + DAY_MS;
    World::ok(&w.accept(REGISTRAR, &held, closes));
}

#[test]
fn c03_parties_file_disputes_and_submit_evidence_before_the_deadline() {
    let mut w = world();
    let good = w.terms(ESCROW, [5; 20], [62; 32], 1_000);
    let here = w.disputes.to_bytes();
    let claimant = w.addr(CLAIMANT);
    let respondent = w.addr(RESPONDENT);
    let cases: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t| t.reference = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.claim = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.forum = [99; 32]), "ForumNotActive"),
        (Box::new(|t| t.respondents.clear()), "InvalidInput"),
        (Box::new(|t| t.respondents.push([0; 20])), "ZeroAddress"),
        (
            Box::new(move |t| t.respondents.push(claimant)),
            "InvalidInput",
        ),
        (
            Box::new(move |t| t.respondents.push(respondent)),
            "AlreadyExists",
        ),
        (Box::new(|t| t.subject_id = [0; 32]), "InvalidInput"),
        (Box::new(|t| t.subject_contract = [0; 20]), "ZeroAddress"),
        (Box::new(move |t| t.subject_contract = here), "InvalidInput"),
        (Box::new(|t| t.amount = 0), "ZeroAmount"),
        (
            Box::new(|t| {
                t.kind = PAYMENT;
                t.amount = 0;
            }),
            "ZeroAmount",
        ),
    ];
    for (edit, wanted) in cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.file(CLAIMANT, &t);
        w.refused(&r, wanted);
    }
    let r = w.file(CLAIMANT, &good);
    World::ok(&r);
    let id = w.id_of(CLAIMANT, &good.reference);
    let filed = event_named(&r, "DisputeFiled");
    assert_eq!(&filed[0][10..42], &id);
    assert_eq!(&filed[0][70..102], &w.court);
    assert_eq!(&filed[0][102..104], &ESCROW.to_le_bytes());
    let d = w.dispute(&id);
    assert_eq!(
        (d.claimant, d.respondents.clone()),
        (claimant, vec![respondent])
    );
    assert_eq!((d.kind, d.amount, d.forum), (ESCROW, 1_000, w.court));
    assert_eq!((d.round, d.quorum, d.evidence, d.status), (0, 0, 0, FILED));
    let r = w.file(CLAIMANT, &good);
    w.refused(&r, "AlreadyExists");
    // Another matter needs no contract.
    let other = w.other_terms();
    World::ok(&w.file(CLAIMANT, &other));

    // Evidence from the parties only, until the forum's deadline.
    let r = w.evidence(OUTSIDER, &id, 1);
    w.refused(&r, "NotDisputant");
    let r = w.call(
        CLAIMANT,
        "submitEvidence",
        cat(&[&id, &[0; 32], &reference_of(1)[32..]]),
    );
    w.refused(&r, "InvalidInput");
    World::ok(&w.evidence(CLAIMANT, &id, 1));
    let r = w.evidence(RESPONDENT, &id, 2);
    World::ok(&r);
    let submitted = event_named(&r, "EvidenceSubmitted");
    assert_eq!(submitted[0][70], 2);
    assert_eq!(&submitted[0][71..103], &[2; 32]);
    let item = w.view("evidenceOf", cat(&[&id, &[2]]));
    assert_eq!(&item[..20], &respondent);
    assert_eq!(&item[20..52], &[2; 32]);
    let closes = next_block_ms(&w.net) + DAY_MS;
    World::ok(&w.accept(REGISTRAR, &id, closes));
    World::ok(&w.evidence(CLAIMANT, &id, 3));
    w.wait_until(closes);
    let r = w.evidence(CLAIMANT, &id, 4);
    w.refused(&r, "Expired");
    assert_eq!(w.dispute(&id).evidence, 3);

    // At most 32 items.
    let t = w.other_terms();
    let full = w.filed(&t);
    for n in 1..=32 {
        World::ok(&w.evidence(CLAIMANT, &full, n));
    }
    let r = w.evidence(RESPONDENT, &full, 40);
    w.refused(&r, "LimitExceeded");

    // The claimant withdraws; a respondent cannot close the case.
    let r = w.close(RESPONDENT, &full, 50);
    w.refused(&r, "RoleMissing");
    let r = w.close(CLAIMANT, &full, 50);
    World::ok(&r);
    let closed = event_named(&r, "DisputeClosed");
    assert_eq!(&closed[0][70..72], &FILED.to_le_bytes());
    let d = w.dispute(&full);
    assert_eq!((d.status, d.reason), (CLOSED, Some([50; 32])));
    let r = w.evidence(CLAIMANT, &full, 1);
    w.refused(&r, "InvalidState");
    let r = w.close(CLAIMANT, &full, 50);
    w.refused(&r, "InvalidState");
}

#[test]
fn c04_the_forums_registrars_accept_cases_and_assign_qualified_arbitrators() {
    let mut w = world();
    let t = w.other_terms();
    let id = w.filed(&t);
    let now = next_block_ms(&w.net);
    let r = w.assign(REGISTRAR, &id, &[arb(0)], 1);
    w.refused(&r, "InvalidState");
    for who in [REGISTRAR_2, OUTSIDER, arb(0)] {
        let r = w.accept(who, &id, now + DAY_MS);
        w.refused(&r, "RoleMissing");
    }
    let r = w.accept(REGISTRAR, &id, 1);
    w.refused(&r, "InvalidInput");
    let r = w.accept(REGISTRAR, &id, now + 181 * DAY_MS);
    w.refused(&r, "InvalidInput");
    let r = w.accept(REGISTRAR, &id, now + DAY_MS);
    World::ok(&r);
    let accepted = event_named(&r, "CaseAccepted");
    assert_eq!(&accepted[0][70..102], &w.court);
    let d = w.dispute(&id);
    assert_eq!(
        (d.status, d.evidence_closes),
        (ACCEPTED, Some(now + DAY_MS))
    );
    let r = w.accept(REGISTRAR, &id, now + DAY_MS);
    w.refused(&r, "InvalidState");

    let three = [arb(0), arb(1), arb(2)];
    let respondent = w.addr(RESPONDENT);
    let first = w.addr(arb(0));
    for (list, quorum, wanted) in [
        (Vec::new(), 1, "InvalidInput"),
        (vec![w.addr(arb(0))], 0, "InvalidInput"),
        (vec![w.addr(arb(0))], 2, "InvalidInput"),
        (vec![w.addr(arb(0)), w.addr(arb(1))], 1, "InvalidInput"),
        (vec![w.addr(arb(0)), [0; 20]], 2, "ZeroAddress"),
        (vec![w.addr(arb(0)), respondent], 2, "ArbitratorConflicted"),
        (vec![first, first], 2, "AlreadyExists"),
        (
            vec![w.addr(arb(0)), w.addr(appeal_arb(0))],
            2,
            "RoleMissing",
        ),
        (vec![w.addr(arb(0)), w.addr(OUTSIDER)], 2, "RoleMissing"),
    ] {
        let r = w.assign_addresses(REGISTRAR, &id, &list, quorum);
        w.refused(&r, wanted);
    }
    let r = w.assign(OUTSIDER, &id, &three, 2);
    w.refused(&r, "RoleMissing");
    let r = w.assign(REGISTRAR, &id, &three, 2);
    World::ok(&r);
    let assigned = event_named(&r, "ArbitratorsAssigned");
    assert_eq!(&assigned[0][70..74], &1u32.to_le_bytes());
    assert_eq!(&assigned[0][74..76], &[3, 2]);
    let d = w.dispute(&id);
    assert_eq!((d.status, d.round, d.quorum), (UNDER_REVIEW, 1, 2));
    assert_eq!(d.arbitrators.len(), 3);
    // Reassigning starts a new round: earlier votes lapse.
    let plain = Decision::plain(1);
    World::ok(&w.vote(arb(0), &id, &plain));
    assert_eq!(
        w.view("voteOf", cat(&[&id, &w.addr(arb(0))])),
        plain.key().to_vec()
    );
    World::ok(&w.assign(REGISTRAR, &id, &[arb(0), arb(3), arb(4)], 2));
    assert_eq!(w.dispute(&id).round, 2);
    assert_eq!(
        w.view_error("voteOf", cat(&[&id, &w.addr(arb(0))])),
        "NotFound"
    );
    World::ok(&w.vote(arb(0), &id, &plain));
    assert_eq!(w.status(&id), UNDER_REVIEW);
    let r = w.vote(arb(1), &id, &plain);
    w.refused(&r, "NotAssignedArbitrator");
}

#[test]
fn c05_a_decision_stands_on_a_quorum_of_arbitrators_holding_the_role_at_decision() {
    let mut w = world();
    let t = w.terms(ESCROW, [5; 20], [62; 32], 1_000);
    let id = w.under_review(&t, &[arb(0), arb(1), arb(2)], 2);
    let a = Decision::division(1, 600, 400);
    let b = Decision::division(2, 500, 500);
    for who in [OUTSIDER, arb(3), REGISTRAR] {
        let r = w.vote(who, &id, &a);
        w.refused(&r, "NotAssignedArbitrator");
    }
    let mut blank = a.clone();
    blank.document = 0;
    let mut nowhere = a.clone();
    nowhere.uri = "";
    let mut too_much = a.clone();
    too_much.to_beneficiary = 601;
    let mut terminate = Decision::plain(3);
    terminate.action = AGREEMENT_TERMINATION;
    let mut refund = Decision::plain(3);
    refund.action = REFUND_APPROVAL;
    refund.refund_contract = w.refunds.to_bytes();
    refund.refund = [1; 32];
    let mut paid_plain = Decision::plain(3);
    paid_plain.to_buyer = 1;
    let mut stray = a.clone();
    stray.refund = [1; 32];
    for (d, wanted) in [
        (blank, "InvalidInput"),
        (nowhere, "InvalidInput"),
        (too_much, "SettlementExceedsDispute"),
        (terminate, "InstructionMismatch"),
        (refund, "InstructionMismatch"),
        (paid_plain, "InstructionMismatch"),
        (stray, "InstructionMismatch"),
    ] {
        let r = w.vote(arb(0), &id, &d);
        w.refused(&r, wanted);
    }
    // Different decisions do not add up.
    let r = w.vote(arb(0), &id, &a);
    World::ok(&r);
    let voted = event_named(&r, "DecisionVoted");
    assert_eq!(&voted[0][74..106], &a.key());
    assert!(event_named(&r, "DecisionReached").is_empty());
    World::ok(&w.vote(arb(1), &id, &b));
    assert_eq!(w.status(&id), UNDER_REVIEW);
    assert_eq!(w.view("proposalOf", b.key().to_vec()), b.encode());
    // A dismissed arbitrator can no longer vote, and its earlier vote no longer counts.
    w.dismiss(arb(1));
    let r = w.vote(arb(1), &id, &a);
    w.refused(&r, "RoleMissing");
    let r = w.vote(arb(2), &id, &b);
    World::ok(&r);
    assert!(event_named(&r, "DecisionReached").is_empty());
    assert_eq!(w.status(&id), UNDER_REVIEW);
    // An arbitrator may change its vote within the round.
    let r = w.vote(arb(2), &id, &a);
    World::ok(&r);
    let reached = event_named(&r, "DecisionReached");
    assert_eq!(&reached[0][70..102], &a.key());
    assert_eq!(&reached[0][102..104], &1u16.to_le_bytes());
    assert_eq!(&reached[0][104..136], &[1; 32]);
    assert_eq!(reached[0][136], 2);
    let d = w.dispute(&id);
    let s = d.decision.unwrap();
    assert_eq!(
        (s.key, s.outcome, s.document, s.action, s.forum, s.votes),
        (a.key(), 1, [1; 32], ESCROW_DIVISION, w.court, 2)
    );
    assert_eq!(d.appeal_closes, Some(s.decided_at + APPEAL_WINDOW));
    assert_eq!(d.status, DECIDED);
    let r = w.vote(arb(0), &id, &b);
    w.refused(&r, "InvalidState");
    let r = w.execute(OUTSIDER, &id);
    w.refused(&r, "TimelockActive");
    let r = w.close(REGISTRAR, &id, 51);
    w.refused(&r, "InvalidState");
    let r = w.close(CLAIMANT, &id, 51);
    w.refused(&r, "InvalidState");
}

#[test]
fn c06_a_party_appeals_within_the_window_to_the_higher_forum() {
    let mut w = world();
    let t = w.other_terms();
    let first = Decision::plain(1);
    let id = w.decided(&t, &first);
    for (who, wanted) in [(OUTSIDER, "NotDisputant"), (arb(0), "NotDisputant")] {
        let r = w.call(who, "appeal", cat(&[&id, &reference_of(5)]));
        w.refused(&r, wanted);
    }
    let r = w.call(
        RESPONDENT,
        "appeal",
        cat(&[&id, &[0; 32], &reference_of(5)[32..]]),
    );
    w.refused(&r, "InvalidInput");
    let r = w.call(RESPONDENT, "appeal", cat(&[&id, &reference_of(5)]));
    World::ok(&r);
    let appealed = event_named(&r, "DecisionAppealed");
    assert_eq!(&appealed[0][70..102], &first.key());
    assert_eq!(&appealed[0][102..134], &w.appeal);
    let d = w.dispute(&id);
    assert_eq!((d.status, d.forum, d.appeals), (APPEALED, w.appeal, 1));
    assert_eq!(
        (d.appealed, d.decision, d.appeal_closes),
        (Some(first.key()), None, None)
    );
    assert!(d.arbitrators.is_empty());
    assert_eq!(d.evidence_closes, None);
    World::ok(&w.evidence(RESPONDENT, &id, 6));
    let r = w.execute(OUTSIDER, &id);
    w.refused(&r, "InvalidState");
    // The higher forum hears it afresh, with its own registrar and arbitrators.
    let closes = next_block_ms(&w.net) + DAY_MS;
    let r = w.accept(REGISTRAR, &id, closes);
    w.refused(&r, "RoleMissing");
    World::ok(&w.accept(REGISTRAR_2, &id, closes));
    let r = w.assign(REGISTRAR_2, &id, &[arb(0)], 1);
    w.refused(&r, "RoleMissing");
    World::ok(&w.assign(
        REGISTRAR_2,
        &id,
        &[appeal_arb(0), appeal_arb(1), appeal_arb(2)],
        2,
    ));
    let second = Decision::plain(2);
    World::ok(&w.vote(appeal_arb(0), &id, &second));
    World::ok(&w.vote(appeal_arb(2), &id, &second));
    let d = w.dispute(&id);
    let s = d.decision.unwrap();
    assert_eq!((s.key, s.forum), (second.key(), w.appeal));
    // The court of appeal has no higher forum: its decision is final at once.
    assert_eq!(d.appeal_closes, Some(s.decided_at));
    let r = w.call(CLAIMANT, "appeal", cat(&[&id, &reference_of(7)]));
    w.refused(&r, "AppealUnavailable");
    let r = w.execute(OUTSIDER, &id);
    World::ok(&r);
    let executed = event_named(&r, "SettlementExecuted");
    assert_eq!(&executed[0][70..102], &second.key());
    assert_eq!(&executed[0][102..104], &NO_INSTRUCTION.to_le_bytes());
    assert_eq!(w.status(&id), SETTLED);
    let r = w.execute(OUTSIDER, &id);
    w.refused(&r, "InvalidState");
    let r = w.close(REGISTRAR, &id, 52);
    w.refused(&r, "RoleMissing");
    let r = w.close(CLAIMANT, &id, 52);
    w.refused(&r, "RoleMissing");
    World::ok(&w.close(REGISTRAR_2, &id, 52));
    assert_eq!(w.status(&id), CLOSED);

    // No appeal once the window has closed.
    let t = w.other_terms();
    let late = w.decided(&t, &first);
    w.after_appeal_window(&late);
    let r = w.call(CLAIMANT, "appeal", cat(&[&late, &reference_of(5)]));
    w.refused(&r, "Expired");
    World::ok(&w.execute(OUTSIDER, &late));
    // Nor to a higher forum no longer active.
    let t = w.other_terms();
    let barred = w.decided(&t, &first);
    let appeal = w.appeal;
    World::ok(&w.configure(&appeal, None, 0, false));
    let r = w.call(CLAIMANT, "appeal", cat(&[&barred, &reference_of(5)]));
    w.refused(&r, "ForumNotActive");
}

#[test]
fn c07_settlements_divide_escrows_approve_refunds_and_terminate_agreements_once() {
    let mut w = world();
    let me = w.disputes.to_bytes();
    let escrow = w.escrow.to_bytes();

    // An escrow this contract arbitrates: 600 to the seller, 400 back to the buyer.
    let held = w.disputed_escrow(1_000, me);
    let t = w.terms(ESCROW, escrow, held, 1_000);
    let division = Decision::division(1, 600, 400);
    let id = w.decided(&t, &division);
    w.after_appeal_window(&id);
    let r = w.execute(OUTSIDER, &id);
    World::ok(&r);
    assert_eq!(event_named(&r, "SettlementExecuted").len(), 1);
    assert_eq!(w.status(&id), SETTLED);
    let state = support::view(&w.net, w.escrow, "escrowOf", held.to_vec());
    assert_eq!(last_u16(&state), 5);
    assert_eq!((w.owed(RESPONDENT), w.owed(CLAIMANT)), (600, 400));
    let r = w.execute(OUTSIDER, &id);
    w.refused(&r, "InvalidState");
    // ABS-007 refuses a division of less than it holds, and an escrow it does not arbitrate.
    let held = w.disputed_escrow(1_000, me);
    let t = w.terms(ESCROW, escrow, held, 1_000);
    let id = w.decided(&t, &Decision::division(2, 500, 400));
    w.after_appeal_window(&id);
    let r = w.execute(OUTSIDER, &id);
    World::refused_by(&r, w.escrow, &w.escrow_package, "ResolutionMismatch");
    assert_eq!(w.status(&id), DECIDED);
    let elsewhere = w.addr(OUTSIDER);
    let held = w.disputed_escrow(1_000, elsewhere);
    let t = w.terms(ESCROW, escrow, held, 1_000);
    let id = w.decided(&t, &division);
    w.after_appeal_window(&id);
    let r = w.execute(OUTSIDER, &id);
    World::refused_by(&r, w.escrow, &w.escrow_package, "Unauthorized");

    // A refund of the disputed payment, within the amount in dispute.
    let payments = w.payments.to_bytes();
    let payment = w.paid(1_000);
    let refund = w.requested(&payment, 800);
    let other_payment = w.paid(300);
    let other_refund = w.requested(&other_payment, 300);
    let approve = |refund: [u8; 32], contract: [u8; 20]| Decision {
        action: REFUND_APPROVAL,
        refund_contract: contract,
        refund,
        ..Decision::plain(4)
    };
    let t = w.terms(PAYMENT, payments, payment, 1_000);
    let id = w.under_review(&t, &[arb(0), arb(1), arb(2)], 2);
    let refunds = w.refunds.to_bytes();
    for (d, wanted) in [
        (approve(other_refund, refunds), "RefundNotForDispute"),
        (approve([5; 32], refunds), "NotFound"),
        (approve(refund, [0; 20]), "ZeroAddress"),
        (approve(refund, me), "InvalidInput"),
        (approve(refund, escrow), "NotFound"),
    ] {
        let r = w.vote(arb(0), &id, &d);
        w.refused(&r, wanted);
    }
    let small = w.terms(PAYMENT, payments, payment, 500);
    let small_id = w.under_review(&small, &[arb(0), arb(1), arb(2)], 2);
    let r = w.vote(arb(0), &small_id, &approve(refund, refunds));
    w.refused(&r, "SettlementExceedsDispute");
    let d = approve(refund, refunds);
    World::ok(&w.vote(arb(0), &id, &d));
    World::ok(&w.vote(arb(1), &id, &d));
    w.after_appeal_window(&id);
    World::ok(&w.execute(OUTSIDER, &id));
    let f = w.refund_view(&refund);
    assert_eq!(last_u16(&f), 1);
    assert!(f.windows(20).any(|s| s == me));
    assert!(f.windows(32).any(|s| s == id));

    // An agreement naming this contract as resolver is terminated, the dispute linked.
    let agreement = w.executed_agreement();
    let agreements = w.agreements.to_bytes();
    let t = w.terms(AGREEMENT, agreements, agreement, 0);
    let mut end = Decision::plain(5);
    end.action = AGREEMENT_TERMINATION;
    let id = w.decided(&t, &end);
    w.after_appeal_window(&id);
    let r = w.execute(OUTSIDER, &id);
    World::ok(&r);
    assert_eq!(w.agreement_status(&agreement), 4);
    let linked = support::view(&w.net, w.agreements, "agreementOf", agreement.to_vec());
    assert!(linked.windows(32).any(|s| s == id));
    // The registrar closes the settled dispute.
    let r = w.close(CLAIMANT, &id, 53);
    w.refused(&r, "RoleMissing");
    World::ok(&w.close(REGISTRAR, &id, 53));
}

#[test]
fn c08_random_votes_and_dismissals_decide_exactly_when_the_model_says() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(21_021),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // Up to eight steps, each one of three arbitrators voting for one of two decisions, or
    // being dismissed from the court.
    let step = (0usize..3, 0u8..3);
    runner
        .run(&proptest::collection::vec(step, 1..8), |steps| {
            let mut w = world();
            let t = w.other_terms();
            let id = w.under_review(&t, &[arb(0), arb(1), arb(2)], 2);
            let choices = [Decision::plain(1), Decision::plain(2)];
            let mut votes: [Option<usize>; 3] = [None; 3];
            let mut dismissed = [false; 3];
            let mut decided: Option<usize> = None;
            for (k, what) in &steps {
                if *what == 2 {
                    if !dismissed[*k] {
                        w.dismiss(arb(*k));
                        dismissed[*k] = true;
                    }
                    continue;
                }
                let choice = usize::from(*what);
                let r = w.vote(arb(*k), &id, &choices[choice]);
                if decided.is_some() {
                    w.refused(&r, "InvalidState");
                } else if dismissed[*k] {
                    w.refused(&r, "RoleMissing");
                } else {
                    World::ok(&r);
                    votes[*k] = Some(choice);
                    let count = (0..3)
                        .filter(|i| votes[*i] == Some(choice) && !dismissed[*i])
                        .count();
                    if count >= 2 {
                        decided = Some(choice);
                    }
                    prop_assert_eq!(
                        event_named(&r, "DecisionReached").len(),
                        usize::from(count >= 2)
                    );
                }
            }
            let d = w.dispute(&id);
            match decided {
                Some(choice) => {
                    prop_assert_eq!(d.status, DECIDED);
                    let s = d.decision.unwrap();
                    prop_assert_eq!(s.key, choices[choice].key());
                    prop_assert!(s.votes >= 2);
                }
                None => {
                    prop_assert_eq!(d.status, UNDER_REVIEW);
                    prop_assert!(d.decision.is_none());
                    for (i, vote) in votes.iter().enumerate() {
                        let found = support::simulate(
                            &w.net,
                            w.disputes,
                            "voteOf",
                            cat(&[&id, &w.addr(arb(i))]),
                        )
                        .status
                            == ReceiptStatus::Success;
                        prop_assert_eq!(found, vote.is_some());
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
    let court = w.court;
    let appeal = w.appeal;
    let r = w.configure(&court, Some(appeal), APPEAL_WINDOW, true);
    World::ok(&r);
    let configure_cost = r.eu_used;
    let me = w.disputes.to_bytes();
    let escrow = w.escrow.to_bytes();
    let held = w.disputed_escrow(1_000, me);
    let mut t = w.terms(ESCROW, escrow, held, 1_000);
    for k in 0..7 {
        t.respondents.push(w.addr(MORE + k));
    }
    let r = w.file(CLAIMANT, &t);
    World::ok(&r);
    let file_cost = r.eu_used;
    let id = w.id_of(CLAIMANT, &t.reference);
    let r = w.evidence(RESPONDENT, &id, 1);
    World::ok(&r);
    let evidence_cost = r.eu_used;
    let closes = next_block_ms(&w.net) + 30 * DAY_MS;
    let r = w.accept(REGISTRAR, &id, closes);
    World::ok(&r);
    let accept_cost = r.eu_used;
    let nine: Vec<usize> = (0..9).map(arb).collect();
    let r = w.assign(REGISTRAR, &id, &nine, 9);
    World::ok(&r);
    let assign_cost = r.eu_used;
    let division = Decision::division(1, 600, 400);
    let mut vote_cost = 0;
    for k in 0..8 {
        let r = w.vote(arb(k), &id, &division);
        World::ok(&r);
        vote_cost = vote_cost.max(r.eu_used);
    }
    // The ninth of nine votes re-checks all nine in ABS-014.
    let r = w.vote(arb(8), &id, &division);
    World::ok(&r);
    assert_eq!(event_named(&r, "DecisionReached")[0][136], 9);
    let decide_cost = r.eu_used;
    w.after_appeal_window(&id);
    let r = w.execute(OUTSIDER, &id);
    World::ok(&r);
    let divide_cost = r.eu_used;
    let r = w.close(REGISTRAR, &id, 54);
    World::ok(&r);
    let close_cost = r.eu_used;
    // An appeal.
    let t = w.other_terms();
    let appealed = w.decided(&t, &Decision::plain(2));
    let r = w.call(CLAIMANT, "appeal", cat(&[&appealed, &reference_of(5)]));
    World::ok(&r);
    let appeal_cost = r.eu_used;
    // A refund approval, read and then approved in ABS-011.
    let payments = w.payments.to_bytes();
    let payment = w.paid(1_000);
    let refund = w.requested(&payment, 800);
    let t = w.terms(PAYMENT, payments, payment, 1_000);
    let d = Decision {
        action: REFUND_APPROVAL,
        refund_contract: w.refunds.to_bytes(),
        refund,
        ..Decision::plain(4)
    };
    let id = w.decided(&t, &d);
    w.after_appeal_window(&id);
    let r = w.execute(OUTSIDER, &id);
    World::ok(&r);
    let refund_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(DISPUTES_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(configure_cost <= 47_000, "configureForum: {configure_cost}");
    assert!(file_cost <= 47_000, "file, 8 respondents: {file_cost}");
    assert!(evidence_cost <= 48_000, "submitEvidence: {evidence_cost}");
    assert!(accept_cost <= 69_000, "acceptCase: {accept_cost}");
    assert!(
        assign_cost <= 360_000,
        "assignArbitrators, 9: {assign_cost}"
    );
    assert!(vote_cost <= 328_000, "submitDecision: {vote_cost}");
    assert!(
        decide_cost <= 377_000,
        "submitDecision, 9th of 9: {decide_cost}"
    );
    assert!(
        divide_cost <= 109_000,
        "executeSettlement, escrow: {divide_cost}"
    );
    assert!(close_cost <= 77_000, "close: {close_cost}");
    assert!(appeal_cost <= 41_000, "appeal: {appeal_cost}");
    assert!(
        refund_cost <= 90_000,
        "executeSettlement, refund: {refund_cost}"
    );
}
