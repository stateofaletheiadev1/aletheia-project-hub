//! Integration scenario S5, certificate issuance and verification (ABS-013, ABS-014, ABS-016): a
//! university registered in an `Abs014InstitutionalRegistry.arno` issues a graduate's degree
//! credential in an `Abs013GovernmentIdentity.arno` register and the degree certificate's hash
//! in an `Abs016GovernmentDocument.arno` register, both bound to the same salted holder
//! commitment; an employer verifies the certificate copy and the credential; the university
//! corrects the certificate, and the old version then reports Superseded and points to the new
//! one. Every contract is compiled by the real compiler and driven by signed transactions on a
//! devnet running protocol version 4. People, keys and documents are synthetic.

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
use aletheia_test_harness::Devnet;
use aletheia_vm::Package;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
/// The university's registrar, an issuer in both registers.
const CLERK: usize = 4;
/// A document issuer of another institution.
const OTHER_CLERK: usize = 5;
/// An employer checking a job applicant's certificate.
const VERIFIER: usize = 6;
const ACCOUNTS: usize = 7;

const WINDOW: u64 = 20;
const DAY_MS: u64 = 86_400_000;
const DEGREE: &str = "abs.credential.degree";

const CERTIFICATE: u16 = 0;
const VALID: u16 = 0;
const SUPERSEDED: u16 = 1;

const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const IDENTITY_SOURCE: &str =
    "contracts/standards/abs-013-government-identity/Abs013GovernmentIdentity.arno";
const DOCUMENTS_SOURCE: &str =
    "contracts/standards/abs-016-government-document/Abs016GovernmentDocument.arno";

/// The university's registered signing key.
fn university_key() -> Ed25519SigningKey {
    Ed25519SigningKey::from_seed(&Secret::new([0x65; 32]))
}

fn addresses_into(e: &mut Encoder, list: &[[u8; 20]]) {
    e.count(list.len());
    for a in list {
        e.address(a);
    }
}

fn cite(e: &mut Encoder, n: u8) {
    e.hash(&[n; 32])
        .text(&format!("https://education.example/{n}"))
        .text("abs.source/v1");
}

fn schema_of(code: &str) -> [u8; 32] {
    blake3_text(&format!("schema:{code}"))
}

/// The holder's commitment: BLAKE3(salt ‖ subject identifier), the salt known only to the
/// university and the graduate.
fn holder_commitment() -> [u8; 32] {
    let mut seed = vec![0x5E; 32];
    seed.extend_from_slice(b"graduate-2027-0001");
    *blake3::hash(&seed).as_bytes()
}

