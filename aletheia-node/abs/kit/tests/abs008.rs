//! ABS-008 Conditional Payment, end to end: `Abs008ConditionalPayment.arno` with an ABS-029
//! oracle (three providers signing attestations, an ABS-014 registry behind it) and an ABS-001
//! asset, all compiled by the real compiler and driven by signed transactions on a devnet
//! running protocol version 4. Providers, keys, topics and observations are synthetic. Test
//! names map to the conformance requirements in docs/abs/standards/ABS-008.md.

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
use aletheia_core::monetary::{Attachment, ContractCall};
use aletheia_core::{Address, AssetId, Hash32, Payload};
use aletheia_crypto::{Ed25519SigningKey, Secret};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, ONE_AEY, ONE_ALNT, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

type RuleEdit = Box<dyn Fn(&mut Rule)>;
type TermsEdit = Box<dyn Fn(&mut Terms)>;

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const RELAYER: usize = 4;
const PAYER: usize = 5;
const PAYEE: usize = 6;
const AP1: usize = 7;
const AP2: usize = 8;
const AP3: usize = 9;
const OUTSIDER: usize = 10;
const I1: usize = 11;
const I2: usize = 12;
const I3: usize = 13;
const ACCOUNTS: usize = 14;

const WINDOW: u64 = 20;
const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 86_400_000;
const UNIT: u128 = 1_000_000;

const ATTESTATION: u16 = 0;
const TIME: u16 = 1;
const APPROVAL: u16 = 2;
const COMPOSITE: u16 = 3;

const HASH_EQUALS: u16 = 0;
const AT_LEAST: u16 = 1;
const AT_MOST: u16 = 2;

const MEDIAN: u16 = 0;
const THRESHOLD: u16 = 2;

const LOCKED: u16 = 0;
const MET: u16 = 1;
const EXECUTED: u16 = 2;
const CANCELLED: u16 = 3;
const LAPSED: u16 = 4;

const PAYMENTS_SOURCE: &str =
    "contracts/standards/abs-008-conditional-payment/Abs008ConditionalPayment.arno";
const ORACLE_SOURCE: &str =
    "contracts/standards/abs-029-oracle-attestation/Abs029OracleAttestation.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const FUND_SOURCE: &str = "contracts/standards/abs-001-fungible-asset/Abs001FungibleAsset.arno";

fn arrival() -> [u8; 32] {
    blake3_text("abs.topic.trade.arrival.bl-2026-0042")
}

fn rate() -> [u8; 32] {
    blake3_text("abs.topic.fx.aey-usd")
}

fn site() -> [u8; 32] {
    blake3_text("abs.topic.inspection.site-7")
}

fn arrived() -> [u8; 32] {
    blake3_text("arrived:rotterdam")
}

fn numeric(value: u128) -> [u8; 32] {
    hash_of(&value.to_le_bytes())
}

fn signer(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x40 + n; 32]))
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

fn reference(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://records.example/{n}"))
        .text("abs.source/v1");
}

fn fund_args(net: &Devnet) -> Vec<u8> {
    let mut e = Encoder::new();
    e.text("Aletheia Export Note").text("AEN").u8(6).nothing();
    e.boolean(true).boolean(false).boolean(true).boolean(true);
    e.nothing();
    members(&mut e, &[addr(net, G1), addr(net, G2), addr(net, G3)]);
    e.u8(2);
    members(&mut e, &[addr(net, I1), addr(net, I2), addr(net, I3)]);
    e.u8(2).u64(WINDOW).u64(7 * DAY_MS);
    e.count(1).address(&addr(net, PAYER)).u128(1_000 * UNIT);
    e.nothing();
    e.finish()
}

#[derive(Clone)]
struct Rule {
    oracle: [u8; 20],
    topic: [u8; 32],
    comparison: u16,
    value: u128,
    value_hash: [u8; 32],
    min_providers: u8,
    not_before: u64,
}

impl Rule {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.oracle)
            .hash(&self.topic)
            .variant(self.comparison)
            .u128(self.value)
            .hash(&self.value_hash)
            .u8(self.min_providers)
            .u64(self.not_before);
        e.finish()
    }
}

fn optional_reason(reason: Option<u8>) -> Vec<u8> {
    let mut e = Encoder::new();
    match reason {
        Some(n) => {
            e.some();
            reference(&mut e, n);
        }
        None => {
            e.nothing();
        }
    }
    e.finish()
}

#[derive(Clone, Copy)]
enum Asset {
    Aey,
    Alnt,
    Note(Address),
}

impl Asset {
    fn encode(self, e: &mut Encoder) {
        match self {
            Asset::Aey => e.variant(0).address(&[0; 20]),
            Asset::Alnt => e.variant(1).address(&[0; 20]),
            Asset::Note(at) => e.variant(2).address(&at.to_bytes()),
        };
    }
}

#[derive(Clone)]
struct Terms {
    payee: [u8; 20],
    asset: Asset,
    amount: u128,
    condition: [u8; 32],
    expires: u64,
    memo: Option<u8>,
}

