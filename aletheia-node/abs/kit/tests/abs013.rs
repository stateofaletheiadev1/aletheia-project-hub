//! ABS-013 Government Identity, end to end: `Abs013GovernmentIdentity.arno` and the ABS-014
//! registry its issuers belong to, compiled by the real compiler and driven by signed
//! transactions on a devnet running protocol version 4. Issuing institutions sign credential
//! claims with Ed25519 keys registered in ABS-014. All subjects, salts and keys are
//! synthetic. Test names map to the conformance requirements in docs/abs/standards/ABS-013.md.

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
/// Issuer representative of the interior ministry ("INT").
const ISSUER_A: usize = 4;
/// Issuer representative of the transport authority ("TRN").
const ISSUER_B: usize = 5;
/// A representative of "INT" in another role.
const CLERK: usize = 6;
const OUTSIDER: usize = 7;
const ACCOUNTS: usize = 8;
const WINDOW: u64 = 20;

const ACTIVE: u16 = 0;
const SUSPENDED: u16 = 1;
const REVOKED: u16 = 2;

const DAY_MS: u64 = 86_400_000;

const IDENTITY_SOURCE: &str =
    "contracts/standards/abs-013-government-identity/Abs013GovernmentIdentity.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";

fn signer(n: u8) -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x60 + n; 32]))
}

fn public(n: u8) -> [u8; 32] {
    signer(n).public_key().to_bytes()
}

fn issuer_role() -> [u8; 32] {
    blake3_text("abs.role.identity.issuer")
}

fn id_card() -> [u8; 32] {
    blake3_text("abs.credential.national-id")
}

fn licence() -> [u8; 32] {
    blake3_text("abs.credential.driving-licence")
}

/// A salted subject commitment as an issuer computes it off chain: BLAKE3 over a fresh
/// 32-byte salt followed by the subject's identifier. Synthetic subjects only.
fn commitment(salt: u8, subject: &str) -> [u8; 32] {
    let mut input = vec![salt; 32];
    input.extend_from_slice(subject.as_bytes());
    *blake3::hash(&input).as_bytes()
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://law.example/{n}"))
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

// ---------------------------------------------------------------- credentials

#[derive(Clone)]
struct Credential {
    id: [u8; 32],
    issuer: [u8; 32],
    subject: [u8; 32],
    kind: [u8; 32],
    schema: [u8; 32],
    expires: u64,
}

impl Credential {
    /// The claim digest the issuer signs, computed off chain.
    fn claim(&self, register: &Address) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs013.credential")
            .u32(CHAIN_ID)
            .address(&register.to_bytes())
            .hash(&self.id)
            .hash(&self.issuer)
            .hash(&self.subject)
            .hash(&self.kind)
            .hash(&self.schema)
            .u64(self.expires);
        hash_of(&e.finish())
    }

    fn issuance(&self, key: &[u8; 32], signature: &[u8; 64]) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.id)
            .hash(&self.issuer)
            .hash(&self.subject)
            .hash(&self.kind)
            .u64(self.expires)
            .fixed(key)
            .fixed(signature);
        e.finish()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Status {
    id: [u8; 32],
    issuer: [u8; 32],
    subject: [u8; 32],
    kind: [u8; 32],
    schema: [u8; 32],
    issued: u64,
    expires: u64,
    status: u16,
    key: [u8; 32],
    reason: u16,
    changed: u64,
}

fn decode_status(bytes: &[u8]) -> Status {
    let mut r = AceReader::new(bytes);
    let status = Status {
        id: r.array().unwrap(),
        issuer: r.array().unwrap(),
        subject: r.array().unwrap(),
        kind: r.array().unwrap(),
        schema: r.array().unwrap(),
        issued: r.u64().unwrap(),
        expires: r.u64().unwrap(),
        status: r.u16().unwrap(),
        key: r.array().unwrap(),
        reason: r.u16().unwrap(),
        changed: r.u64().unwrap(),
    };
    r.finish().unwrap();
    status
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    register: Address,
    package: Package,
    registry: Address,
    /// "INT": keys public(1) and public(3); ISSUER_A issues, CLERK holds another role.
    int: [u8; 32],
    /// "TRN": key public(2); ISSUER_B issues.
    trn: [u8; 32],
    reference: u8,
    serial: u8,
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
    let (register, package) = support::deploy(
        &mut net,
        &support::source(IDENTITY_SOURCE),
        governor_args(&governors, 2, WINDOW, &registry.to_bytes()),
    )
    .unwrap();
    let mut w = World {
        net,
        register,
        package,
        registry,
        int: [0; 32],
        trn: [0; 32],
        reference: 0,
        serial: 0,
    };
    let other_role = blake3_text("abs.role.identity.clerk");
    w.int = w.institution(
        "INT",
        &[public(1), public(3)],
        &[(ISSUER_A, issuer_role()), (CLERK, other_role)],
    );
    w.trn = w.institution("TRN", &[public(2)], &[(ISSUER_B, issuer_role())]);
    let (int, trn) = (w.int, w.trn);
    World::ok(&w.define(
        "abs.credential.national-id",
        &[int],
        10 * 365 * DAY_MS,
        true,
    ));
    World::ok(&w.define(
        "abs.credential.driving-licence",
        &[trn],
        10 * 365 * DAY_MS,
        true,
    ));
    w
}