/// The hash of a certificate file.
fn certificate_hash(edition: &str) -> [u8; 32] {
    blake3_text(&format!("degree-certificate-2027-0001-{edition}"))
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

/// What ABS-016 `verify` answers about a copy.
#[derive(Debug, PartialEq)]
struct Verification {
    valid: bool,
    status: u16,
    issuer: [u8; 32],
    revision: u32,
    latest: [u8; 32],
}

fn verification(b: &[u8]) -> Verification {
    assert_eq!(b.len(), 1 + 2 + 32 + 4 + 32);
    Verification {
        valid: b[0] == 1,
        status: u16::from_le_bytes(b[1..3].try_into().unwrap()),
        issuer: b[3..35].try_into().unwrap(),
        revision: u32::from_le_bytes(b[35..39].try_into().unwrap()),
        latest: b[39..71].try_into().unwrap(),
    }
}

// ---------------------------------------------------------------- the world

struct World {
    net: Devnet,
    registry: Address,
    identity: Address,
    identity_package: Package,
    documents: Address,
    documents_package: Package,
    university: [u8; 32],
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
    let governed_by = |registry: &Address| {
        let mut e = Encoder::new();
        addresses_into(&mut e, &governors);
        e.u8(2).u64(WINDOW).address(&registry.to_bytes());
        e.finish()
    };
    let (identity, identity_package) = support::deploy(
        &mut net,
        &support::source(IDENTITY_SOURCE),
        governed_by(&registry),
    )
    .unwrap();
    let (documents, documents_package) = support::deploy(
        &mut net,
        &support::source(DOCUMENTS_SOURCE),
        governed_by(&registry),
    )
    .unwrap();
    let mut w = World {
        net,
        registry,
        identity,
        identity_package,
        documents,
        documents_package,
        university: [0; 32],
        reference: 0,
    };

    // The university, its signing key and its registrar; another institution's clerk.
    w.university = w.institution(
        "UNI",
        university_key().public_key().to_bytes(),
        &[
            (CLERK, blake3_text("abs.role.identity.issuer")),
            (CLERK, blake3_text("abs.role.document.issuer")),
        ],
    );
    w.institution(
        "COL",
        [32; 32],
        &[(OTHER_CLERK, blake3_text("abs.role.document.issuer"))],
    );

    // The governors let the university issue degree credentials.
    let mut d = Encoder::new();
    d.text(DEGREE).count(1).hash(&w.university);
    d.hash(&schema_of(DEGREE))
        .text("https://schema.example/degree")
        .text("abs.schema/v1");
    d.u64(50 * 365 * DAY_MS).boolean(true);
    cite(&mut d, 82);
    let identity = w.identity;
    ok(&w.governed(identity, "abs013.defineType", "defineType", &d.finish()));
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
        let mut r = [0x55; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    /// G1 and G2 approve an action at `at`; G3 carries it out.
    fn governed(&mut self, at: Address, kind: &str, routine: &str, params: &[u8]) -> Receipt {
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
        self.call(G3, at, routine, cat(&[params, &reference]))
    }

    fn institution(&mut self, short: &str, key: [u8; 32], reps: &[(usize, [u8; 32])]) -> [u8; 32] {
        let mut e = Encoder::new();
        e.text(&format!("Institution {short}"))
            .text(short)
            .variant(0)
            .nothing();
        cite(&mut e, 80);
        e.count(1).fixed(&key);
        e.u8(1).count(reps.len() + 1);
        e.address(&self.addr(G1))
            .hash(&blake3_text("abs.role.institution.keys"))
            .u64(0)
            .nothing();
        for (who, role) in reps {
            e.address(&self.addr(*who)).hash(role).u64(0).nothing();
        }
        let registry = self.registry;
        ok(&self.governed(registry, "abs014.register", "register", &e.finish()));
        support::view(
            &self.net,
            registry,
            "institutionId",
            Encoder::new().text(short).finish(),
        )
        .try_into()
        .unwrap()
    }

    // ---- ABS-013

    /// The degree credential `id` for `commitment`, signed by the university's key; the
    /// arguments of `issueCredential` and the signature the graduate carries.
    fn credential(&self, id: &[u8; 32], commitment: &[u8; 32]) -> (Vec<u8>, [u8; 64]) {
        let expires = next_block_ms(&self.net) + 40 * 365 * DAY_MS;
        let mut claim = Encoder::new();
        claim
            .text("abs013.credential")
            .u32(CHAIN_ID)
            .address(&self.identity.to_bytes())
            .hash(id)
            .hash(&self.university)
            .hash(commitment)
            .hash(&blake3_text(DEGREE))
            .hash(&schema_of(DEGREE))
            .u64(expires);
        let signature = university_key()
            .sign(&Hash32::from_bytes(hash_of(&claim.finish())))
            .to_bytes();
        let mut e = Encoder::new();
        e.hash(id)
            .hash(&self.university)
            .hash(commitment)
            .hash(&blake3_text(DEGREE))
            .u64(expires)
            .fixed(&university_key().public_key().to_bytes())
            .fixed(&signature);
        (e.finish(), signature)
    }

    fn credential_verifies(
        &self,
        id: &[u8; 32],
        commitment: &[u8; 32],
        signature: &[u8; 64],
    ) -> bool {
        support::view(
            &self.net,
            self.identity,
            "verify",
            cat(&[id, commitment, signature]),
        ) == vec![1]
    }

    // ---- ABS-016

    /// `issueDocument` arguments for a degree certificate with content `hash` for `commitment`.
    fn certificate(&self, reference: &[u8; 32], hash: &[u8; 32], commitment: &[u8; 32]) -> Vec<u8> {
        let mut e = Encoder::new();
        e.hash(&self.university)
            .hash(reference)
            .variant(CERTIFICATE)
            .hash(&blake3_text("abs.doc.degree-certificate"))
            .hash(hash)
            .some()
            .hash(commitment)
            .u64(next_block_ms(&self.net))
            .nothing()
            .hash(&schema_of("degree-certificate"))
            .text("https://schema.example/degree-certificate")
            .text("abs.schema/v1");
        e.finish()
    }

    fn document_id(&self, reference: &[u8; 32]) -> [u8; 32] {
        support::view(
            &self.net,
            self.documents,
            "documentId",
            cat(&[&self.university, reference]),
        )
        .try_into()
        .unwrap()
    }

    fn verify(&self, id: &[u8; 32], hash: &[u8; 32]) -> Verification {
        verification(&support::view(
            &self.net,
            self.documents,
            "verify",
            cat(&[id, hash]),
        ))
    }

    /// Whether the stored document is bound to `commitment`.
    fn bound_to(&self, id: &[u8; 32], commitment: &[u8; 32]) -> bool {
        let d = support::view(&self.net, self.documents, "document", id.to_vec());
        // id, issuer, kind, type code, content hash, then the optional subject commitment.
        let at = 32 + 32 + 2 + 32 + 32;
        d[at] == 1 && &d[at + 1..at + 33] == commitment
    }
}

// ---------------------------------------------------------------- the scenario

#[test]
fn s5_a_degree_certificate_is_issued_verified_and_superseded() {
    let mut w = world();
    let (identity, documents) = (w.identity, w.documents);
    let commitment = holder_commitment();

    // The degree credential, bound to the graduate's commitment.
    let credential = blake3_text("degree-2027-0001");
    let (args, signature) = w.credential(&credential, &commitment);
    let r = w.call(CLERK, identity, "issueCredential", args);
    ok(&r);
    assert_eq!(event_named(&r, "CredentialIssued").len(), 1);

    // The certificate's hash, bound to the same commitment.
    let reference = blake3_text("UNI/2027/0001");
    let first = certificate_hash("original");
    let args = w.certificate(&reference, &first, &commitment);
    let r = w.call(CLERK, documents, "issueDocument", args);
    ok(&r);
    assert_eq!(event_named(&r, "DocumentIssued").len(), 1);
    let v1 = w.document_id(&reference);

    // The employer checks the copy the applicant handed over, that it belongs to the holder of
    // the credential, and that the credential is current and the university's.
    assert_eq!(
        w.verify(&v1, &first),
        Verification {
            valid: true,
            status: VALID,
            issuer: w.university,
            revision: 1,
            latest: v1,
        }
    );
    assert!(w.bound_to(&v1, &commitment));
    assert!(w.credential_verifies(&credential, &commitment, &signature));

    // Negative: a copy whose hash differs, or a commitment that is not the holder's.
    let forged = certificate_hash("altered");
    let v = w.verify(&v1, &forged);
    assert!(!v.valid);
    assert_eq!(
        v.status, VALID,
        "the record stands; the copy does not match it"
    );
    let stranger = blake3_text("someone-else");
    assert!(!w.bound_to(&v1, &stranger));
    assert!(!w.credential_verifies(&credential, &stranger, &signature));

    // Negative: revocation by anyone but the issuing university's issuers.
    for who in [OTHER_CLERK, VERIFIER, G1] {
        let r = w.call(who, documents, "revoke", cat(&[&v1, &1u16.to_le_bytes()]));
        refused(&w.documents_package, documents, &r, "RoleMissing");
        let r = w.call(
            who,
            identity,
            "revoke",
            cat(&[&credential, &1u16.to_le_bytes()]),
        );
        refused(&w.identity_package, identity, &r, "RoleMissing");
    }
    assert!(w.verify(&v1, &first).valid);

    // The university corrects the certificate: version 2 replaces version 1.
    let second = certificate_hash("corrected");
    let mut s = Encoder::new();
    s.hash(&v1)
        .hash(&second)
        .u64(next_block_ms(&w.net))
        .nothing()
        .hash(&schema_of("degree-certificate"))
        .text("https://schema.example/degree-certificate")
        .text("abs.schema/v1");
    let r = w.call(CLERK, documents, "supersede", s.finish());
    ok(&r);
    assert_eq!(event_named(&r, "DocumentSuperseded").len(), 1);
    let v2: [u8; 32] = support::view(&w.net, documents, "latestVersion", v1.to_vec())
        .try_into()
        .unwrap();
    assert_ne!(v2, v1);

    // The old version reports Superseded and points to the new one; the new one verifies and
    // stays bound to the holder.
    assert_eq!(
        w.verify(&v1, &first),
        Verification {
            valid: false,
            status: SUPERSEDED,
            issuer: w.university,
            revision: 1,
            latest: v2,
        }
    );
    assert_eq!(
        w.verify(&v2, &second),
        Verification {
            valid: true,
            status: VALID,
            issuer: w.university,
            revision: 2,
            latest: v2,
        }
    );
    assert!(w.bound_to(&v2, &commitment));
    assert!(!w.verify(&v2, &first).valid);
    let history = support::view(
        &w.net,
        documents,
        "history",
        cat(&[&v1, &1u32.to_le_bytes()]),
    );
    assert!(history.windows(32).any(|x| x == v1));
    assert!(history.windows(32).any(|x| x == v2));
    // A superseded version cannot be superseded again.
    let mut again = Encoder::new();
    again
        .hash(&v1)
        .hash(&certificate_hash("third"))
        .u64(next_block_ms(&w.net))
        .nothing()
        .hash(&schema_of("degree-certificate"))
        .text("https://schema.example/degree-certificate")
        .text("abs.schema/v1");
    let r = w.call(CLERK, documents, "supersede", again.finish());
    refused(&w.documents_package, documents, &r, "InvalidState");
}

#[test]
fn s5_a_suspended_institution_cannot_issue() {
    let mut w = world();
    let (identity, documents) = (w.identity, w.documents);

    // The registrars suspend the university in ABS-014.
    let mut e = Encoder::new();
    e.hash(&w.university);
    cite(&mut e, 83);
    let registry = w.registry;
    ok(&w.governed(registry, "abs014.suspend", "suspend", &e.finish()));

    // Its registrar can no longer issue a certificate or a credential.
    let reference = blake3_text("UNI/2027/0002");
    let commitment = holder_commitment();
    let args = w.certificate(&reference, &certificate_hash("original"), &commitment);
    let r = w.call(CLERK, documents, "issueDocument", args);
    refused(&w.documents_package, documents, &r, "RoleMissing");
    let credential = blake3_text("degree-2027-0002");
    let (args, _) = w.credential(&credential, &commitment);
    let r = w.call(CLERK, identity, "issueCredential", args);
    refused(&w.identity_package, identity, &r, "RoleMissing");
    assert_eq!(
        support::view(&w.net, documents, "isCommitmentUsed", commitment.to_vec()),
        vec![0]
    );
    assert_eq!(
        support::view(&w.net, identity, "isCommitmentUsed", commitment.to_vec()),
        vec![0]
    );
}