impl Terms {
    fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.address(&self.payee);
        self.asset.encode(&mut e);
        e.u128(self.amount).hash(&self.condition).u64(self.expires);
        e.raw(&optional_reason(self.memo));
        e.finish()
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
    payments: Address,
    package: Package,
    oracle: Address,
    note: Address,
    providers: [[u8; 32]; 3],
    nonces: [u64; 4],
    reference: u8,
}

fn world() -> World {
    let mut net = support::upgraded(ACCOUNTS);
    let governors = [addr(&net, G1), addr(&net, G2), addr(&net, G3)];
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
    let (oracle, _) = support::deploy(
        &mut net,
        &support::source(ORACLE_SOURCE),
        oracle_args.finish(),
    )
    .unwrap();
    let (payments, package) =
        support::deploy(&mut net, &support::source(PAYMENTS_SOURCE), Vec::new()).unwrap();
    let args = fund_args(&net);
    let (note, _) = support::deploy(&mut net, &support::source(FUND_SOURCE), args).unwrap();
    let mut w = World {
        net,
        payments,
        package,
        oracle,
        note,
        providers: [[0; 32]; 3],
        nonces: [0; 4],
        reference: 0,
    };
    for n in 1..=3u8 {
        w.providers[usize::from(n - 1)] = w.provider(n);
    }
    let all = w.providers;
    w.feed(&arrival(), &all, 2, THRESHOLD, false);
    w.feed(&rate(), &all, 2, MEDIAN, false);
    w.feed(&site(), &all[..1], 1, THRESHOLD, true);
    let mut e = Encoder::new();
    e.address(&w.payments.to_bytes())
        .u128(0)
        .u128(1_000_000 * UNIT);
    let note = w.note;
    World::ok(&support::call(
        &mut w.net,
        PAYER,
        note,
        "approveSpender",
        e.finish(),
    ));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        addr(&self.net, i)
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let at = self.payments;
        support::call(&mut self.net, from, at, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.payments, routine, args)
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.payments), r),
            error,
            "{r:?}"
        );
        assert!(r.events.is_empty());
    }

    // ---- the oracle ----

    fn oracle_governed(&mut self, kind: &str, routine: &str, params: &[u8]) {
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
        World::ok(&support::call(
            &mut self.net,
            G3,
            oracle,
            routine,
            cat(&[params, &reference]),
        ));
    }

    fn provider(&mut self, n: u8) -> [u8; 32] {
        let code = format!("P{n}");
        let mut e = Encoder::new();
        e.text(&code).nothing().count(1);
        e.fixed(&signer(n).public_key().to_bytes());
        e.count(3).hash(&arrival()).hash(&rate()).hash(&site());
        e.nothing();
        reference(&mut e, 90);
        self.oracle_governed("abs029.registerProvider", "registerProvider", &e.finish());
        support::view(
            &self.net,
            self.oracle,
            "providerId",
            Encoder::new().text(&code).finish(),
        )
        .try_into()
        .unwrap()
    }

    fn feed(
        &mut self,
        t: &[u8; 32],
        providers: &[[u8; 32]],
        quorum: u8,
        aggregation: u16,
        single: bool,
    ) {
        let mut e = Encoder::new();
        e.hash(t).count(providers.len());
        for p in providers {
            e.hash(p);
        }
        e.u8(quorum)
            .u64(DAY_MS)
            .variant(aggregation)
            .boolean(single);
        reference(&mut e, 91);
        self.oracle_governed("abs029.configureFeed", "configureFeed", &e.finish());
    }

    /// Provider `n` attests `value` with `value_hash` on `topic`, observed a second ago.
    fn attest(&mut self, n: u8, topic: [u8; 32], value: u128, value_hash: [u8; 32]) {
        self.nonces[usize::from(n)] += 1;
        let now = next_block_ms(&self.net);
        let mut body = Encoder::new();
        body.hash(&self.providers[usize::from(n - 1)])
            .hash(&topic)
            .u128(value)
            .hash(&value_hash);
        reference(&mut body, n);
        body.u64(now - 1_000)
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
        let signature = signer(n).sign(&Hash32::from_bytes(digest)).to_bytes();
        let mut s = Encoder::new();
        s.raw(&body).u8(1).fixed(&signature);
        let oracle = self.oracle;
        World::ok(&support::call(
            &mut self.net,
            RELAYER,
            oracle,
            "submitAttestation",
            s.finish(),
        ));
    }

    // ---- conditions ----

    fn rule(
        &self,
        topic: [u8; 32],
        comparison: u16,
        value: u128,
        value_hash: [u8; 32],
        min: u8,
    ) -> Rule {
        Rule {
            oracle: self.oracle.to_bytes(),
            topic,
            comparison,
            value,
            value_hash,
            min_providers: min,
            not_before: 0,
        }
    }

    fn condition_id(&self, creator: usize, n: u64) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs008.condition")
            .u32(CHAIN_ID)
            .address(&self.payments.to_bytes())
            .address(&self.addr(creator))
            .u64(n);
        hash_of(&e.finish())
    }

    fn count(&self, routine: &str, who: usize) -> u64 {
        u64::from_le_bytes(
            self.view(routine, self.addr(who).to_vec())
                .try_into()
                .unwrap(),
        )
    }

    /// Registers by PAYER; returns the condition id.
    fn registered(&mut self, routine: &str, args: Vec<u8>) -> [u8; 32] {
        let n = self.count("conditionCountOf", PAYER) + 1;
        let r = self.call(PAYER, routine, args);
        World::ok(&r);
        let id = self.condition_id(PAYER, n);
        assert_eq!(&event_named(&r, "ConditionRegistered")[0][10..42], &id);
        id
    }

    fn expiry(&self) -> u64 {
        next_block_ms(&self.net) + 30 * DAY_MS
    }

    fn attestation(&mut self, rule: &Rule, reason: Option<u8>) -> [u8; 32] {
        let args = cat(&[
            &rule.encode(),
            &self.expiry().to_le_bytes(),
            &optional_reason(reason),
        ]);
        self.registered("registerAttestationCondition", args)
    }

    fn time(&mut self, after: u64) -> [u8; 32] {
        let args = cat(&[&after.to_le_bytes(), &self.expiry().to_le_bytes()]);
        self.registered("registerTimeCondition", args)
    }

    fn approval_args(&self, approvers: &[usize], threshold: u8, reason: Option<u8>) -> Vec<u8> {
        let mut e = Encoder::new();
        members(
            &mut e,
            &approvers.iter().map(|i| self.addr(*i)).collect::<Vec<_>>(),
        );
        e.u8(threshold).u64(self.expiry());
        e.raw(&optional_reason(reason));
        e.finish()
    }

    fn approval(&mut self, approvers: &[usize], threshold: u8) -> [u8; 32] {
        let args = self.approval_args(approvers, threshold, None);
        self.registered("registerApprovalCondition", args)
    }

    fn composite_args(&self, all: bool, children: &[[u8; 32]]) -> Vec<u8> {
        let mut e = Encoder::new();
        e.boolean(all).count(children.len());
        for c in children {
            e.hash(c);
        }
        e.u64(self.expiry());
        e.finish()
    }

    fn composite(&mut self, all: bool, children: &[[u8; 32]]) -> [u8; 32] {
        let args = self.composite_args(all, children);
        self.registered("registerCompositeCondition", args)
    }

    fn approve(&mut self, who: usize, condition: &[u8; 32]) -> Receipt {
        self.call(who, "approveCondition", condition.to_vec())
    }

    // ---- payments ----

    fn terms(&self, asset: Asset, amount: u128, condition: [u8; 32]) -> Terms {
        Terms {
            payee: self.addr(PAYEE),
            asset,
            amount,
            condition,
            expires: next_block_ms(&self.net) + 10 * DAY_MS,
            memo: Some(44),
        }
    }

    fn payment_id(&self, payer: usize, n: u64) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs008.payment")
            .u32(CHAIN_ID)
            .address(&self.payments.to_bytes())
            .address(&self.addr(payer))
            .u64(n);
        hash_of(&e.finish())
    }

    fn lock(&mut self, t: &Terms) -> Receipt {
        match t.asset {
            Asset::Note(_) => self.call(PAYER, "createPayment", t.encode()),
            Asset::Aey | Asset::Alnt => {
                let (routine, asset) = if matches!(t.asset, Asset::Aey) {
                    ("createPaymentAey", AssetId::AEY)
                } else {
                    ("createPaymentAlnt", AssetId::ALNT)
                };
                let at = self.payments;
                support::submit(
                    &mut self.net,
                    PAYER,
                    Payload::ContractCall(Box::new(ContractCall {
                        contract: at,
                        routine: routine.to_owned(),
                        args: t.encode(),
                        attach: Some(Attachment {
                            asset,
                            amount: t.amount,
                        }),
                    })),
                )
            }
        }
    }

    /// Locks `t` and returns the payment id.
    fn locked(&mut self, t: &Terms) -> [u8; 32] {
        let n = self.count("paymentCountOf", PAYER) + 1;
        let r = self.lock(t);
        World::ok(&r);
        let id = self.payment_id(PAYER, n);
        assert_eq!(&event_named(&r, "PaymentLocked")[0][10..42], &id);
        id
    }

    fn state(&self, id: &[u8; 32]) -> u16 {
        let p = self.view("paymentOf", id.to_vec());
        u16::from_le_bytes(p[p.len() - 2..].try_into().unwrap())
    }

    fn note_of_addr(&self, who: &[u8; 20]) -> u128 {
        u128::from_le_bytes(
            support::view(&self.net, self.note, "balanceOf", who.to_vec())
                .try_into()
                .unwrap(),
        )
    }

    fn note_of(&self, i: usize) -> u128 {
        self.note_of_addr(&self.addr(i))
    }

    fn native(&self, i: usize, asset: AssetId) -> u128 {
        self.net.balance(&self.net.address(i), asset).available
    }

    fn wait_until(&mut self, ms: u64) {
        let now = next_block_ms(&self.net);
        if ms > now {
            self.net.skip_slots((ms - now).div_ceil(SLOT_MS));
        }
    }

    fn evaluate(&mut self, id: &[u8; 32]) -> Receipt {
        self.call(OUTSIDER, "evaluate", id.to_vec())
    }
}