impl World {
    fn addr(&self, i: usize) -> [u8; 20] {
        self.net.address(i).to_bytes()
    }

    fn call(&mut self, from: usize, routine: &str, args: Vec<u8>) -> Receipt {
        let register = self.register;
        support::call(&mut self.net, from, register, routine, args)
    }

    fn view(&self, routine: &str, args: Vec<u8>) -> Vec<u8> {
        support::view(&self.net, self.register, routine, args)
    }

    fn view_bool(&self, routine: &str, args: Vec<u8>) -> bool {
        match self.view(routine, args).as_slice() {
            [0] => false,
            [1] => true,
            other => panic!("not a Boolean: {other:?}"),
        }
    }

    fn refused(&self, r: &Receipt, error: &str) {
        assert_eq!(
            support::error_name(&self.package, Some(&self.register), r),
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
            .address(&self.register.to_bytes())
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

    /// Carries out an ABS-014 change through its registrars (the same three accounts).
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

    /// Registers an ABS-014 institution with G1 as its key administrator.
    fn institution(
        &mut self,
        code: &str,
        keys: &[[u8; 32]],
        reps: &[(usize, [u8; 32])],
    ) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(&format!("Office {code}"))
            .text(code)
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
        for (who, role) in reps {
            e.address(&self.addr(*who)).hash(role).u64(0).nothing();
        }
        let params = e.finish();
        self.registrars("abs014.register", "register", &params);
        support::view(
            &self.net,
            self.registry,
            "institutionId",
            Encoder::new().text(code).finish(),
        )
        .try_into()
        .unwrap()
    }

    fn institution_status(&mut self, institution: &[u8; 32], kind: &str) {
        let mut e = Encoder::new();
        e.hash(institution);
        cite(&mut e, 81);
        let routine = kind.strip_prefix("abs014.").unwrap().to_owned();
        self.registrars(kind, &routine, &e.finish());
    }

    fn definition(code: &str, issuers: &[[u8; 32]], max_validity: u64, issuing: bool) -> Vec<u8> {
        let mut e = Encoder::new();
        e.text(code).count(issuers.len());
        for i in issuers {
            e.hash(i);
        }
        e.hash(&schema_of(code))
            .text(&format!("https://schema.example/{code}"))
            .text("abs.schema/v1");
        e.u64(max_validity).boolean(issuing);
        cite(&mut e, 82);
        e.finish()
    }

    fn define(
        &mut self,
        code: &str,
        issuers: &[[u8; 32]],
        max_validity: u64,
        issuing: bool,
    ) -> Receipt {
        let params = World::definition(code, issuers, max_validity, issuing);
        self.governed("abs013.defineType", "defineType", &params)
    }

    /// A fresh credential of `kind` from `issuer`, valid for a year.
    fn credential(&mut self, issuer: [u8; 32], kind: [u8; 32]) -> Credential {
        self.serial += 1;
        let code = if kind == id_card() {
            "abs.credential.national-id"
        } else {
            "abs.credential.driving-licence"
        };
        Credential {
            id: blake3_text(&format!("credential-{}", self.serial)),
            issuer,
            subject: commitment(self.serial, "synthetic-subject"),
            kind,
            schema: schema_of(code),
            expires: next_block_ms(&self.net) + 365 * DAY_MS,
        }
    }

    fn sign(&self, c: &Credential, key: u8) -> [u8; 64] {
        signer(key)
            .sign(&Hash32::from_bytes(c.claim(&self.register)))
            .to_bytes()
    }

    fn issue_as(&mut self, who: usize, c: &Credential, key: u8) -> Receipt {
        let signature = self.sign(c, key);
        self.call(who, "issueCredential", c.issuance(&public(key), &signature))
    }

    /// An interior-ministry national id card, issued by ISSUER_A with key 1.
    fn issued(&mut self) -> (Credential, [u8; 64]) {
        let c = self.credential(self.int, id_card());
        World::ok(&self.issue_as(ISSUER_A, &c, 1));
        let signature = self.sign(&c, 1);
        (c, signature)
    }

    fn status(&self, id: &[u8; 32]) -> Status {
        decode_status(&self.view("status", id.to_vec()))
    }

    fn verify(&self, c: &Credential, subject: &[u8; 32], signature: &[u8; 64]) -> bool {
        self.view_bool("verify", cat(&[&c.id, subject, signature]))
    }

    fn current(&self, id: &[u8; 32]) -> bool {
        self.view_bool("isCurrent", id.to_vec())
    }

    fn change(&mut self, who: usize, routine: &str, id: &[u8; 32], reason: Option<u16>) -> Receipt {
        let mut args = id.to_vec();
        if let Some(code) = reason {
            args.extend_from_slice(&code.to_le_bytes());
        }
        self.call(who, routine, args)
    }

    fn revocation(id: &[u8; 32], reason: u16) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(id).u16(reason);
        cite(&mut e, 83);
        e.finish()
    }
}

