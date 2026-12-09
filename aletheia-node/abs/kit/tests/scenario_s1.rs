//! Integration scenario S1, AEY issuance and transfer (ABS-001, ABS-002, ABS-006): an issuance
//! order is proposed, approved M-of-N and executed after its timelock in an
//! `Abs002NationalCurrency.arno` register; the monetary authority carries it out with a real
//! native `MintAuthorization` whose id is the order id; ABS-029 attestors confirm the mint and
//! the register reconciles it against the native transaction id; the treasury then pays a
//! citizen, and the citizen pays a merchant, through an `Abs006Payments.arno` contract. A
//! payment contract given the issuer role tries to issue, through ABS-002 and through an
//! `Abs001FungibleAsset.arno` asset, and fails. Every contract is compiled by the real compiler
//! and driven by signed transactions on a devnet running protocol version 4 with a monetary
//! authority in its genesis. Accounts, keys and sources are synthetic.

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
use aletheia_core::monetary::{Attachment, ContractCall, IndexedSignature, MintAuthorization};
use aletheia_core::{AceReader, Address, AssetId, ErrorCode, Hash32, Payload};
use aletheia_crypto::{Ed25519SigningKey, Secret};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const PROPOSER: usize = 4;
const APPROVER_A: usize = 5;
const APPROVER_B: usize = 6;
const APPROVER_C: usize = 7;
const EXECUTOR: usize = 8;
const TREASURY: usize = 9;
const CITIZEN: usize = 10;
const MERCHANT: usize = 11;
const COLLECTOR: usize = 12;
const RELAYER: usize = 13;
/// Issuers of the ABS-001 note are accounts I1 .. I1 + 2.
const I1: usize = 14;
const ACCOUNTS: usize = 17;

const WINDOW: u64 = 20;
const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 86_400_000;
const ONE_AEY: u128 = 1_000_000_000_000_000_000;
const TIMELOCK: u64 = DAY_MS;
const CEILING: u128 = 1_000 * ONE_AEY;
const FEE_BPS: u16 = 50;
const ISSUED: u128 = 500 * ONE_AEY;
const TO_CITIZEN: u128 = 200 * ONE_AEY;
const TO_MERCHANT: u128 = 30 * ONE_AEY;

const ISSUE: u16 = 0;
const PROPOSED: u16 = 0;
const APPROVED: u16 = 1;
const EXECUTED: u16 = 2;
const SETTLED: u16 = 3;
const PAYMENT_SETTLED: u16 = 1;
const THRESHOLD_AGGREGATION: u16 = 2;

const REGISTER_SOURCE: &str =
    "contracts/standards/abs-002-national-currency/Abs002NationalCurrency.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const ORACLE_SOURCE: &str =
    "contracts/standards/abs-029-oracle-attestation/Abs029OracleAttestation.arno";
const PAYMENTS_SOURCE: &str = "contracts/standards/abs-006-universal-payment/Abs006Payments.arno";
const NOTE_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";

/// A merchant's point-of-sale contract that also tries to create money: once through the
/// ABS-002 register, once through an ABS-001 asset. NON-PRODUCTION: the attacker in S1.
const TILL: &str = r"
contract MerchantTill {
    version 0.2;
    uses Auth, Contracts;

    record Reference {
        Hash digest;
        Text max 200 uri;
        Text max 64 schema;
    }

    record Issuance {
        Address recipient;
        UInt128 amount;
        Hash ref;
        Reference basis;
    }

    interface Register {
        function executeOrder(Signer caller, Hash id);
    }

    interface Note {
        function issue(Signer caller, Issuance i, Hash reference);
    }

    constructor(Signer caller) {
    }

    public function issueCurrency(Signer caller, Address register, Hash id) calls contracts {
        Register(register).executeOrder(id);
    }

    public function issueNotes(Signer caller, Address note, Issuance i, Hash reference)
        calls contracts
    {
        Note(note).issue(i, reference);
    }
}
";

fn role(name: &str) -> [u8; 32] {
    blake3_text(&format!("abs.role.monetary.{name}"))
}

