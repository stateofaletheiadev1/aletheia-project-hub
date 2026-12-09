//! Integration scenario S2, commercial escrow with dispute (ABS-001, ABS-006, ABS-007, ABS-020,
//! ABS-021): a buyer and a seller sign an `Abs020Agreement.arno` agreement naming an
//! `Abs021Disputes.arno` court as resolver; the buyer pays an advance through
//! `Abs006Payments.arno` and funds an `Abs007Escrow.arno` escrow of two milestones, all in one
//! `Abs001FungibleAsset.arno` trade note; the first milestone is released; the buyer disputes
//! the rest; the court's arbitrators decide 60/40 and the settlement completes the escrow. Every
//! contract is compiled by the real compiler and driven by signed transactions on a devnet
//! running protocol version 4. Parties, documents and the court are synthetic.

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
use aletheia_core::{Address, ErrorCode};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::Devnet;
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const REGISTRAR: usize = 4;
const BUYER: usize = 5;
const SELLER: usize = 6;
const OUTSIDER: usize = 7;
const COLLECTOR: usize = 8;
/// Arbitrators of the court are accounts ARB .. ARB + 3; the fourth is never assigned.
const ARB: usize = 9;
/// Issuers of the trade note are accounts I1 .. I1 + 2.
const I1: usize = 13;
const ACCOUNTS: usize = 16;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;
const OPENING: u128 = 2_000 * UNIT;
const ADVANCE: u128 = 100 * UNIT;
const FIRST: u128 = 400 * UNIT;
const SECOND: u128 = 600 * UNIT;
const FEE_BPS: u16 = 50;

const ESCROW: u16 = 1;
const ESCROW_DIVISION: u16 = 1;
const EXECUTED: u16 = 2;
const DECIDED: u16 = 3;
const SETTLED: u16 = 5;
const ACTIVE: u16 = 3;
const DISPUTED: u16 = 4;
const COMPLETED: u16 = 5;

const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const DISPUTES_SOURCE: &str = "contracts/standards/abs-021-dispute-resolution/Abs021Disputes.arno";
const ESCROW_SOURCE: &str = "contracts/standards/abs-007-universal-escrow/Abs007Escrow.arno";
const AGREEMENT_SOURCE: &str = "contracts/standards/abs-020-digital-agreement/Abs020Agreement.arno";
const PAYMENTS_SOURCE: &str = "contracts/standards/abs-006-universal-payment/Abs006Payments.arno";
const NOTE_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";

fn arb(k: usize) -> usize {
    ARB + k
}

fn addresses_into(e: &mut Encoder, list: &[[u8; 20]]) {
    e.count(list.len());
    for a in list {
        e.address(a);
    }
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://courts.example/{n}"))
        .text("abs.source/v1");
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

fn ok(r: &Receipt) {
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
}

fn refused(package: &Package, at: Address, r: &Receipt, error: &str) {
    assert_eq!(support::error_name(package, Some(&at), r), error, "{r:?}");
    assert!(r.events.is_empty());
}

/// A refusal by a contract called from the one transacted with (ADR-081).
fn refused_below(r: &Receipt, at: Address, package: &Package, error: &str) {
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    let refusal = Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, at.to_bytes());
    assert_eq!(refusal.error(package).unwrap().name, error);
    assert!(r.events.is_empty());
}

fn fee_of(amount: u128) -> u128 {
    amount * u128::from(FEE_BPS) / 10_000
}

