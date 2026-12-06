//! ABS-029 Oracle and Attestation, end to end: `Abs029OracleAttestation.arno` and the ABS-014
//! registry it consults, compiled by the real compiler and driven by signed transactions on a
//! devnet running protocol version 4. Providers sign statements off chain with Ed25519 keys
//! that are not chain accounts; a relayer submits them. Test names map to the conformance
//! requirements in docs/abs/standards/ABS-029.md.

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
use aletheia_core::{AceReader, Address, Hash32};
use aletheia_crypto::{Ed25519SigningKey, Secret};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
const OUTSIDER: usize = 4;
const RELAYER: usize = 5;
const ACCOUNTS: usize = 6;
const WINDOW: u64 = 20;

const MEDIAN: u16 = 0;
const UNANIMOUS: u16 = 1;
const THRESHOLD: u16 = 2;

const VALID: u16 = 0;
const SUPERSEDED: u16 = 1;
const DISPUTED: u16 = 2;
const REVOKED: u16 = 3;

const ORACLE_SOURCE: &str =
    "contracts/standards/abs-029-oracle-attestation/Abs029OracleAttestation.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";

fn topic(name: &str) -> [u8; 32] {
    blake3_text(name)
}

fn cpi() -> [u8; 32] {
    topic("abs.topic.statistics.cpi")
}

fn rate() -> [u8; 32] {
    topic("abs.topic.fx.aey-usd")
}

/// A provider's off-chain signing key.
fn signer(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x40 + n; 32]))
}

fn public(n: u8) -> [u8; 32] {
    signer(n).public_key().to_bytes()
}

/// The value hash of a numeric observation: hashOf the UInt128.
fn numeric(value: u128) -> [u8; 32] {
    hash_of(&value.to_le_bytes())
}

fn reference(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://data.example/{n}"))
        .text("abs.source/v1");
}

fn governor_args(
    governors: &[[u8; 20]],
    threshold: u8,
    window: u64,
    registry: &[u8; 20],
) -> Vec<u8> {
    let mut e = Encoder::new();
    e.count(governors.len());
    for g in governors {
        e.address(g);
    }
    e.u8(threshold).u64(window).address(registry);
    e.finish()
}

// ---------------------------------------------------------------- statements

#[derive(Clone)]
struct Statement {
    provider: [u8; 32],
    topic: [u8; 32],
    value: u128,
    value_hash: [u8; 32],
    source: u8,
    observed: u64,
    valid_until: u64,
    corrects: Option<[u8; 32]>,
    nonce: u64,
}

impl Statement {
    fn body(&self, e: &mut Encoder) {
        e.hash(&self.provider)
            .hash(&self.topic)
            .u128(self.value)
            .hash(&self.value_hash);
        reference(e, self.source);
        e.u64(self.observed).u64(self.valid_until);
        match self.corrects {
            Some(c) => e.some().hash(&c),
            None => e.nothing(),
        };
        e.u64(self.nonce);
    }

    /// The digest the provider signs, computed off chain.
    fn digest(&self, kind: &str, oracle: &Address) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(kind).u32(CHAIN_ID).address(&oracle.to_bytes());
        self.body(&mut e);
        hash_of(&e.finish())
    }

    fn submission(&self, key_index: u8, signature: &[u8; 64]) -> Vec<u8> {
        let mut e = Encoder::new();
        self.body(&mut e);
        e.u8(key_index).fixed(signature);
        e.finish()
    }
}

struct Decoded {
    status: u16,
    corrects: Option<[u8; 32]>,
}

fn decode_attestation(bytes: &[u8]) -> Decoded {
    let mut r = AceReader::new(bytes);
    for _ in 0..3 {
        r.array::<32>().unwrap();
    }
    r.u128().unwrap();
    r.array::<32>().unwrap();
    r.array::<32>().unwrap();
    r.bytes(200).unwrap();
    r.bytes(64).unwrap();
    r.u64().unwrap();
    r.u64().unwrap();
    r.array::<64>().unwrap();
    let status = r.u16().unwrap();
    let corrects = (r.u8().unwrap() == 1).then(|| r.array::<32>().unwrap());
    r.u64().unwrap();
    r.u64().unwrap();
    r.finish().unwrap();
    Decoded { status, corrects }
}

#[derive(Debug, PartialEq, Eq)]
struct Latest {
    value: u128,
    value_hash: [u8; 32],
    agreeing: u8,
    as_of: u64,
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    oracle: Address,
    package: Package,
    registry: Address,
    reference: u8,
    nonces: [u64; 32],
}

