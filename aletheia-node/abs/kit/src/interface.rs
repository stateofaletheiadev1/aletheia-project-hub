//! InterfaceIds (ABS-027) and routine signatures in Arno spelling.
//!
//! A routine's signature is `name(T1,T2)` or `name(T1,T2)->R`, with each type spelled as
//! Arno spells it (`Text max 16`, `List of Address max 16`, `Optional of Hash`, record and
//! enumeration names as declared). An interface is a standard number, a major version and a
//! set of signatures sorted by their UTF-8 bytes. Its InterfaceId is the `hashOf` digest
//! (ADR-080) of the record
//!
//! ```text
//! record InterfaceDescription {
//!     Text max 32 tag;            // "abs.interface/v1"
//!     UInt16 standard;
//!     UInt16 major;
//!     List of Text max 160 max 64 routines;
//! }
//! ```
//!
//! which a contract computes in its constructor from literal signatures; this module derives
//! the same digest from the compiled package, so a contract cannot claim an interface its
//! routines do not have.

use aletheia_core::AceWriter;
use aletheia_vm::package::{FLAG_CONSTRUCTOR, FLAG_ENTRY, FLAG_VIEW};
use aletheia_vm::{FunctionDef, Package, TypeDef};

/// The tag of the InterfaceDescription record.
pub const TAG: &str = "abs.interface/v1";
/// The ABS-027 core interface every ABS contract implements.
pub const CORE: [&str; 2] = ["absInfo()->AbsInfo", "supportsInterface(Hash)->Boolean"];
/// The standard number the core interface is described under.
pub const CORE_STANDARD: u16 = 27;

/// A type of `package` in Arno spelling, or `None` for an index with no type.
pub fn spell(package: &Package, index: u16) -> Option<String> {
    let text = |i: u16| package.text(i).map(str::to_owned);
    Some(match package.types.get(usize::from(index))? {
        TypeDef::Bool => "Boolean".to_owned(),
        TypeDef::U8 => "UInt8".to_owned(),
        TypeDef::U16 => "UInt16".to_owned(),
        TypeDef::U32 => "UInt32".to_owned(),
        TypeDef::U64 => "UInt64".to_owned(),
        TypeDef::U128 => "UInt128".to_owned(),
        TypeDef::I64 => "Int64".to_owned(),
        TypeDef::Address => "Address".to_owned(),
        TypeDef::Hash => "Hash".to_owned(),
        TypeDef::Height => "Height".to_owned(),
        TypeDef::Slot => "Slot".to_owned(),
        TypeDef::Epoch => "Epoch".to_owned(),
        TypeDef::Text { max } => format!("Text max {max}"),
        TypeDef::BytesFixed { len } => format!("Bytes[{len}]"),
        TypeDef::BytesMax { max } => format!("Bytes max {max}"),
        TypeDef::Enum { name, .. } | TypeDef::Record { name, .. } => text(*name)?,
        TypeDef::Array { len, elem } => format!("array[1..{len}] of {}", spell(package, *elem)?),
        TypeDef::List { max, elem } => format!("List of {} max {max}", spell(package, *elem)?),
        TypeDef::Map { key, value } => format!(
            "Map of {} to {}",
            spell(package, *key)?,
            spell(package, *value)?
        ),
        TypeDef::Optional { elem } => format!("Optional of {}", spell(package, *elem)?),
        TypeDef::Coins { asset } => format!("Coins of {}", asset_name(*asset)?),
        TypeDef::Vault { asset } => format!("Vault of {}", asset_name(*asset)?),
        TypeDef::Signer => "Signer".to_owned(),
    })
}

fn asset_name(asset: u32) -> Option<&'static str> {
    match asset {
        1 => Some("AEY"),
        2 => Some("ALnT"),
        _ => None,
    }
}

/// The signature of one routine, or `None` if a type does not resolve.
pub fn signature(package: &Package, f: &FunctionDef) -> Option<String> {
    let name = package.text(f.name)?;
    let params = f
        .registers
        .iter()
        .take(usize::from(f.params))
        .map(|ty| spell(package, *ty))
        .collect::<Option<Vec<_>>>()?;
    let mut out = format!("{name}({})", params.join(","));
    if let Some(returns) = f.returns {
        out.push_str("->");
        out.push_str(&spell(package, returns)?);
    }
    Some(out)
}

/// The signatures of every routine a transaction or another contract can reach (entry and
/// view routines; not the constructor), sorted by bytes.
pub fn public_signatures(package: &Package) -> Option<Vec<String>> {
    let mut all = package
        .functions
        .iter()
        .filter(|f| f.flags & (FLAG_ENTRY | FLAG_VIEW) != 0 && f.flags & FLAG_CONSTRUCTOR == 0)
        .map(|f| signature(package, f))
        .collect::<Option<Vec<_>>>()?;
    all.sort();
    Some(all)
}

/// The InterfaceId of `routines` (sorted here) under `standard` and `major`.
pub fn interface_id(standard: u16, major: u16, routines: &[String]) -> [u8; 32] {
    let mut sorted: Vec<&String> = routines.iter().collect();
    sorted.sort();
    let mut out = AceWriter::new();
    out.bytes(TAG.as_bytes());
    out.u16(standard);
    out.u16(major);
    out.u32(u32::try_from(sorted.len()).unwrap_or(u32::MAX));
    for routine in sorted {
        out.bytes(routine.as_bytes());
    }
    aletheia_vm::hash_of_encoding(&out.into_bytes())
}

/// The InterfaceId of the ABS-027 core interface.
pub fn core_id() -> [u8; 32] {
    let core: Vec<String> = CORE.iter().map(|s| (*s).to_owned()).collect();
    interface_id(CORE_STANDARD, 1, &core)
}

/// The InterfaceId a standard's own routines (every public routine but the core ones) give.
pub fn standard_id(package: &Package, standard: u16, major: u16) -> Option<[u8; 32]> {
    let own: Vec<String> = public_signatures(package)?
        .into_iter()
        .filter(|s| !CORE.contains(&s.as_str()))
        .collect();
    Some(interface_id(standard, major, &own))
}
