//! Integration scenario S8, externally verified conditional payment (ABS-007, ABS-008,
//! ABS-029): three providers are registered in an `Abs029OracleAttestation.arno` for a
//! shipment's arrival topic, quorum two of three. A buyer pays a seller in an ABS-001 trade note:
//! the deposit in an `Abs007Escrow.arno` milestone, the balance as an `Abs008ConditionalPayment.arno`
//! payment under a condition that two providers attest the arrival. The milestone's inspector is
//! a release agent bound to that escrow milestone and that payment: it evaluates the ABS-008
//! payment and, only once its condition holds, releases the milestone. Every contract is
//! compiled by the real compiler and driven by signed transactions on a devnet running protocol
//! version 4. Providers, keys and observations are synthetic.
//!
//! The release agent is test code, not one of the 30 standards. ABS-007 and ABS-008 both state
//! that an ABS-008 condition contract releases an ABS-007 milestone as its inspector, but
//! ABS-008 has no routine that calls ABS-007 and its condition check is private, so a contract
//! of this kind is needed in between (finding S8-01 in the implementation report).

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
use aletheia_core::{AceReader, Address, ErrorCode, Hash32};
use aletheia_crypto::{Ed25519SigningKey, Secret};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const RELAYER: usize = 4;
const BUYER: usize = 5;
const SELLER: usize = 6;
const OUTSIDER: usize = 7;
const I1: usize = 8;
const I2: usize = 9;
const I3: usize = 10;
const ACCOUNTS: usize = 11;

const WINDOW: u64 = 20;
const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;
const DEPOSIT: u128 = 60 * UNIT;
const BALANCE: u128 = 40 * UNIT;
/// The feed counts an attestation for six hours after its observation.
const MAX_AGE_MS: u64 = 6 * HOUR_MS;

const THRESHOLD: u16 = 2;
const HASH_EQUALS: u16 = 0;
const NOTE: u16 = 2;

// ABS-007 escrow and milestone states.
const ACTIVE: u16 = 3;
const COMPLETED: u16 = 5;
const OPEN: u16 = 0;
const RELEASED: u16 = 1;
// ABS-008 payment states.
const LOCKED: u16 = 0;
const MET: u16 = 1;
const EXECUTED: u16 = 2;

const ESCROW_SOURCE: &str = "contracts/standards/abs-007-universal-escrow/Abs007Escrow.arno";
const PAYMENTS_SOURCE: &str =
    "contracts/standards/abs-008-conditional-payment/Abs008ConditionalPayment.arno";
const ORACLE_SOURCE: &str =
    "contracts/standards/abs-029-oracle-attestation/Abs029OracleAttestation.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const NOTE_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";

/// The release agent named as the escrow milestone's inspector, bound at deployment to one
/// milestone and one ABS-008 payment. Anyone may call `release`: it evaluates the payment if it
/// is still locked (ABS-008 refuses unless the condition holds) and then releases the
/// milestone. NON-PRODUCTION: test code bridging ABS-008 to ABS-007 (finding S8-01).
const AGENT: &str = r#"
contract DeliveryReleaseAgent {
    version 0.2;
    uses Auth, Contracts;

    enum PayAsset {
        Aey,
        Alnt,
        Fungible
    }

    enum PaymentState {
        Locked,
        Met,
        Executed,
        Cancelled,
        Lapsed
    }

    record AssetRef {
        PayAsset kind;
        Address assetContract;
    }

    record Payment {
        Address payer;
        Address payee;
        AssetRef asset;
        UInt128 amount;
        Hash condition;
        UInt64 createdAtMs;
        UInt64 expiresAtMs;
        Optional of UInt64 metAtMs;
        Optional of Hash memo;
        PaymentState state;
    }

    interface ConditionalPayments {
        function evaluate(Signer caller, Hash id);
        function paymentOf(Hash id) returns Payment;
    }

    interface Escrows {
        function releaseMilestone(Signer caller, Hash id, UInt8 index);
    }

    error InvalidInput "ABS 2: An argument is out of range or malformed.";
    error ZeroAddress "ABS 3: The zero address cannot be named here.";
    error InvalidState "ABS 11: The bound payment was cancelled or has lapsed.";

    private Address escrowContract;
    private Address paymentsContract;
    private Hash escrowId;
    private UInt8 milestoneIndex;
    private Hash paymentId;

    constructor(Signer caller, Address escrowAt, Address paymentsAt, Hash escrowRef,
        UInt8 index, Hash paymentRef) changes storage
    {
        Address zero;
        Hash none;
        require escrowAt is not zero otherwise ZeroAddress;
        require paymentsAt is not zero otherwise ZeroAddress;
        require escrowRef is not none otherwise InvalidInput;
        require paymentRef is not none otherwise InvalidInput;
        escrowContract = escrowAt;
        paymentsContract = paymentsAt;
        escrowId = escrowRef;
        milestoneIndex = index;
        paymentId = paymentRef;
    }

    public function release(Signer caller) calls contracts {
        Payment p = ConditionalPayments(paymentsContract).paymentOf(paymentId);
        if p.state is Locked {
            ConditionalPayments(paymentsContract).evaluate(paymentId);
        } else {
            require p.state is Met or p.state is Executed otherwise InvalidState;
        }
        Escrows(escrowContract).releaseMilestone(escrowId, milestoneIndex);
    }
}
"#;