fn world() -> World {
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
    let (oracle, package) = support::deploy(
        &mut net,
        &support::source(ORACLE_SOURCE),
        governor_args(&governors, 2, WINDOW, &registry.to_bytes()),
    )
    .unwrap();
    World {
        net,
        oracle,
        package,
        registry,
        reference: 0,
        nonces: [0; 32],
    }
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let oracle = self.oracle;
        support::call(&mut self.net, from, oracle, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.oracle, routine, args)
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.oracle), r),
            error,
            "{r:?}"
        );
    }

    fn ok(r: &Receipt) {
        assert_eq!(r.status, ReceiptStatus::Success, "{r:?}");
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        [self.reference; 32]
    }

    fn action(&self, kind: &str, params: &[u8], reference: &[u8; 32]) -> [u8; 32] {
        let epoch = u64::from_le_bytes(self.view("governorEpoch", Vec::new()).try_into().unwrap());
        let mut e = Encoder::new();
        e.text(kind)
            .u32(CHAIN_ID)
            .address(&self.oracle.to_bytes())
            .u64(epoch)
            .hash(&hash_of(params))
            .hash(reference);
        hash_of(&e.finish())
    }

    /// G1 and G2 approve; G3 carries it out.
    fn governed(&mut self, kind: &str, routine: &str, params: &[u8]) -> Receipt {
        let reference = self.next_reference();
        let action = self.action(kind, params, &reference);
        for who in [G1, G2] {
            World::ok(&self.call(who, "approve", action.to_vec()));
        }
        self.call(G3, routine, cat(&[params, &reference]))
    }

    fn provider_id(&self, code: &str) -> [u8; 32] {
        self.view("providerId", Encoder::new().text(code).finish())
            .try_into()
            .unwrap()
    }

    fn registration(
        code: &str,
        institution: Option<[u8; 32]>,
        keys: &[[u8; 32]],
        scopes: &[[u8; 32]],
    ) -> Vec<u8> {
        let mut e = Encoder::new();
        e.text(code);
        match institution {
            Some(i) => e.some().hash(&i),
            None => e.nothing(),
        };
        e.count(keys.len());
        for k in keys {
            e.fixed(k);
        }
        e.count(scopes.len());
        for s in scopes {
            e.hash(s);
        }
        e.nothing();
        reference(&mut e, 90);
        e.finish()
    }

    /// Registers provider `n` (code "P<n>") for both topics, keyed by `signer(n)`.
    fn provider(&mut self, n: u8) -> [u8; 32] {
        let code = format!("P{n}");
        let params = World::registration(&code, None, &[public(n)], &[cpi(), rate()]);
        let r = self.governed("abs029.registerProvider", "registerProvider", &params);
        World::ok(&r);
        self.provider_id(&code)
    }

    fn feed(
        &mut self,
        t: &[u8; 32],
        providers: &[[u8; 32]],
        quorum: u8,
        max_age: u64,
        aggregation: u16,
        single: bool,
    ) -> Receipt {
        let mut e = Encoder::new();
        e.hash(t).count(providers.len());
        for p in providers {
            e.hash(p);
        }
        e.u8(quorum)
            .u64(max_age)
            .variant(aggregation)
            .boolean(single);
        reference(&mut e, 91);
        let params = e.finish();
        self.governed("abs029.configureFeed", "configureFeed", &params)
    }

    /// A fresh statement by provider `n` (id `id`), observed one second before the next block.
    fn statement(&mut self, n: u8, id: [u8; 32], t: [u8; 32], value: u128) -> Statement {
        self.nonces[usize::from(n)] += 1;
        let now = next_block_ms(&self.net);
        Statement {
            provider: id,
            topic: t,
            value,
            value_hash: numeric(value),
            source: n,
            observed: now - 1_000,
            valid_until: now + 3_600_000,
            corrects: None,
            nonce: self.nonces[usize::from(n)],
        }
    }

    fn sign(&self, s: &Statement, kind: &str, n: u8) -> [u8; 64] {
        signer(n)
            .sign(&Hash32::from_bytes(s.digest(kind, &self.oracle)))
            .to_bytes()
    }

    fn submit_signed(&mut self, s: &Statement, n: u8) -> Receipt {
        let signature = self.sign(s, "abs029.submit", n);
        self.call(RELAYER, "submitAttestation", s.submission(1, &signature))
    }

    /// Provider `n` attests `value`; returns the attestation id.
    fn attest(&mut self, n: u8, id: [u8; 32], t: [u8; 32], value: u128) -> [u8; 32] {
        let s = self.statement(n, id, t, value);
        World::ok(&self.submit_signed(&s, n));
        s.digest("abs029.submit", &self.oracle)
    }

    fn latest(&self, t: &[u8; 32]) -> Result<Latest, String> {
        let r = support::simulate(&self.net, self.oracle, "latest", t.to_vec());
        if r.status != ReceiptStatus::Success {
            return Err(support::error_name(&self.package, Some(&self.oracle), &r));
        }
        let mut reader = AceReader::new(&r.return_data);
        let latest = Latest {
            value: reader.u128().unwrap(),
            value_hash: reader.array().unwrap(),
            agreeing: reader.u8().unwrap(),
            as_of: reader.u64().unwrap(),
        };
        reader.finish().unwrap();
        Ok(latest)
    }

    fn status_of(&self, attestation: &[u8; 32]) -> Decoded {
        decode_attestation(&self.view("attestation", attestation.to_vec()))
    }
}

// ---------------------------------------------------------------- deployment

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 29, &Codes::load().unwrap()).is_empty());
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes().to_vec()
    );
    assert_eq!(w.view("governorThreshold", Vec::new()), vec![2]);
    let mut info = Encoder::new();
    info.u16(29)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 29, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
}