// ---------------------------------------------------------------- conformance

#[test]
fn c01_deploys_with_its_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 8, &Codes::load().unwrap()).is_empty());
    assert_eq!(w.view("storageLayout", Vec::new()), 1u64.to_le_bytes());
    let mut info = Encoder::new();
    info.u16(8)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 8, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert_eq!(
        w.view("conditionIdOf", cat(&[&w.addr(PAYER), &4u64.to_le_bytes()])),
        w.condition_id(PAYER, 4).to_vec()
    );
    assert_eq!(
        w.view("paymentIdOf", cat(&[&w.addr(PAYER), &4u64.to_le_bytes()])),
        w.payment_id(PAYER, 4).to_vec()
    );
}

#[test]
fn c02_conditions_are_checked_when_registered() {
    let mut w = world();
    let good = w.rule(arrival(), HASH_EQUALS, 0, arrived(), 2);
    let expiry = w.expiry();
    let attempt = |w: &mut World, rule: &Rule, expires: u64, reason: Option<u8>| {
        let args = cat(&[
            &rule.encode(),
            &expires.to_le_bytes(),
            &optional_reason(reason),
        ]);
        w.call(PAYER, "registerAttestationCondition", args)
    };
    let note = w.note.to_bytes();
    let payee = w.addr(PAYEE);
    let rule_cases: Vec<(RuleEdit, &str)> = vec![
        (Box::new(|r: &mut Rule| r.oracle = [0; 20]), "ZeroAddress"),
        (Box::new(move |r: &mut Rule| r.oracle = note), "NotAnOracle"),
        (
            Box::new(move |r: &mut Rule| r.oracle = payee),
            "NotAnOracle",
        ),
        (Box::new(|r: &mut Rule| r.topic = [0; 32]), "InvalidInput"),
        (Box::new(|r: &mut Rule| r.min_providers = 0), "InvalidInput"),
        (
            Box::new(|r: &mut Rule| r.value_hash = [0; 32]),
            "InvalidInput",
        ),
        (
            Box::new(|r: &mut Rule| r.min_providers = 1),
            "SingleSourceUnjustified",
        ),
    ];
    for (edit, wanted) in rule_cases {
        let mut rule = good.clone();
        edit(&mut rule);
        let r = attempt(&mut w, &rule, expiry, None);
        w.refused(&r, wanted);
    }
    // A reason is required for one source and refused for more.
    let r = attempt(&mut w, &good, expiry, Some(70));
    w.refused(&r, "InvalidInput");
    let now = next_block_ms(&w.net);
    let r = attempt(&mut w, &good, now - 1, None);
    w.refused(&r, "InvalidInput");
    let r = attempt(&mut w, &good, now + 3_651 * DAY_MS, None);
    w.refused(&r, "InvalidInput");
    let mut single = good.clone();
    single.min_providers = 1;
    w.attestation(&single, Some(70));
    let p = w.view("conditionOf", w.condition_id(PAYER, 1).to_vec());
    assert_eq!(u16::from_le_bytes(p[..2].try_into().unwrap()), ATTESTATION);
    assert_eq!(&p[p.len() - 32..], &[70; 32]);

    // Time.
    let r = w.call(
        PAYER,
        "registerTimeCondition",
        cat(&[&expiry.to_le_bytes(), &expiry.to_le_bytes()]),
    );
    w.refused(&r, "InvalidInput");
    // Approvals.
    for (approvers, threshold, reason, wanted) in [
        (vec![], 1u8, None, "InvalidInput"),
        (vec![AP1, AP2], 0, None, "InvalidInput"),
        (vec![AP1, AP2], 3, None, "InvalidInput"),
        (vec![AP1, AP1], 2, None, "InvalidInput"),
        (vec![AP1, AP2], 1, None, "SingleSourceUnjustified"),
        (vec![AP1, AP2], 2, Some(71), "InvalidInput"),
    ] {
        let args = w.approval_args(&approvers, threshold, reason);
        let r = w.call(PAYER, "registerApprovalCondition", args);
        w.refused(&r, wanted);
    }
    let one_of_two = {
        let args = w.approval_args(&[AP1, AP2], 1, Some(71));
        w.registered("registerApprovalCondition", args)
    };
    // Composites: 2..8 distinct, existing, non-composite children.
    let t = w.time(now);
    let args = w.composite_args(true, &[t]);
    let r = w.call(PAYER, "registerCompositeCondition", args);
    w.refused(&r, "InvalidInput");
    let args = w.composite_args(true, &[t, t]);
    let r = w.call(PAYER, "registerCompositeCondition", args);
    w.refused(&r, "InvalidInput");
    let args = w.composite_args(true, &[t, [9; 32]]);
    let r = w.call(PAYER, "registerCompositeCondition", args);
    w.refused(&r, "NotFound");
    let both = w.composite(true, &[t, one_of_two]);
    let args = w.composite_args(false, &[t, both]);
    let r = w.call(PAYER, "registerCompositeCondition", args);
    w.refused(&r, "CompositeTooDeep");
    assert_eq!(w.count("conditionCountOf", PAYER), 4);
    let p = w.view("conditionOf", both.to_vec());
    assert_eq!(u16::from_le_bytes(p[..2].try_into().unwrap()), COMPOSITE);
    let p = w.view("conditionOf", t.to_vec());
    assert_eq!(u16::from_le_bytes(p[..2].try_into().unwrap()), TIME);
    let p = w.view("conditionOf", one_of_two.to_vec());
    assert_eq!(u16::from_le_bytes(p[..2].try_into().unwrap()), APPROVAL);
}

