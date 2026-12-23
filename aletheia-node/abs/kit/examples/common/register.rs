//! A document register on a throwaway in-process devnet (protocol version 4): the ABS-014
//! Institutional Registry and the ABS-016 Government Document register compiled from this
//! repository, three governors (2 of 3), and one institution with one document issuer. Shared by
//! the certificate examples. NON-PRODUCTION: demonstration only; nothing touches a live network.

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_core::{Address, NetworkKind};
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::Devnet;

use crate::support::{self, CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
/// The institution's registrar, its only document issuer.
const CLERK: usize = 4;
const ACCOUNTS: usize = 5;
const WINDOW: u64 = 20;

const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const DOCUMENTS_SOURCE: &str =
    "contracts/standards/abs-016-government-document/Abs016GovernmentDocument.arno";

/// ABS-016 status positions.
pub(crate) const STATUS: [&str; 4] = ["Valid", "Superseded", "Suspended", "Revoked"];

/// What ABS-016 `verify` answers about a copy.
pub(crate) struct Verification {
    pub(crate) valid: bool,
    pub(crate) status: u16,
    pub(crate) issuer: [u8; 32],
    pub(crate) revision: u32,
}

impl Verification {
    pub(crate) fn status_name(&self) -> &'static str {
        STATUS
            .get(usize::from(self.status))
            .copied()
            .unwrap_or("Unknown")
    }
}

pub(crate) struct Register {
    net: Devnet,
    pub(crate) registry: Address,
    pub(crate) documents: Address,
    pub(crate) institution: [u8; 32],
    pub(crate) institution_name: String,
    reference: u64,
}

fn ok(what: &str, r: &Receipt) {
    assert_eq!(r.status, ReceiptStatus::Success, "{what}: {r:?}");
}

impl Register {
    /// Deploys both registers and registers `name` (short form `short`) with a document issuer.
    pub(crate) fn new(name: &str, short: &str) -> Register {
        let mut net = support::upgraded(ACCOUNTS);
        let governors: Vec<[u8; 20]> = [G1, G2, G3]
            .iter()
            .map(|i| net.address(*i).to_bytes())
            .collect();
        let governor_list = |e: &mut Encoder| {
            e.count(governors.len());
            for g in &governors {
                e.address(g);
            }
        };
        let mut e = Encoder::new();
        governor_list(&mut e);
        e.u8(2).u64(WINDOW).u64(12);
        let (registry, _) =
            support::deploy(&mut net, &support::source(REGISTRY_SOURCE), e.finish()).unwrap();
        let mut e = Encoder::new();
        governor_list(&mut e);
        e.u8(2).u64(WINDOW).address(&registry.to_bytes());
        let (documents, _) =
            support::deploy(&mut net, &support::source(DOCUMENTS_SOURCE), e.finish()).unwrap();
        let mut register = Register {
            net,
            registry,
            documents,
            institution: [0; 32],
            institution_name: name.to_owned(),
            reference: 0,
        };
        register.institution = register.register_institution(name, short);
        register
    }

    pub(crate) fn address_text(&self, a: &Address) -> String {
        a.to_text(NetworkKind::Devnet)
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x55; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    /// G1 and G2 approve an action at `at`; G3 carries it out.
    fn governed(&mut self, at: Address, kind: &str, routine: &str, params: &[u8]) -> Receipt {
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
            ok(
                "approve",
                &support::call(&mut self.net, who, at, "approve", action.to_vec()),
            );
        }
        support::call(&mut self.net, G3, at, routine, cat(&[params, &reference]))
    }

    fn register_institution(&mut self, name: &str, short: &str) -> [u8; 32] {
        let g1 = self.net.address(G1).to_bytes();
        let clerk = self.net.address(CLERK).to_bytes();
        let mut e = Encoder::new();
        e.text(name).text(short).variant(0).nothing();
        e.hash(&[80; 32])
            .text("https://example.org/demo-institution")
            .text("abs.source/v1");
        e.count(1).fixed(&[0x41; 32]);
        e.u8(1).count(2);
        e.address(&g1)
            .hash(&blake3_text("abs.role.institution.keys"))
            .u64(0)
            .nothing();
        e.address(&clerk)
            .hash(&blake3_text("abs.role.document.issuer"))
            .u64(0)
            .nothing();
        let registry = self.registry;
        ok(
            "register",
            &self.governed(registry, "abs014.register", "register", &e.finish()),
        );
        support::view(
            &self.net,
            registry,
            "institutionId",
            Encoder::new().text(short).finish(),
        )
        .try_into()
        .unwrap()
    }

    /// The id a certificate with the issuer's reference `file_number` will have; known before
    /// issuing, so it can be printed on the document.
    pub(crate) fn document_id(&self, file_number: &str) -> [u8; 32] {
        support::view(
            &self.net,
            self.documents,
            "documentId",
            cat(&[&self.institution, &blake3_text(file_number)]),
        )
        .try_into()
        .unwrap()
    }

    /// Issues a certificate whose file hashes to `content`; its id and the block height.
    pub(crate) fn issue(
        &mut self,
        file_number: &str,
        type_code: &str,
        content: &[u8; 32],
    ) -> ([u8; 32], u64) {
        let mut e = Encoder::new();
        e.hash(&self.institution)
            .hash(&blake3_text(file_number))
            .variant(0) // Certificate
            .hash(&blake3_text(type_code))
            .hash(content)
            .nothing() // not bound to a holder commitment
            .u64(next_block_ms(&self.net))
            .nothing() // no expiry
            .hash(&blake3_text(&format!("schema:{type_code}")))
            .text("https://example.org/schema/certificate")
            .text("abs.schema/v1");
        let documents = self.documents;
        let r = support::call(&mut self.net, CLERK, documents, "issueDocument", e.finish());
        ok("issueDocument", &r);
        (self.document_id(file_number), r.height)
    }

    pub(crate) fn revoke(&mut self, id: &[u8; 32]) -> u64 {
        let documents = self.documents;
        let r = support::call(
            &mut self.net,
            CLERK,
            documents,
            "revoke",
            cat(&[id, &1u16.to_le_bytes()]),
        );
        ok("revoke", &r);
        r.height
    }

    /// ABS-016 `verify(id, content)`; `None` if no document has that id.
    pub(crate) fn verify(&self, id: &[u8; 32], content: &[u8; 32]) -> Option<Verification> {
        let r = support::simulate(&self.net, self.documents, "verify", cat(&[id, content]));
        if r.status != ReceiptStatus::Success {
            return None;
        }
        let b = r.return_data;
        Some(Verification {
            valid: b[0] == 1,
            status: u16::from_le_bytes(b[1..3].try_into().unwrap()),
            issuer: b[3..35].try_into().unwrap(),
            revision: u32::from_le_bytes(b[35..39].try_into().unwrap()),
        })
    }

    pub(crate) fn issuer_name(&self, issuer: &[u8; 32]) -> &str {
        if issuer == &self.institution {
            &self.institution_name
        } else {
            "an unregistered issuer"
        }
    }
}
