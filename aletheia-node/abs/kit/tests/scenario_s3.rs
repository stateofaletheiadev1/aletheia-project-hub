//! Integration scenario S3, government procurement (ABS-014, ABS-017, ABS-018, ABS-020): a
//! ministry is registered in an `Abs014InstitutionalRegistry.arno` with its procurement and
//! treasury officials; the treasury governors open its account in an `Abs017Treasury.arno` and
//! its budget officer allocates a budget line under the appropriation; an officer publishes a
//! tender in an `Abs018Procurement.arno`; three suppliers commit and reveal sealed bids; the
//! evaluation committee supports the lowest bid and the officer awards it with the contract
//! drafted in an `Abs020Agreement.arno`; ministry and supplier sign it; the first milestone is
//! disbursed from the treasury line to the supplier. Every contract is compiled by the real
//! compiler and driven by signed transactions on a devnet running protocol version 4.
//!
//! ABS-015 is listed for S3 in the commissioning prompt, but ABS-017 and ABS-018 read every
//! role from ABS-014 by design, so S3 does not exercise it. ABS-018 pays an award only through
//! an ABS-007 escrow funded by the tender's buyer, which an ABS-017 treasury cannot fund; the
//! milestone here is paid by treasury disbursement and the tender stays Awarded.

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
use aletheia_core::monetary::{Attachment, ContractCall};
use aletheia_core::{Address, AssetId, Payload};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const OFFICER: usize = 4;
const BUDGET: usize = 5;
const DISBURSER: usize = 6;
const BIDDER_A: usize = 7;
const BIDDER_B: usize = 8;
const BIDDER_C: usize = 9;
/// A supplier who arrives after bidding has closed.
const LATECOMER: usize = 10;
const DONOR: usize = 11;
/// The evaluation committee is accounts EVALUATOR .. EVALUATOR + 2.
const EVALUATOR: usize = 12;
/// Treasury approvers are accounts APPROVER and APPROVER + 1.
const APPROVER: usize = 15;
const ACCOUNTS: usize = 17;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const YEAR: u32 = 2027;
const LINE: &str = "works/bridge-repair";
const BUDGETED: u128 = 1_000_000;
const DEPOSITED: u128 = 3_000_000;
const MAX_PRICE: u128 = 1_000_000;
const PRICE_A: u128 = 500_000;
const PRICE_B: u128 = 400_000;
const PRICE_C: u128 = 450_000;
/// The first milestone, 40% of the awarded price.
const MILESTONE_1: u128 = 160_000;

const AWARDED: u16 = 6;
const EVALUATION: u16 = 5;
const EXECUTED: u16 = 2;
const DISBURSED: u16 = 1;

const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const TREASURY_SOURCE: &str = "contracts/standards/abs-017-public-treasury/Abs017Treasury.arno";
const PROCUREMENT_SOURCE: &str =
    "contracts/standards/abs-018-public-procurement/Abs018Procurement.arno";
const AGREEMENT_SOURCE: &str = "contracts/standards/abs-020-digital-agreement/Abs020Agreement.arno";
const ESCROW_SOURCE: &str = "contracts/standards/abs-007-universal-escrow/Abs007Escrow.arno";

fn evaluator(k: usize) -> usize {
    EVALUATOR + k
}

fn approver(k: usize) -> usize {
    APPROVER + k
}

fn addresses_into(e: &mut Encoder, list: &[[u8; 20]]) {
    e.count(list.len());
    for a in list {
        e.address(a);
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

fn document_of(bidder: usize) -> [u8; 32] {
    blake3_text(&format!("bid-document-{bidder}"))
}

fn salt_of(bidder: usize) -> [u8; 32] {
    [u8::try_from(bidder).unwrap(); 32]
}

fn event_named<'a>(r: &'a Receipt, name: &str) -> Vec<&'a [u8]> {
    let wanted = blake3_text(&format!("arno.{name}"));
    r.events
        .iter()
        .filter(|e| e.event_type.as_bytes() == &wanted)
        .map(|e| e.data.as_slice())
        .collect()
}

fn ok(r: &Receipt) {
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
}