#[test]
fn c03_a_time_condition_releases_locked_coins_once_it_holds() {
    let mut w = world();
    let after = next_block_ms(&w.net) + 2 * DAY_MS;
    let condition = w.time(after);
    let payer0 = w.native(PAYER, AssetId::AEY);
    let t = w.terms(Asset::Aey, 3 * ONE_AEY, condition);
    let id = w.locked(&t);
    assert_eq!(payer0 - w.native(PAYER, AssetId::AEY), 3 * ONE_AEY);
    assert_eq!(
        w.net.balance(&w.payments, AssetId::AEY).available,
        3 * ONE_AEY
    );
    assert_eq!(w.state(&id), LOCKED);
    let r = w.evaluate(&id);
    w.refused(&r, "ConditionNotMet");
    let r = w.call(OUTSIDER, "execute", id.to_vec());
    w.refused(&r, "InvalidState");
    // The same condition gates a second payment, which the payer cancels in time.
    let t2 = w.terms(Asset::Alnt, 500 * ONE_ALNT, condition);
    let second = w.locked(&t2);
    let r = w.call(PAYEE, "cancel", cat(&[&second, &[1; 32]]));
    w.refused(&r, "Unauthorized");
    let r = w.call(PAYER, "cancel", cat(&[&second, &[6; 32]]));
    World::ok(&r);
    assert_eq!(&event_named(&r, "PaymentCancelled")[0][70..102], &[6; 32]);
    assert_eq!(w.state(&second), CANCELLED);
    assert_eq!(w.net.balance(&w.payments, AssetId::ALNT).available, 0);
    let third = w.locked(&w.terms(Asset::Aey, ONE_AEY, condition));

    w.wait_until(after);
    // Once the condition holds the payer cannot cancel, even before anyone evaluates.
    let r = w.call(PAYER, "cancel", cat(&[&third, &[1; 32]]));
    w.refused(&r, "ConditionHolds");
    let r = w.evaluate(&id);
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "PaymentConditionMet")[0][70..102],
        &condition
    );
    assert_eq!(w.state(&id), MET);
    let r = w.call(PAYER, "cancel", cat(&[&id, &[1; 32]]));
    w.refused(&r, "InvalidState");
    let r = w.evaluate(&id);
    w.refused(&r, "InvalidState");
    let payee0 = w.native(PAYEE, AssetId::AEY);
    let r = w.call(OUTSIDER, "execute", id.to_vec());
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "PaymentExecuted")[0][70..90],
        &w.addr(PAYEE)
    );
    assert_eq!(w.native(PAYEE, AssetId::AEY), payee0 + 3 * ONE_AEY);
    assert_eq!(w.state(&id), EXECUTED);
    let r = w.call(OUTSIDER, "execute", id.to_vec());
    w.refused(&r, "InvalidState");
    assert_eq!(w.net.balance(&w.payments, AssetId::AEY).available, ONE_AEY);
}