#[test]
fn c02_the_constructor_refuses_bad_governors_and_settings() {
    let mut w = world();
    let a = w.addr(G1);
    let b = w.addr(G2);
    let registry = w.registry.to_bytes();
    let source = support::source(ORACLE_SOURCE);
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (governor_args(&[], 1, WINDOW, &registry), "InvalidInput"),
        (governor_args(&[a, b], 0, WINDOW, &registry), "InvalidInput"),
        (governor_args(&[a, b], 3, WINDOW, &registry), "InvalidInput"),
        (
            governor_args(&[a, a], 1, WINDOW, &registry),
            "AlreadyExists",
        ),
        (
            governor_args(&[a, [0; 20]], 1, WINDOW, &registry),
            "ZeroAddress",
        ),
        (governor_args(&[a, b], 1, 9, &registry), "InvalidInput"),
        (governor_args(&[a, b], 1, WINDOW, &[0; 20]), "ZeroAddress"),
    ];
    for (args, wanted) in cases {
        let r = support::deploy(&mut w.net, &source, args).unwrap_err();
        assert_eq!(support::error_name(&w.package, None, &r), wanted);
    }
}

// ---------------------------------------------------------------- providers

#[test]
fn c03_providers_are_registered_by_the_governors_and_checked_against_abs_014() {
    let mut w = world();
    let p1 = w.provider(1);
    let mut seed = Encoder::new();
    seed.text("abs029.provider")
        .u32(CHAIN_ID)
        .address(&w.oracle.to_bytes())
        .text("P1");
    assert_eq!(p1, hash_of(&seed.finish()));

    let unknown = World::registration("P9", Some([5; 32]), &[public(9)], &[cpi()]);
    let r = w.governed("abs029.registerProvider", "registerProvider", &unknown);
    w.refused(&r, "NotFound");

    // An institution registered in ABS-014 backs a provider; the check is a contract call.
    let stat = register_institution(&mut w, "STAT");
    let backed = World::registration("P8", Some(stat), &[public(8)], &[cpi()]);
    let r = w.governed("abs029.registerProvider", "registerProvider", &backed);
    World::ok(&r);

    let cases: Vec<(Vec<u8>, &str)> = vec![
        (
            World::registration("P1", None, &[public(2)], &[cpi()]),
            "AlreadyExists",
        ),
        (
            World::registration("", None, &[public(2)], &[cpi()]),
            "InvalidInput",
        ),
        (
            World::registration("P2", None, &[], &[cpi()]),
            "InvalidInput",
        ),
        (
            World::registration("P2", None, &[[0; 32]], &[cpi()]),
            "InvalidInput",
        ),
        (
            World::registration("P2", None, &[public(2), public(2)], &[cpi()]),
            "AlreadyExists",
        ),
        (
            World::registration("P2", None, &[public(2)], &[]),
            "InvalidInput",
        ),
        (
            World::registration("P2", None, &[public(2)], &[cpi(), cpi()]),
            "AlreadyExists",
        ),
    ];
    for (params, wanted) in cases {
        let r = w.governed("abs029.registerProvider", "registerProvider", &params);
        w.refused(&r, wanted);
    }
    let r = w.call(
        OUTSIDER,
        "registerProvider",
        cat(&[
            &World::registration("P2", None, &[public(2)], &[cpi()]),
            &[1; 32],
        ]),
    );
    w.refused(&r, "Unauthorized");
}

/// Registers an institution in the world's ABS-014 registry through its own registrars.
fn register_institution(w: &mut World, code: &str) -> [u8; 32] {
    let mut e = Encoder::new();
    e.text(&format!("Office of {code}"))
        .text(code)
        .variant(5)
        .nothing();
    reference(&mut e, 80);
    e.count(1).fixed(&[7; 32]).u8(1).count(1);
    e.address(&w.addr(G1))
        .hash(&blake3_text("abs.role.institution.keys"))
        .u64(0)
        .nothing();
    let params = e.finish();
    let reference = [0xEE; 32];
    let mut a = Encoder::new();
    a.text("abs014.register")
        .u32(CHAIN_ID)
        .address(&w.registry.to_bytes())
        .u64(1)
        .hash(&hash_of(&params))
        .hash(&reference);
    let action = hash_of(&a.finish());
    let registry = w.registry;
    for who in [G1, G2] {
        World::ok(&support::call(
            &mut w.net,
            who,
            registry,
            "approve",
            action.to_vec(),
        ));
    }
    World::ok(&support::call(
        &mut w.net,
        G3,
        registry,
        "register",
        cat(&[&params, &reference]),
    ));
    support::view(
        &w.net,
        registry,
        "institutionId",
        Encoder::new().text(code).finish(),
    )
    .try_into()
    .unwrap()
}

// ---------------------------------------------------------------- statements and signatures

#[test]
fn c04_the_statement_digest_is_the_off_chain_digest_and_binds_kind_and_contract() {
    let mut w = world();
    let p1 = w.provider(1);
    let s = w.statement(1, p1, cpi(), 1234);
    let signature = [0; 64];
    let on_chain = w.view(
        "statementHash",
        cat(&[
            &Encoder::new().text("abs029.submit").finish(),
            &s.submission(1, &signature),
        ]),
    );
    assert_eq!(on_chain, s.digest("abs029.submit", &w.oracle).to_vec());
    assert_ne!(
        s.digest("abs029.correct", &w.oracle),
        s.digest("abs029.submit", &w.oracle)
    );
    assert_ne!(
        s.digest("abs029.submit", &w.registry),
        s.digest("abs029.submit", &w.oracle)
    );
}

