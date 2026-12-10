//! Every ABS contract under `abs/contracts/standards`: it compiles with the real compiler, two
//! builds give the same bytes (gate G3), the compiled package follows the ABS conventions, and
//! `docs/abs/errors.md` matches the registry.
//!
//! `ABS_BLESS=1` rewrites `docs/abs/errors.md` from the registry (review the diff).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use aletheia_abs::registry::Registry;
use aletheia_abs::{abs_dir, compile, conventions, interface, standard_sources};
use aletheia_vm::Package;

/// The standard a contract implements, from its directory: `abs-014-...` is 14.
fn standard_of(path: &Path) -> u16 {
    let dir = path.parent().and_then(Path::file_name).unwrap();
    let dir = dir.to_str().unwrap();
    let digits = dir.strip_prefix("abs-").unwrap().get(..3).unwrap();
    digits.parse().unwrap()
}

#[test]
fn the_registry_validates() {
    let registry = Registry::load().unwrap();
    assert!(registry.errors.len() >= 24, "{}", registry.errors.len());
}

#[test]
fn every_standard_contract_builds_deterministically_and_follows_the_conventions() {
    let registry = Registry::load().unwrap();
    let sources = standard_sources().unwrap();
    assert!(!sources.is_empty(), "no ABS contracts found");
    for path in sources {
        let source = std::fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_str().unwrap();
        let first = compile(name, &source).unwrap_or_else(|e| panic!("{e}"));
        let second = compile(name, &source).unwrap();
        assert_eq!(first, second, "{name}: two builds differ (gate G3)");

        let package = Package::from_bytes(&first).unwrap();
        let standard = standard_of(&path);
        let problems = conventions::check(&package, standard, &registry);
        assert!(problems.is_empty(), "{name}:\n{}", problems.join("\n"));
        assert_eq!(
            package.text(package.name),
            name.strip_suffix(".arno"),
            "{name}: the file is named after its contract"
        );
        assert!(
            interface::public_signatures(&package).is_some(),
            "{name}: a routine type does not resolve"
        );
    }
}

#[test]
fn the_error_document_matches_the_registry() {
    let registry = Registry::load().unwrap();
    let path = abs_dir()
        .join("..")
        .join("docs")
        .join("abs")
        .join("errors.md");
    let expected = registry.to_markdown();
    if std::env::var_os("ABS_BLESS").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    let actual = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert_eq!(
        actual, expected,
        "docs/abs/errors.md is stale: run with ABS_BLESS=1"
    );
}

#[test]
fn the_checker_catches_each_convention() {
    let registry = Registry::load().unwrap();
    let base = r#"
contract Abs014Sample {
    version 0.2;
    uses Auth;
    record AbsInfo {
        UInt16 standard;
        UInt64 specVersion;
        UInt64 implVersion;
        List of Hash max 4 interfaces;
    }
    error NotFound "ABS 9: Missing.";
    event Done(UInt16 abs, UInt64 implVersion, Hash subject, Address actor, UInt64 seq)
        topics abs, subject, actor;
    public view function absInfo() returns AbsInfo {
        AbsInfo info;
        return info;
    }
    public view function supportsInterface(Hash id) returns Boolean {
        return false;
    }
    public function act(Signer caller) emits events {
        Hash none;
        emit Done(14, 1, none, caller.address, 1);
    }
}
"#;
    let check = |source: &str, standard: u16| {
        let package = Package::from_bytes(&compile("s.arno", source).unwrap()).unwrap();
        conventions::check(&package, standard, &registry)
    };
    assert_eq!(check(base, 14), Vec::<String>::new());

    let cases = [
        (base.replace("Abs014Sample", "Registry"), 14, "is not named"),
        (base.to_owned(), 29, "is not named"),
        (
            base.replace("\"ABS 9: Missing.\"", "\"Missing.\""),
            14,
            "does not start with 'ABS <code>: '",
        ),
        (
            base.replace("ABS 9:", "ABS 10:"),
            14,
            "is registered as AlreadyExists",
        ),
        (base.replace("ABS 9:", "ABS 98:"), 14, "is not registered"),
        (
            base.replace(
                "error NotFound \"ABS 9: Missing.\";",
                "error ShortCodeTaken \"ABS 14001: Taken.\";",
            ),
            14,
            "",
        ),
        (
            base.replace("Abs014Sample", "Abs029Sample").replace(
                "error NotFound \"ABS 9: Missing.\";",
                "error ShortCodeTaken \"ABS 14001: Taken.\";",
            ),
            29,
            "belongs to another standard",
        ),
        (
            base.replace("Hash subject, Address actor", "Address actor, Hash subject")
                .replace(
                    "emit Done(14, 1, none, caller.address, 1)",
                    "emit Done(14, 1, caller.address, none, 1)",
                ),
            14,
            "does not start with the envelope",
        ),
        (
            base.replace("topics abs, subject, actor;", ";"),
            14,
            "its topics must start with abs, subject, actor",
        ),
        (
            base.replace("topics abs, subject, actor;", "topics abs, actor;"),
            14,
            "its topics must start with abs, subject, actor",
        ),
        (
            base.replace(
                "List of Hash max 4 interfaces;",
                "List of Hash max 5 interfaces;",
            ),
            14,
            "absInfo does not return the AbsInfo record",
        ),
        (
            base.replace(
                "supportsInterface(Hash id)",
                "supportsInterface(Address id)",
            ),
            14,
            "no public view supportsInterface",
        ),
        (
            base.replace(
                "public function act(Signer caller)",
                "public reentrant function act(Signer caller)",
            ),
            14,
            "marked reentrant",
        ),
        (
            base.replace("UInt64 seq)", "UInt64 seq, Hash correlationId)")
                .replace(
                    "emit Done(14, 1, none, caller.address, 1)",
                    "emit Done(14, 1, none, caller.address, 1, none)",
                ),
            14,
            "",
        ),
        (
            base.replace("UInt64 seq)", "UInt64 seq, UInt8 kind, Hash correlationId)")
                .replace(
                    "emit Done(14, 1, none, caller.address, 1)",
                    "emit Done(14, 1, none, caller.address, 1, 0, none)",
                ),
            14,
            "correlationId must be the Hash right after the envelope",
        ),
    ];
    for (source, standard, wanted) in cases {
        let problems = check(&source, standard);
        if wanted.is_empty() {
            assert!(problems.is_empty(), "{problems:?}");
        } else {
            assert!(
                problems.iter().any(|p| p.contains(wanted)),
                "wanted '{wanted}', got {problems:?}"
            );
        }
    }
}
