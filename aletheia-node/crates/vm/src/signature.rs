//! Call signatures across packages (ADR-079) [CONSENSUS-CRITICAL].
//!
//! A caller and a callee are compiled separately and number their types differently, so they
//! agree on a routine through a hash of its *structure*: the routine's name, whether it takes
//! a `Signer`, and the structural descriptors of its parameter and result types. Records
//! describe their names and their fields' names and types, enumerations their names and
//! values. The hash never depends on positions in a type table.
//!
//! ```text
//! hash        = BLAKE3 derive-key "ALETHEIA/ARNO-CALL/v1" over
//!               name bytes | signer u8 | u32 count | descriptor… | 0 | 1 descriptor
//! descriptor  = tag u8 | the type's own fields, nested types as descriptors
//! ```

use aletheia_core::{AceWriter, Hash32};

use crate::package::{CallSig, FunctionDef, Package, TypeDef};

const CALL_CONTEXT: &str = "ALETHEIA/ARNO-CALL/v1";
/// Type nesting deeper than this has no descriptor (the verifier refuses such signatures).
pub const MAX_DESCRIPTOR_DEPTH: u32 = 32;

/// Why a type has no call descriptor: it cannot cross between contracts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotCallable;

fn text(package: &Package, index: u16, out: &mut AceWriter) -> Result<(), NotCallable> {
    out.bytes(package.text(index).ok_or(NotCallable)?.as_bytes());
    Ok(())
}

/// Writes the structural descriptor of type `index`. Vaults, maps and signers never cross a
/// call; coins only as a parameter, which the caller checks separately.
pub fn describe(
    package: &Package,
    index: u16,
    out: &mut AceWriter,
    depth: u32,
) -> Result<(), NotCallable> {
    if depth > MAX_DESCRIPTOR_DEPTH {
        return Err(NotCallable);
    }
    let next = depth.saturating_add(1);
    let ty = package.types.get(usize::from(index)).ok_or(NotCallable)?;
    match ty {
        TypeDef::Bool => out.u8(1),
        TypeDef::U8 => out.u8(2),
        TypeDef::U16 => out.u8(3),
        TypeDef::U32 => out.u8(4),
        TypeDef::U64 => out.u8(5),
        TypeDef::U128 => out.u8(6),
        TypeDef::I64 => out.u8(7),
        TypeDef::Address => out.u8(8),
        TypeDef::Hash => out.u8(9),
        TypeDef::Height => out.u8(10),
        TypeDef::Slot => out.u8(11),
        TypeDef::Epoch => out.u8(12),
        TypeDef::Text { max } => {
            out.u8(13);
            out.u32(*max);
        }
        TypeDef::BytesFixed { len } => {
            out.u8(14);
            out.u32(*len);
        }
        TypeDef::BytesMax { max } => {
            out.u8(15);
            out.u32(*max);
        }
        TypeDef::Enum { name, variants } => {
            out.u8(16);
            text(package, *name, out)?;
            out.u32(u32::try_from(variants.len()).map_err(|_| NotCallable)?);
            for variant in variants {
                text(package, *variant, out)?;
            }
        }
        TypeDef::Record { name, fields } => {
            out.u8(17);
            text(package, *name, out)?;
            out.u32(u32::try_from(fields.len()).map_err(|_| NotCallable)?);
            for (field, field_ty) in fields {
                text(package, *field, out)?;
                describe(package, *field_ty, out, next)?;
            }
        }
        TypeDef::Array { len, elem } => {
            out.u8(18);
            out.u32(*len);
            describe(package, *elem, out, next)?;
        }
        TypeDef::List { max, elem } => {
            out.u8(19);
            out.u32(*max);
            describe(package, *elem, out, next)?;
        }
        TypeDef::Optional { elem } => {
            out.u8(21);
            describe(package, *elem, out, next)?;
        }
        TypeDef::Coins { asset } if depth == 0 => {
            out.u8(22);
            out.u32(*asset);
        }
        TypeDef::Coins { .. } | TypeDef::Map { .. } | TypeDef::Vault { .. } | TypeDef::Signer => {
            return Err(NotCallable);
        }
    }
    Ok(())
}

fn hash_parts(
    package: &Package,
    name: &str,
    signer: bool,
    params: &[u16],
    returns: Option<u16>,
) -> Result<Hash32, NotCallable> {
    let mut out = AceWriter::new();
    out.bytes(name.as_bytes());
    out.bool(signer);
    out.u32(u32::try_from(params.len()).map_err(|_| NotCallable)?);
    for ty in params {
        describe(package, *ty, &mut out, 0)?;
    }
    match returns {
        None => out.u8(0),
        Some(ty) => {
            if package
                .types
                .get(usize::from(ty))
                .is_some_and(TypeDef::is_coins)
            {
                return Err(NotCallable);
            }
            out.u8(1);
            describe(package, ty, &mut out, 0)?;
        }
    }
    let mut hasher = blake3::Hasher::new_derive_key(CALL_CONTEXT);
    hasher.update(out.as_bytes());
    Ok(Hash32::from_bytes(*hasher.finalize().as_bytes()))
}

/// The hash a caller sends for one of its call signatures.
pub fn of_call(package: &Package, sig: &CallSig) -> Result<Hash32, NotCallable> {
    let name = package.text(sig.name).ok_or(NotCallable)?;
    hash_parts(package, name, sig.signer, &sig.params, sig.returns)
}

/// The hash a callee's routine answers to.
pub fn of_function(package: &Package, f: &FunctionDef) -> Result<Hash32, NotCallable> {
    let name = package.text(f.name).ok_or(NotCallable)?;
    let params = f
        .registers
        .get(..usize::from(f.params))
        .ok_or(NotCallable)?;
    let signer = params
        .first()
        .and_then(|ty| package.types.get(usize::from(*ty)))
        .is_some_and(|ty| matches!(ty, TypeDef::Signer));
    let rest = if signer {
        params.get(1..).unwrap_or_default()
    } else {
        params
    };
    hash_parts(package, name, signer, rest, f.returns)
}