fn schema_of(code: &str) -> [u8; 32] {
    blake3_text(&format!("schema:{code}"))
}

// ---------------------------------------------------------------- deployment and types

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 13, &Codes::load().unwrap()).is_empty());
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes().to_vec()
    );
    assert_eq!(w.view("governorThreshold", Vec::new()), vec![2]);
    assert_eq!(w.view("issuerRole", Vec::new()), issuer_role().to_vec());
    let mut info = Encoder::new();
    info.u16(13)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 13, 1).unwrap());
    assert_eq!(w.view("absInfo", Vec::new()), info.finish());
    assert!(w.view_bool("supportsInterface", interface::core_id().to_vec()));
    assert!(!w.view_bool("supportsInterface", [3; 32].to_vec()));
}

#[test]
fn c02_the_constructor_refuses_bad_governors_and_settings() {
    let mut w = world();
    let a = w.addr(G1);
    let b = w.addr(G2);
    let registry = w.registry.to_bytes();
    let source = support::source(IDENTITY_SOURCE);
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

#[test]
fn c03_credential_types_are_defined_by_the_governors() {
    let mut w = world();
    let mut card = Encoder::new();
    card.hash(&id_card())
        .text("abs.credential.national-id")
        .count(1)
        .hash(&w.int);
    let stored = w.view("credentialType", id_card().to_vec());
    assert!(
        stored.starts_with(&card.finish()),
        "id is blake3 of the code"
    );

    let int = w.int;
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (World::definition("", &[int], DAY_MS, true), "InvalidInput"),
        (
            World::definition("abs.credential.x", &[], DAY_MS, true),
            "InvalidInput",
        ),
        (
            World::definition("abs.credential.x", &[int], 0, true),
            "InvalidInput",
        ),
        (
            World::definition("abs.credential.x", &[int, int], DAY_MS, true),
            "AlreadyExists",
        ),
        (
            World::definition("abs.credential.x", &[int, [9; 32]], DAY_MS, true),
            "NotFound",
        ),
    ];
    for (params, wanted) in cases {
        let r = w.governed("abs013.defineType", "defineType", &params);
        w.refused(&r, wanted);
    }
    let r = w.call(
        ISSUER_A,
        "defineType",
        cat(&[
            &World::definition("abs.credential.x", &[int], DAY_MS, true),
            &[1; 32],
        ]),
    );
    w.refused(&r, "Unauthorized");
    let r = support::simulate(&w.net, w.register, "credentialType", [4; 32].to_vec());
    w.refused(&r, "NotFound");

    // Redefining replaces: the transport authority may now issue id cards too.
    let trn = w.trn;
    World::ok(&w.define(
        "abs.credential.national-id",
        &[int, trn],
        10 * 365 * DAY_MS,
        true,
    ));
    let c = w.credential(trn, id_card());
    World::ok(&w.issue_as(ISSUER_B, &c, 2));
}

// ---------------------------------------------------------------- issuance

#[test]
fn c04_the_claim_digest_is_the_off_chain_digest_and_binds_the_register() {
    let mut w = world();
    let (c, _) = w.issued();
    assert_eq!(
        w.view("claimHash", c.id.to_vec()),
        c.claim(&w.register).to_vec()
    );
    assert_ne!(c.claim(&w.registry), c.claim(&w.register));
}