fn settlement_topic() -> [u8; 32] {
    blake3_text("abs.topic.monetary.aey-settlement")
}

fn key(seed: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([seed; 32]))
}

/// The monetary authority's native keys, 2 of 3.
fn authority_key(i: u8) -> Ed25519SigningKey {
    key(50 + i)
}

/// The ABS-029 providers' keys.
fn provider_key(n: u8) -> Ed25519SigningKey {
    key(0x60 + n)
}

fn hex_keys(keys: impl Iterator<Item = Ed25519SigningKey>) -> String {
    keys.map(|k| {
        format!(
            "\"{}\"",
            aletheia_core::base16::encode(&k.public_key().to_bytes())
        )
    })
    .collect::<Vec<_>>()
    .join(", ")
}

/// The genesis monetary section: a 2-of-3 authority, room for the scenario's issuance, and no
/// native reserve-ratio check (ABS-002's own reserve check is not configured in S1 either).
fn monetary_genesis() -> String {
    let capacity = u128::try_from(ACCOUNTS).unwrap() * 100 * ONE_AEY + 10_000 * ONE_AEY;
    format!(
        "\n[monetary]\nauthority_keys = [{}]\nauthority_threshold = 2\nredemption_agents = [{}]\nattestors = [{}]\nattestor_threshold = 2\nattestor_threshold_large_deviation = 3\nmax_deviation_bps = 1000\nmax_attestation_age_slots = 20\nreserve_feed_id = 1\nenforce_reserve_ratio = false\nmin_reserve_ratio_bps = 10000\naey_authorized_capacity = \"{capacity}\"\naey_epoch_issuance_cap = \"{CEILING}\"\n",
        hex_keys((0..3).map(authority_key)),
        hex_keys((0..1).map(|i| key(60 + i))),
        hex_keys((0..3).map(|i| key(70 + i))),
    )
}