#[test]
fn c05_a_relayed_statement_needs_the_providers_signature_and_a_new_nonce() {
    let mut w = world();
    let p1 = w.provider(1);
    let p2 = w.provider(2);

    let s = w.statement(1, p1, cpi(), 500);
    let good = w.sign(&s, "abs029.submit", 1);
    // Signed by another provider's key, by the right key over other contents, or as a
    // correction: none verifies.
    let r = w.call(
        RELAYER,
        "submitAttestation",
        s.submission(1, &w.sign(&s, "abs029.submit", 2)),
    );
    w.refused(&r, "InvalidSignature");
    let mut tampered = s.clone();
    tampered.value = 501;
    tampered.value_hash = numeric(501);
    let r = w.call(RELAYER, "submitAttestation", tampered.submission(1, &good));
    w.refused(&r, "InvalidSignature");
    let r = w.call(
        RELAYER,
        "submitAttestation",
        s.submission(1, &w.sign(&s, "abs029.correct", 1)),
    );
    w.refused(&r, "InvalidSignature");
    for index in [0u8, 2] {
        let r = w.call(RELAYER, "submitAttestation", s.submission(index, &good));
        w.refused(&r, "InvalidInput");
    }

    // Anyone may relay a good one.
    let r = w.call(OUTSIDER, "submitAttestation", s.submission(1, &good));
    World::ok(&r);
    let id = s.digest("abs029.submit", &w.oracle);
    let event = r.events.last().unwrap();
    let mut data = Encoder::new();
    data.u16(29)
        .u64(1 << 32)
        .hash(&id)
        .address(&w.addr(OUTSIDER))
        .u64(event_seq(&event.data))
        .hash(&p1)
        .hash(&cpi())
        .u128(500)
        .hash(&numeric(500))
        .u64(s.observed);
    assert_eq!(event.data, data.finish());
    let current = w.view("currentAttestation", cat(&[&cpi(), &p1]));
    assert_eq!(current, cat(&[&[1], &id]));
    assert_eq!(w.status_of(&id).status, VALID);

    // The same statement again, or an older nonce: replay.
    let r = w.call(RELAYER, "submitAttestation", s.submission(1, &good));
    w.refused(&r, "Replay");
    let mut stale = w.statement(1, p1, cpi(), 7);
    stale.nonce = 1;
    let sig = w.sign(&stale, "abs029.submit", 1);
    let r = w.call(RELAYER, "submitAttestation", stale.submission(1, &sig));
    w.refused(&r, "Replay");

    // Timing and scope.
    let mut future = w.statement(1, p1, cpi(), 7);
    future.observed = next_block_ms(&w.net) + 1;
    let sig = w.sign(&future, "abs029.submit", 1);
    let r = w.call(RELAYER, "submitAttestation", future.submission(1, &sig));
    w.refused(&r, "InvalidInput");
    let mut lapsed = w.statement(1, p1, cpi(), 7);
    lapsed.valid_until = next_block_ms(&w.net) - 1;
    lapsed.observed = lapsed.valid_until - 10;
    let sig = w.sign(&lapsed, "abs029.submit", 1);
    let r = w.call(RELAYER, "submitAttestation", lapsed.submission(1, &sig));
    w.refused(&r, "Expired");
    let mut older = w.statement(1, p1, cpi(), 7);
    older.observed = s.observed;
    let sig = w.sign(&older, "abs029.submit", 1);
    let r = w.call(RELAYER, "submitAttestation", older.submission(1, &sig));
    w.refused(&r, "InvalidInput");
    let mut correcting = w.statement(1, p1, cpi(), 7);
    correcting.corrects = Some(id);
    let sig = w.sign(&correcting, "abs029.submit", 1);
    let r = w.call(RELAYER, "submitAttestation", correcting.submission(1, &sig));
    w.refused(&r, "InvalidInput");
    let elsewhere = w.statement(2, p2, topic("abs.topic.unrelated"), 7);
    let r = w.submit_signed(&elsewhere, 2);
    w.refused(&r, "OutOfScope");

    // A newer observation supersedes the current one.
    let newer = w.attest(1, p1, cpi(), 600);
    assert_eq!(w.status_of(&id).status, SUPERSEDED);
    assert_eq!(w.status_of(&newer).status, VALID);
}

fn event_seq(data: &[u8]) -> u64 {
    // abs (2) + implVersion (8) + subject (32) + actor (20), then seq.
    u64::from_le_bytes(data[62..70].try_into().unwrap())
}

// ---------------------------------------------------------------- feeds