#[test]
fn c05_issuance_stores_only_status_and_a_commitment() {
    let mut w = world();
    let c = w.credential(w.int, id_card());
    let at = next_block_ms(&w.net);
    let r = w.issue_as(ISSUER_A, &c, 1);
    World::ok(&r);
    assert_eq!(
        w.status(&c.id),
        Status {
            id: c.id,
            issuer: w.int,
            subject: c.subject,
            kind: id_card(),
            schema: c.schema,
            issued: at,
            expires: c.expires,
            status: ACTIVE,
            key: public(1),
            reason: 0,
            changed: at,
        }
    );
    assert!(w.current(&c.id));
    assert!(w.view_bool("isCommitmentUsed", c.subject.to_vec()));
    let signature = w.sign(&c, 1);
    assert!(w.verify(&c, &c.subject, &signature));

    let event = r.events.last().unwrap();
    let mut data = Encoder::new();
    data.u16(13)
        .u64(1 << 32)
        .hash(&c.id)
        .address(&w.addr(ISSUER_A))
        .u64(u64::from_le_bytes(event.data[62..70].try_into().unwrap()))
        .hash(&w.int)
        .hash(&id_card())
        .u64(c.expires);
    assert_eq!(
        event.data,
        data.finish(),
        "the event carries no subject data"
    );
    assert!(
        !event.data.windows(32).any(|x| x == c.subject),
        "the commitment is not in the event"
    );

    // The issuer's second key works too.
    let second = w.credential(w.int, id_card());
    World::ok(&w.issue_as(ISSUER_A, &second, 3));
}

#[test]
fn c06_malformed_or_unauthorised_issuance_is_refused() {
    let mut w = world();
    let (first, _) = w.issued();
    let base = w.credential(w.int, id_card());

    let mut unknown_type = base.clone();
    unknown_type.kind = [5; 32];
    let r = w.issue_as(ISSUER_A, &unknown_type, 1);
    w.refused(&r, "NotFound");
    // TRN may issue licences only.
    let mut not_allowed = base.clone();
    not_allowed.issuer = w.trn;
    let r = w.issue_as(ISSUER_B, &not_allowed, 2);
    w.refused(&r, "IssuerNotAllowed");
    for who in [OUTSIDER, CLERK, ISSUER_B, G1] {
        let r = w.issue_as(who, &base, 1);
        w.refused(&r, "RoleMissing");
    }
    let mut zero_id = base.clone();
    zero_id.id = [0; 32];
    let r = w.issue_as(ISSUER_A, &zero_id, 1);
    w.refused(&r, "InvalidInput");
    let mut zero_subject = base.clone();
    zero_subject.subject = [0; 32];
    let r = w.issue_as(ISSUER_A, &zero_subject, 1);
    w.refused(&r, "InvalidInput");
    let mut same_id = base.clone();
    same_id.id = first.id;
    let r = w.issue_as(ISSUER_A, &same_id, 1);
    w.refused(&r, "AlreadyExists");
    let mut same_subject = base.clone();
    same_subject.subject = first.subject;
    let r = w.issue_as(ISSUER_A, &same_subject, 1);
    w.refused(&r, "CommitmentReused");
    let mut lapsed = base.clone();
    lapsed.expires = next_block_ms(&w.net);
    let r = w.issue_as(ISSUER_A, &lapsed, 1);
    w.refused(&r, "InvalidInput");
    let mut too_long = base.clone();
    too_long.expires = next_block_ms(&w.net) + 10 * 365 * DAY_MS + 1;
    let r = w.issue_as(ISSUER_A, &too_long, 1);
    w.refused(&r, "InvalidInput");
    // TRN's key is not one of INT's keys.
    let r = w.issue_as(ISSUER_A, &base, 2);
    w.refused(&r, "IssuerKeyUnknown");
    // INT's key 1 named, signed by key 3; or signed over other contents.
    let signature = w.sign(&base, 3);
    let r = w.call(
        ISSUER_A,
        "issueCredential",
        base.issuance(&public(1), &signature),
    );
    w.refused(&r, "InvalidSignature");
    let mut altered = base.clone();
    altered.expires -= 1;
    let signature = w.sign(&altered, 1);
    let r = w.call(
        ISSUER_A,
        "issueCredential",
        base.issuance(&public(1), &signature),
    );
    w.refused(&r, "InvalidSignature");

    // A retired type issues nothing new; what was issued keeps its status.
    let int = w.int;
    World::ok(&w.define("abs.credential.national-id", &[int], DAY_MS, false));
    let r = w.issue_as(ISSUER_A, &base, 1);
    w.refused(&r, "InvalidState");
    assert!(w.current(&first.id));
    assert!(!w.view_bool("isCommitmentUsed", base.subject.to_vec()));
}

