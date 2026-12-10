//! The ABS conventions a compiled contract must follow (docs/abs/architecture.md, ABS Part 5).
//!
//! Arno cannot share code between contracts, so every ABS contract carries the core
//! conventions in its own source. This checker reads the compiled package, not the source,
//! so it sees exactly what will be deployed.

use aletheia_vm::package::{FLAG_ENTRY, FLAG_REENTRANT, FLAG_VIEW};
use aletheia_vm::{Package, TypeDef};

use crate::interface;
use crate::registry::Registry;

/// The event envelope (ABS Part 5.4) in Arno spelling: `version` and `record` are reserved
/// words in Arno, so the implementation version is `implVersion` and the record is `subject`.
pub const ENVELOPE: [(&str, &str); 5] = [
    ("abs", "UInt16"),
    ("implVersion", "UInt64"),
    ("subject", "Hash"),
    ("actor", "Address"),
    ("seq", "UInt64"),
];

/// The envelope fields every event indexes (ABS Part 5.4: abs, kind, record, actor; the kind
/// is the event type, which the chain records anyway): their indices in `ENVELOPE`. A fourth
/// topic, when an event has one, is the party receiving value (ADR-083).
pub const ENVELOPE_TOPICS: [u8; 3] = [0, 2, 3];

/// The `AbsInfo` record `absInfo()` returns.
pub const ABS_INFO: [(&str, &str); 4] = [
    ("standard", "UInt16"),
    ("specVersion", "UInt64"),
    ("implVersion", "UInt64"),
    ("interfaces", "List of Hash max 4"),
];

/// Parses an ABS error message, `ABS <code>: <text>`, into its code.
pub fn error_code(message: &str) -> Option<u32> {
    let rest = message.strip_prefix("ABS ")?;
    let (digits, text) = rest.split_once(": ")?;
    if digits.is_empty() || digits.starts_with('0') || text.trim().is_empty() {
        return None;
    }
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Every violation of the conventions in `package`, which implements `standard`. Empty when
/// the package conforms.
pub fn check(package: &Package, standard: u16, registry: &Registry) -> Vec<String> {
    let mut problems = Vec::new();

    let name = package.text(package.name).unwrap_or("");
    let prefix = format!("Abs{standard:03}");
    let rest = name.strip_prefix(&prefix).unwrap_or("");
    if !rest.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        problems.push(format!(
            "contract '{name}' is not named {prefix}<ShortName> (ABS Part 5.2)"
        ));
    }

    for error in &package.errors {
        let error_name = package.text(error.name).unwrap_or("?");
        let message = package.text(error.message).unwrap_or("");
        let Some(code) = error_code(message) else {
            problems.push(format!(
                "error {error_name}: message does not start with 'ABS <code>: '"
            ));
            continue;
        };
        match registry.errors.get(&code) {
            None => problems.push(format!("error {error_name}: code {code} is not registered")),
            Some(entry) => {
                if entry.name != error_name {
                    problems.push(format!(
                        "error {error_name}: code {code} is registered as {}",
                        entry.name
                    ));
                }
                if !entry.owner.usable_by(standard) {
                    problems.push(format!(
                        "error {error_name}: code {code} belongs to another standard"
                    ));
                }
            }
        }
    }

    for event in &package.events {
        let event_name = package.text(event.name).unwrap_or("?");
        let head: Vec<(String, String)> = event
            .fields
            .iter()
            .take(ENVELOPE.len())
            .map(|(n, ty)| {
                (
                    package.text(*n).unwrap_or("?").to_owned(),
                    interface::spell(package, *ty).unwrap_or_default(),
                )
            })
            .collect();
        let want: Vec<(String, String)> = ENVELOPE
            .iter()
            .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
            .collect();
        if head != want {
            problems.push(format!(
                "event {event_name}: does not start with the envelope abs, implVersion, \
                 subject, actor, seq (ABS Part 5.4)"
            ));
        }
        if !event.topics.starts_with(&ENVELOPE_TOPICS) {
            problems.push(format!(
                "event {event_name}: its topics must start with abs, subject, actor \
                 (ABS Part 5.4, ADR-083)"
            ));
        }
        // ABS-030 rule 6: a correlation id sits right after the envelope, so indexers find
        // it at the same place in every event that carries one.
        let correlation = event
            .fields
            .iter()
            .position(|(n, _)| package.text(*n) == Some("correlationId"));
        if let Some(at) = correlation {
            let ty = event
                .fields
                .get(at)
                .and_then(|(_, ty)| interface::spell(package, *ty));
            if at != ENVELOPE.len() || ty.as_deref() != Some("Hash") {
                problems.push(format!(
                    "event {event_name}: correlationId must be the Hash right after the envelope (ABS-030)"
                ));
            }
        }
    }

    let routine = |wanted: &str| {
        package
            .functions
            .iter()
            .find(|f| package.text(f.name) == Some(wanted))
    };
    match routine("absInfo") {
        Some(f) if f.flags & FLAG_VIEW != 0 && f.params == 0 => {
            let fields = f
                .returns
                .and_then(|ty| match package.types.get(usize::from(ty)) {
                    Some(TypeDef::Record { name, fields })
                        if package.text(*name) == Some("AbsInfo") =>
                    {
                        Some(fields.clone())
                    }
                    _ => None,
                });
            let shape: Option<Vec<(String, String)>> = fields.map(|fields| {
                fields
                    .iter()
                    .map(|(n, ty)| {
                        (
                            package.text(*n).unwrap_or("?").to_owned(),
                            interface::spell(package, *ty).unwrap_or_default(),
                        )
                    })
                    .collect()
            });
            let want: Vec<(String, String)> = ABS_INFO
                .iter()
                .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
                .collect();
            if shape.as_ref() != Some(&want) {
                problems.push("absInfo does not return the AbsInfo record".to_owned());
            }
        }
        _ => problems.push("no public view absInfo() (ABS Part 5.7)".to_owned()),
    }
    let supports = routine("supportsInterface")
        .and_then(|f| interface::signature(package, f).map(|s| (f.flags, s)));
    if !matches!(supports, Some((flags, ref s))
        if flags & FLAG_VIEW != 0 && s == "supportsInterface(Hash)->Boolean")
    {
        problems.push("no public view supportsInterface(Hash)->Boolean (ABS-027)".to_owned());
    }

    for f in &package.functions {
        let reachable = f.flags & (FLAG_ENTRY | FLAG_VIEW) != 0;
        let routine_name = package.text(f.name).unwrap_or("?");
        if reachable && interface::signature(package, f).is_none() {
            problems.push(format!("routine {routine_name}: a type does not resolve"));
        }
        // ABS-030 rule 4: the VM's reentrancy guard stays on for every routine.
        if f.flags & FLAG_REENTRANT != 0 {
            problems.push(format!(
                "routine {routine_name}: marked reentrant; ABS contracts keep the reentrancy                  guard on every routine (ABS-030)"
            ));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_messages_carry_a_decimal_code() {
        assert_eq!(error_code("ABS 9: No such record."), Some(9));
        assert_eq!(error_code("ABS 14001: Taken."), Some(14001));
        for bad in [
            "ABS 09: x",
            "ABS : x",
            "ABS 9 x",
            "ABS 9:",
            "ABS 9:  ",
            "abs 9: x",
            "ABS 1a: x",
            "No code.",
        ] {
            assert_eq!(error_code(bad), None, "{bad}");
        }
    }
}