/// An escrow division as an ABS-021 decision.
fn division(document: u8, to_seller: u128, to_buyer: u128) -> Vec<u8> {
    let mut e = Encoder::new();
    e.u16(1)
        .hash(&[document; 32])
        .text("https://courts.example/decisions/s2")
        .text("abs.decision/v1")
        .variant(ESCROW_DIVISION)
        .u128(to_seller)
        .u128(to_buyer)
        .address(&[0; 20])
        .hash(&[0; 32]);
    e.finish()
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    registry: Address,
    disputes: Address,
    disputes_package: Package,
    escrow: Address,
    escrow_package: Package,
    agreements: Address,
    agreements_package: Package,
    payments: Address,
    note: Address,
    court: [u8; 32],
    reference: u64,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors: Vec<[u8; 20]> = [G1, G2, G3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();
    let mut registrars = Encoder::new();
    addresses_into(&mut registrars, &governors);
    registrars.u8(2).u64(WINDOW).u64(12);
    let (registry, _) = support::deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        registrars.finish(),
    )
    .unwrap();
    let mut d = Encoder::new();
    addresses_into(&mut d, &governors);
    d.u8(2).u64(WINDOW).address(&registry.to_bytes());
    let (disputes, disputes_package) =
        support::deploy(&mut net, &support::source(DISPUTES_SOURCE), d.finish()).unwrap();
    let (escrow, escrow_package) =
        support::deploy(&mut net, &support::source(ESCROW_SOURCE), Vec::new()).unwrap();
    let (agreements, agreements_package) =
        support::deploy(&mut net, &support::source(AGREEMENT_SOURCE), Vec::new()).unwrap();
    let mut p = Encoder::new();
    p.text("Aletheia Pay")
        .u16(FEE_BPS)
        .address(&net.address(COLLECTOR).to_bytes());
    let (payments, _) =
        support::deploy(&mut net, &support::source(PAYMENTS_SOURCE), p.finish()).unwrap();

    // The trade note the deal is priced in; the buyer holds 2,000.
    let mut n = Encoder::new();
    n.text("Aletheia Trade Note").text("ATN").u8(6).nothing();
    n.boolean(true).boolean(false).boolean(true).boolean(true);
    n.nothing();
    addresses_into(&mut n, &governors);
    n.u8(2);
    let issuers: Vec<[u8; 20]> = (I1..I1 + 3).map(|i| net.address(i).to_bytes()).collect();
    addresses_into(&mut n, &issuers);
    n.u8(2).u64(WINDOW).u64(7 * DAY_MS);
    n.count(1)
        .address(&net.address(BUYER).to_bytes())
        .u128(OPENING);
    n.nothing();
    let (note, _) = support::deploy(&mut net, &support::source(NOTE_SOURCE), n.finish()).unwrap();

    let mut w = World {
        net,
        registry,
        disputes,
        disputes_package,
        escrow,
        escrow_package,
        agreements,
        agreements_package,
        payments,
        note,
        court: [0; 32],
        reference: 0,
    };

    // The commercial court in ABS-014: a registrar and four arbitrators. It has no higher
    // forum, so its decisions may be carried out at once.
    let mut e = Encoder::new();
    e.text("Commercial Court").text("CCT").variant(0).nothing();
    cite(&mut e, 80);
    e.count(1).fixed(&[41; 32]);
    e.u8(1).count(6);
    e.address(&w.addr(G1))
        .hash(&blake3_text("abs.role.institution.keys"))
        .u64(0)
        .nothing();
    e.address(&w.addr(REGISTRAR))
        .hash(&blake3_text("abs.role.dispute.registrar"))
        .u64(0)
        .nothing();
    for k in 0..4 {
        e.address(&w.addr(arb(k)))
            .hash(&blake3_text("abs.role.dispute.arbitrator"))
            .u64(0)
            .nothing();
    }
    let registry = w.registry;
    w.governed(registry, "abs014.register", "register", &e.finish());
    w.court = support::view(
        &w.net,
        registry,
        "institutionId",
        Encoder::new().text("CCT").finish(),
    )
    .try_into()
    .unwrap();
    let mut f = Encoder::new();
    f.hash(&w.court).nothing().u64(0).boolean(true);
    cite(&mut f, 90);
    let disputes = w.disputes;
    w.governed(
        disputes,
        "abs021.configureForum",
        "configureForum",
        &f.finish(),
    );
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, at: Address, routine: &str, args: Vec<u8>) -> Receipt {
        support::call(&mut self.net, from, at, routine, args)
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x52; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    /// G1 and G2 approve an action at `at` (governor epoch 1); G3 carries it out.
    fn governed(&mut self, at: Address, kind: &str, routine: &str, params: &[u8]) {
        let reference = self.next_reference();
        let mut a = Encoder::new();
        a.text(kind)
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .u64(1)
            .hash(&hash_of(params))
            .hash(&reference);
        let action = hash_of(&a.finish());
        for who in [G1, G2] {
            ok(&self.call(who, at, "approve", action.to_vec()));
        }
        ok(&self.call(G3, at, routine, cat(&[params, &reference])));
    }

    fn notes(&self, i: usize) -> u128 {
        self.notes_at(&self.addr(i))
    }

    fn notes_at(&self, who: &[u8; 20]) -> u128 {
        u128::from_le_bytes(
            support::view(&self.net, self.note, "balanceOf", who.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    /// `who` lets `spender` move `amount` of the note.
    fn allow(&mut self, who: usize, spender: Address, amount: u128) {
        let mut e = Encoder::new();
        e.address(&spender.to_bytes()).u128(0).u128(amount);
        let note = self.note;
        ok(&self.call(who, note, "approveSpender", e.finish()));
    }

    fn note_ref(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.variant(2).address(&self.note.to_bytes());
        e.finish()
    }

    // ---- ABS-020

    /// The buyer proposes the sale agreement, resolvable by the court; both parties sign.
    fn signed_agreement(&mut self) -> [u8; 32] {
        let now = next_block_ms(&self.net);
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.hash(&reference)
            .hash(&[70; 32])
            .text("https://agreements.example/supply-contract")
            .text("abs.agreement/v1");
        e.count(2);
        for (who, name) in [(BUYER, "buyer"), (SELLER, "seller")] {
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
        ok(&self.call(BUYER, at, "propose", e.finish()));
        let id: [u8; 32] = support::view(
            &self.net,
            at,
            "agreementIdOf",
            cat(&[&self.addr(BUYER), &reference]),
        )
        .try_into()
        .unwrap();
        for who in [BUYER, SELLER] {
            ok(&self.call(who, at, "sign", id.to_vec()));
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

    // ---- ABS-006

    /// The buyer pays the seller the advance in the note, the agreement as memo.
    fn pay_advance(&mut self, agreement: &[u8; 32]) -> Receipt {
        let payments = self.payments;
        self.allow(BUYER, payments, ADVANCE);
        let reference = self.next_reference();
        let mut o = Encoder::new();
        o.address(&self.addr(SELLER))
            .variant(2)
            .address(&self.note.to_bytes())
            .hash(&[0; 32])
            .u128(ADVANCE)
            .hash(&reference)
            .some()
            .hash(agreement)
            .text("https://agreements.example/supply-contract")
            .text("abs.memo/v1")
            .boolean(false);
        self.call(BUYER, payments, "pay", o.finish())
    }

    // ---- ABS-007

    /// The buyer creates the escrow for `agreement`: milestones of 400 and 600, the court as
    /// arbiter; then funds it in full.
    fn funded_escrow(&mut self, agreement: &[u8; 32]) -> [u8; 32] {
        let now = next_block_ms(&self.net);
        let mut e = Encoder::new();
        e.address(&self.addr(BUYER)).address(&self.addr(SELLER));
        e.nothing()
            .nothing()
            .some()
            .address(&self.disputes.to_bytes());
        e.raw(&self.note_ref());
        e.count(2);
        for amount in [FIRST, SECOND] {
            e.u128(amount).nothing().nothing();
        }
        e.u64(now + 7 * DAY_MS)
            .u64(now + 90 * DAY_MS)
            .boolean(false)
            .boolean(false)
            .variant(0)
            .some()
            .hash(agreement)
            .text("https://agreements.example/supply-contract")
            .text("abs.agreement/v1");
        let at = self.escrow;
        ok(&self.call(BUYER, at, "createEscrow", e.finish()));
        let buyer = self.addr(BUYER);
        let count = support::view(&self.net, at, "escrowCountOf", buyer.to_vec());
        let id: [u8; 32] = support::view(&self.net, at, "escrowIdOf", cat(&[&buyer, &count]))
            .try_into()
            .unwrap();
        self.allow(BUYER, at, FIRST + SECOND);
        let total = FIRST + SECOND;
        ok(&self.call(BUYER, at, "fund", cat(&[&id, &total.to_le_bytes()])));
        id
    }

    fn escrow_state(&self, id: &[u8; 32]) -> u16 {
        last_u16(&support::view(
            &self.net,
            self.escrow,
            "escrowOf",
            id.to_vec(),
        ))
    }

    fn release(&mut self, id: &[u8; 32], index: u8) -> Receipt {
        let at = self.escrow;
        self.call(BUYER, at, "releaseMilestone", cat(&[id, &[index]]))
    }

    fn owed(&self, who: usize) -> u128 {
        u128::from_le_bytes(
            support::view(
                &self.net,
                self.escrow,
                "owedOf",
                cat(&[&self.addr(who), &self.note_ref()]),
            )
            .try_into()
            .unwrap(),
        )
    }

    fn withdraw(&mut self, who: usize) {
        let at = self.escrow;
        let asset = self.note_ref();
        ok(&self.call(who, at, "withdraw", asset));
    }

    // ---- ABS-021

    /// `claimant` files a claim of `amount` about escrow `held` against `respondent`; the
    /// registrar accepts it and assigns the first three arbitrators, two to decide.
    fn case(
        &mut self,
        claimant: usize,
        respondent: usize,
        held: &[u8; 32],
        amount: u128,
    ) -> [u8; 32] {
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.hash(&reference);
        addresses_into(&mut e, &[self.addr(respondent)]);
        e.variant(ESCROW)
            .address(&self.escrow.to_bytes())
            .hash(held)
            .u128(amount)
            .hash(&[60; 32])
            .text("https://courts.example/claims/s2")
            .text("abs.claim/v1")
            .hash(&self.court);
        let at = self.disputes;
        ok(&self.call(claimant, at, "file", e.finish()));
        let mut k = Encoder::new();
        k.text("abs021.dispute")
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .address(&self.addr(claimant))
            .hash(&reference);
        let id = hash_of(&k.finish());
        let closes = next_block_ms(&self.net) + 30 * DAY_MS;
        ok(&self.call(
            REGISTRAR,
            at,
            "acceptCase",
            cat(&[&id, &closes.to_le_bytes()]),
        ));
        let mut a = Encoder::new();
        a.hash(&id);
        addresses_into(
            &mut a,
            &[self.addr(arb(0)), self.addr(arb(1)), self.addr(arb(2))],
        );
        a.u8(2);
        ok(&self.call(REGISTRAR, at, "assignArbitrators", a.finish()));
        id
    }

    fn vote(&mut self, from: usize, id: &[u8; 32], decision: &[u8]) -> Receipt {
        let at = self.disputes;
        self.call(from, at, "submitDecision", cat(&[id, decision]))
    }

    fn dispute_status(&self, id: &[u8; 32]) -> u16 {
        last_u16(&support::view(
            &self.net,
            self.disputes,
            "disputeOf",
            id.to_vec(),
        ))
    }

    fn execute(&mut self, id: &[u8; 32]) -> Receipt {
        self.net.skip_slots(1);
        let at = self.disputes;
        self.call(OUTSIDER, at, "executeSettlement", id.to_vec())
    }
}

// ---------------------------------------------------------------- the scenario

#[test]
fn s2_a_disputed_escrow_is_divided_60_40_by_the_court_and_completed() {
    let mut w = world();

    // The agreement, signed by both parties, the court as its resolver.
    let agreement = w.signed_agreement();
    assert_eq!(w.agreement_status(&agreement), EXECUTED);

    // The advance, through ABS-006, the agreement as memo.
    let r = w.pay_advance(&agreement);
    ok(&r);
    assert_eq!(event_named(&r, "PaymentSettled").len(), 1);
    assert_eq!(w.notes(SELLER), ADVANCE - fee_of(ADVANCE));
    assert_eq!(w.notes(COLLECTOR), fee_of(ADVANCE));

    // The escrow for the agreement, funded in full, linked from the agreement.
    let held = w.funded_escrow(&agreement);
    assert_eq!(w.escrow_state(&held), ACTIVE);
    assert_eq!(w.notes_at(&w.escrow.to_bytes()), FIRST + SECOND);
    let at = w.agreements;
    let escrow = w.escrow;
    ok(&w.call(
        SELLER,
        at,
        "linkEscrow",
        cat(&[&agreement, &escrow.to_bytes(), &held]),
    ));
    let linked = support::view(&w.net, at, "agreementOf", agreement.to_vec());
    assert!(linked.windows(32).any(|s| s == held));
    // The same escrow cannot be linked twice.
    let r = w.call(
        BUYER,
        at,
        "linkEscrow",
        cat(&[&agreement, &escrow.to_bytes(), &held]),
    );
    refused(&w.agreements_package, at, &r, "AlreadyExists");

    // The first milestone is released to the seller.
    let r = w.release(&held, 0);
    ok(&r);
    assert_eq!(event_named(&r, "MilestoneReleased").len(), 1);
    assert_eq!(w.owed(SELLER), FIRST);

    // Negative: the same milestone released twice.
    let r = w.release(&held, 0);
    refused(&w.escrow_package, escrow, &r, "MilestoneAlreadySettled");
    assert_eq!(w.owed(SELLER), FIRST);
    w.withdraw(SELLER);
    assert_eq!(w.notes(SELLER), ADVANCE - fee_of(ADVANCE) + FIRST);

    // The buyer files the dispute with the court and stops the escrow under it.
    let case = w.case(BUYER, SELLER, &held, SECOND);
    let mut claim = Encoder::new();
    claim
        .hash(&case)
        .text("https://courts.example/claims/s2")
        .text("abs.claim/v1");
    ok(&w.call(BUYER, escrow, "openDispute", cat(&[&held, &claim.finish()])));
    assert_eq!(w.escrow_state(&held), DISPUTED);

    // Negative: a release after the dispute was opened.
    let r = w.release(&held, 1);
    refused(&w.escrow_package, escrow, &r, "InvalidState");

    // Negative: a decision by an arbitrator the registrar did not assign, or by no arbitrator.
    let sixty_forty = division(1, 360 * UNIT, 240 * UNIT);
    let disputes = w.disputes;
    for who in [arb(3), OUTSIDER, REGISTRAR] {
        let r = w.vote(who, &case, &sixty_forty);
        refused(&w.disputes_package, disputes, &r, "NotAssignedArbitrator");
    }

    // Negative: a settlement exceeding what is in dispute, which is all the escrow still holds.
    let r = w.vote(arb(0), &case, &division(2, 400 * UNIT, 300 * UNIT));
    refused(
        &w.disputes_package,
        disputes,
        &r,
        "SettlementExceedsDispute",
    );

    // Two of the three assigned arbitrators decide 60/40.
    ok(&w.vote(arb(0), &case, &sixty_forty));
    let r = w.vote(arb(1), &case, &sixty_forty);
    ok(&r);
    assert_eq!(event_named(&r, "DecisionReached").len(), 1);
    assert_eq!(w.dispute_status(&case), DECIDED);

    // Anyone carries out the settlement: the escrow divides what it holds and completes.
    let r = w.execute(&case);
    ok(&r);
    assert_eq!(event_named(&r, "SettlementExecuted").len(), 1);
    assert_eq!(event_named(&r, "DisputeResolved").len(), 1);
    assert_eq!(event_named(&r, "EscrowCompleted").len(), 1);
    assert_eq!(w.dispute_status(&case), SETTLED);
    assert_eq!(w.escrow_state(&held), COMPLETED);
    assert_eq!((w.owed(SELLER), w.owed(BUYER)), (360 * UNIT, 240 * UNIT));
    // Settled once.
    let r = w.execute(&case);
    refused(&w.disputes_package, disputes, &r, "InvalidState");

    // Both parties withdraw; every unit of the note is where the deal put it.
    w.withdraw(SELLER);
    w.withdraw(BUYER);
    assert_eq!(w.notes_at(&w.escrow.to_bytes()), 0);
    assert_eq!(w.notes_at(&w.payments.to_bytes()), 0);
    assert_eq!(
        w.notes(SELLER),
        ADVANCE - fee_of(ADVANCE) + FIRST + 360 * UNIT
    );
    assert_eq!(
        w.notes(BUYER),
        OPENING - ADVANCE - FIRST - SECOND + 240 * UNIT
    );
    assert_eq!(
        w.notes(BUYER) + w.notes(SELLER) + w.notes(COLLECTOR),
        OPENING
    );
    // The agreement stands; the escrow carrying it out is complete.
    assert_eq!(w.agreement_status(&agreement), EXECUTED);
}

#[test]
fn s2_a_settlement_above_what_the_escrow_holds_is_refused_by_the_escrow() {
    let mut w = world();
    let agreement = w.signed_agreement();
    let held = w.funded_escrow(&agreement);
    ok(&w.release(&held, 0));

    // The seller claims the whole contract value, more than the 600 the escrow still holds,
    // and the court divides that inflated amount.
    let inflated = w.case(SELLER, BUYER, &held, FIRST + SECOND);
    let escrow = w.escrow;
    let mut claim = Encoder::new();
    claim
        .hash(&inflated)
        .text("https://courts.example/claims/s2")
        .text("abs.claim/v1");
    ok(&w.call(
        SELLER,
        escrow,
        "openDispute",
        cat(&[&held, &claim.finish()]),
    ));
    let too_much = division(3, 600 * UNIT, 400 * UNIT);
    ok(&w.vote(arb(0), &inflated, &too_much));
    ok(&w.vote(arb(1), &inflated, &too_much));
    assert_eq!(w.dispute_status(&inflated), DECIDED);

    // ABS-007 divides exactly what it holds, so the settlement fails and nothing moves.
    let r = w.execute(&inflated);
    refused_below(&r, escrow, &w.escrow_package, "ResolutionMismatch");
    assert_eq!(w.dispute_status(&inflated), DECIDED);
    assert_eq!(w.escrow_state(&held), DISPUTED);
    assert_eq!((w.owed(SELLER), w.owed(BUYER)), (FIRST, 0));
    assert_eq!(w.notes_at(&w.escrow.to_bytes()), FIRST + SECOND);

    // A claim within what is held is settled, after which the inflated one can never be.
    let fair = w.case(BUYER, SELLER, &held, SECOND);
    let sixty_forty = division(4, 360 * UNIT, 240 * UNIT);
    ok(&w.vote(arb(0), &fair, &sixty_forty));
    ok(&w.vote(arb(2), &fair, &sixty_forty));
    ok(&w.execute(&fair));
    assert_eq!(w.escrow_state(&held), COMPLETED);
    let r = w.execute(&inflated);
    refused_below(&r, escrow, &w.escrow_package, "InvalidState");
    assert_eq!(
        (w.owed(SELLER), w.owed(BUYER)),
        (FIRST + 360 * UNIT, 240 * UNIT)
    );
}