#[test]
fn c04_attestation_conditions_need_enough_agreeing_providers() {
    let mut w = world();
    let note = Asset::Note(w.note);
    let rule = w.rule(arrival(), HASH_EQUALS, 0, arrived(), 2);
    let condition = w.attestation(&rule, None);
    let id = w.locked(&w.terms(note, 100 * UNIT, condition));
    assert_eq!(w.note_of(PAYER), 900 * UNIT);
    assert_eq!(w.note_of_addr(&w.payments.to_bytes()), 100 * UNIT);
    // No data, one provider, or two disagreeing: the feed fails and the condition does not hold.
    let r = w.evaluate(&id);
    w.refused(&r, "ConditionNotMet");
    w.attest(1, arrival(), 1, arrived());
    let r = w.evaluate(&id);
    w.refused(&r, "ConditionNotMet");
    w.attest(2, arrival(), 1, blake3_text("delayed:antwerp"));
    let r = w.evaluate(&id);
    w.refused(&r, "ConditionNotMet");
    w.attest(3, arrival(), 1, arrived());
    World::ok(&w.evaluate(&id));
    World::ok(&w.call(OUTSIDER, "execute", id.to_vec()));
    assert_eq!(w.note_of(PAYEE), 100 * UNIT);
    assert_eq!(w.note_of_addr(&w.payments.to_bytes()), 0);

    // Numeric comparisons on the median feed.
    let at_least = w.rule(rate(), AT_LEAST, 101, [0; 32], 2);
    let at_least = w.attestation(&at_least, None);
    let at_most = w.rule(rate(), AT_MOST, 101, [0; 32], 2);
    let at_most = w.attestation(&at_most, None);
    let three = w.rule(rate(), AT_MOST, 1_000, [0; 32], 3);
    let three = w.attestation(&three, None);
    let up = w.locked(&w.terms(note, UNIT, at_least));
    let down = w.locked(&w.terms(note, UNIT, at_most));
    let all_three = w.locked(&w.terms(note, UNIT, three));
    w.attest(1, rate(), 100, numeric(100));
    w.attest(2, rate(), 105, numeric(105));
    // The lower median of 100 and 105 is 100.
    let r = w.evaluate(&up);
    w.refused(&r, "ConditionNotMet");
    let r = w.evaluate(&all_three);
    w.refused(&r, "ConditionNotMet");
    World::ok(&w.evaluate(&down));
    w.attest(3, rate(), 110, numeric(110));
    World::ok(&w.evaluate(&up));
    World::ok(&w.evaluate(&all_three));

    // Observations before notBeforeMs do not count.
    let mut late = w.rule(rate(), AT_LEAST, 1, [0; 32], 2);
    late.not_before = next_block_ms(&w.net) + HOUR_MS;
    let late = w.attestation(&late, None);
    let waiting = w.locked(&w.terms(note, UNIT, late));
    let r = w.evaluate(&waiting);
    w.refused(&r, "ConditionNotMet");
    w.wait_until(next_block_ms(&w.net) + 2 * HOUR_MS);
    for n in 1..=3 {
        w.attest(n, rate(), 100, numeric(100));
    }
    World::ok(&w.evaluate(&waiting));
}