fn refused(package: &Package, at: Address, r: &Receipt, error: &str) {
    assert_eq!(support::error_name(package, Some(&at), r), error, "{r:?}");
    assert!(r.events.is_empty());
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    registry: Address,
    treasury: Address,
    treasury_package: Package,
    procurement: Address,
    procurement_package: Package,
    agreements: Address,
    escrow: Address,
    ministry: [u8; 32],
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
    let mut t = Encoder::new();
    addresses_into(&mut t, &governors);
    t.u8(2).u64(WINDOW).address(&registry.to_bytes());
    let (treasury, treasury_package) =
        support::deploy(&mut net, &support::source(TREASURY_SOURCE), t.finish()).unwrap();
    let (procurement, procurement_package) = support::deploy(
        &mut net,
        &support::source(PROCUREMENT_SOURCE),
        registry.to_bytes().to_vec(),
    )
    .unwrap();
    let (agreements, _) =
        support::deploy(&mut net, &support::source(AGREEMENT_SOURCE), Vec::new()).unwrap();
    let (escrow, _) =
        support::deploy(&mut net, &support::source(ESCROW_SOURCE), Vec::new()).unwrap();
    World {
        net,
        registry,
        treasury,
        treasury_package,
        procurement,
        procurement_package,
        agreements,
        escrow,
        ministry: [0; 32],
        reference: 0,
    }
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
        let mut r = [0x53; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    fn aey(&self, i: usize) -> u128 {
        self.net
            .balance(&self.net.address(i), AssetId::AEY)
            .available
    }

    /// G1 and G2 approve an action at `at`; G3 carries it out.
    fn governed(&mut self, at: Address, kind: &str, routine: &str, params: &[u8]) {
        // The ABS-014 registry keeps its registrars at epoch 1 and has no epoch view.
        let read = support::simulate(&self.net, at, "governorEpoch", Vec::new());
        let epoch = if read.status == ReceiptStatus::Success {
            u64::from_le_bytes(read.return_data.try_into().unwrap())
        } else {
            1
        };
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
            ok(&self.call(who, at, "approve", action.to_vec()));
        }
        ok(&self.call(G3, at, routine, cat(&[params, &reference])));
    }

    // ---- ABS-014

    /// The ministry of works and its officials: a procurement officer, three evaluators, a
    /// budget officer, a disbursing officer and two treasury approvers.
    fn register_ministry(&mut self) {
        let procurement = |name: &str| blake3_text(&format!("abs.role.procurement.{name}"));
        let treasury = |name: &str| blake3_text(&format!("abs.role.treasury.{name}"));
        let mut reps = vec![
            (G1, blake3_text("abs.role.institution.keys")),
            (OFFICER, procurement("officer")),
            (BUDGET, treasury("budget-officer")),
            (DISBURSER, treasury("disbursing-officer")),
        ];
        for k in 0..3 {
            reps.push((evaluator(k), procurement("evaluator")));
        }
        for k in 0..2 {
            reps.push((approver(k), treasury("approver")));
        }
        let mut e = Encoder::new();
        e.text("Ministry of Works").text("MOW").variant(0).nothing();
        cite(&mut e, 80);
        e.count(1).fixed(&[31; 32]);
        e.u8(1).count(reps.len());
        for (who, role) in &reps {
            e.address(&self.addr(*who)).hash(role).u64(0).nothing();
        }
        let registry = self.registry;
        self.governed(registry, "abs014.register", "register", &e.finish());
        self.ministry = support::view(
            &self.net,
            registry,
            "institutionId",
            Encoder::new().text("MOW").finish(),
        )
        .try_into()
        .unwrap();
    }

    // ---- ABS-017

    /// The governors open the ministry's AEY account (2 approvals, one-day timelock); a donor
    /// deposits; the budget officer allocates the line under the appropriation act.
    fn fund_ministry(&mut self) -> [u8; 32] {
        let code = blake3_text("consolidated-fund/works");
        let mut o = Encoder::new();
        o.hash(&self.ministry).hash(&code);
        o.variant(0).address(&[0; 20]);
        o.u8(2)
            .u64(DAY_MS)
            .hash(&[40; 32])
            .text("https://law.example/treasury-act")
            .text("abs.source/v1");
        let treasury = self.treasury;
        self.governed(treasury, "abs017.openAccount", "openAccount", &o.finish());
        let mut k = Encoder::new();
        k.text("abs017.account")
            .u32(CHAIN_ID)
            .address(&treasury.to_bytes())
            .hash(&self.ministry)
            .hash(&code);
        let account = hash_of(&k.finish());
        ok(&support::submit(
            &mut self.net,
            DONOR,
            Payload::ContractCall(Box::new(ContractCall {
                contract: treasury,
                routine: "depositAey".to_owned(),
                args: account.to_vec(),
                attach: Some(Attachment {
                    asset: AssetId::AEY,
                    amount: DEPOSITED,
                }),
            })),
        ));
        let mut a = Encoder::new();
        a.hash(&account)
            .hash(&blake3_text(LINE))
            .u32(YEAR)
            .u128(BUDGETED);
        cite(&mut a, 41);
        ok(&self.call(BUDGET, treasury, "allocate", a.finish()));
        account
    }

    /// (allocated, committed, disbursed) of the line.
    fn line(&self, account: &[u8; 32]) -> (u128, u128, u128) {
        let b = support::view(
            &self.net,
            self.treasury,
            "lineOf",
            cat(&[account, &blake3_text(LINE), &YEAR.to_le_bytes()]),
        );
        // account, code, period, appropriation, then allocated, committed, disbursed.
        let at = 32 + 32 + 4 + 32;
        let read =
            |i: usize| u128::from_le_bytes(b[at + 16 * i..at + 16 * (i + 1)].try_into().unwrap());
        (read(0), read(1), read(2))
    }

    /// The disbursing officer proposes paying `amount` to `payee` from the line for
    /// `purpose`; the receipt and the disbursement id.
    fn propose(
        &mut self,
        account: &[u8; 32],
        payee: usize,
        amount: u128,
        purpose: &[u8; 32],
    ) -> (Receipt, [u8; 32]) {
        let reference = self.next_reference();
        let mut p = Encoder::new();
        p.hash(account)
            .hash(&blake3_text(LINE))
            .u32(YEAR)
            .address(&self.addr(payee))
            .u128(amount)
            .hash(purpose)
            .text("https://treasury.example/vouchers/bridge-1")
            .text("abs.voucher/v1")
            .hash(&reference);
        let treasury = self.treasury;
        let r = self.call(DISBURSER, treasury, "proposeDisbursement", p.finish());
        let mut k = Encoder::new();
        k.text("abs017.disbursement")
            .u32(CHAIN_ID)
            .address(&treasury.to_bytes())
            .hash(account)
            .hash(&reference);
        (r, hash_of(&k.finish()))
    }

    // ---- ABS-018

    fn tender_terms(&mut self) -> (Vec<u8>, [u8; 32], u64, u64, u64) {
        let opens = next_block_ms(&self.net) + DAY_MS;
        let closes = opens + 7 * DAY_MS;
        let reveal_opens = closes + DAY_MS;
        let reveal_closes = reveal_opens + 2 * DAY_MS;
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.hash(&self.ministry)
            .hash(&reference)
            .hash(&[50; 32])
            .text("https://works.example/tenders/bridge-repair")
            .text("abs.tender/v1")
            .variant(0)
            .address(&[0; 20])
            .u128(MAX_PRICE)
            .address(&self.treasury.to_bytes())
            .address(&self.escrow.to_bytes());
        let committee: Vec<[u8; 20]> = (0..3).map(|k| self.addr(evaluator(k))).collect();
        addresses_into(&mut e, &committee);
        e.u8(2)
            .u64(opens)
            .u64(closes)
            .u64(reveal_opens)
            .u64(reveal_closes)
            .u64(reveal_closes + 14 * DAY_MS)
            .boolean(false)
            .nothing();
        let mut k = Encoder::new();
        k.text("abs018.tender")
            .u32(CHAIN_ID)
            .address(&self.procurement.to_bytes())
            .hash(&self.ministry)
            .hash(&reference);
        (
            e.finish(),
            hash_of(&k.finish()),
            opens,
            reveal_opens,
            reveal_closes,
        )
    }

    fn seal(&self, tender: &[u8; 32], bidder: usize, price: u128) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs018.bid")
            .u32(CHAIN_ID)
            .address(&self.procurement.to_bytes())
            .hash(tender)
            .address(&self.addr(bidder))
            .hash(&document_of(bidder))
            .u128(price)
            .hash(&salt_of(bidder));
        hash_of(&e.finish())
    }

    fn commit(&mut self, bidder: usize, tender: &[u8; 32], price: u128) -> Receipt {
        let seal = self.seal(tender, bidder, price);
        let at = self.procurement;
        self.call(bidder, at, "commitBid", cat(&[tender, &seal]))
    }

    fn reveal(&mut self, bidder: usize, tender: &[u8; 32], price: u128) -> Receipt {
        let args = cat(&[
            tender,
            &document_of(bidder),
            &price.to_le_bytes(),
            &salt_of(bidder),
        ]);
        let at = self.procurement;
        self.call(bidder, at, "revealBid", args)
    }

    fn tender_status(&self, tender: &[u8; 32]) -> u16 {
        u16::from_le_bytes(
            support::view(&self.net, self.procurement, "statusOf", tender.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    // ---- ABS-020

    /// The officer drafts the works contract with the supplier, the ministry signing through
    /// its officer; the agreement id.
    fn draft_contract(&mut self, supplier: usize) -> [u8; 32] {
        let now = next_block_ms(&self.net);
        let reference = self.next_reference();
        let mut e = Encoder::new();
        e.hash(&reference)
            .hash(&[70; 32])
            .text("https://works.example/contracts/bridge-repair")
            .text("abs.agreement/v1");
        e.count(2);
        for (who, name) in [(OFFICER, "buyer"), (supplier, "supplier")] {
            e.address(&self.addr(who))
                .hash(&blake3_text(&format!("abs.agreement.role.{name}")))
                .boolean(true);
        }
        e.u64(now + 7 * DAY_MS)
            .u64(now)
            .nothing()
            .variant(0)
            .nothing();
        let at = self.agreements;
        ok(&self.call(OFFICER, at, "propose", e.finish()));
        support::view(
            &self.net,
            at,
            "agreementIdOf",
            cat(&[&self.addr(OFFICER), &reference]),
        )
        .try_into()
        .unwrap()
    }

    fn agreement_status(&self, id: &[u8; 32]) -> u16 {
        u16::from_le_bytes(
            support::view(&self.net, self.agreements, "statusOf", id.to_vec())
                .try_into()
                .unwrap(),
        )
    }
}

// ---------------------------------------------------------------- the scenario

#[test]
fn s3_a_tender_is_bid_awarded_contracted_and_its_first_milestone_paid_by_the_treasury() {
    let mut w = world();

    // The ministry is registered; its account is opened, funded and a line allocated.
    w.register_ministry();
    let account = w.fund_ministry();
    assert_eq!(w.line(&account), (BUDGETED, 0, 0));

    // The officer publishes the tender: the treasury pays, three evaluators, two to award.
    let (terms, tender, opens, reveal_opens, reveal_closes) = w.tender_terms();
    let procurement = w.procurement;
    ok(&w.call(OFFICER, procurement, "createTender", terms));
    ok(&w.call(OFFICER, procurement, "publishTender", tender.to_vec()));

    // Three sealed bids.
    w.wait_until(opens);
    for (bidder, price) in [
        (BIDDER_A, PRICE_A),
        (BIDDER_B, PRICE_B),
        (BIDDER_C, PRICE_C),
    ] {
        let r = w.commit(bidder, &tender, price);
        ok(&r);
        assert_eq!(event_named(&r, "BidCommitted").len(), 1);
    }

    // Negative: a member of the evaluation committee bids.
    let r = w.commit(evaluator(0), &tender, 1);
    refused(&w.procurement_package, procurement, &r, "ConflictedBidder");

    // Negative: a bid after bidding has closed.
    w.wait_until(reveal_opens);
    let r = w.commit(LATECOMER, &tender, 300_000);
    refused(&w.procurement_package, procurement, &r, "Expired");

    // The bids are revealed. Negative: a reveal that does not match its seal.
    let r = w.reveal(BIDDER_C, &tender, PRICE_C - 10_000);
    refused(&w.procurement_package, procurement, &r, "BidMismatch");
    for (bidder, price) in [
        (BIDDER_A, PRICE_A),
        (BIDDER_B, PRICE_B),
        (BIDDER_C, PRICE_C),
    ] {
        ok(&w.reveal(bidder, &tender, price));
    }
    w.wait_until(reveal_closes);
    assert_eq!(w.tender_status(&tender), EVALUATION);

    // The contract for the lowest bidder is drafted; its id is what the award records.
    let contract = w.draft_contract(BIDDER_B);
    let award = |w: &World| {
        cat(&[
            &tender,
            &w.addr(BIDDER_B),
            &[7; 32],
            &Encoder::new()
                .hash(&contract)
                .text("https://works.example/contracts/bridge-repair")
                .text("abs.agreement/v1")
                .finish(),
        ])
    };

    // Negative: an award the committee threshold does not support.
    let scores = reference_of(7);
    let assessment = cat(&[&tender, &w.addr(BIDDER_B), &scores]);
    ok(&w.call(
        evaluator(0),
        procurement,
        "recordEvaluation",
        assessment.clone(),
    ));
    let args = award(&w);
    let r = w.call(OFFICER, procurement, "award", args);
    refused(&w.procurement_package, procurement, &r, "ThresholdNotMet");

    // A second evaluator supports the same assessment; the officer awards.
    ok(&w.call(evaluator(1), procurement, "recordEvaluation", assessment));
    let args = award(&w);
    let r = w.call(OFFICER, procurement, "award", args);
    ok(&r);
    let awarded = event_named(&r, "TenderAwarded");
    assert_eq!(awarded.len(), 1);
    assert!(awarded[0].windows(32).any(|s| s == contract));
    assert_eq!(w.tender_status(&tender), AWARDED);
    let stored = support::view(&w.net, procurement, "tenderOf", tender.to_vec());
    assert!(stored.windows(20).any(|s| s == w.addr(BIDDER_B)));
    assert!(stored.windows(32).any(|s| s == contract));

    // The ministry's officer and the supplier sign the contract.
    let agreements = w.agreements;
    for who in [OFFICER, BIDDER_B] {
        ok(&w.call(who, agreements, "sign", contract.to_vec()));
    }
    assert_eq!(w.agreement_status(&contract), EXECUTED);

    // The first milestone, from the line, approved by two approvers after the timelock.
    let treasury = w.treasury;
    let (r, milestone) = w.propose(&account, BIDDER_B, MILESTONE_1, &contract);
    ok(&r);
    assert_eq!(w.line(&account), (BUDGETED, MILESTONE_1, 0));
    for k in 0..2 {
        ok(&w.call(
            approver(k),
            treasury,
            "approveDisbursement",
            milestone.to_vec(),
        ));
    }
    let r = w.call(
        BIDDER_B,
        treasury,
        "executeDisbursement",
        milestone.to_vec(),
    );
    refused(&w.treasury_package, treasury, &r, "TimelockActive");
    w.net.skip_slots(DAY_MS / SLOT_MS);
    let supplier0 = w.aey(BIDDER_B);
    let r = w.call(
        BIDDER_B,
        treasury,
        "executeDisbursement",
        milestone.to_vec(),
    );
    ok(&r);
    assert_eq!(w.aey(BIDDER_B), supplier0 + MILESTONE_1);
    assert_eq!(w.line(&account), (BUDGETED, 0, MILESTONE_1));
    let d = support::view(&w.net, treasury, "disbursementOf", milestone.to_vec());
    assert_eq!(
        u16::from_le_bytes(d[d.len() - 2..].try_into().unwrap()),
        DISBURSED
    );
    assert!(d.windows(32).any(|s| s == contract));

    // Negative: a disbursement above what remains of the allocation, though the account
    // holds enough.
    let (r, _) = w.propose(&account, BIDDER_B, BUDGETED - MILESTONE_1 + 1, &contract);
    refused(&w.treasury_package, treasury, &r, "ExceedsAllocation");
    assert_eq!(w.line(&account), (BUDGETED, 0, MILESTONE_1));
    // The remainder of the contract price fits.
    let (r, _) = w.propose(&account, BIDDER_B, PRICE_B - MILESTONE_1, &contract);
    ok(&r);
    assert_eq!(
        w.line(&account),
        (BUDGETED, PRICE_B - MILESTONE_1, MILESTONE_1)
    );
}