fn addresses_into(e: &mut Encoder, list: &[[u8; 20]]) {
    e.count(list.len());
    for a in list {
        e.address(a);
    }
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://law.example/{n}"))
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

fn ok(r: &Receipt) {
    assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
}

/// The error a called contract raised under a calling contract (ADR-081).
fn refused_below(r: &Receipt, at: Address, package: &Package, error: &str) {
    assert_eq!(r.error(), Some(ErrorCode::VmCallFailed), "{r:?}");
    let refusal = Refusal::decode(&r.return_data).unwrap();
    assert_eq!(refusal.contract, at.to_bytes());
    assert_eq!(refusal.error(package).unwrap().name, error);
    assert!(r.events.is_empty());
}

#[derive(Debug)]
struct Order {
    amount: u128,
    account: [u8; 20],
    approvals: u8,
    status: u16,
    native_tx: [u8; 32],
}

fn decode_order(bytes: &[u8]) -> Order {
    let mut r = AceReader::new(bytes);
    let _id: [u8; 32] = r.array().unwrap();
    let _kind = r.u16().unwrap();
    let amount = r.u128().unwrap();
    let account = r.array().unwrap();
    let _basis: [u8; 32] = r.array().unwrap();
    let _proposer: [u8; 20] = r.array().unwrap();
    let _created = r.u64().unwrap();
    let _expires = r.u64().unwrap();
    let _needed = r.u8().unwrap();
    let approvals = r.u8().unwrap();
    let _timelock = r.u64().unwrap();
    let _ready = r.u64().unwrap();
    let status = r.u16().unwrap();
    let _executed_at = r.u64().unwrap();
    let native_tx = r.array().unwrap();
    r.finish().unwrap();
    Order {
        amount,
        account,
        approvals,
        status,
        native_tx,
    }
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    register: Address,
    register_package: Package,
    oracle: Address,
    payments: Address,
    payments_package: Package,
    note: Address,
    note_package: Package,
    till: Address,
    providers: [[u8; 32]; 2],
    opening: u128,
    nonces: [u64; 3],
    reference: u8,
}

/// Carries out an M-of-N change on an ABS registry run by G1, G2 and G3 at epoch 1.
fn by_registrars(net: &mut Devnet, at: Address, kind: &str, routine: &str, params: &[u8], n: u8) {
    let reference = [0xE0 + n; 32];
    let mut a = Encoder::new();
    a.text(kind)
        .u32(CHAIN_ID)
        .address(&at.to_bytes())
        .u64(1)
        .hash(&hash_of(params))
        .hash(&reference);
    let action = hash_of(&a.finish());
    for who in [G1, G2] {
        ok(&support::call(net, who, at, "approve", action.to_vec()));
    }
    ok(&support::call(
        net,
        G3,
        at,
        routine,
        cat(&[params, &reference]),
    ));
}

fn aey_issued_total(net: &Devnet) -> u128 {
    net.records()
        .supply_ledger(&net.view(), AssetId::AEY)
        .unwrap()
        .unwrap()
        .issued_total
}

fn world() -> World {
    let mut net = support::upgraded_with_genesis(ACCOUNTS, &monetary_genesis());
    let governors: Vec<[u8; 20]> = [G1, G2, G3]
        .iter()
        .map(|i| net.address(*i).to_bytes())
        .collect();

    // ABS-014: the registry and the monetary authority, whose representatives hold the
    // monetary roles. The merchant's till is (wrongly) named an issuer there too.
    let mut registrars = Encoder::new();
    addresses_into(&mut registrars, &governors);
    registrars.u8(2).u64(WINDOW).u64(12);
    let (registry, _) = support::deploy(
        &mut net,
        &support::source(REGISTRY_SOURCE),
        registrars.finish(),
    )
    .unwrap();
    let (till, _) = support::deploy(&mut net, TILL, Vec::new()).unwrap();
    let mut e = Encoder::new();
    e.text("Aletheia Monetary Authority")
        .text("AMA")
        .variant(0)
        .nothing();
    cite(&mut e, 80);
    e.count(1).fixed(&[31; 32]).u8(1);
    let reps: Vec<([u8; 20], [u8; 32])> = vec![
        (
            net.address(G1).to_bytes(),
            blake3_text("abs.role.institution.keys"),
        ),
        (net.address(PROPOSER).to_bytes(), role("proposer")),
        (net.address(APPROVER_A).to_bytes(), role("approver")),
        (net.address(APPROVER_B).to_bytes(), role("approver")),
        (net.address(APPROVER_C).to_bytes(), role("approver")),
        (net.address(EXECUTOR).to_bytes(), role("issuer")),
        (till.to_bytes(), role("issuer")),
    ];
    e.count(reps.len());
    for (account, role) in &reps {
        e.address(account).hash(role).u64(0).nothing();
    }
    by_registrars(
        &mut net,
        registry,
        "abs014.register",
        "register",
        &e.finish(),
        1,
    );
    let authority: [u8; 32] = support::view(
        &net,
        registry,
        "institutionId",
        Encoder::new().text("AMA").finish(),
    )
    .try_into()
    .unwrap();

    // ABS-029: two providers and the settlement feed, 2 of 2.
    let mut o = Encoder::new();
    addresses_into(&mut o, &governors);
    o.u8(2).u64(WINDOW).address(&registry.to_bytes());
    let (oracle, _) =
        support::deploy(&mut net, &support::source(ORACLE_SOURCE), o.finish()).unwrap();
    let mut providers = [[0u8; 32]; 2];
    for n in 1..=2u8 {
        let code = format!("ATT{n}");
        let mut r = Encoder::new();
        r.text(&code).nothing();
        r.count(1).fixed(&provider_key(n).public_key().to_bytes());
        r.count(1).hash(&settlement_topic());
        r.nothing();
        cite(&mut r, 90);
        by_registrars(
            &mut net,
            oracle,
            "abs029.registerProvider",
            "registerProvider",
            &r.finish(),
            n,
        );
        providers[usize::from(n) - 1] = support::view(
            &net,
            oracle,
            "providerId",
            Encoder::new().text(&code).finish(),
        )
        .try_into()
        .unwrap();
    }
    let mut f = Encoder::new();
    f.hash(&settlement_topic())
        .count(2)
        .hash(&providers[0])
        .hash(&providers[1]);
    f.u8(2)
        .u64(HOUR_MS)
        .variant(THRESHOLD_AGGREGATION)
        .boolean(false);
    cite(&mut f, 91);
    by_registrars(
        &mut net,
        oracle,
        "abs029.configureFeed",
        "configureFeed",
        &f.finish(),
        3,
    );

    // ABS-002: the register opens at the native AEY supply of genesis, with the treasury
    // listed and a 2-of-3 approval, one-day timelock policy.
    let opening = aey_issued_total(&net);
    let mut r = Encoder::new();
    addresses_into(&mut r, &governors);
    r.u8(2).u64(WINDOW);
    r.address(&registry.to_bytes())
        .hash(&authority)
        .address(&oracle.to_bytes())
        .hash(&settlement_topic());
    r.u8(2).u64(TIMELOCK).u64(10 * DAY_MS);
    r.some().u128(CEILING).u64(30 * DAY_MS);
    cite(&mut r, 61);
    addresses_into(&mut r, &[net.address(TREASURY).to_bytes()]);
    r.u128(opening)
        .hash(&[62; 32])
        .text("https://law.example/opening")
        .text("abs.source/v1");
    let (register, register_package) =
        support::deploy(&mut net, &support::source(REGISTER_SOURCE), r.finish()).unwrap();

    // ABS-006: the payment contract, a fixed 0.5% fee to the collector.
    let mut p = Encoder::new();
    p.text("Aletheia Pay")
        .u16(FEE_BPS)
        .address(&net.address(COLLECTOR).to_bytes());
    let (payments, payments_package) =
        support::deploy(&mut net, &support::source(PAYMENTS_SOURCE), p.finish()).unwrap();

    // ABS-001: a treasury note with its own governors and issuers; the treasury holds 1,000.
    let mut n = Encoder::new();
    n.text("Aletheia Treasury Note").text("ATN").u8(6).nothing();
    n.boolean(true).boolean(false).boolean(true).boolean(true);
    n.nothing();
    addresses_into(&mut n, &governors);
    n.u8(2);
    let issuers: Vec<[u8; 20]> = (I1..I1 + 3).map(|i| net.address(i).to_bytes()).collect();
    addresses_into(&mut n, &issuers);
    n.u8(2).u64(WINDOW).u64(7 * DAY_MS);
    n.count(1)
        .address(&net.address(TREASURY).to_bytes())
        .u128(1_000_000_000);
    n.nothing();
    let (note, note_package) =
        support::deploy(&mut net, &support::source(NOTE_SOURCE), n.finish()).unwrap();

    World {
        net,
        register,
        register_package,
        oracle,
        payments,
        payments_package,
        note,
        note_package,
        till,
        providers,
        opening,
        nonces: [0; 3],
        reference: 0,
    }
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn now(&self) -> u64 {
        next_block_ms(&self.net)
    }

    fn skip(&mut self, ms: u64) {
        self.net.skip_slots(ms / SLOT_MS);
    }

    fn aey(&self, i: usize) -> u128 {
        self.net
            .balance(&self.net.address(i), AssetId::AEY)
            .available
    }

    fn register_call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.register;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn register_view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.register, routine, args)
    }

    fn register_refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.register_package, Some(&self.register), r),
            error,
            "{r:?}"
        );
    }

    fn order(&self, id: &[u8; 32]) -> Order {
        decode_order(&self.register_view("order", id.to_vec()))
    }

    fn outstanding(&self) -> u128 {
        u128::from_le_bytes(
            self.register_view("outstanding", Vec::new())
                .try_into()
                .unwrap(),
        )
    }

    /// The proposer orders `amount` of AEY issued to the treasury; the order id.
    fn propose(&mut self, amount: u128) -> [u8; 32] {
        let next = self.register_view("nextSerial", Vec::new());
        let id: [u8; 32] = self.register_view("orderId", next).try_into().unwrap();
        let mut q = Encoder::new();
        q.variant(ISSUE).u128(amount).address(&self.addr(TREASURY));
        cite(&mut q, 63);
        q.u64(self.now() + 5 * DAY_MS);
        ok(&self.register_call(PROPOSER, "createOrder", q.finish()));
        id
    }

    /// The monetary authority mints natively for order `id`, signed by authority keys
    /// `signers`; the receipt and the native transaction id.
    fn mint(&mut self, id: &[u8; 32], amount: u128, signers: &[u8]) -> (Receipt, [u8; 32]) {
        let mut authorization = MintAuthorization {
            authorization_id: Hash32::from_bytes(*id),
            asset: AssetId::AEY,
            amount,
            destination: self.net.address(TREASURY),
            reserve_ref: Hash32::from_bytes([63; 32]),
            valid_until_epoch: 1_000_000,
            signatures: Vec::new(),
        };
        let digest = authorization.digest(&self.net.network);
        authorization.signatures = signers
            .iter()
            .map(|i| IndexedSignature {
                index: *i,
                signature: authority_key(*i).sign(&digest).to_bytes(),
            })
            .collect();
        support::submit_with_id(
            &mut self.net,
            EXECUTOR,
            Payload::Mint(Box::new(authorization)),
        )
    }

    /// Both providers attest, on the settlement feed, that native transaction `native` carried
    /// out order `id` for `amount`.
    fn attest_settlement(&mut self, id: &[u8; 32], native: &[u8; 32], amount: u128) {
        let value_hash: [u8; 32] = self
            .register_view("settlementHash", cat(&[id, native]))
            .try_into()
            .unwrap();
        for n in 1..=2u8 {
            self.nonces[usize::from(n)] += 1;
            let now = self.now();
            let mut body = Encoder::new();
            body.hash(&self.providers[usize::from(n) - 1])
                .hash(&settlement_topic())
                .u128(amount)
                .hash(&value_hash);
            cite(&mut body, 92);
            body.u64(now - 1)
                .u64(now + HOUR_MS)
                .nothing()
                .u64(self.nonces[usize::from(n)]);
            let body = body.finish();
            let mut d = Encoder::new();
            d.text("abs029.submit")
                .u32(CHAIN_ID)
                .address(&self.oracle.to_bytes())
                .raw(&body);
            let digest = hash_of(&d.finish());
            let signature = provider_key(n).sign(&Hash32::from_bytes(digest)).to_bytes();
            let mut s = Encoder::new();
            s.raw(&body).u8(1).fixed(&signature);
            let oracle = self.oracle;
            ok(&support::call(
                &mut self.net,
                RELAYER,
                oracle,
                "submitAttestation",
                s.finish(),
            ));
        }
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        [0x5A ^ self.reference; 32]
    }

    /// `from` pays `amount` of AEY to `payee` through ABS-006 under `reference`.
    fn pay_aey(
        &mut self,
        from: usize,
        payee: usize,
        amount: u128,
        reference: &[u8; 32],
    ) -> Receipt {
        let mut o = Encoder::new();
        o.address(&self.addr(payee))
            .variant(0)
            .address(&[0; 20])
            .hash(&[0; 32])
            .u128(amount)
            .hash(reference)
            .nothing()
            .boolean(false);
        let at = self.payments;
        support::submit(
            &mut self.net,
            from,
            Payload::ContractCall(Box::new(ContractCall {
                contract: at,
                routine: "payAey".to_owned(),
                args: o.finish(),
                attach: Some(Attachment {
                    asset: AssetId::AEY,
                    amount,
                }),
            })),
        )
    }

    fn payment_status(&self, payer: usize, reference: &[u8; 32]) -> u16 {
        let id = support::view(
            &self.net,
            self.payments,
            "paymentIdOf",
            cat(&[&self.addr(payer), reference]),
        );
        let record = support::view(&self.net, self.payments, "paymentOf", id);
        // payer, payee, asset (kind, contract, class), amount, fee, reference, no memo, status.
        assert_eq!(&record[..20], &self.addr(payer));
        assert_eq!(record[158], 0, "no memo");
        u16::from_le_bytes(record[159..161].try_into().unwrap())
    }
}

