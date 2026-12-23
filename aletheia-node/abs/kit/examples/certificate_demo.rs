//! Certificate demo: an organisation issues a certificate file on AletheiaChain, and anyone holding
//! a copy can check it. Runs entirely on a throwaway in-process devnet (protocol version 4) with
//! the real ABS-014 Institutional Registry and ABS-016 Government Document contracts, compiled
//! from this repository; nothing touches Mainnet Beta. NON-PRODUCTION: demonstration only.
//!
//! ```text
//! cargo run -p aletheia-abs --example certificate_demo -- <issued file> [<copy to check> ...]
//! ```
//!
//! The first file is issued by a demo institution ("Aletheia Demo Academy"). Each further file is
//! checked against the register, as an employer or school would check a copy they were handed.
//! The demo then revokes the certificate and checks the original again.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::print_stdout,
    clippy::print_stderr,
    dead_code
)]

#[path = "../tests/support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::process::ExitCode;

use aletheia_abs::digest::{Encoder, blake3_text, hash_of};
use aletheia_core::Address;
use aletheia_core::base16;
use aletheia_execution::{Receipt, ReceiptStatus};
use aletheia_test_harness::Devnet;
use support::{CHAIN_ID, cat, next_block_ms};

const G1: usize = 1;
const G2: usize = 2;
const G3: usize = 3;
/// The academy's registrar, its document issuer.
const CLERK: usize = 4;
const ACCOUNTS: usize = 5;
const WINDOW: u64 = 20;

const REGISTRY_SOURCE: &str =
    "contracts/standards/abs-014-institutional-registry/Abs014InstitutionalRegistry.arno";
const DOCUMENTS_SOURCE: &str =
    "contracts/standards/abs-016-government-document/Abs016GovernmentDocument.arno";

const STATUS: [&str; 4] = ["Valid", "Superseded", "Suspended", "Revoked"];

struct Demo {
    net: Devnet,
    registry: Address,
    documents: Address,
    academy: [u8; 32],
    reference: u64,
}

fn ok(what: &str, r: &Receipt) {
    assert_eq!(r.status, ReceiptStatus::Success, "{what}: {r:?}");
}

impl Demo {
    fn new() -> Demo {
        let mut net = support::upgraded(ACCOUNTS);
        let governors: Vec<[u8; 20]> = [G1, G2, G3]
            .iter()
            .map(|i| net.address(*i).to_bytes())
            .collect();
        let mut e = Encoder::new();
        e.count(governors.len());
        for g in &governors {
            e.address(g);
        }
        e.u8(2).u64(WINDOW).u64(12);
        let (registry, _) =
            support::deploy(&mut net, &support::source(REGISTRY_SOURCE), e.finish()).unwrap();
        let mut e = Encoder::new();
        e.count(governors.len());
        for g in &governors {
            e.address(g);
        }
        e.u8(2).u64(WINDOW).address(&registry.to_bytes());
        let (documents, _) =
            support::deploy(&mut net, &support::source(DOCUMENTS_SOURCE), e.finish()).unwrap();
        let mut demo = Demo {
            net,
            registry,
            documents,
            academy: [0; 32],
            reference: 0,
        };
        demo.academy = demo.register_academy();
        demo
    }

    fn next_reference(&mut self) -> [u8; 32] {
        self.reference += 1;
        let mut r = [0x55; 32];
        r[..8].copy_from_slice(&self.reference.to_le_bytes());
        r
    }

    /// G1 and G2 approve an action at `at`; G3 carries it out (2 of 3 governors).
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