#[test]
fn c07_a_suspended_or_dissolved_institution_cannot_issue_or_change_credentials() {
    let mut w = world();
    let (c, signature) = w.issued();
    let int = w.int;
    w.institution_status(&int, "abs014.suspend");
    let fresh = w.credential(int, id_card());
    let r = w.issue_as(ISSUER_A, &fresh, 1);
    w.refused(&r, "RoleMissing");
    let r = w.change(ISSUER_A, "suspend", &c.id, Some(1));
    w.refused(&r, "RoleMissing");
    assert!(
        w.verify(&c, &c.subject, &signature),
        "issued credentials stand"
    );

    w.institution_status(&int, "abs014.reinstate");
    World::ok(&w.issue_as(ISSUER_A, &fresh, 1));
    w.institution_status(&int, "abs014.dissolve");
    let r = w.change(ISSUER_A, "revoke", &c.id, Some(4));
    w.refused(&r, "RoleMissing");
    // Only the governors can still revoke a dissolved issuer's credentials.
    let r = w.governed(
        "abs013.revoke",
        "revokeByGovernors",
        &World::revocation(&c.id, 4),
    );
    World::ok(&r);
    assert_eq!(w.status(&c.id).status, REVOKED);
    assert!(!w.verify(&c, &c.subject, &signature));
}

// ---------------------------------------------------------------- verification

#[test]
fn c08_verify_is_true_only_for_a_current_credential_its_subject_and_its_issuers_signature() {
    let mut w = world();
    let (c, signature) = w.issued();
    assert!(w.verify(&c, &c.subject, &signature));
    assert!(!w.verify(&c, &commitment(99, "synthetic-subject"), &signature));
    assert!(
        !w.verify(&c, &c.subject, &w.sign(&c, 3)),
        "another key of the issuer"
    );
    let mut bad = signature;
    bad[0] ^= 1;
    assert!(!w.verify(&c, &c.subject, &bad));
    let mut unknown = c.clone();
    unknown.id = [8; 32];
    assert!(!w.verify(&unknown, &c.subject, &signature));
    assert!(!w.current(&unknown.id));
    let r = support::simulate(&w.net, w.register, "status", [8; 32].to_vec());
    w.refused(&r, "NotFound");

    World::ok(&w.change(ISSUER_A, "suspend", &c.id, Some(3)));
    assert!(!w.verify(&c, &c.subject, &signature));
    World::ok(&w.change(ISSUER_A, "reinstate", &c.id, None));
    assert!(w.verify(&c, &c.subject, &signature));

    // Expiry ends it without any transaction.
    let mut short = w.credential(w.int, id_card());
    short.expires = next_block_ms(&w.net) + 60_000;
    World::ok(&w.issue_as(ISSUER_A, &short, 1));
    let short_signature = w.sign(&short, 1);
    assert!(w.verify(&short, &short.subject, &short_signature));
    w.net.skip_slots(60_000 / SLOT_MS);
    assert!(!w.current(&short.id));
    assert!(!w.verify(&short, &short.subject, &short_signature));
    assert_eq!(
        w.status(&short.id).status,
        ACTIVE,
        "expiry is derived, not stored"
    );
}

// ---------------------------------------------------------------- status changes

