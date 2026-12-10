//! Tooling for the Aletheia Blockchain Standards (ABS), the national contract standards
//! written in Arno (docs/abs/architecture.md).
//!
//! Arno has no imports, so the shared ABS core is a set of conventions every contract carries
//! in its own source. This crate makes those conventions checkable: the error code registry
//! ([`registry`]), the convention checker run on every compiled ABS package
//! ([`conventions`]), and the InterfaceId derivation of ABS-027 ([`interface`]). It also
//! computes the digests a contract computes with `hashOf`, so that off-chain tools and
//! approvers agree with the chain ([`digest`]), and the ABS-030 identifiers and refusals of
//! cross-contract calls ([`calls`]).

pub mod calls;
pub mod constructors;
pub mod conventions;
pub mod digest;
pub mod interface;
pub mod registry;

use std::path::{Path, PathBuf};

/// The `aletheia-node/abs` directory.
pub fn abs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("abs"), Path::to_path_buf)
}

/// Every ABS contract source under `abs/contracts/standards`, in path order.
///
/// # Errors
/// When the directory cannot be read.
pub fn standard_sources() -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let root = abs_dir().join("contracts").join("standards");
    for entry in std::fs::read_dir(root)? {
        let dir = entry?.path();
        if !dir.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(&dir)? {
            let file = file?.path();
            if file.extension().is_some_and(|e| e == "arno") {
                found.push(file);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Compiles an Arno source with the real compiler, rendering diagnostics on failure.
///
/// # Errors
/// The rendered diagnostics, when the source does not compile.
pub fn compile(name: &str, source: &str) -> Result<Vec<u8>, String> {
    let file = aletheia_arno::SourceFile::new(name, source);
    aletheia_arno::compile(&file).map_err(|diagnostics| {
        diagnostics
            .iter()
            .map(|d| d.render(&file))
            .collect::<Vec<_>>()
            .join("\n")
    })
}
