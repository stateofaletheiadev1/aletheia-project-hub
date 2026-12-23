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

#[path = "common/register.rs"]
mod register;
#[path = "../tests/support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::process::ExitCode;

use aletheia_core::base16;
use register::Register;

fn report(register: &Register, label: &str, id: &[u8; 32], content: &[u8; 32]) {
    let v = register
        .verify(id, content)
        .expect("the certificate exists");
    println!("  Checking {label}");
    println!("    file fingerprint (BLAKE3): {}", base16::encode(content));
    if v.valid {
        println!(
            "    RESULT: GENUINE. Issued by {}, version {}, status Valid.",
            register.issuer_name(&v.issuer),
            v.revision
        );
    } else if v.status_name() == "Valid" {
        println!(
            "    RESULT: NOT VALID. The certificate exists, but this copy does not match it (altered or a different file)."
        );
    } else {
        println!(
            "    RESULT: NOT VALID. The certificate is {}; it is no longer in force.",
            v.status_name()
        );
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
    let mut demo = Register::new("Aletheia Demo Academy", "ADA");
    println!("   Registry  {}", demo.address_text(&demo.registry));
    println!("   Documents {}", demo.address_text(&demo.documents));
    println!();

    let content = fingerprint(issued);
    let (id, _) = demo.issue("ADA/2026/0001", "abs.doc.course-certificate", &content);
    println!("2. The academy issues {}", issued.display());
    println!("   Only the file's fingerprint goes on chain; the file itself stays private.");
    println!(
        "   Certificate ID (printed on the certificate / QR code): {}",
        base16::encode(&id)
    );
    println!();

    println!("3. Anyone checks a copy against the chain:");
    report(
        &demo,
        &format!("{} (the issued file)", issued.display()),
        &id,
        &content,
    );
    for copy in copies {
        report(&demo, &copy.display().to_string(), &id, &fingerprint(copy));
    }
    println!();

    println!("4. The academy revokes the certificate (for example, issued in error).");
    demo.revoke(&id);
    report(&demo, &format!("{} again", issued.display()), &id, &content);
    println!();
    println!(
        "Done. Every step above was a real signed transaction or contract read on a local chain."
    );
    ExitCode::SUCCESS
}