#[test]
fn c09_status_changes_follow_the_allow_list_and_revocation_is_final() {
    let mut w = world();
    let (c, _) = w.issued();
    let r = w.change(ISSUER_A, "reinstate", &c.id, None);
    w.refused(&r, "InvalidState");
    for reason in [0u16, 7] {
        let r = w.change(ISSUER_A, "suspend", &c.id, Some(reason));
        w.refused(&r, "InvalidInput");
    }
    let at = next_block_ms(&w.net);
    let r = w.change(ISSUER_A, "suspend", &c.id, Some(2));
    World::ok(&r);
    let s = w.status(&c.id);
    assert_eq!((s.status, s.reason, s.changed), (SUSPENDED, 2, at));
    let event = r.events.last().unwrap();
    let tail = cat(&[
        &ACTIVE.to_le_bytes(),
        &SUSPENDED.to_le_bytes(),
        &2u16.to_le_bytes(),
        &[0; 32],
    ]);
    assert!(event.data.ends_with(&tail), "{:?}", event.data);
    let r = w.change(ISSUER_A, "suspend", &c.id, Some(2));
    w.refused(&r, "InvalidState");
    World::ok(&w.change(ISSUER_A, "reinstate", &c.id, None));
    assert_eq!(w.status(&c.id).reason, 0);

    World::ok(&w.change(ISSUER_A, "revoke", &c.id, Some(1)));
    assert_eq!(
        (w.status(&c.id).status, w.status(&c.id).reason),
        (REVOKED, 1)
    );
    for (routine, reason) in [
        ("suspend", Some(1)),
        ("reinstate", None),
        ("revoke", Some(1)),
    ] {
        let r = w.change(ISSUER_A, routine, &c.id, reason);
        w.refused(&r, "InvalidState");
    }
    let r = w.governed(
        "abs013.revoke",
        "revokeByGovernors",
        &World::revocation(&c.id, 1),
    );
    w.refused(&r, "InvalidState");
    // A revoked credential's commitment stays used.
    assert!(w.view_bool("isCommitmentUsed", c.subject.to_vec()));

    // A suspended credential can be revoked; an expired one cannot be reinstated.
    let mut short = w.credential(w.int, id_card());
    short.expires = next_block_ms(&w.net) + 30_000;
    World::ok(&w.issue_as(ISSUER_A, &short, 1));
    World::ok(&w.change(ISSUER_A, "suspend", &short.id, Some(5)));
    w.net.skip_slots(30_000 / SLOT_MS);
    let r = w.change(ISSUER_A, "reinstate", &short.id, None);
    w.refused(&r, "Expired");
    World::ok(&w.change(ISSUER_A, "revoke", &short.id, Some(5)));
}

#[test]
fn c10_only_the_issuers_own_representatives_change_its_credentials() {
    let mut w = world();
    let (c, _) = w.issued();
    for who in [ISSUER_B, CLERK, OUTSIDER, G1] {
        for (routine, reason) in [("suspend", Some(1)), ("revoke", Some(1))] {
            let r = w.change(who, routine, &c.id, reason);
            w.refused(&r, "RoleMissing");
        }
    }
    let r = w.change(ISSUER_A, "suspend", &[6; 32], Some(1));
    w.refused(&r, "NotFound");
    assert_eq!(w.status(&c.id).status, ACTIVE);
}