fn fee_of(amount: u128) -> u128 {
    amount * u128::from(FEE_BPS) / 10_000
}

// ---------------------------------------------------------------- the scenario

#[test]
fn s1_aey_is_ordered_minted_natively_reconciled_and_paid_onward() {
    let mut w = world();
    assert_eq!(w.outstanding(), w.opening);

    // Proposed by one officer, approved by two others of three.
    let id = w.propose(ISSUED);
    assert_eq!(w.order(&id).status, PROPOSED);
    ok(&w.register_call(APPROVER_A, "approve", id.to_vec()));

    // Negative: execution below the threshold.
    let r = w.register_call(EXECUTOR, "executeOrder", id.to_vec());
    w.register_refused(&r, "InvalidState");
    ok(&w.register_call(APPROVER_C, "approve", id.to_vec()));
    let o = w.order(&id);
    assert_eq!((o.status, o.approvals), (APPROVED, 2));

    // Negative: execution before the timelock has run.
    let r = w.register_call(EXECUTOR, "executeOrder", id.to_vec());
    w.register_refused(&r, "TimelockActive");
    w.skip(TIMELOCK);
    let r = w.register_call(EXECUTOR, "executeOrder", id.to_vec());
    ok(&r);
    let executed = event_named(&r, "IssuanceOrderExecuted");
    assert_eq!(executed.len(), 1);
    assert_eq!(&executed[0][10..42], &id);
    let o = w.order(&id);
    assert_eq!(
        (o.status, o.amount, o.account),
        (EXECUTED, ISSUED, w.addr(TREASURY))
    );

    // Negative: the same order executed a second time.
    let r = w.register_call(EXECUTOR, "executeOrder", id.to_vec());
    w.register_refused(&r, "InvalidState");

    // The authority mints natively under the order id: one key is not enough, two are.
    let treasury0 = w.aey(TREASURY);
    let (r, _) = w.mint(&id, ISSUED, &[0]);
    assert_eq!(r.status, ReceiptStatus::FailedExecution, "{r:?}");
    assert_eq!(w.aey(TREASURY), treasury0);
    let (r, native) = w.mint(&id, ISSUED, &[0, 2]);
    ok(&r);
    assert_eq!(w.aey(TREASURY), treasury0 + ISSUED);
    assert_eq!(aey_issued_total(&w.net), w.opening + ISSUED);
    // The native authorization, like the order, is used once.
    let (r, _) = w.mint(&id, ISSUED, &[1, 2]);
    assert_eq!(
        r.error(),
        Some(ErrorCode::MintAuthorizationConsumed),
        "{r:?}"
    );
    assert_eq!(w.aey(TREASURY), treasury0 + ISSUED);

    // The attestors confirm the mint; anyone reconciles it against the native transaction.
    assert_eq!(
        w.outstanding(),
        w.opening,
        "outstanding moves at settlement"
    );
    w.attest_settlement(&id, &native, ISSUED);
    let r = w.register_call(RELAYER, "reconcile", cat(&[&id, &native]));
    ok(&r);
    assert_eq!(event_named(&r, "IssuanceOrderReconciled").len(), 1);
    let o = w.order(&id);
    assert_eq!((o.status, o.native_tx), (SETTLED, native));
    assert_eq!(w.register_view("isNativeTxUsed", native.to_vec()), vec![1]);
    // The register and the native ledger agree on AEY outstanding.
    assert_eq!(w.outstanding(), aey_issued_total(&w.net));
    assert_eq!(w.outstanding(), w.opening + ISSUED);

    // The treasury pays a citizen through ABS-006.
    let (citizen0, collector0) = (w.aey(CITIZEN), w.aey(COLLECTOR));
    let to_citizen = w.next_reference();
    let r = w.pay_aey(TREASURY, CITIZEN, TO_CITIZEN, &to_citizen);
    ok(&r);
    assert_eq!(event_named(&r, "PaymentSettled").len(), 1);
    assert_eq!(w.aey(TREASURY), treasury0 + ISSUED - TO_CITIZEN);
    assert_eq!(w.aey(CITIZEN), citizen0 + TO_CITIZEN - fee_of(TO_CITIZEN));
    assert_eq!(w.payment_status(TREASURY, &to_citizen), PAYMENT_SETTLED);

    // The citizen pays a merchant with a reference of the citizen's own.
    let (citizen1, merchant0) = (w.aey(CITIZEN), w.aey(MERCHANT));
    let invoice = w.next_reference();
    let r = w.pay_aey(CITIZEN, MERCHANT, TO_MERCHANT, &invoice);
    ok(&r);
    let settled = event_named(&r, "PaymentSettled");
    assert_eq!(&settled[0][70..90], &w.addr(CITIZEN));
    assert_eq!(&settled[0][90..110], &w.addr(MERCHANT));
    assert_eq!(&settled[0][196..228], &invoice);
    assert_eq!(w.aey(CITIZEN), citizen1 - TO_MERCHANT);
    assert_eq!(
        w.aey(MERCHANT),
        merchant0 + TO_MERCHANT - fee_of(TO_MERCHANT)
    );

    // Negative: the same payment reference a second time moves nothing.
    let r = w.pay_aey(CITIZEN, MERCHANT, TO_MERCHANT, &invoice);
    assert_eq!(
        support::error_name(&w.payments_package, Some(&w.payments), &r),
        "Replay"
    );
    assert!(r.events.is_empty());
    assert_eq!(w.aey(CITIZEN), citizen1 - TO_MERCHANT);
    assert_eq!(
        w.aey(MERCHANT),
        merchant0 + TO_MERCHANT - fee_of(TO_MERCHANT)
    );

    // Every unit is accounted for: the payment contract holds nothing, the collector holds the
    // fees, and the payments created no AEY.
    assert_eq!(w.net.balance(&w.payments, AssetId::AEY).available, 0);
    assert_eq!(
        w.aey(COLLECTOR),
        collector0 + fee_of(TO_CITIZEN) + fee_of(TO_MERCHANT)
    );
    assert_eq!(aey_issued_total(&w.net), w.opening + ISSUED);
    assert_eq!(w.outstanding(), w.opening + ISSUED);
}