#[test]
fn c06_feed_configuration_is_checked() {
    let mut w = world();
    let p1 = w.provider(1);
    let p2 = w.provider(2);
    let p3 = w.provider(3);
    let narrow = World::registration("PX", None, &[public(7)], &[rate()]);
    World::ok(&w.governed("abs029.registerProvider", "registerProvider", &narrow));
    let px = w.provider_id("PX");
    // (providers, quorum, maximum age, aggregation, single provider allowed, expected error)
    type Case = (Vec<[u8; 32]>, u8, u64, u16, bool, &'static str);
    let cases: Vec<Case> = vec![
        (vec![], 1, 60_000, MEDIAN, false, "InvalidInput"),
        (vec![p1, p2], 0, 60_000, MEDIAN, false, "InvalidInput"),
        (vec![p1, p2], 3, 60_000, MEDIAN, false, "InvalidInput"),
        (vec![p1, p2], 1, 60_000, MEDIAN, false, "InvalidInput"),
        (vec![p1, p2], 2, 0, MEDIAN, false, "InvalidInput"),
        (
            vec![p1, p2, p3, px],
            2,
            60_000,
            THRESHOLD,
            false,
            "InvalidInput",
        ),
        (vec![p1, px], 2, 60_000, MEDIAN, false, "OutOfScope"),
        (vec![p1, p1], 2, 60_000, MEDIAN, false, "AlreadyExists"),
        (vec![p1, [9; 32]], 2, 60_000, MEDIAN, false, "NotFound"),
    ];
    for (providers, quorum, age, aggregation, single, wanted) in cases {
        let r = w.feed(&cpi(), &providers, quorum, age, aggregation, single);
        w.refused(&r, wanted);
    }
    World::ok(&w.feed(&cpi(), &[p1, p2, p3], 2, 60_000, THRESHOLD, false));
    let r = support::simulate(&w.net, w.oracle, "feed", rate().to_vec());
    w.refused(&r, "NotFound");
    assert_eq!(w.latest(&rate()), Err("NotFound".to_owned()));
}

#[test]
fn c07_a_median_feed_returns_the_lower_median_of_fresh_values() {
    let mut w = world();
    let ids: Vec<[u8; 32]> = (1..=4).map(|n| w.provider(n)).collect();
    World::ok(&w.feed(&cpi(), &ids, 2, 600_000, MEDIAN, false));
    assert_eq!(w.latest(&cpi()), Err("QuorumNotMet".to_owned()));

    let first = next_block_ms(&w.net) - 1_000;
    w.attest(1, ids[0], cpi(), 100);
    assert_eq!(
        w.latest(&cpi()),
        Err("QuorumNotMet".to_owned()),
        "one is not enough"
    );
    w.attest(2, ids[1], cpi(), 300);
    w.attest(3, ids[2], cpi(), 200);
    let got = w.latest(&cpi()).unwrap();
    assert_eq!(
        got,
        Latest {
            value: 200,
            value_hash: numeric(200),
            agreeing: 3,
            as_of: first
        }
    );
    // Four values: the lower median.
    w.attest(4, ids[3], cpi(), 400);
    assert_eq!(w.latest(&cpi()).unwrap().value, 200);
    w.attest(1, ids[0], cpi(), 250);
    let got = w.latest(&cpi()).unwrap();
    assert_eq!((got.value, got.agreeing), (250, 4));
}

#[test]
fn c08_stale_or_expired_data_fails_closed() {
    let mut w = world();
    let p1 = w.provider(1);
    let p2 = w.provider(2);
    World::ok(&w.feed(&cpi(), &[p1, p2], 2, 60_000, MEDIAN, false));
    w.attest(1, p1, cpi(), 10);
    w.attest(2, p2, cpi(), 20);
    assert_eq!(w.latest(&cpi()).unwrap().value, 10);
    // Two minutes on: older than the feed's 60 s maximum age.
    w.net.skip_slots(120_000 / SLOT_MS);
    assert_eq!(w.latest(&cpi()), Err("QuorumNotMet".to_owned()));
    w.attest(1, p1, cpi(), 11);
    assert_eq!(
        w.latest(&cpi()),
        Err("QuorumNotMet".to_owned()),
        "one fresh of two"
    );
    w.attest(2, p2, cpi(), 12);
    assert_eq!(w.latest(&cpi()).unwrap().value, 11);

    // A statement valid for only five seconds drops out when its validity ends, even while
    // the feed would still count its age.
    let mut short = w.statement(2, p2, cpi(), 13);
    short.valid_until = short.observed + 5_000;
    let sig = w.sign(&short, "abs029.submit", 2);
    World::ok(&w.call(RELAYER, "submitAttestation", short.submission(1, &sig)));
    assert_eq!(w.latest(&cpi()).unwrap().value, 11);
    w.net.skip_slots(10_000 / SLOT_MS);
    assert_eq!(w.latest(&cpi()), Err("QuorumNotMet".to_owned()));
}

#[test]
fn c09_a_unanimous_feed_needs_every_fresh_value_to_agree() {
    let mut w = world();
    let p1 = w.provider(1);
    let p2 = w.provider(2);
    World::ok(&w.feed(&rate(), &[p1, p2], 2, 600_000, UNANIMOUS, false));
    w.attest(1, p1, rate(), 42);
    w.attest(2, p2, rate(), 42);
    let got = w.latest(&rate()).unwrap();
    assert_eq!((got.value, got.agreeing), (42, 2));
    w.attest(2, p2, rate(), 43);
    assert_eq!(w.latest(&rate()), Err("ValuesDisagree".to_owned()));
}

#[test]
fn c10_a_threshold_feed_takes_the_value_a_majority_attests() {
    let mut w = world();
    let ids: Vec<[u8; 32]> = (1..=3).map(|n| w.provider(n)).collect();
    World::ok(&w.feed(&rate(), &ids, 2, 600_000, THRESHOLD, false));
    w.attest(1, ids[0], rate(), 7);
    w.attest(2, ids[1], rate(), 8);
    w.attest(3, ids[2], rate(), 9);
    assert_eq!(w.latest(&rate()), Err("ValuesDisagree".to_owned()));
    let observed = next_block_ms(&w.net) - 1_000;
    w.attest(1, ids[0], rate(), 8);
    let got = w.latest(&rate()).unwrap();
    assert_eq!(got.value, 8);
    assert_eq!(got.agreeing, 2);
    assert!(
        got.as_of < observed,
        "the oldest agreeing observation: {got:?}"
    );
}

#[test]
fn c11_one_provider_is_enough_only_when_the_feed_says_so() {
    let mut w = world();
    let p1 = w.provider(1);
    let r = w.feed(&cpi(), &[p1], 1, 60_000, MEDIAN, false);
    w.refused(&r, "InvalidInput");
    World::ok(&w.feed(&cpi(), &[p1], 1, 60_000, MEDIAN, true));
    w.attest(1, p1, cpi(), 99);
    assert_eq!(w.latest(&cpi()).unwrap().agreeing, 1);
}

// ---------------------------------------------------------------- corrections and disputes

#[test]
fn c12_a_correction_replaces_only_the_current_attestation() {
    let mut w = world();
    let p1 = w.provider(1);
    let p2 = w.provider(2);
    World::ok(&w.feed(&cpi(), &[p1, p2], 2, 600_000, MEDIAN, false));

    let mut orphan = w.statement(1, p1, cpi(), 5);
    orphan.corrects = Some([3; 32]);
    let sig = w.sign(&orphan, "abs029.correct", 1);
    let r = w.call(RELAYER, "correct", orphan.submission(1, &sig));
    w.refused(&r, "NotCurrent");

    let first = w.attest(1, p1, cpi(), 1000);
    w.attest(2, p2, cpi(), 10);
    assert_eq!(w.latest(&cpi()).unwrap().value, 10);

    let mut fix = w.statement(1, p1, cpi(), 1);
    let r = w.call(
        RELAYER,
        "correct",
        fix.submission(1, &w.sign(&fix, "abs029.correct", 1)),
    );
    w.refused(&r, "InvalidInput");
    fix.corrects = Some([3; 32]);
    let r = w.call(
        RELAYER,
        "correct",
        fix.submission(1, &w.sign(&fix, "abs029.correct", 1)),
    );
    w.refused(&r, "NotCurrent");
    fix.corrects = Some(first);
    let r = w.call(
        RELAYER,
        "correct",
        fix.submission(1, &w.sign(&fix, "abs029.submit", 1)),
    );
    w.refused(&r, "InvalidSignature");
    let r = w.call(
        RELAYER,
        "correct",
        fix.submission(1, &w.sign(&fix, "abs029.correct", 1)),
    );
    World::ok(&r);
    let fixed = fix.digest("abs029.correct", &w.oracle);
    assert_eq!(w.status_of(&first).status, SUPERSEDED);
    let now = w.status_of(&fixed);
    assert_eq!((now.status, now.corrects), (VALID, Some(first)));
    assert_eq!(w.latest(&cpi()).unwrap().value, 1);
    // The superseded one can no longer be corrected.
    let mut again = w.statement(1, p1, cpi(), 2);
    again.corrects = Some(first);
    let r = w.call(
        RELAYER,
        "correct",
        again.submission(1, &w.sign(&again, "abs029.correct", 1)),
    );
    w.refused(&r, "NotCurrent");
}

#[test]
fn c13_a_dispute_withholds_until_the_governors_decide() {
    let mut w = world();
    let p1 = w.provider(1);
    let p2 = w.provider(2);
    World::ok(&w.feed(&cpi(), &[p1, p2], 2, 600_000, MEDIAN, false));
    let a1 = w.attest(1, p1, cpi(), 10);
    w.attest(2, p2, cpi(), 20);

    let mut evidence = Encoder::new();
    reference(&mut evidence, 70);
    let evidence = evidence.finish();
    let r = w.call(OUTSIDER, "dispute", cat(&[&a1, &evidence]));
    w.refused(&r, "Unauthorized");
    let r = w.call(G1, "dispute", cat(&[&[4; 32], &evidence]));
    w.refused(&r, "NotFound");
    World::ok(&w.call(G1, "dispute", cat(&[&a1, &evidence])));
    assert_eq!(w.status_of(&a1).status, DISPUTED);
    assert_eq!(w.latest(&cpi()), Err("QuorumNotMet".to_owned()), "withheld");
    let r = w.call(G2, "dispute", cat(&[&a1, &evidence]));
    w.refused(&r, "InvalidState");

    let resolution = |id: &[u8; 32], upheld: bool| {
        let mut e = Encoder::new();
        e.hash(id).boolean(upheld);
        reference(&mut e, 71);
        e.finish()
    };
    // Dismissed: counted again.
    World::ok(&w.governed(
        "abs029.resolveDispute",
        "resolveDispute",
        &resolution(&a1, false),
    ));
    assert_eq!(w.status_of(&a1).status, VALID);
    assert_eq!(w.latest(&cpi()).unwrap().agreeing, 2);
    let r = w.governed(
        "abs029.resolveDispute",
        "resolveDispute",
        &resolution(&a1, true),
    );
    w.refused(&r, "InvalidState");
    // Upheld: revoked for good, even once superseded.
    World::ok(&w.call(G3, "dispute", cat(&[&a1, &evidence])));
    World::ok(&w.governed(
        "abs029.resolveDispute",
        "resolveDispute",
        &resolution(&a1, true),
    ));
    assert_eq!(w.status_of(&a1).status, REVOKED);
    assert_eq!(w.latest(&cpi()), Err("QuorumNotMet".to_owned()));
    let r = w.call(G1, "dispute", cat(&[&a1, &evidence]));
    w.refused(&r, "InvalidState");
    w.attest(1, p1, cpi(), 11);
    assert_eq!(
        w.status_of(&a1).status,
        REVOKED,
        "superseding keeps the revocation"
    );
    assert_eq!(w.latest(&cpi()).unwrap().value, 11);

    // Replaced while disputed, then dismissed: superseded, never valid again.
    let a2 = w.attest(2, p2, cpi(), 21);
    World::ok(&w.call(G1, "dispute", cat(&[&a2, &evidence])));
    let a3 = w.attest(2, p2, cpi(), 22);
    assert_eq!(w.status_of(&a2).status, DISPUTED);
    World::ok(&w.governed(
        "abs029.resolveDispute",
        "resolveDispute",
        &resolution(&a2, false),
    ));
    assert_eq!(w.status_of(&a2).status, SUPERSEDED);
    assert_eq!(w.status_of(&a3).status, VALID);
    let got = w.latest(&cpi()).unwrap();
    assert_eq!((got.value, got.agreeing), (11, 2));
}

// ---------------------------------------------------------------- withdrawal and key changes

#[test]
fn c14_withdrawn_providers_and_removed_keys_stop_counting() {
    let mut w = world();
    let p1 = w.provider(1);
    let p2 = w.provider(2);
    let p3 = w.provider(3);
    World::ok(&w.feed(&cpi(), &[p1, p2, p3], 2, 600_000, MEDIAN, false));
    w.attest(1, p1, cpi(), 10);
    w.attest(2, p2, cpi(), 20);
    assert_eq!(w.latest(&cpi()).unwrap().agreeing, 2);

    // New keys for P2: statements under the old key no longer verify.
    let mut update = Encoder::new();
    update
        .hash(&p2)
        .count(1)
        .fixed(&public(6))
        .count(1)
        .hash(&cpi());
    reference(&mut update, 72);
    World::ok(&w.governed("abs029.updateProvider", "updateProvider", &update.finish()));
    let s = w.statement(2, p2, cpi(), 21);
    let r = w.submit_signed(&s, 2);
    w.refused(&r, "InvalidSignature");
    let sig = w.sign(&s, "abs029.submit", 6);
    World::ok(&w.call(RELAYER, "submitAttestation", s.submission(1, &sig)));

    // Withdrawn: excluded at read time, refused for new statements and updates.
    let mut revocation = Encoder::new();
    revocation.hash(&p1);
    reference(&mut revocation, 73);
    let revocation = revocation.finish();
    World::ok(&w.governed("abs029.revokeProvider", "revokeProvider", &revocation));
    assert_eq!(w.latest(&cpi()), Err("QuorumNotMet".to_owned()));
    let s = w.statement(1, p1, cpi(), 12);
    let r = w.submit_signed(&s, 1);
    w.refused(&r, "ProviderNotActive");
    let r = w.governed("abs029.revokeProvider", "revokeProvider", &revocation);
    w.refused(&r, "InvalidState");
    let r = w.feed(&rate(), &[p1, p2], 2, 600_000, MEDIAN, false);
    w.refused(&r, "ProviderNotActive");
    w.attest(3, p3, cpi(), 30);
    let got = w.latest(&cpi()).unwrap();
    assert_eq!((got.value, got.agreeing), (21, 2));
}

// ---------------------------------------------------------------- permissions

#[test]
fn c15_governor_routines_refuse_everyone_else_and_change_nothing() {
    let mut w = world();
    let p1 = w.provider(1);
    let before = w.view("provider", p1.to_vec());
    let mut basis = Encoder::new();
    reference(&mut basis, 1);
    let basis = basis.finish();
    let routines: Vec<(&str, Vec<u8>)> = vec![
        (
            "registerProvider",
            World::registration("P5", None, &[public(5)], &[cpi()]),
        ),
        (
            "updateProvider",
            cat(&[
                &p1,
                &[1, 0, 0, 0],
                &public(5),
                &[1, 0, 0, 0],
                &cpi(),
                &basis,
            ]),
        ),
        ("revokeProvider", cat(&[&p1, &basis])),
        ("resolveDispute", cat(&[&[1; 32], &[0], &basis])),
        (
            "replaceGovernors",
            cat(&[&[1, 0, 0, 0], &w.addr(OUTSIDER), &[1], &basis]),
        ),
    ];
    for (routine, params) in routines {
        for who in [OUTSIDER, RELAYER] {
            let r = w.call(who, routine, cat(&[&params, &[9; 32]]));
            w.refused(&r, "Unauthorized");
        }
    }
    let mut feed = Encoder::new();
    feed.hash(&cpi())
        .count(1)
        .hash(&p1)
        .u8(1)
        .u64(1)
        .variant(MEDIAN)
        .boolean(true);
    reference(&mut feed, 1);
    let r = w.call(OUTSIDER, "configureFeed", cat(&[&feed.finish(), &[9; 32]]));
    w.refused(&r, "Unauthorized");
    for routine in ["approve", "revokeApproval"] {
        let r = w.call(RELAYER, routine, [1; 32].to_vec());
        w.refused(&r, "Unauthorized");
    }
    assert_eq!(w.view("provider", p1.to_vec()), before);
    assert_eq!(w.latest(&cpi()), Err("NotFound".to_owned()));
}

// ---------------------------------------------------------------- invariants

/// What the model expects of one provider's current attestation.
#[derive(Clone, Copy)]
struct Held {
    value: u128,
    observed: u64,
    valid_until: u64,
    status: u16,
    id: [u8; 32],
}

#[test]
fn c16_reads_match_a_reference_model_over_random_sequences() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};

    const AGE: u64 = 20_000;
    let mut runner = TestRunner::new(Config {
        cases: 6,
        rng_seed: RngSeed::Fixed(29_029),
        failure_persistence: None,
        ..Config::default()
    });
    // (operation, provider 0..4, value)
    let op = (0u8..6, 0usize..4, 1u128..50);
    runner
        .run(&proptest::collection::vec(op, 6..16), |ops| {
            let mut w = world();
            let ids: Vec<[u8; 32]> = (1..=4).map(|n| w.provider(n)).collect();
            World::ok(&w.feed(&cpi(), &ids, 2, AGE, MEDIAN, false));
            let mut held: Vec<Option<Held>> = vec![None; 4];
            let mut active = [true; 4];
            let mut evidence = Encoder::new();
            reference(&mut evidence, 60);
            let evidence = evidence.finish();
            for (kind, i, value) in ops {
                let n = u8::try_from(i).unwrap() + 1;
                match kind {
                    0..=2 => {
                        let s = w.statement(n, ids[i], cpi(), value);
                        let r = w.submit_signed(&s, n);
                        if active[i] {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            if let Some(previous) = held[i]
                                && previous.status == VALID
                            {
                                prop_assert_eq!(w.status_of(&previous.id).status, SUPERSEDED);
                            }
                            held[i] = Some(Held {
                                value,
                                observed: s.observed,
                                valid_until: s.valid_until,
                                status: VALID,
                                id: s.digest("abs029.submit", &w.oracle),
                            });
                        } else {
                            w.refused(&r, "ProviderNotActive");
                        }
                    }
                    3 => {
                        if let Some(h) = held[i].as_mut() {
                            let r = w.call(G1, "dispute", cat(&[&h.id, &evidence]));
                            if h.status == VALID {
                                prop_assert_eq!(r.status, ReceiptStatus::Success);
                                h.status = DISPUTED;
                            } else {
                                w.refused(&r, "InvalidState");
                            }
                        }
                    }
                    4 => w
                        .net
                        .skip_slots(u64::try_from(value).unwrap() * 1_000 / SLOT_MS),
                    _ => {
                        if active[i] && active.iter().filter(|a| **a).count() > 2 {
                            let mut v = Encoder::new();
                            v.hash(&ids[i]);
                            reference(&mut v, 61);
                            let r =
                                w.governed("abs029.revokeProvider", "revokeProvider", &v.finish());
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            active[i] = false;
                        }
                    }
                }
                // The model: active providers' valid, fresh current values; the lower median.
                let now = next_block_ms(&w.net);
                let mut counted: Vec<(u128, u64)> = held
                    .iter()
                    .zip(active)
                    .filter_map(|(h, a)| {
                        let h = (*h)?;
                        let fresh = now <= h.valid_until && now - h.observed <= AGE;
                        (a && h.status == VALID && fresh).then_some((h.value, h.observed))
                    })
                    .collect();
                let got = w.latest(&cpi());
                if counted.len() < 2 {
                    prop_assert_eq!(got, Err("QuorumNotMet".to_owned()));
                } else {
                    let oldest = counted.iter().map(|c| c.1).min().unwrap();
                    counted.sort_unstable();
                    let median = counted[(counted.len() - 1) / 2].0;
                    let got = got.unwrap();
                    prop_assert_eq!(got.value, median);
                    prop_assert_eq!(usize::from(got.agreeing), counted.len());
                    prop_assert_eq!(got.as_of, oldest);
                }
            }
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------- resources

#[test]
fn c17_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let ids: Vec<[u8; 32]> = (1..=16).map(|n| w.provider(n)).collect();
    let r = w.feed(&cpi(), &ids, 9, 600_000, THRESHOLD, false);
    World::ok(&r);
    assert!(
        r.eu_used <= 105_000,
        "configureFeed, 16 providers: {}",
        r.eu_used
    );
    let mut submit = 0;
    for (n, id) in (1..=16u8).zip(&ids) {
        let s = w.statement(n, *id, cpi(), u128::from(n % 2));
        let r = w.submit_signed(&s, n);
        World::ok(&r);
        submit = submit.max(r.eu_used);
    }
    assert!(submit <= 60_000, "submitAttestation: {submit}");
    for aggregation in [MEDIAN, THRESHOLD] {
        let quorum = if aggregation == THRESHOLD { 9 } else { 16 };
        World::ok(&w.feed(&cpi(), &ids, quorum, 600_000, aggregation, false));
        let r = support::simulate(&w.net, w.oracle, "latest", cpi().to_vec());
        let expected = if aggregation == THRESHOLD {
            "ValuesDisagree"
        } else {
            ""
        };
        if expected.is_empty() {
            World::ok(&r);
        } else {
            w.refused(&r, expected);
        }
        assert!(
            r.eu_used <= 95_000,
            "latest over 16 providers: {}",
            r.eu_used
        );
    }
}