#[test]
fn c11_governor_revocation_needs_the_threshold_a_basis_and_runs_once() {
    let mut w = world();
    let (c, _) = w.issued();
    let params = World::revocation(&c.id, 3);
    let reference = w.next_reference();
    let action = w.action("abs013.revoke", &params, &reference);
    World::ok(&w.call(G1, "approve", action.to_vec()));
    let r = w.call(G3, "revokeByGovernors", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
    World::ok(&w.call(G2, "approve", action.to_vec()));
    let r = w.call(OUTSIDER, "revokeByGovernors", cat(&[&params, &reference]));
    w.refused(&r, "Unauthorized");
    World::ok(&w.call(G3, "revokeByGovernors", cat(&[&params, &reference])));
    assert!(w.view_bool("isExecuted", action.to_vec()));
    let r = w.call(G3, "revokeByGovernors", cat(&[&params, &reference]));
    w.refused(&r, "Replay");
    let s = w.status(&c.id);
    assert_eq!((s.status, s.reason), (REVOKED, 3));

    let (d, _) = w.issued();
    for reason in [0u16, 7] {
        let r = w.governed(
            "abs013.revoke",
            "revokeByGovernors",
            &World::revocation(&d.id, reason),
        );
        w.refused(&r, "InvalidInput");
    }
    let r = w.governed(
        "abs013.revoke",
        "revokeByGovernors",
        &World::revocation(&[2; 32], 1),
    );
    w.refused(&r, "NotFound");
    // A governor revocation must cite its basis.
    let mut uncited = Encoder::new();
    uncited.hash(&d.id).u16(1).hash(&[0; 32]).text("").text("");
    let r = w.governed("abs013.revoke", "revokeByGovernors", &uncited.finish());
    w.refused(&r, "InvalidInput");
    assert_eq!(w.status(&d.id).status, ACTIVE);
}

#[test]
fn c12_approvals_expire_and_die_with_the_governor_set() {
    let mut w = world();
    let (c, _) = w.issued();
    let params = World::revocation(&c.id, 1);
    let reference = w.next_reference();
    let action = w.action("abs013.revoke", &params, &reference);
    World::ok(&w.call(G1, "approve", action.to_vec()));
    let r = w.call(G1, "approve", action.to_vec());
    w.refused(&r, "AlreadyExists");
    World::ok(&w.call(G1, "revokeApproval", action.to_vec()));
    let r = w.call(G1, "revokeApproval", action.to_vec());
    w.refused(&r, "NotFound");
    World::ok(&w.call(G1, "approve", action.to_vec()));
    for _ in 0..=WINDOW {
        w.net.produce(vec![]).unwrap();
    }
    let r = w.call(G2, "approve", action.to_vec());
    w.refused(&r, "Expired");

    // A new governor set: approvals given under the old epoch no longer match.
    let reference = w.next_reference();
    let stale = w.action("abs013.revoke", &params, &reference);
    World::ok(&w.call(G1, "approve", stale.to_vec()));
    World::ok(&w.call(G2, "approve", stale.to_vec()));
    let mut change = Encoder::new();
    change.count(3);
    for g in [G1, G2, OUTSIDER] {
        change.address(&w.addr(g));
    }
    change.u8(2);
    cite(&mut change, 84);
    World::ok(&w.governed(
        "abs013.replaceGovernors",
        "replaceGovernors",
        &change.finish(),
    ));
    assert_eq!(
        w.view("governorEpoch", Vec::new()),
        2u64.to_le_bytes().to_vec()
    );
    let r = w.call(G1, "revokeByGovernors", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
    let r = w.call(G3, "approve", [1; 32].to_vec());
    w.refused(&r, "Unauthorized");
    assert_eq!(w.status(&c.id).status, ACTIVE);
}

// ---------------------------------------------------------------- privacy

#[test]
fn c13_commitments_are_salted_and_unlinkable_on_chain() {
    let mut w = world();
    // Two credentials of the same synthetic subject from two issuers, each with its own salt.
    let mut card = w.credential(w.int, id_card());
    card.subject = commitment(201, "synthetic-subject-42");
    World::ok(&w.issue_as(ISSUER_A, &card, 1));
    let mut permit = w.credential(w.trn, licence());
    permit.subject = commitment(202, "synthetic-subject-42");
    World::ok(&w.issue_as(ISSUER_B, &permit, 2));
    let a = w.status(&card.id);
    let b = w.status(&permit.id);
    assert_ne!(a.subject, b.subject);
    // Reusing a salt, the mistake that would link them, is refused.
    let mut reused = w.credential(w.trn, licence());
    reused.subject = card.subject;
    let r = w.issue_as(ISSUER_B, &reused, 2);
    w.refused(&r, "CommitmentReused");
    // Nothing stored is the subject identifier or derived from it without a salt.
    let unsalted = *blake3::hash(b"synthetic-subject-42").as_bytes();
    for s in [&a, &b] {
        assert_ne!(s.subject, unsalted);
        assert_ne!(s.id, unsalted);
    }
}

// ---------------------------------------------------------------- permissions

#[test]
fn c14_governor_routines_refuse_everyone_else_and_change_nothing() {
    let mut w = world();
    let (c, _) = w.issued();
    let before = w.view("status", c.id.to_vec());
    let int = w.int;
    let mut change = Encoder::new();
    change.count(1).address(&w.addr(OUTSIDER)).u8(1);
    cite(&mut change, 85);
    let change = change.finish();
    let routines: Vec<(&str, Vec<u8>)> = vec![
        (
            "defineType",
            World::definition("abs.credential.x", &[int], DAY_MS, true),
        ),
        ("revokeByGovernors", World::revocation(&c.id, 1)),
        ("replaceGovernors", change),
    ];
    for (routine, params) in routines {
        for who in [OUTSIDER, ISSUER_A] {
            let r = w.call(who, routine, cat(&[&params, &[9; 32]]));
            w.refused(&r, "Unauthorized");
        }
    }
    for routine in ["approve", "revokeApproval"] {
        let r = w.call(ISSUER_A, routine, [1; 32].to_vec());
        w.refused(&r, "Unauthorized");
    }
    assert_eq!(w.view("status", c.id.to_vec()), before);
    let r = support::simulate(
        &w.net,
        w.register,
        "credentialType",
        blake3_text("abs.credential.x").to_vec(),
    );
    w.refused(&r, "NotFound");
}

// ---------------------------------------------------------------- invariants

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Model {
    status: u16,
    expires: u64,
}

#[test]
fn c15_random_operation_sequences_match_the_model() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};

    let mut runner = TestRunner::new(Config {
        cases: 6,
        rng_seed: RngSeed::Fixed(13_013),
        failure_persistence: None,
        ..Config::default()
    });
    // (operation, credential 0..4, amount)
    let op = (0u8..6, 0usize..4, 1u64..40);
    runner
        .run(&proptest::collection::vec(op, 6..16), |ops| {
            let mut w = world();
            let mut held: Vec<Option<(Credential, [u8; 64], Model)>> = vec![None; 4];
            for (kind, i, amount) in ops {
                match (kind, held[i].clone()) {
                    (0, None) => {
                        let mut c = w.credential(w.int, id_card());
                        c.expires = next_block_ms(&w.net) + amount * 1_000;
                        World::ok(&w.issue_as(ISSUER_A, &c, 1));
                        let signature = w.sign(&c, 1);
                        let expires = c.expires;
                        held[i] = Some((
                            c,
                            signature,
                            Model {
                                status: ACTIVE,
                                expires,
                            },
                        ));
                    }
                    (1, Some((c, s, m))) => {
                        let r = w.change(ISSUER_A, "suspend", &c.id, Some(1));
                        if m.status == ACTIVE {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            held[i] = Some((
                                c,
                                s,
                                Model {
                                    status: SUSPENDED,
                                    ..m
                                },
                            ));
                        } else {
                            w.refused(&r, "InvalidState");
                        }
                    }
                    (2, Some((c, s, m))) => {
                        let r = w.change(ISSUER_A, "reinstate", &c.id, None);
                        let live = next_block_ms(&w.net) < m.expires;
                        if m.status == SUSPENDED && live {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            held[i] = Some((
                                c,
                                s,
                                Model {
                                    status: ACTIVE,
                                    ..m
                                },
                            ));
                        } else if m.status == SUSPENDED {
                            w.refused(&r, "Expired");
                        } else {
                            w.refused(&r, "InvalidState");
                        }
                    }
                    (3 | 4, Some((c, s, m))) => {
                        let r = if kind == 3 {
                            w.change(ISSUER_A, "revoke", &c.id, Some(2))
                        } else {
                            w.governed(
                                "abs013.revoke",
                                "revokeByGovernors",
                                &World::revocation(&c.id, 2),
                            )
                        };
                        if m.status == REVOKED {
                            w.refused(&r, "InvalidState");
                        } else {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            held[i] = Some((
                                c,
                                s,
                                Model {
                                    status: REVOKED,
                                    ..m
                                },
                            ));
                        }
                    }
                    (5, _) => w.net.skip_slots(amount * 1_000 / SLOT_MS),
                    _ => {}
                }
                // The model: stored status as tracked; current and verifiable only while
                // active and unexpired; revocation never undone.
                let now = next_block_ms(&w.net);
                for (c, signature, m) in held.iter().flatten() {
                    let s = w.status(&c.id);
                    prop_assert_eq!(s.status, m.status);
                    let current = m.status == ACTIVE && now < m.expires;
                    prop_assert_eq!(w.current(&c.id), current);
                    prop_assert_eq!(w.verify(c, &c.subject, signature), current);
                }
            }
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------- resources

#[test]
fn c16_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    // Sixteen issuers, the interior ministry last: the longest allow-list walk.
    let mut issuers: Vec<[u8; 32]> = (0..15)
        .map(|n| w.institution(&format!("X{n}"), &[[50 + n; 32]], &[]))
        .collect();
    issuers.push(w.int);
    let r = w.define(
        "abs.credential.national-id",
        &issuers,
        10 * 365 * DAY_MS,
        true,
    );
    World::ok(&r);
    let define = r.eu_used;
    let c = w.credential(w.int, id_card());
    let r = w.issue_as(ISSUER_A, &c, 3);
    World::ok(&r);
    let issue = r.eu_used;
    let signature = w.sign(&c, 3);
    let r = support::simulate(
        &w.net,
        w.register,
        "verify",
        cat(&[&c.id, &c.subject, &signature]),
    );
    World::ok(&r);
    let verify = r.eu_used;
    let r = w.change(ISSUER_A, "suspend", &c.id, Some(1));
    World::ok(&r);
    let suspend = r.eu_used;
    assert!(define <= 460_000, "defineType, 16 issuers: {define}");
    assert!(issue <= 100_000, "issueCredential: {issue}");
    assert!(verify <= 23_000, "verify: {verify}");
    assert!(suspend <= 59_000, "suspend: {suspend}");
}