#[test]
fn s1_a_payment_contract_holding_the_issuer_role_cannot_issue() {
    let mut w = world();
    let id = w.propose(ISSUED);
    for who in [APPROVER_A, APPROVER_B] {
        ok(&w.register_call(who, "approve", id.to_vec()));
    }
    w.skip(TIMELOCK);

    // Through ABS-002: the till holds the issuer role in ABS-014, but it is a contract and is
    // not listed as monetary infrastructure (INV-11).
    let till = w.till;
    let register = w.register;
    let r = support::call(
        &mut w.net,
        MERCHANT,
        till,
        "issueCurrency",
        cat(&[&register.to_bytes(), &id]),
    );
    refused_below(&r, register, &w.register_package, "InfrastructureNotListed");
    assert_eq!(w.order(&id).status, APPROVED);

    // Through ABS-001: the till is not one of the note's issuers.
    let mut i = Encoder::new();
    i.address(&w.addr(MERCHANT)).u128(1_000_000).hash(&[7; 32]);
    cite(&mut i, 64);
    let note = w.note;
    let r = support::call(
        &mut w.net,
        MERCHANT,
        till,
        "issueNotes",
        cat(&[&note.to_bytes(), &i.finish(), &[0x77; 32]]),
    );
    refused_below(&r, note, &w.note_package, "Unauthorized");
    let merchant_notes = support::view(&w.net, note, "balanceOf", w.addr(MERCHANT).to_vec());
    assert_eq!(merchant_notes, 0u128.to_le_bytes());

    // Nothing was created anywhere; the order is still the authority's to execute.
    assert_eq!(aey_issued_total(&w.net), w.opening);
    assert_eq!(w.outstanding(), w.opening);
    ok(&w.register_call(EXECUTOR, "executeOrder", id.to_vec()));
}