#[test]
fn c05_one_provider_counts_only_where_the_condition_records_why() {
    let mut w = world();
    let note = Asset::Note(w.note);
    let inspected = blake3_text("inspection:passed");
    let single = w.rule(site(), HASH_EQUALS, 0, inspected, 1);
    let single = w.attestation(&single, Some(72));
    let strict = w.rule(site(), HASH_EQUALS, 0, inspected, 2);
    let strict = w.attestation(&strict, None);
    let a = w.locked(&w.terms(note, UNIT, single));
    let b = w.locked(&w.terms(note, UNIT, strict));
    w.attest(1, site(), 1, inspected);
    World::ok(&w.evaluate(&a));
    // The feed allows one provider, but this condition asks for two.
    let r = w.evaluate(&b);
    w.refused(&r, "ConditionNotMet");
}

#[test]
fn c06_approval_conditions_hold_once_enough_named_approvers_approve() {
    let mut w = world();
    let condition = w.approval(&[AP1, AP2, AP3], 2);
    let id = w.locked(&w.terms(Asset::Note(w.note), 10 * UNIT, condition));
    let r = w.approve(OUTSIDER, &condition);
    w.refused(&r, "Unauthorized");
    let r = w.approve(AP1, &condition);
    World::ok(&r);
    assert_eq!(event_named(&r, "ConditionApproved")[0][70], 1);
    let r = w.approve(AP1, &condition);
    w.refused(&r, "AlreadyExists");
    let r = w.evaluate(&id);
    w.refused(&r, "ConditionNotMet");
    World::ok(&w.call(AP1, "revokeConditionApproval", condition.to_vec()));
    let r = w.call(AP1, "revokeConditionApproval", condition.to_vec());
    w.refused(&r, "NotFound");
    World::ok(&w.approve(AP1, &condition));
    World::ok(&w.approve(AP3, &condition));
    assert_eq!(w.view("approvalsOf", condition.to_vec()), vec![2]);
    assert_eq!(
        w.view("hasApproved", cat(&[&condition, &w.addr(AP3)])),
        vec![1]
    );
    World::ok(&w.evaluate(&id));
    // A withdrawn approval does not undo a payment already met.
    World::ok(&w.call(AP3, "revokeConditionApproval", condition.to_vec()));
    World::ok(&w.call(OUTSIDER, "execute", id.to_vec()));
    assert_eq!(w.note_of(PAYEE), 10 * UNIT);
    // Approving is only for approval conditions.
    let t = w.time(0);
    let r = w.approve(AP1, &t);
    w.refused(&r, "InvalidInput");
}

#[test]
fn c07_composite_conditions_combine_their_parts_with_and_or_or() {
    let mut w = world();
    let note = Asset::Note(w.note);
    let after = next_block_ms(&w.net) + DAY_MS;
    let time = w.time(after);
    let approval = w.approval(&[AP1, AP2], 2);
    let rule = w.rule(arrival(), HASH_EQUALS, 0, arrived(), 2);
    let attested = w.attestation(&rule, None);
    let both = w.composite(true, &[time, approval]);
    let either = w.composite(false, &[attested, approval]);
    let and_payment = w.locked(&w.terms(note, UNIT, both));
    let or_payment = w.locked(&w.terms(note, UNIT, either));
    World::ok(&w.approve(AP1, &approval));
    World::ok(&w.approve(AP2, &approval));
    // OR: the approvals suffice. AND: the time has not come.
    World::ok(&w.evaluate(&or_payment));
    let r = w.evaluate(&and_payment);
    w.refused(&r, "ConditionNotMet");
    w.wait_until(after);
    World::ok(&w.evaluate(&and_payment));
    // OR with neither part holding.
    let other = w.approval(&[AP1, AP3], 2);
    let neither = w.composite(false, &[attested, other]);
    let none = w.locked(&w.terms(note, UNIT, neither));
    let r = w.evaluate(&none);
    w.refused(&r, "ConditionNotMet");
    w.attest(1, arrival(), 1, arrived());
    w.attest(2, arrival(), 1, arrived());
    World::ok(&w.evaluate(&none));
}