fn arrival() -> [u8; 32] {
    blake3_text("abs.topic.trade.arrival.bl-2026-0042")
}

fn arrived() -> [u8; 32] {
    blake3_text("arrived:rotterdam")
}

fn signer(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x40 + n; 32]))
}

fn members(e: &mut Encoder, set: &[[u8; 20]]) {
    e.count(set.len());
    for m in set {
        e.address(m);
    }
}

fn reference(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://trade.example/{n}"))
        .text("abs.source/v1");
}

fn last_u16(b: &[u8]) -> u16 {
    u16::from_le_bytes(b[b.len() - 2..].try_into().unwrap())
}

struct World {
    net: Devnet,
    oracle: Address,
    oracle_package: Package,
    payments: Address,
    payments_package: Package,
    escrow: Address,
    escrow_package: Package,
    note: Address,
    agent: Address,
    agent_package: Package,
    providers: [[u8; 32]; 3],
    nonces: [u64; 4],
    reference: u8,
    condition: [u8; 32],
    escrow_id: [u8; 32],
    payment_id: [u8; 32],
}

impl World {
    /// The oracle with three providers and the arrival feed, the note, the escrow and the
    /// conditional payments, the release agent, and the deal: the deposit escrowed and
    /// accepted by the seller, the balance locked under the arrival condition.
    fn new() -> World {
        let mut net = support::upgraded(ACCOUNTS);
        let a = |net: &Devnet, i: usize| net.address(i).to_bytes();
        let governors = [a(&net, G1), a(&net, G2), a(&net, G3)];
        let mut registrars = Encoder::new();
        members(&mut registrars, &governors);
        registrars.u8(2).u64(WINDOW).u64(12);
        let (registry, _) = support::deploy(
            &mut net,
            &support::source(REGISTRY_SOURCE),
            registrars.finish(),
        )
        .unwrap();
        let mut oracle_args = Encoder::new();
        members(&mut oracle_args, &governors);
        oracle_args.u8(2).u64(WINDOW).address(&registry.to_bytes());
        let (oracle, oracle_package) = support::deploy(
            &mut net,
            &support::source(ORACLE_SOURCE),
            oracle_args.finish(),
        )
        .unwrap();
        let (payments, payments_package) =
            support::deploy(&mut net, &support::source(PAYMENTS_SOURCE), Vec::new()).unwrap();
        let (escrow, escrow_package) =
            support::deploy(&mut net, &support::source(ESCROW_SOURCE), Vec::new()).unwrap();
        let mut n = Encoder::new();
        n.text("Aletheia Export Note").text("AEN").u8(6).nothing();
        n.boolean(true).boolean(false).boolean(true).boolean(true);
        n.nothing();
        members(&mut n, &governors);
        n.u8(2);
        members(&mut n, &[a(&net, I1), a(&net, I2), a(&net, I3)]);
        n.u8(2).u64(WINDOW).u64(7 * DAY_MS);
        n.count(1).address(&a(&net, BUYER)).u128(1_000 * UNIT);
        n.nothing();
        let (note, _) =
            support::deploy(&mut net, &support::source(NOTE_SOURCE), n.finish()).unwrap();
        let mut w = World {
            net,
            oracle,
            oracle_package,
            payments,
            payments_package: payments_package.clone(),
            escrow,
            escrow_package,
            note,
            agent: payments,
            agent_package: payments_package,
            providers: [[0; 32]; 3],
            nonces: [0; 4],
            reference: 0,
            condition: [0; 32],
            escrow_id: [0; 32],
            payment_id: [0; 32],
        };
        for p in 1..=3u8 {
            w.providers[usize::from(p - 1)] = w.provider(p);
        }
        let mut f = Encoder::new();
        f.hash(&arrival()).count(3);
        for p in w.providers {
            f.hash(&p);
        }
        f.u8(2).u64(MAX_AGE_MS).variant(THRESHOLD).boolean(false);
        reference(&mut f, 91);
        w.governed("abs029.configureFeed", "configureFeed", &f.finish());
        w.deal();
        w
    }

    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    /// `r` was refused by `at` itself with `error`.
    fn refused(r: &Receipt, at: Address, package: &Package, error: &str) {
        assert_eq!(support::error_name(package, Some(&at), r), error, "{r:?}");
        assert!(r.events.is_empty());
    }

