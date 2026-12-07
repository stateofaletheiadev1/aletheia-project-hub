//! ABS-016 Government Document, end to end: `Abs016GovernmentDocument.arno` and the ABS-014
//! registry its issuers belong to, compiled by the real compiler and driven by signed
//! transactions on a devnet running protocol version 4. Documents, holders and references are
//! synthetic. Test names map to the conformance requirements in docs/abs/standards/ABS-016.md.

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
use aletheia_core::{AceReader, Address};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::{Devnet, SLOT_MS};
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
/// Document issuer of the education ministry ("EDU").
const ISSUER_A: usize = 4;
/// Document issuer of the transport authority ("TRN").
const ISSUER_B: usize = 5;
/// A representative of "EDU" in another role.
const CLERK: usize = 6;
const OUTSIDER: usize = 7;
const ACCOUNTS: usize = 8;
const WINDOW: u64 = 20;

const CERTIFICATE: u16 = 0;
const LICENCE: u16 = 1;
const NOTICE: u16 = 3;

const VALID: u16 = 0;
const SUPERSEDED: u16 = 1;
const SUSPENDED: u16 = 2;
const REVOKED: u16 = 3;

const DAY_MS: u64 = 86_400_000;

const DOCUMENT_SOURCE: &str =
    "contracts/standards/abs-016-government-document/Abs016GovernmentDocument.arno";
const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";

fn issuer_role() -> [u8; 32] {
    blake3_text("abs.role.document.issuer")
}

/// A salted holder commitment as an issuer computes it off chain. Synthetic holders only.
fn commitment(salt: u8, holder: &str) -> [u8; 32] {
    let mut input = vec![salt; 32];
    input.extend_from_slice(holder.as_bytes());
    *blake3::hash(&input).as_bytes()
}

/// The hash a holder or third party computes over their copy of a document.
fn content(text: &str) -> [u8; 32] {
    *blake3::hash(text.as_bytes()).as_bytes()
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://law.example/{n}"))
        .text("abs.source/v1");
}

fn schema(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://schema.example/document/{n}"))
        .text("abs.schema/v1");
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

fn optional_u64(e: &mut Encoder, v: Option<u64>) {
    match v {
        Some(x) => e.some().u64(x),
        None => e.nothing(),
    };
}

// ---------------------------------------------------------------- documents

#[derive(Clone)]
struct Draft {
    issuer: [u8; 32],
    reference: [u8; 32],
    kind: u16,
    type_code: [u8; 32],
    content: [u8; 32],
    holder: Option<[u8; 32]>,
    from: u64,
    to: Option<u64>,
    schema: u8,
}

impl Draft {
    fn issuance(&self) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.issuer)
            .hash(&self.reference)
            .variant(self.kind)
            .hash(&self.type_code)
            .hash(&self.content);
        match self.holder {
            Some(h) => e.some().hash(&h),
            None => e.nothing(),
        };
        e.u64(self.from);
        optional_u64(&mut e, self.to);
        schema(&mut e, self.schema);
        e.finish()
    }
}

fn supersession(document: &[u8; 32], content: &[u8; 32], from: u64, to: Option<u64>) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(document).hash(content).u64(from);
    optional_u64(&mut e, to);
    schema(&mut e, 2);
    e.finish()
}

fn revocation(document: &[u8; 32], reason: u16) -> Vec<u8> {
    let mut e = Encoder::new();
    e.hash(document).u16(reason);
    cite(&mut e, 83);
    e.finish()
}

fn optional_hash(r: &mut AceReader<'_>) -> Option<[u8; 32]> {
    match r.u8().unwrap() {
        0 => None,
        1 => Some(r.array().unwrap()),
        other => panic!("tag {other}"),
    }
}

#[derive(Debug, PartialEq, Eq, Clone)]
struct Doc {
    id: [u8; 32],
    issuer: [u8; 32],
    kind: u16,
    type_code: [u8; 32],
    content: [u8; 32],
    holder: Option<[u8; 32]>,
    issued: u64,
    from: u64,
    to: Option<u64>,
    status: u16,
    revision: u32,
    root: [u8; 32],
    previous: Option<[u8; 32]>,
    superseded_by: Option<[u8; 32]>,
    schema: [u8; 32],
    reason: u16,
    changed: u64,
}