    /// Registers the demo academy in ABS-014 with the clerk as its document issuer.
    fn register_academy(&mut self) -> [u8; 32] {
        let g1 = self.net.address(G1).to_bytes();
        let clerk = self.net.address(CLERK).to_bytes();
        let mut e = Encoder::new();
        e.text("Aletheia Demo Academy")
            .text("ADA")
            .variant(0)
            .nothing();
        e.hash(&[80; 32])
            .text("https://example.org/demo-academy")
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
            Encoder::new().text("ADA").finish(),
        )
        .try_into()
        .unwrap()
    }

    /// Issues a certificate whose file hashes to `content`; returns its document id.
    fn issue(&mut self, file_number: &str, content: &[u8; 32]) -> [u8; 32] {
        let reference = blake3_text(file_number);
        let mut e = Encoder::new();
        e.hash(&self.academy)
            .hash(&reference)
            .variant(0) // Certificate
            .hash(&blake3_text("abs.doc.course-certificate"))
            .hash(content)
            .nothing() // not bound to a person in this demo
            .u64(next_block_ms(&self.net))
            .nothing() // no expiry
            .hash(&blake3_text("schema:course-certificate"))
            .text("https://example.org/schema/course-certificate")
            .text("abs.schema/v1");
        let documents = self.documents;
        ok(
            "issueDocument",
            &support::call(&mut self.net, CLERK, documents, "issueDocument", e.finish()),
        );
        support::view(
            &self.net,
            documents,
            "documentId",
            cat(&[&self.academy, &reference]),
        )
        .try_into()
        .unwrap()
    }

    fn revoke(&mut self, id: &[u8; 32]) {
        let documents = self.documents;
        ok(
            "revoke",
            &support::call(
                &mut self.net,
                CLERK,
                documents,
                "revoke",
                cat(&[id, &1u16.to_le_bytes()]),
            ),
        );
    }

    /// ABS-016 `verify`: (valid, status, issuer, version).
    fn verify(&self, id: &[u8; 32], content: &[u8; 32]) -> (bool, u16, [u8; 32], u32) {
        let b = support::view(&self.net, self.documents, "verify", cat(&[id, content]));
        (
            b[0] == 1,
            u16::from_le_bytes(b[1..3].try_into().unwrap()),
            b[3..35].try_into().unwrap(),
            u32::from_le_bytes(b[35..39].try_into().unwrap()),
        )
    }

    fn report(&self, label: &str, id: &[u8; 32], content: &[u8; 32]) -> bool {
        let (valid, status, issuer, version) = self.verify(id, content);
        let by = if issuer == self.academy {
            "Aletheia Demo Academy"
        } else {
            "an unknown issuer"
        };
        println!("  Checking {label}");
        println!("    file fingerprint (BLAKE3): {}", base16::encode(content));
        if valid {
            println!("    RESULT: GENUINE. Issued by {by}, version {version}, status Valid.");
        } else {
            let status = STATUS
                .get(usize::from(status))
                .copied()
                .unwrap_or("Unknown");
            if status == "Valid" {
                println!(
                    "    RESULT: NOT VALID. The certificate exists, but this copy does not match it (altered or a different file)."
                );
            } else {
                println!(
                    "    RESULT: NOT VALID. The certificate is {status}; it is no longer in force."
                );
            }
        }
        valid
    }
}

fn fingerprint(path: &PathBuf) -> [u8; 32] {
    let bytes =
        std::fs::read(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    *blake3::hash(&bytes).as_bytes()
}

fn main() -> ExitCode {
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let Some((issued, copies)) = files.split_first() else {
        eprintln!("usage: certificate_demo <issued file> [<copy to check> ...]");
        return ExitCode::from(64);
    };

    println!(
        "AletheiaChain certificate demo (local test chain, protocol version 4; not Mainnet Beta)"
    );
    println!();
    println!(
        "1. Setting up: deploying the Institutional Registry (ABS-014) and Document Register (ABS-016),"
    );
    println!("   and registering \"Aletheia Demo Academy\" with one authorised document issuer.");
    let mut demo = Demo::new();
    println!(
        "   Registry  {}",
        demo.registry.to_text(aletheia_core::NetworkKind::Devnet)
    );
    println!(
        "   Documents {}",
        demo.documents.to_text(aletheia_core::NetworkKind::Devnet)
    );
    println!();

    let content = fingerprint(issued);
    let id = demo.issue("ADA/2026/0001", &content);
    println!("2. The academy issues {}", issued.display());
    println!("   Only the file's fingerprint goes on chain; the file itself stays private.");
    println!(
        "   Certificate ID (printed on the certificate / QR code): {}",
        base16::encode(&id)
    );
    println!();

    println!("3. Anyone checks a copy against the chain:");
    demo.report(
        &format!("{} (the issued file)", issued.display()),
        &id,
        &content,
    );
    for copy in copies {
        demo.report(&copy.display().to_string(), &id, &fingerprint(copy));
    }
    println!();

    println!("4. The academy revokes the certificate (for example, issued in error).");
    demo.revoke(&id);
    demo.report(&format!("{} again", issued.display()), &id, &content);
    println!();
    println!(
        "Done. Every step above was a real signed transaction or contract read on a local chain."
    );
    ExitCode::SUCCESS
}