    /// `r` was refused by `at`, called from another contract, with `error`.
    fn refused_inside(r: &Receipt, at: Address, package: &Package, error: &str) {
        assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
        let refusal = Refusal::decode(&r.return_data).unwrap();
        assert_eq!(refusal.contract, at.to_bytes());
        assert_eq!(refusal.error(package).unwrap().name, error);
        assert!(r.events.is_empty());
    }

    fn wait(&mut self, ms: u64) {
        self.net.skip_slots(ms.div_ceil(SLOT_MS));
    }

    // ---- the oracle ----

    fn governed(&mut self, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        self.reference += 1;
        let reference = [self.reference; 32];
        let epoch = u64::from_le_bytes(
            support::view(&self.net, self.oracle, "governorEpoch", Vec::new())
                .try_into()
                .unwrap(),
        );
        let mut a = Encoder::new();
        a.text(kind)
            .u32(CHAIN_ID)
            .address(&self.oracle.to_bytes())
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(&reference);
        let action = hash_of(&a.finish());
        let oracle = self.oracle;
        for who in [G1, G2] {
            World::ok(&support::call(
                &mut self.net,
                who,
                oracle,
                "approve",
                action.to_vec(),
            ));
        }
        support::call(
            &mut self.net,
            G3,
            oracle,
            routine,
            cat(&[params, &reference]),
        )
    }

    fn provider(&mut self, n: u8) -> [u8; 32] {
        let code = format!("P{n}");
        let mut e = Encoder::new();
        e.text(&code).nothing().count(1);
        e.fixed(&signer(n).public_key().to_bytes());
        e.count(1).hash(&arrival());
        e.nothing();
        reference(&mut e, 90);
        World::ok(&self.governed("abs029.registerProvider", "registerProvider", &e.finish()));
        support::view(
            &self.net,
            self.oracle,
            "providerId",
            Encoder::new().text(&code).finish(),
        )
        .try_into()
        .unwrap()
    }

    fn revoke(&mut self, n: u8) {
        let mut e = Encoder::new();
        e.hash(&self.providers[usize::from(n - 1)]);
        reference(&mut e, 73);
        World::ok(&self.governed("abs029.revokeProvider", "revokeProvider", &e.finish()));
    }