#[test]
fn c08_failure_paths_return_the_amount_to_the_payer() {
    let mut w = world();
    let note = Asset::Note(w.note);
    let condition = w.approval(&[AP1, AP2], 2);
    // Locking checks.
    let good = w.terms(note, UNIT, condition);
    let now = next_block_ms(&w.net);
    let payer = w.addr(PAYER);
    let here = w.payments.to_bytes();
    let terms_cases: Vec<(TermsEdit, &str)> = vec![
        (Box::new(|t: &mut Terms| t.payee = [0; 20]), "ZeroAddress"),
        (
            Box::new(move |t: &mut Terms| t.payee = payer),
            "InvalidInput",
        ),
        (
            Box::new(move |t: &mut Terms| t.payee = here),
            "InvalidInput",
        ),
        (Box::new(|t: &mut Terms| t.amount = 0), "ZeroAmount"),
        (Box::new(|t: &mut Terms| t.condition = [9; 32]), "NotFound"),
        (
            Box::new(move |t: &mut Terms| t.expires = now - 1),
            "InvalidInput",
        ),
        (
            Box::new(|t: &mut Terms| t.asset = Asset::Note(Address::from_bytes([0; 20]))),
            "ZeroAddress",
        ),
    ];
    for (edit, wanted) in terms_cases {
        let mut t = good.clone();
        edit(&mut t);
        let r = w.lock(&t);
        w.refused(&r, wanted);
    }
    let r = w.call(
        PAYER,
        "createPayment",
        w.terms(Asset::Aey, ONE_AEY, condition).encode(),
    );
    w.refused(&r, "InvalidInput");
    let mut attach = w.terms(Asset::Aey, ONE_AEY, condition);
    let at = w.payments;
    attach.amount = 2 * ONE_AEY;
    let r = support::submit(
        &mut w.net,
        PAYER,
        Payload::ContractCall(Box::new(ContractCall {
            contract: at,
            routine: "createPaymentAey".to_owned(),
            args: attach.encode(),
            attach: Some(Attachment {
                asset: AssetId::AEY,
                amount: ONE_AEY,
            }),
        })),
    );
    w.refused(&r, "AttachedAmountDiffers");

    // The payment's deadline passes unmet: it can no longer be evaluated, and anyone expires it.
    let id = w.locked(&good);
    let met = w.locked(&good);
    World::ok(&w.approve(AP1, &condition));
    World::ok(&w.approve(AP2, &condition));
    World::ok(&w.evaluate(&met));
    World::ok(&w.call(AP1, "revokeConditionApproval", condition.to_vec()));
    let r = w.call(OUTSIDER, "expire", id.to_vec());
    w.refused(&r, "TimelockActive");
    w.wait_until(good.expires);
    let r = w.evaluate(&id);
    w.refused(&r, "Expired");
    let before = w.note_of(PAYER);
    let r = w.call(OUTSIDER, "expire", id.to_vec());
    World::ok(&r);
    assert_eq!(
        &event_named(&r, "PaymentExpired")[0][70..90],
        &w.addr(PAYER)
    );
    assert_eq!(w.state(&id), LAPSED);
    assert_eq!(w.note_of(PAYER), before + UNIT);
    let r = w.call(OUTSIDER, "expire", id.to_vec());
    w.refused(&r, "InvalidState");
    // A met payment does not lapse and still executes after the deadline.
    let r = w.call(OUTSIDER, "expire", met.to_vec());
    w.refused(&r, "InvalidState");
    World::ok(&w.call(OUTSIDER, "execute", met.to_vec()));

    // A payment whose condition has expired can be expired before its own deadline.
    let mut e = Encoder::new();
    members(&mut e, &[w.addr(AP1), w.addr(AP2)]);
    let short = next_block_ms(&w.net) + DAY_MS;
    e.u8(2).u64(short).nothing();
    let brief = w.registered("registerApprovalCondition", e.finish());
    let mut t = w.terms(note, UNIT, brief);
    t.expires = short + 20 * DAY_MS;
    let id = w.locked(&t);
    w.wait_until(short);
    World::ok(&w.call(OUTSIDER, "expire", id.to_vec()));
    // An expired condition gates no new payment.
    let r = w.lock(&w.terms(note, UNIT, brief));
    w.refused(&r, "InvalidInput");
}

