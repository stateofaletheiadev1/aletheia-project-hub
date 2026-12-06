//! Canonical encodings and `hashOf` digests (ADR-080) of the values ABS contracts hash, built
//! off chain so that approvers and signers agree with the contract byte for byte.
//!
//! An encoding is the value's ACE form (Section 12.2) by its Arno type: fixed-width integers,
//! 20-byte addresses, 32-byte hashes, length-prefixed text and variable bytes, a `UInt32`
//! count before list items, a 0/1 tag before an optional's value, records field by field.

use aletheia_core::AceWriter;

/// Builds one encoding. Methods follow Arno's types.
#[derive(Default)]
pub struct Encoder {
    out: AceWriter,
}

impl core::fmt::Debug for Encoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Encoder").finish_non_exhaustive()
    }
}

impl Encoder {
    pub fn new() -> Encoder {
        Encoder::default()
    }

    pub fn boolean(&mut self, v: bool) -> &mut Encoder {
        self.out.bool(v);
        self
    }

    pub fn u8(&mut self, v: u8) -> &mut Encoder {
        self.out.u8(v);
        self
    }

    pub fn u16(&mut self, v: u16) -> &mut Encoder {
        self.out.u16(v);
        self
    }

    pub fn u32(&mut self, v: u32) -> &mut Encoder {
        self.out.u32(v);
        self
    }

    pub fn u64(&mut self, v: u64) -> &mut Encoder {
        self.out.u64(v);
        self
    }

    pub fn u128(&mut self, v: u128) -> &mut Encoder {
        self.out.u128(v);
        self
    }

    /// An enumeration value: its zero-based position in the declaration.
    pub fn variant(&mut self, position: u16) -> &mut Encoder {
        self.out.u16(position);
        self
    }

    pub fn address(&mut self, v: &[u8; 20]) -> &mut Encoder {
        self.out.fixed(v);
        self
    }

    pub fn hash(&mut self, v: &[u8; 32]) -> &mut Encoder {
        self.out.fixed(v);
        self
    }

    /// `Bytes[N]`.
    pub fn fixed(&mut self, v: &[u8]) -> &mut Encoder {
        self.out.fixed(v);
        self
    }

    /// `Text max N` (and `Bytes max N`).
    pub fn text(&mut self, v: &str) -> &mut Encoder {
        self.out.bytes(v.as_bytes());
        self
    }

    /// A list's item count; the items follow.
    pub fn count(&mut self, n: usize) -> &mut Encoder {
        self.out.u32(u32::try_from(n).unwrap_or(u32::MAX));
        self
    }

    pub fn nothing(&mut self) -> &mut Encoder {
        self.out.u8(0);
        self
    }

    /// `some(...)`: the tag; the value follows.
    pub fn some(&mut self) -> &mut Encoder {
        self.out.u8(1);
        self
    }

    /// Bytes already encoded (a nested record).
    pub fn raw(&mut self, encoded: &[u8]) -> &mut Encoder {
        self.out.fixed(encoded);
        self
    }

    /// The bytes written so far; the encoder starts again empty.
    pub fn finish(&mut self) -> Vec<u8> {
        core::mem::replace(&mut self.out, AceWriter::new()).into_bytes()
    }
}

/// The `hashOf` digest of an encoding.
pub fn hash_of(encoding: &[u8]) -> [u8; 32] {
    aletheia_vm::hash_of_encoding(encoding)
}

/// The `blake3(text)` digest, as `blake3("abs.role...")` gives a RoleId.
pub fn blake3_text(text: &str) -> [u8; 32] {
    *blake3::hash(text.as_bytes()).as_bytes()
}