    /// Provider `n` attests the arrival, observed a second ago and valid for a day, relayed.
    fn attest(&mut self, n: u8) -> Receipt {
        self.nonces[usize::from(n)] += 1;
        let now = next_block_ms(&self.net);
        let mut body = Encoder::new();
        body.hash(&self.providers[usize::from(n - 1)])
            .hash(&arrival())
            .u128(1)
            .hash(&arrived());
        reference(&mut body, 30 + n);
        body.u64(now - 1_000)
            .u64(now + DAY_MS)
            .nothing()
            .u64(self.nonces[usize::from(n)]);
        let body = body.finish();
        let mut d = Encoder::new();
        d.text("abs029.submit")
            .u32(CHAIN_ID)
            .address(&self.oracle.to_bytes())
            .raw(&body);
        let digest = hash_of(&d.finish());
        let signature = signer(n).sign(&Hash32::from_bytes(digest)).to_bytes();
        let mut s = Encoder::new();
        s.raw(&body).u8(1).fixed(&signature);
        let oracle = self.oracle;
        support::call(
            &mut self.net,
            RELAYER,
            oracle,
            "submitAttestation",
            s.finish(),
        )
    }

    /// The arrival feed's current value hash and agreeing providers, or the oracle's refusal.
    fn latest(&self) -> Result<([u8; 32], u8), String> {
        let r = support::simulate(&self.net, self.oracle, "latest", arrival().to_vec());
        if r.status != ReceiptStatus::Success {
            return Err(support::error_name(
                &self.oracle_package,
                Some(&self.oracle),
                &r,
            ));
        }
        let mut reader = AceReader::new(&r.return_data);
        reader.u128().unwrap();
        let value_hash = reader.array().unwrap();
        let agreeing = reader.u8().unwrap();
        reader.u64().unwrap();
        reader.finish().unwrap();
        Ok((value_hash, agreeing))
    }

    // ---- the deal ----