#[test]
fn c09_random_sequences_pay_each_locked_amount_exactly_once() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config as RunConfig, RngSeed, TestRunner};

    let mut runner = TestRunner::new(RunConfig {
        cases: 4,
        rng_seed: RngSeed::Fixed(8_008),
        failure_persistence: None,
        ..RunConfig::default()
    });
    // (operation, payment, approver, units)
    let op = (0u8..7, 0usize..3, 0usize..3, 1u128..50);
    runner
        .run(&proptest::collection::vec(op, 6..16), |ops| {
            let mut w = world();
            let note = Asset::Note(w.note);
            let approvers = [AP1, AP2, AP3];
            let condition = w.approval(&approvers, 2);
            let mut ids = Vec::new();
            let mut amounts = Vec::new();
            for k in 0..3u128 {
                let t = w.terms(note, (k + 1) * 10 * UNIT, condition);
                ids.push(w.locked(&t));
                amounts.push(t.amount);
            }
            let mut approved = [false; 3];
            let total: u128 = amounts.iter().sum();
            for (kind, which, who, _units) in ops {
                let id = ids[which];
                let before = w.state(&id);
                let holds = approved.iter().filter(|a| **a).count() >= 2;
                let r = match kind {
                    0 => w.approve(approvers[who], &condition),
                    1 => w.call(
                        approvers[who],
                        "revokeConditionApproval",
                        condition.to_vec(),
                    ),
                    2 | 3 => w.evaluate(&id),
                    4 => w.call(OUTSIDER, "execute", id.to_vec()),
                    _ => w.call(PAYER, "cancel", cat(&[&id, &[2; 32]])),
                };
                let ok = r.status == ReceiptStatus::Success;
                match kind {
                    0 => {
                        prop_assert_eq!(ok, !approved[who]);
                        approved[who] = true;
                    }
                    1 => {
                        prop_assert_eq!(ok, approved[who]);
                        approved[who] = false;
                    }
                    2 | 3 => prop_assert_eq!(ok, before == LOCKED && holds),
                    4 => prop_assert_eq!(ok, before == MET),
                    _ => prop_assert_eq!(ok, before == LOCKED && !holds),
                }
                let mut held = 0;
                let mut paid = 0;
                let mut back = 0;
                for (k, id) in ids.iter().enumerate() {
                    match w.state(id) {
                        LOCKED | MET => held += amounts[k],
                        EXECUTED => paid += amounts[k],
                        _ => back += amounts[k],
                    }
                }
                prop_assert_eq!(w.note_of_addr(&w.payments.to_bytes()), held);
                prop_assert_eq!(w.note_of(PAYEE), paid);
                prop_assert_eq!(w.note_of(PAYER), 1_000 * UNIT - total + back);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn c10_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let note = Asset::Note(w.note);
    let rule = w.rule(rate(), AT_LEAST, 1, [0; 32], 3);
    let args = cat(&[
        &rule.encode(),
        &w.expiry().to_le_bytes(),
        &optional_reason(None),
    ]);
    let r = w.call(PAYER, "registerAttestationCondition", args);
    World::ok(&r);
    let register_cost = r.eu_used;
    let attested = w.condition_id(PAYER, 1);
    let mut children = vec![attested];
    for _ in 0..7 {
        children.push(w.approval(&[AP1, AP2, AP3], 3));
    }
    let args = w.composite_args(true, &children);
    let r = w.call(PAYER, "registerCompositeCondition", args);
    World::ok(&r);
    let composite_cost = r.eu_used;
    let composite = w.condition_id(PAYER, 9);
    for n in 1..=3 {
        w.attest(n, rate(), 100, numeric(100));
    }
    for child in &children[1..] {
        for who in [AP1, AP2, AP3] {
            World::ok(&w.approve(who, child));
        }
    }
    let t = w.terms(note, 10 * UNIT, composite);
    let r = w.lock(&t);
    World::ok(&r);
    let lock_cost = r.eu_used;
    let id = w.payment_id(PAYER, 1);
    let simple = w.locked(&w.terms(note, UNIT, attested));
    let r = w.evaluate(&simple);
    World::ok(&r);
    let attestation_cost = r.eu_used;
    let r = w.evaluate(&id);
    World::ok(&r);
    let evaluate_cost = r.eu_used;
    let r = w.call(OUTSIDER, "execute", id.to_vec());
    World::ok(&r);
    let execute_cost = r.eu_used;
    // Cancelling evaluates the whole composite first (the last child withheld).
    World::ok(&w.call(AP3, "revokeConditionApproval", children[7].to_vec()));
    let pending = w.locked(&w.terms(note, UNIT, composite));
    let r = w.call(PAYER, "cancel", cat(&[&pending, &[3; 32]]));
    World::ok(&r);
    let cancel_cost = r.eu_used;
    // Two compilations of the same source give the same code.
    let again = aletheia_abs::compile("contract.arno", &support::source(PAYMENTS_SOURCE)).unwrap();
    assert_eq!(
        Package::from_bytes(&again).unwrap().code_hash(),
        w.package.code_hash()
    );
    assert!(
        register_cost <= 72_000,
        "registerAttestationCondition: {register_cost}"
    );
    assert!(
        composite_cost <= 57_000,
        "registerCompositeCondition, 8: {composite_cost}"
    );
    assert!(lock_cost <= 113_000, "createPayment, ABS-001: {lock_cost}");
    assert!(
        attestation_cost <= 72_000,
        "evaluate, 3-provider feed: {attestation_cost}"
    );
    assert!(
        evaluate_cost <= 101_000,
        "evaluate, composite of 8: {evaluate_cost}"
    );
    assert!(execute_cost <= 89_000, "execute, ABS-001: {execute_cost}");
    assert!(
        cancel_cost <= 157_000,
        "cancel, composite of 8 and refund: {cancel_cost}"
    );
}