fn decode_doc(bytes: &[u8]) -> Doc {
    let mut r = AceReader::new(bytes);
    let id = r.array().unwrap();
    let issuer = r.array().unwrap();
    let kind = r.u16().unwrap();
    let type_code = r.array().unwrap();
    let content = r.array().unwrap();
    let holder = optional_hash(&mut r);
    let issued = r.u64().unwrap();
    let from = r.u64().unwrap();
    let to = match r.u8().unwrap() {
        0 => None,
        _ => Some(r.u64().unwrap()),
    };
    let status = r.u16().unwrap();
    let revision = r.u32().unwrap();
    let root = r.array().unwrap();
    let previous = optional_hash(&mut r);
    let superseded_by = optional_hash(&mut r);
    let schema = r.array().unwrap();
    r.bytes(200).unwrap();
    r.bytes(64).unwrap();
    let reason = r.u16().unwrap();
    let changed = r.u64().unwrap();
    r.finish().unwrap();
    Doc {
        id,
        issuer,
        kind,
        type_code,
        content,
        holder,
        issued,
        from,
        to,
        status,
        revision,
        root,
        previous,
        superseded_by,
        schema,
        reason,
        changed,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Check {
    valid: bool,
    status: u16,
    issuer: [u8; 32],
    revision: u32,
    latest: [u8; 32],
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    register: Address,
    package: Package,
    registry: Address,
    /// "EDU": ISSUER_A issues, CLERK holds another role.
    edu: [u8; 32],
    /// "TRN": ISSUER_B issues.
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
        &support::source(DOCUMENT_SOURCE),
        governor_args(&governors, 2, WINDOW, &registry.to_bytes()),
    )
    .unwrap();
    let mut w = World {
        net,
        register,
        package,
        registry,
        edu: [0; 32],
        trn: [0; 32],
        reference: 0,
        serial: 0,
    };
    let other_role = blake3_text("abs.role.document.clerk");
    w.edu = w.institution(
        "EDU",
        &[[31; 32]],
        &[(ISSUER_A, issuer_role()), (CLERK, other_role)],
    );
    w.trn = w.institution("TRN", &[[32; 32]], &[(ISSUER_B, issuer_role())]);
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

    fn view_hash(&self, routine: &str, args: Vec<u8>) -> [u8; 32] {
        self.view(routine, args).try_into().unwrap()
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

    /// A fresh EDU certificate for a synthetic holder, in force now for a year.
    fn draft(&mut self) -> Draft {
        self.serial += 1;
        let now = next_block_ms(&self.net);
        Draft {
            issuer: self.edu,
            reference: blake3_text(&format!("EDU/CERT/{}", self.serial)),
            kind: CERTIFICATE,
            type_code: blake3_text("abs.doc.degree-certificate"),
            content: content(&format!("certificate {} version 1", self.serial)),
            holder: Some(commitment(self.serial, "synthetic-holder")),
            from: now,
            to: Some(now + 365 * DAY_MS),
            schema: 1,
        }
    }

    fn id_of(&self, d: &Draft) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text("abs016.document")
            .u32(CHAIN_ID)
            .address(&self.register.to_bytes())
            .hash(&d.issuer)
            .hash(&d.reference);
        hash_of(&e.finish())
    }

    fn version_of(&self, root: &[u8; 32], revision: u32) -> [u8; 32] {
        if revision <= 1 {
            return *root;
        }
        let mut e = Encoder::new();
        e.text("abs016.revision")
            .u32(CHAIN_ID)
            .address(&self.register.to_bytes())
            .hash(root)
            .u32(revision);
        hash_of(&e.finish())
    }

    fn issue_as(&mut self, who: usize, d: &Draft) -> Receipt {
        self.call(who, "issueDocument", d.issuance())
    }

    /// Issues a fresh EDU certificate through ISSUER_A; returns it and its id.
    fn issued(&mut self) -> (Draft, [u8; 32]) {
        let d = self.draft();
        World::ok(&self.issue_as(ISSUER_A, &d));
        let id = self.id_of(&d);
        (d, id)
    }

    fn supersede_as(&mut self, who: usize, id: &[u8; 32], new: &[u8; 32]) -> Receipt {
        let now = next_block_ms(&self.net);
        self.call(
            who,
            "supersede",
            supersession(id, new, now, Some(now + 365 * DAY_MS)),
        )
    }

    fn doc(&self, id: &[u8; 32]) -> Doc {
        decode_doc(&self.view("document", id.to_vec()))
    }

    fn verify(&self, id: &[u8; 32], copy: &[u8; 32]) -> Check {
        let bytes = self.view("verify", cat(&[id, copy]));
        let mut r = AceReader::new(&bytes);
        let check = Check {
            valid: r.bool().unwrap(),
            status: r.u16().unwrap(),
            issuer: r.array().unwrap(),
            revision: r.u32().unwrap(),
            latest: r.array().unwrap(),
        };
        r.finish().unwrap();
        check
    }

    fn history(&self, root: &[u8; 32], from: u32) -> (Vec<[u8; 32]>, Option<u32>) {
        let bytes = self.view("history", cat(&[root, &from.to_le_bytes()]));
        let mut r = AceReader::new(&bytes);
        let n = r.u32().unwrap();
        let versions = (0..n).map(|_| r.array().unwrap()).collect();
        let next = match r.u8().unwrap() {
            0 => None,
            _ => Some(r.u32().unwrap()),
        };
        r.finish().unwrap();
        (versions, next)
    }

    fn change(&mut self, who: usize, routine: &str, id: &[u8; 32], reason: Option<u16>) -> Receipt {
        let mut args = id.to_vec();
        if let Some(code) = reason {
            args.extend_from_slice(&code.to_le_bytes());
        }
        self.call(who, routine, args)
    }
}

// ---------------------------------------------------------------- deployment

#[test]
fn c01_deploys_with_its_settings_conventions_and_interfaces() {
    let w = world();
    assert!(conventions::check(&w.package, 16, &Codes::load().unwrap()).is_empty());
    assert_eq!(
        w.view("institutionRegistry", Vec::new()),
        w.registry.to_bytes().to_vec()
    );
    assert_eq!(w.view("governorThreshold", Vec::new()), vec![2]);
    assert_eq!(w.view("issuerRole", Vec::new()), issuer_role().to_vec());
    let mut info = Encoder::new();
    info.u16(16)
        .u64(1 << 32)
        .u64(1 << 32)
        .count(2)
        .hash(&interface::core_id())
        .hash(&interface::standard_id(&w.package, 16, 1).unwrap());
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
    let source = support::source(DOCUMENT_SOURCE);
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

// ---------------------------------------------------------------- issuance

#[test]
fn c03_issuance_stores_the_hash_and_minimal_metadata_under_a_predictable_id() {
    let mut w = world();
    let d = w.draft();
    let id = w.id_of(&d);
    assert_eq!(
        w.view_hash("documentId", cat(&[&d.issuer, &d.reference])),
        id
    );
    let at = next_block_ms(&w.net);
    let r = w.issue_as(ISSUER_A, &d);
    World::ok(&r);
    assert_eq!(
        w.doc(&id),
        Doc {
            id,
            issuer: w.edu,
            kind: CERTIFICATE,
            type_code: d.type_code,
            content: d.content,
            holder: d.holder,
            issued: at,
            from: d.from,
            to: d.to,
            status: VALID,
            revision: 1,
            root: id,
            previous: None,
            superseded_by: None,
            schema: [1; 32],
            reason: 0,
            changed: at,
        }
    );
    assert!(w.view_bool("isCommitmentUsed", d.holder.unwrap().to_vec()));
    assert_eq!(w.view_hash("latestVersion", id.to_vec()), id);

    let event = r.events.last().unwrap();
    let mut data = Encoder::new();
    data.u16(16)
        .u64(1 << 32)
        .hash(&id)
        .address(&w.addr(ISSUER_A))
        .u64(u64::from_le_bytes(event.data[62..70].try_into().unwrap()))
        .hash(&w.edu)
        .variant(CERTIFICATE)
        .hash(&d.type_code)
        .hash(&d.content);
    assert_eq!(event.data, data.finish());
    assert!(
        !event.data.windows(32).any(|x| x == d.holder.unwrap()),
        "the holder commitment is not in the event"
    );

    // A public notice about no one, open-ended; another institution may reuse a reference.
    let notice = Draft {
        issuer: w.trn,
        kind: NOTICE,
        holder: None,
        to: None,
        reference: d.reference,
        ..w.draft()
    };
    World::ok(&w.issue_as(ISSUER_B, &notice));
    let stored = w.doc(&w.id_of(&notice));
    assert_eq!(
        (stored.kind, stored.holder, stored.to),
        (NOTICE, None, None)
    );
    assert_ne!(w.id_of(&notice), id);
}

#[test]
fn c04_malformed_duplicate_or_unauthorised_issuance_is_refused() {
    let mut w = world();
    let (first, _) = w.issued();
    let base = w.draft();
    let now = next_block_ms(&w.net);
    let cases: Vec<(Draft, &str)> = vec![
        (
            Draft {
                reference: [0; 32],
                ..base.clone()
            },
            "InvalidInput",
        ),
        (
            Draft {
                content: [0; 32],
                ..base.clone()
            },
            "InvalidInput",
        ),
        (
            Draft {
                holder: Some([0; 32]),
                ..base.clone()
            },
            "InvalidInput",
        ),
        (
            Draft {
                from: now + DAY_MS,
                to: Some(now + DAY_MS),
                ..base.clone()
            },
            "InvalidInput",
        ),
        (
            Draft {
                from: now - DAY_MS,
                to: Some(now),
                ..base.clone()
            },
            "InvalidInput",
        ),
        (
            Draft {
                reference: first.reference,
                ..base.clone()
            },
            "AlreadyExists",
        ),
        (
            Draft {
                holder: first.holder,
                ..base.clone()
            },
            "SubjectCommitmentReused",
        ),
    ];
    for (d, wanted) in cases {
        let r = w.issue_as(ISSUER_A, &d);
        w.refused(&r, wanted);
    }
    // A schema must be named.
    let mut unnamed = base.issuance();
    let tail = Encoder::new()
        .hash(&[1; 32])
        .text("https://schema.example/document/1")
        .text("abs.schema/v1")
        .finish();
    unnamed.truncate(unnamed.len() - tail.len());
    unnamed.extend(Encoder::new().hash(&[1; 32]).text("").text("").finish());
    let r = w.call(ISSUER_A, "issueDocument", unnamed);
    w.refused(&r, "InvalidInput");
    // Only EDU's document issuers issue for EDU.
    for who in [OUTSIDER, CLERK, ISSUER_B, G1] {
        let r = w.issue_as(who, &base);
        w.refused(&r, "RoleMissing");
    }
    let r = w.issue_as(
        ISSUER_A,
        &Draft {
            issuer: [9; 32],
            ..base.clone()
        },
    );
    w.refused(&r, "RoleMissing");
    // Nothing of the refused attempts was kept.
    assert!(!w.view_bool("isCommitmentUsed", base.holder.unwrap().to_vec()));
    World::ok(&w.issue_as(ISSUER_A, &base));
}

// ---------------------------------------------------------------- scenario S5

#[test]
fn c05_a_certificate_is_verified_superseded_and_the_old_version_reports_it() {
    let mut w = world();
    let (d, v1) = w.issued();
    let edu = w.edu;
    // A third party hashes the copy it was shown.
    assert_eq!(
        w.verify(&v1, &d.content),
        Check {
            valid: true,
            status: VALID,
            issuer: edu,
            revision: 1,
            latest: v1,
        }
    );
    // A wrong hash: an altered or different copy.
    let forged = content("certificate 1 version 1, grade altered");
    assert!(!w.verify(&v1, &forged).valid);

    // The ministry corrects the certificate.
    let corrected = content("certificate 1 version 2");
    let r = w.supersede_as(ISSUER_A, &v1, &corrected);
    World::ok(&r);
    let v2 = w.version_of(&v1, 2);
    assert_eq!(
        w.view_hash("versionId", cat(&[&v1, &2u32.to_le_bytes()])),
        v2
    );
    let event = r.events.last().unwrap();
    assert_eq!(&event.data[10..42], &v2);
    assert!(
        event
            .data
            .ends_with(&cat(&[&v1, &2u32.to_le_bytes(), &corrected]))
    );

    // The old copy still matches its hash but reports Superseded and points to the new one.
    assert_eq!(
        w.verify(&v1, &d.content),
        Check {
            valid: false,
            status: SUPERSEDED,
            issuer: edu,
            revision: 1,
            latest: v2,
        }
    );
    assert_eq!(
        w.verify(&v2, &corrected),
        Check {
            valid: true,
            status: VALID,
            issuer: edu,
            revision: 2,
            latest: v2,
        }
    );
    assert!(!w.verify(&v2, &d.content).valid);
    let old = w.doc(&v1);
    let new = w.doc(&v2);
    assert_eq!(old.superseded_by, Some(v2));
    assert_eq!((new.previous, new.root, new.revision), (Some(v1), v1, 2));
    assert_eq!(
        (new.issuer, new.kind, new.type_code, new.holder),
        (old.issuer, old.kind, old.type_code, old.holder),
        "issuer, kind, type and holder carry over"
    );
    assert_eq!(w.history(&v1, 1), (vec![v1, v2], None));
    assert_eq!(w.view_hash("latestVersion", v1.to_vec()), v2);
}

#[test]
fn c06_only_a_valid_version_is_superseded_and_history_pages() {
    let mut w = world();
    let (_, v1) = w.issued();
    let mut ids = vec![v1];
    for n in 2..=18u32 {
        let latest = *ids.last().unwrap();
        World::ok(&w.supersede_as(ISSUER_A, &latest, &content(&format!("v{n}"))));
        ids.push(w.version_of(&v1, n));
    }
    let (page, next) = w.history(&v1, 1);
    assert_eq!((page.as_slice(), next), (&ids[..16], Some(17)));
    assert_eq!(w.history(&v1, 17), (ids[16..].to_vec(), None));
    assert_eq!(w.history(&v1, 19), (Vec::new(), None));
    let r = support::simulate(
        &w.net,
        w.register,
        "history",
        cat(&[&v1, &0u32.to_le_bytes()]),
    );
    w.refused(&r, "InvalidInput");
    // History and latest are kept under the first version's id only.
    let r = support::simulate(
        &w.net,
        w.register,
        "history",
        cat(&[&ids[3], &1u32.to_le_bytes()]),
    );
    w.refused(&r, "NotFound");
    let r = support::simulate(&w.net, w.register, "latestVersion", ids[3].to_vec());
    w.refused(&r, "NotFound");
    // Only the latest version can be superseded.
    let r = w.supersede_as(ISSUER_A, &ids[3], &content("fork"));
    w.refused(&r, "InvalidState");
    for who in [ISSUER_B, CLERK, OUTSIDER] {
        let r = w.supersede_as(who, &ids[17], &content("x"));
        w.refused(&r, "RoleMissing");
    }
    let r = w.supersede_as(ISSUER_A, &ids[17], &[0; 32]);
    w.refused(&r, "InvalidInput");
    let r = w.supersede_as(ISSUER_A, &[5; 32], &content("x"));
    w.refused(&r, "NotFound");
    // Neither a suspended nor a revoked document is superseded.
    World::ok(&w.change(ISSUER_A, "suspend", &ids[17], Some(1)));
    let r = w.supersede_as(ISSUER_A, &ids[17], &content("x"));
    w.refused(&r, "InvalidState");
    World::ok(&w.change(ISSUER_A, "revoke", &ids[17], Some(1)));
    let r = w.supersede_as(ISSUER_A, &ids[17], &content("x"));
    w.refused(&r, "InvalidState");
    assert_eq!(w.view_hash("latestVersion", v1.to_vec()), ids[17]);
}

#[test]
fn c07_verify_respects_the_validity_window_and_unknown_ids() {
    let mut w = world();
    let now = next_block_ms(&w.net);
    let d = Draft {
        from: now + 60_000,
        to: Some(now + 120_000),
        kind: LICENCE,
        ..w.draft()
    };
    World::ok(&w.issue_as(ISSUER_A, &d));
    let id = w.id_of(&d);
    let early = w.verify(&id, &d.content);
    assert_eq!(
        (early.valid, early.status),
        (false, VALID),
        "not yet in force"
    );
    w.net.skip_slots(70_000 / SLOT_MS);
    assert!(w.verify(&id, &d.content).valid);
    w.net.skip_slots(60_000 / SLOT_MS);
    let late = w.verify(&id, &d.content);
    assert_eq!(
        (late.valid, late.status),
        (false, VALID),
        "expiry is derived, not stored"
    );
    let r = support::simulate(&w.net, w.register, "verify", cat(&[&[8; 32], &d.content]));
    w.refused(&r, "NotFound");
    let r = support::simulate(&w.net, w.register, "document", [8; 32].to_vec());
    w.refused(&r, "NotFound");
}

// ---------------------------------------------------------------- status changes

#[test]
fn c08_status_changes_follow_the_allow_list_and_revocation_is_final() {
    let mut w = world();
    let (d, id) = w.issued();
    let r = w.change(ISSUER_A, "reinstate", &id, None);
    w.refused(&r, "InvalidState");
    for reason in [0u16, 7] {
        let r = w.change(ISSUER_A, "suspend", &id, Some(reason));
        w.refused(&r, "InvalidInput");
    }
    let at = next_block_ms(&w.net);
    let r = w.change(ISSUER_A, "suspend", &id, Some(2));
    World::ok(&r);
    let s = w.doc(&id);
    assert_eq!((s.status, s.reason, s.changed), (SUSPENDED, 2, at));
    assert!(!w.verify(&id, &d.content).valid);
    let tail = cat(&[
        &VALID.to_le_bytes(),
        &SUSPENDED.to_le_bytes(),
        &2u16.to_le_bytes(),
        &[0; 32],
    ]);
    assert!(r.events.last().unwrap().data.ends_with(&tail));
    let r = w.change(ISSUER_A, "suspend", &id, Some(2));
    w.refused(&r, "InvalidState");
    World::ok(&w.change(ISSUER_A, "reinstate", &id, None));
    assert_eq!(w.doc(&id).reason, 0);
    assert!(w.verify(&id, &d.content).valid);

    World::ok(&w.change(ISSUER_A, "revoke", &id, Some(1)));
    let s = w.doc(&id);
    assert_eq!((s.status, s.reason), (REVOKED, 1));
    for (routine, reason) in [
        ("suspend", Some(1)),
        ("reinstate", None),
        ("revoke", Some(1)),
    ] {
        let r = w.change(ISSUER_A, routine, &id, reason);
        w.refused(&r, "InvalidState");
    }
    let r = w.governed("abs016.revoke", "revokeByGovernors", &revocation(&id, 1));
    w.refused(&r, "InvalidState");
    assert!(w.view_bool("isCommitmentUsed", d.holder.unwrap().to_vec()));

    // A superseded version is history: it can be neither suspended nor revoked.
    let (_, v1) = w.issued();
    World::ok(&w.supersede_as(ISSUER_A, &v1, &content("next")));
    for (routine, reason) in [("suspend", Some(1)), ("revoke", Some(1))] {
        let r = w.change(ISSUER_A, routine, &v1, reason);
        w.refused(&r, "InvalidState");
    }
    // A suspended document can be revoked.
    let (_, other) = w.issued();
    World::ok(&w.change(ISSUER_A, "suspend", &other, Some(5)));
    World::ok(&w.change(ISSUER_A, "revoke", &other, Some(5)));
}

#[test]
fn c09_only_the_issuers_own_document_issuers_change_its_documents() {
    let mut w = world();
    let (_, id) = w.issued();
    for who in [ISSUER_B, CLERK, OUTSIDER, G1] {
        for (routine, reason) in [
            ("suspend", Some(1)),
            ("revoke", Some(1)),
            ("reinstate", None),
        ] {
            let r = w.change(who, routine, &id, reason);
            w.refused(&r, "RoleMissing");
        }
    }
    let r = w.change(ISSUER_A, "revoke", &[6; 32], Some(1));
    w.refused(&r, "NotFound");
    assert_eq!(w.doc(&id).status, VALID);
}

#[test]
fn c10_a_suspended_or_dissolved_institution_cannot_issue_or_change_documents() {
    let mut w = world();
    let (d, id) = w.issued();
    let edu = w.edu;
    w.institution_status(&edu, "abs014.suspend");
    let fresh = w.draft();
    let r = w.issue_as(ISSUER_A, &fresh);
    w.refused(&r, "RoleMissing");
    let r = w.supersede_as(ISSUER_A, &id, &content("x"));
    w.refused(&r, "RoleMissing");
    let r = w.change(ISSUER_A, "revoke", &id, Some(1));
    w.refused(&r, "RoleMissing");
    assert!(w.verify(&id, &d.content).valid, "issued documents stand");

    w.institution_status(&edu, "abs014.reinstate");
    World::ok(&w.issue_as(ISSUER_A, &fresh));
    w.institution_status(&edu, "abs014.dissolve");
    let r = w.change(ISSUER_A, "revoke", &id, Some(4));
    w.refused(&r, "RoleMissing");
    // The governors can still revoke a dissolved issuer's documents.
    World::ok(&w.governed("abs016.revoke", "revokeByGovernors", &revocation(&id, 4)));
    let check = w.verify(&id, &d.content);
    assert_eq!((check.valid, check.status), (false, REVOKED));
}

// ---------------------------------------------------------------- governance

#[test]
fn c11_governor_revocation_needs_the_threshold_a_basis_and_runs_once() {
    let mut w = world();
    let (_, id) = w.issued();
    let params = revocation(&id, 3);
    let reference = w.next_reference();
    let action = w.action("abs016.revoke", &params, &reference);
    World::ok(&w.call(G1, "approve", action.to_vec()));
    let r = w.call(G3, "revokeByGovernors", cat(&[&params, &reference]));
    w.refused(&r, "ThresholdNotMet");
    World::ok(&w.call(G2, "approve", action.to_vec()));
    let r = w.call(OUTSIDER, "revokeByGovernors", cat(&[&params, &reference]));
    w.refused(&r, "Unauthorized");
    let r = w.call(G3, "revokeByGovernors", cat(&[&params, &reference]));
    World::ok(&r);
    assert!(
        r.events.last().unwrap().data.ends_with(&[83; 32]),
        "the basis is cited"
    );
    assert!(w.view_bool("isExecuted", action.to_vec()));
    let r = w.call(G3, "revokeByGovernors", cat(&[&params, &reference]));
    w.refused(&r, "Replay");
    let s = w.doc(&id);
    assert_eq!((s.status, s.reason), (REVOKED, 3));

    let (_, other) = w.issued();
    for reason in [0u16, 7] {
        let r = w.governed(
            "abs016.revoke",
            "revokeByGovernors",
            &revocation(&other, reason),
        );
        w.refused(&r, "InvalidInput");
    }
    let r = w.governed(
        "abs016.revoke",
        "revokeByGovernors",
        &revocation(&[2; 32], 1),
    );
    w.refused(&r, "NotFound");
    let mut uncited = Encoder::new();
    uncited.hash(&other).u16(1).hash(&[0; 32]).text("").text("");
    let r = w.governed("abs016.revoke", "revokeByGovernors", &uncited.finish());
    w.refused(&r, "InvalidInput");
    assert_eq!(w.doc(&other).status, VALID);
}

#[test]
fn c12_approvals_expire_and_die_with_the_governor_set() {
    let mut w = world();
    let (_, id) = w.issued();
    let params = revocation(&id, 1);
    let reference = w.next_reference();
    let action = w.action("abs016.revoke", &params, &reference);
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

    let reference = w.next_reference();
    let stale = w.action("abs016.revoke", &params, &reference);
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
        "abs016.replaceGovernors",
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
    assert_eq!(w.doc(&id).status, VALID);
}

#[test]
fn c13_governor_routines_refuse_everyone_else_and_change_nothing() {
    let mut w = world();
    let (_, id) = w.issued();
    let before = w.view("document", id.to_vec());
    let mut change = Encoder::new();
    change.count(1).address(&w.addr(OUTSIDER)).u8(1);
    cite(&mut change, 85);
    let routines: Vec<(&str, Vec<u8>)> = vec![
        ("revokeByGovernors", revocation(&id, 1)),
        ("replaceGovernors", change.finish()),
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
    assert_eq!(w.view("document", id.to_vec()), before);
}

// ---------------------------------------------------------------- invariants

/// Per document: its versions as (id, content hash, status), oldest first.
type Chains = Vec<Vec<([u8; 32], [u8; 32], u16)>>;

#[test]
fn c14_random_operation_sequences_match_the_model() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed, TestRunner};

    let mut runner = TestRunner::new(Config {
        cases: 6,
        rng_seed: RngSeed::Fixed(16_016),
        failure_persistence: None,
        ..Config::default()
    });
    // (operation, document 0..3)
    let op = (0u8..6, 0usize..3);
    runner
        .run(&proptest::collection::vec(op, 6..18), |ops| {
            let mut w = world();
            let mut held: Chains = vec![Vec::new(); 3];
            for (step, (kind, i)) in ops.into_iter().enumerate() {
                let Some(&(latest, _, status)) = held[i].last() else {
                    if kind == 0 {
                        let (d, id) = w.issued();
                        held[i].push((id, d.content, VALID));
                    }
                    continue;
                };
                let set = |held: &mut Chains, s: u16| {
                    held[i].last_mut().unwrap().2 = s;
                };
                match kind {
                    0 | 1 => {
                        let new = content(&format!("step {step}"));
                        let r = w.supersede_as(ISSUER_A, &latest, &new);
                        if status == VALID {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            set(&mut held, SUPERSEDED);
                            let root = held[i][0].0;
                            let n = u32::try_from(held[i].len()).unwrap() + 1;
                            held[i].push((w.version_of(&root, n), new, VALID));
                        } else {
                            w.refused(&r, "InvalidState");
                        }
                    }
                    2 => {
                        let r = w.change(ISSUER_A, "suspend", &latest, Some(1));
                        if status == VALID {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            set(&mut held, SUSPENDED);
                        } else {
                            w.refused(&r, "InvalidState");
                        }
                    }
                    3 => {
                        let r = w.change(ISSUER_A, "reinstate", &latest, None);
                        if status == SUSPENDED {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            set(&mut held, VALID);
                        } else {
                            w.refused(&r, "InvalidState");
                        }
                    }
                    _ => {
                        let r = if kind == 4 {
                            w.change(ISSUER_A, "revoke", &latest, Some(2))
                        } else {
                            w.governed(
                                "abs016.revoke",
                                "revokeByGovernors",
                                &revocation(&latest, 2),
                            )
                        };
                        if status == REVOKED {
                            w.refused(&r, "InvalidState");
                        } else {
                            prop_assert_eq!(r.status, ReceiptStatus::Success);
                            set(&mut held, REVOKED);
                        }
                    }
                }
                // The model: every version keeps its status; only a Valid version verifies;
                // all point to the same latest; history lists them in order.
                for versions in held.iter().filter(|v| !v.is_empty()) {
                    let newest = versions.last().unwrap().0;
                    for (n, (id, copy, status)) in versions.iter().enumerate() {
                        let check = w.verify(id, copy);
                        prop_assert_eq!(check.status, *status);
                        prop_assert_eq!(check.valid, *status == VALID);
                        prop_assert_eq!(check.latest, newest);
                        prop_assert_eq!(usize::try_from(check.revision).unwrap(), n + 1);
                    }
                    let ids: Vec<[u8; 32]> = versions.iter().map(|v| v.0).collect();
                    prop_assert_eq!(w.history(&ids[0], 1), (ids, None));
                }
            }
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------- resources

#[test]
fn c15_worst_case_costs_stay_within_the_documented_bounds() {
    let mut w = world();
    let d = w.draft();
    let r = w.issue_as(ISSUER_A, &d);
    World::ok(&r);
    let issue = r.eu_used;
    let v1 = w.id_of(&d);
    let mut latest = v1;
    let mut supersede = 0;
    for n in 2..=16u32 {
        let r = w.supersede_as(ISSUER_A, &latest, &content(&format!("v{n}")));
        World::ok(&r);
        supersede = supersede.max(r.eu_used);
        latest = w.version_of(&v1, n);
    }
    let r = support::simulate(&w.net, w.register, "verify", cat(&[&v1, &d.content]));
    World::ok(&r);
    let verify = r.eu_used;
    let r = support::simulate(
        &w.net,
        w.register,
        "history",
        cat(&[&v1, &1u32.to_le_bytes()]),
    );
    World::ok(&r);
    let history = r.eu_used;
    let r = w.change(ISSUER_A, "revoke", &latest, Some(1));
    World::ok(&r);
    let revoke = r.eu_used;
    assert!(issue <= 79_000, "issueDocument: {issue}");
    assert!(supersede <= 76_000, "supersede: {supersede}");
    assert!(verify <= 20_000, "verify: {verify}");
    assert!(history <= 35_000, "history, 16 versions: {history}");
    assert!(revoke <= 61_000, "revoke: {revoke}");
}