    fn condition_args(&self, min_providers: u8) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.oracle.to_bytes())
            .hash(&arrival())
            .variant(HASH_EQUALS)
            .u128(0)
            .hash(&arrived())
            .u8(min_providers)
            .u64(0)
            .u64(next_block_ms(&self.net) + 30 * DAY_MS)
            .nothing();
        e.finish()
    }

    fn record_id(&self, tag: &str, at: Address, creator: usize, n: u64) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(tag)
            .u32(CHAIN_ID)
            .address(&at.to_bytes())
            .address(&self.addr(creator))
            .u64(n);
        hash_of(&e.finish())
    }

    fn approve_spender(&mut self, spender: Address, amount: u128) {
        let mut e = Encoder::new();
        e.address(&spender.to_bytes()).u128(0).u128(amount);
        let note = self.note;
        World::ok(&support::call(
            &mut self.net,
            BUYER,
            note,
            "approveSpender",
            e.finish(),
        ));
    }

    fn deal(&mut self) {
        // One provider is never enough without a recorded reason.
        let single = self.condition_args(1);
        let r = support::call(
            &mut self.net,
            BUYER,
            self.payments,
            "registerAttestationCondition",
            single,
        );
        World::refused(
            &r,
            self.payments,
            &self.payments_package,
            "SingleSourceUnjustified",
        );
        let args = self.condition_args(2);
        World::ok(&support::call(
            &mut self.net,
            BUYER,
            self.payments,
            "registerAttestationCondition",
            args,
        ));
        self.condition = self.record_id("abs008.condition", self.payments, BUYER, 1);

        // The escrow and the payment ids are known before either exists, so the agent is
        // deployed first and bound to them for good.
        self.escrow_id = self.record_id("abs007.escrow", self.escrow, BUYER, 1);
        self.payment_id = self.record_id("abs008.payment", self.payments, BUYER, 1);
        let mut e = Encoder::new();
        e.address(&self.escrow.to_bytes())
            .address(&self.payments.to_bytes())
            .hash(&self.escrow_id)
            .u8(0)
            .hash(&self.payment_id);
        let (agent, agent_package) = support::deploy(&mut self.net, AGENT, e.finish()).unwrap();
        self.agent = agent;
        self.agent_package = agent_package;

        // The deposit: one milestone, the agent its inspector, the bill of lading its reference.
        self.approve_spender(self.escrow, DEPOSIT);
        let now = next_block_ms(&self.net);
        let mut t = Encoder::new();
        t.address(&self.addr(BUYER)).address(&self.addr(SELLER));
        t.nothing().nothing().nothing();
        t.variant(NOTE).address(&self.note.to_bytes());
        t.count(1)
            .u128(DEPOSIT)
            .some()
            .address(&agent.to_bytes())
            .some();
        reference(&mut t, 21);
        t.u64(now + 7 * DAY_MS)
            .u64(now + 60 * DAY_MS)
            .boolean(false)
            .boolean(true)
            .variant(0)
            .nothing();
        World::ok(&support::call(
            &mut self.net,
            BUYER,
            self.escrow,
            "createEscrow",
            t.finish(),
        ));
        let id = self.escrow_id;
        World::ok(&support::call(
            &mut self.net,
            BUYER,
            self.escrow,
            "fund",
            cat(&[&id, &DEPOSIT.to_le_bytes()]),
        ));

        // The balance, locked under the arrival condition for the seller.
        self.approve_spender(self.payments, BALANCE);
        let mut p = Encoder::new();
        p.address(&self.addr(SELLER))
            .variant(NOTE)
            .address(&self.note.to_bytes())
            .u128(BALANCE)
            .hash(&self.condition)
            .u64(next_block_ms(&self.net) + 10 * DAY_MS)
            .nothing();
        World::ok(&support::call(
            &mut self.net,
            BUYER,
            self.payments,
            "createPayment",
            p.finish(),
        ));

        // The seller accepts once the milestone names the agent and the payment is locked.
        World::ok(&support::call(
            &mut self.net,
            SELLER,
            self.escrow,
            "accept",
            id.to_vec(),
        ));
        assert_eq!(self.escrow_state(), ACTIVE);
        assert_eq!(self.milestone_state(), OPEN);
        assert_eq!(self.payment_state(), LOCKED);
        assert_eq!(
            self.note_of(&self.addr(BUYER)),
            1_000 * UNIT - DEPOSIT - BALANCE
        );
        assert_eq!(self.note_of(&self.escrow.to_bytes()), DEPOSIT);
        assert_eq!(self.note_of(&self.payments.to_bytes()), BALANCE);
    }

    fn release(&mut self, from: usize) -> Receipt {
        let agent = self.agent;
        support::call(&mut self.net, from, agent, "release", Vec::new())
    }

    fn escrow_state(&self) -> u16 {
        last_u16(&support::view(
            &self.net,
            self.escrow,
            "escrowOf",
            self.escrow_id.to_vec(),
        ))
    }

    fn milestone_state(&self) -> u16 {
        last_u16(&support::view(
            &self.net,
            self.escrow,
            "milestoneOf",
            cat(&[&self.escrow_id, &[0]]),
        ))
    }

    fn payment_state(&self) -> u16 {
        last_u16(&support::view(
            &self.net,
            self.payments,
            "paymentOf",
            self.payment_id.to_vec(),
        ))
    }

    fn note_of(&self, who: &[u8; 20]) -> u128 {
        u128::from_le_bytes(
            support::view(&self.net, self.note, "balanceOf", who.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn owed_to_seller(&self) -> u128 {
        let mut asset = Encoder::new();
        asset.variant(NOTE).address(&self.note.to_bytes());
        u128::from_le_bytes(
            support::view(
                &self.net,
                self.escrow,
                "owedOf",
                cat(&[&self.addr(SELLER), &asset.finish()]),
            )
            .try_into()
            .unwrap(),
        )
    }

    fn payments_call(&mut self, from: usize, routine: &str) -> Receipt {
        let (at, id) = (self.payments, self.payment_id);
        support::call(&mut self.net, from, at, routine, id.to_vec())
    }

    /// Nothing has moved: the deposit is escrowed, the balance locked.
    fn nothing_released(&self) {
        assert_eq!(self.milestone_state(), OPEN);
        assert_eq!(self.payment_state(), LOCKED);
        assert_eq!(self.owed_to_seller(), 0);
        assert_eq!(self.note_of(&self.addr(SELLER)), 0);
    }

    fn release_refused_by_the_condition(&mut self) {
        let r = self.release(OUTSIDER);
        let (at, package) = (self.payments, self.payments_package.clone());
        World::refused_inside(&r, at, &package, "ConditionNotMet");
        self.nothing_released();
    }
}

#[test]
fn s8_an_arrival_attested_by_two_of_three_providers_releases_the_escrow_and_the_balance() {
    let mut w = World::new();
    let (payments, payments_package) = (w.payments, w.payments_package.clone());
    let (escrow, escrow_package) = (w.escrow, w.escrow_package.clone());

    // Before any attestation: nothing may be released or paid.
    assert_eq!(w.latest(), Err("QuorumNotMet".to_owned()));
    w.release_refused_by_the_condition();
    let r = w.payments_call(OUTSIDER, "evaluate");
    World::refused(&r, payments, &payments_package, "ConditionNotMet");
    let r = w.payments_call(SELLER, "execute");
    World::refused(&r, payments, &payments_package, "InvalidState");
    let id = w.escrow_id;
    let r = support::call(
        &mut w.net,
        SELLER,
        escrow,
        "releaseMilestone",
        cat(&[&id, &[0]]),
    );
    World::refused(&r, escrow, &escrow_package, "Unauthorized");

    // One provider's attestation is not enough.
    World::ok(&w.attest(1));
    assert_eq!(w.latest(), Err("QuorumNotMet".to_owned()));
    w.release_refused_by_the_condition();

    // The second provider agrees: the condition holds and anyone may trigger the release.
    World::ok(&w.attest(2));
    assert_eq!(w.latest(), Ok((arrived(), 2)));
    // Once it holds, the buyer can no longer cancel the balance.
    let r = support::call(
        &mut w.net,
        BUYER,
        payments,
        "cancel",
        cat(&[&w.payment_id, &[5; 32]]),
    );
    World::refused(&r, payments, &payments_package, "ConditionHolds");
    World::ok(&w.release(OUTSIDER));
    assert_eq!(w.payment_state(), MET);
    assert_eq!(w.milestone_state(), RELEASED);
    assert_eq!(w.escrow_state(), COMPLETED);
    assert_eq!(w.owed_to_seller(), DEPOSIT);
    // Released once only.
    let r = w.release(OUTSIDER);
    World::refused_inside(&r, escrow, &escrow_package, "InvalidState");

    // The seller collects both legs.
    World::ok(&w.payments_call(OUTSIDER, "execute"));
    assert_eq!(w.payment_state(), EXECUTED);
    let mut asset = Encoder::new();
    asset.variant(NOTE).address(&w.note.to_bytes());
    World::ok(&support::call(
        &mut w.net,
        SELLER,
        escrow,
        "withdraw",
        asset.finish(),
    ));
    assert_eq!(w.owed_to_seller(), 0);
    assert_eq!(w.note_of(&w.addr(SELLER)), DEPOSIT + BALANCE);
    assert_eq!(w.note_of(&escrow.to_bytes()), 0);
    assert_eq!(w.note_of(&payments.to_bytes()), 0);
    assert_eq!(w.note_of(&w.addr(BUYER)), 1_000 * UNIT - DEPOSIT - BALANCE);
}

#[test]
fn s8_stale_attestations_and_a_revoked_provider_do_not_meet_the_condition() {
    let mut w = World::new();
    let (oracle, oracle_package) = (w.oracle, w.oracle_package.clone());

    // Two agreeing attestations, then left past the feed's six-hour maximum age.
    World::ok(&w.attest(1));
    World::ok(&w.attest(2));
    assert_eq!(w.latest(), Ok((arrived(), 2)));
    w.wait(MAX_AGE_MS + HOUR_MS);
    assert_eq!(w.latest(), Err("QuorumNotMet".to_owned()));
    w.release_refused_by_the_condition();

    // Fresh attestations from the same two, but P2 is revoked before anyone releases.
    World::ok(&w.attest(1));
    World::ok(&w.attest(2));
    assert_eq!(w.latest(), Ok((arrived(), 2)));
    w.revoke(2);
    assert_eq!(w.latest(), Err("QuorumNotMet".to_owned()));
    w.release_refused_by_the_condition();
    let r = w.attest(2);
    World::refused(&r, oracle, &oracle_package, "ProviderNotActive");

    // The third provider makes two of three again.
    World::ok(&w.attest(3));
    assert_eq!(w.latest(), Ok((arrived(), 2)));
    World::ok(&w.release(SELLER));
    assert_eq!(w.payment_state(), MET);
    assert_eq!(w.milestone_state(), RELEASED);
    assert_eq!(w.owed_to_seller(), DEPOSIT);
}
