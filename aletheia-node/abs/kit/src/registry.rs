//! The ABS error code registry (`abs/registry/errors.toml`, ABS Part 5.5).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::Deserialize;

/// Who may declare an error code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// Codes 1 to 99, any standard.
    Generic,
    /// Codes 100 to 199, any standard.
    Authority,
    /// Codes `n * 1000` to `n * 1000 + 999`, standard `n` only.
    Standard(u16),
}

impl Owner {
    fn parse(text: &str) -> Option<Owner> {
        match text {
            "generic" => Some(Owner::Generic),
            "authority" => Some(Owner::Authority),
            _ => {
                let digits = text.strip_prefix("abs-")?;
                if digits.len() != 3 {
                    return None;
                }
                digits
                    .parse::<u16>()
                    .ok()
                    .filter(|n| (1..=30).contains(n))
                    .map(Owner::Standard)
            }
        }
    }

    /// Whether `code` lies in this owner's range.
    pub fn covers(&self, code: u32) -> bool {
        match self {
            Owner::Generic => (1..=99).contains(&code),
            Owner::Authority => (100..=199).contains(&code),
            Owner::Standard(n) => {
                let base = u32::from(*n).saturating_mul(1000);
                (base..=base.saturating_add(999)).contains(&code)
            }
        }
    }

    /// Whether a contract of standard `standard` may raise this owner's codes.
    pub fn usable_by(&self, standard: u16) -> bool {
        match self {
            Owner::Generic | Owner::Authority => true,
            Owner::Standard(n) => *n == standard,
        }
    }

    fn label(&self) -> String {
        match self {
            Owner::Generic => "Generic".to_owned(),
            Owner::Authority => "Authority modules".to_owned(),
            Owner::Standard(n) => format!("ABS-{n:03}"),
        }
    }
}

/// One registered error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorCode {
    pub code: u32,
    pub name: String,
    pub owner: Owner,
    pub meaning: String,
}

/// The whole registry, by code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registry {
    pub errors: BTreeMap<u32, ErrorCode>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    error: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    code: u32,
    name: String,
    owner: String,
    meaning: String,
}

impl Registry {
    /// Parses and validates a registry: every code in its owner's range, codes and names
    /// unique, names in UpperCamelCase.
    ///
    /// # Errors
    /// The first problem found, in words.
    pub fn parse(text: &str) -> Result<Registry, String> {
        let file: File = toml::from_str(text).map_err(|e| format!("errors.toml: {e}"))?;
        let mut errors = BTreeMap::new();
        let mut names = BTreeMap::new();
        for entry in file.error {
            let owner = Owner::parse(&entry.owner)
                .ok_or_else(|| format!("code {}: unknown owner '{}'", entry.code, entry.owner))?;
            if !owner.covers(entry.code) {
                return Err(format!(
                    "code {} is outside the range of owner '{}'",
                    entry.code, entry.owner
                ));
            }
            let camel = entry
                .name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
                && entry.name.chars().all(|c| c.is_ascii_alphanumeric());
            if !camel {
                return Err(format!(
                    "code {}: name '{}' is not UpperCamelCase",
                    entry.code, entry.name
                ));
            }
            if entry.meaning.trim().is_empty() {
                return Err(format!("code {}: no meaning given", entry.code));
            }
            if let Some(other) = names.insert(entry.name.clone(), entry.code) {
                return Err(format!(
                    "name '{}' is used by codes {other} and {}",
                    entry.name, entry.code
                ));
            }
            let code = entry.code;
            let previous = errors.insert(
                code,
                ErrorCode {
                    code,
                    name: entry.name,
                    owner,
                    meaning: entry.meaning,
                },
            );
            if previous.is_some() {
                return Err(format!("code {code} is registered twice"));
            }
        }
        Ok(Registry { errors })
    }

    /// The registry shipped in `abs/registry/errors.toml`.
    ///
    /// # Errors
    /// When the file cannot be read or does not validate.
    pub fn load() -> Result<Registry, String> {
        let path = crate::abs_dir().join("registry").join("errors.toml");
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Registry::parse(&text)
    }

    /// `docs/abs/errors.md`, generated so that it cannot drift from the registry.
    pub fn to_markdown(&self) -> String {
        let mut out = String::from(
            "# ABS error codes\n\n\
             Generated from `abs/registry/errors.toml` by `aletheia-abs`; edit that file, not \
             this one. A contract declares an error as `error <Name> \"ABS <code>: \
             <message>\";`. A call it refuses ends with receipt code `VM_CONTRACT_ABORTED` (or \
             `VM_CALL_FAILED` through a caller), and the receipt's return data names the \
             aborting contract and the error's index in its package (ADR-081). Codes are \
             stable within a major version.\n",
        );
        let mut section = None;
        for error in self.errors.values() {
            let label = error.owner.label();
            if section.as_ref() != Some(&label) {
                let _ = write!(
                    out,
                    "\n## {label}\n\n| Code | Name | Meaning |\n| --- | --- | --- |\n"
                );
                section = Some(label);
            }
            let _ = writeln!(
                out,
                "| {} | `{}` | {} |",
                error.code, error.name, error.meaning
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(code: u32, name: &str, owner: &str) -> String {
        format!(
            "[[error]]\ncode = {code}\nname = \"{name}\"\nowner = \"{owner}\"\nmeaning = \"m\"\n"
        )
    }

    #[test]
    fn ranges_names_and_duplicates_are_enforced() {
        assert!(Registry::parse(&one(1, "Unauthorized", "generic")).is_ok());
        assert!(Registry::parse(&one(14001, "X", "abs-014")).is_ok());
        let refused = [
            one(100, "X", "generic"),
            one(99, "X", "authority"),
            one(15001, "X", "abs-014"),
            one(14001, "X", "abs-14"),
            one(31000, "X", "abs-031"),
            one(5, "lower", "generic"),
            one(5, "Has Space", "generic"),
            one(5, "X", "nobody"),
            format!("{}{}", one(5, "X", "generic"), one(5, "Y", "generic")),
            format!("{}{}", one(5, "X", "generic"), one(6, "X", "generic")),
            "[[error]]\ncode = 1\nname = \"X\"\nowner = \"generic\"\nmeaning = \" \"\n".to_owned(),
            "[[error]]\ncode = 1\nname = \"X\"\nowner = \"generic\"\nmeaning = \"m\"\nextra = 1\n"
                .to_owned(),
        ];
        for text in refused {
            assert!(Registry::parse(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn standard_codes_are_usable_only_by_their_standard() {
        assert!(Owner::Standard(14).usable_by(14));
        assert!(!Owner::Standard(14).usable_by(29));
        assert!(Owner::Generic.usable_by(29));
        assert!(Owner::Authority.usable_by(1));
    }
}
