//! The check-in a checker node sends: its finalized tip, signed with its node key (ADR-084).
//!
//! The signature covers a BLAKE3 `derive_key` digest under a context string used for nothing
//! else, so a check-in signature can never be mistaken for a P2P handshake or any on-chain
//! signature made with the same node key (those use `H_domain`, Section 7).

use aletheia_core::{Hash32, base16};
use aletheia_crypto::{Ed25519PublicKey, Ed25519Signature, Ed25519SigningKey};
use serde::{Deserialize, Serialize};

/// The BLAKE3 key-derivation context of version 1 check-ins.
pub(crate) const CONTEXT: &str = "AletheiaChain checker node check-in v1 2026-12-23";

/// The longest licence reference accepted (`AGV-EOI-YYYY-NNNN` and similar fit easily).
pub(crate) const MAX_LICENCE_LEN: usize = 64;
/// The longest block id text accepted (`alt:B` + 64 base16 digits is 69).
pub(crate) const MAX_BLOCK_ID_LEN: usize = 96;

/// What the node attests: "at `sent_at_ms` my finalized tip on chain `chain_id` was block
/// `block_id` at `height`".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CheckIn {
    pub(crate) version: u32,
    pub(crate) chain_id: u32,
    /// The node key, 64 lowercase base16 digits: the identity the licence register names.
    pub(crate) node_key: String,
    pub(crate) height: u64,
    pub(crate) block_id: String,
    /// The node's clock, milliseconds since the Unix epoch.
    pub(crate) sent_at_ms: u64,
    /// The licence the operator says this node runs under; checked against the register.
    pub(crate) licence: String,
    /// Ed25519 over [`CheckIn::digest`], 128 lowercase base16 digits.
    pub(crate) signature: String,
}

/// Why a check-in is refused before any chain lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MessageError {
    Version(u32),
    NodeKey,
    Signature,
    Field(&'static str),
}

impl core::fmt::Display for MessageError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            MessageError::Version(v) => write!(f, "check-in version {v} is not supported (1 is)"),
            MessageError::NodeKey => f.write_str("nodeKey is not a valid Ed25519 public key"),
            MessageError::Signature => {
                f.write_str("the signature does not verify for this node key")
            }
            MessageError::Field(name) => write!(f, "{name} is empty, too long or malformed"),
        }
    }
}

/// Appends one length-prefixed field, so no two different field lists hash alike.
fn field(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    hasher.update(&len.to_le_bytes());
    hasher.update(bytes);
}

impl CheckIn {
    /// The digest the node key signs: every field but the signature, in a fixed order.
    pub(crate) fn digest(&self) -> Hash32 {
        let mut hasher = blake3::Hasher::new_derive_key(CONTEXT);
        hasher.update(&self.version.to_le_bytes());
        hasher.update(&self.chain_id.to_le_bytes());
        field(&mut hasher, self.node_key.as_bytes());
        hasher.update(&self.height.to_le_bytes());
        field(&mut hasher, self.block_id.as_bytes());
        hasher.update(&self.sent_at_ms.to_le_bytes());
        field(&mut hasher, self.licence.as_bytes());
        Hash32::from_bytes(*hasher.finalize().as_bytes())
    }

    /// Builds and signs a version 1 check-in.
    pub(crate) fn signed(
        key: &Ed25519SigningKey,
        chain_id: u32,
        height: u64,
        block_id: String,
        sent_at_ms: u64,
        licence: String,
    ) -> CheckIn {
        let mut check_in = CheckIn {
            version: 1,
            chain_id,
            node_key: base16::encode(&key.public_key().to_bytes()),
            height,
            block_id,
            sent_at_ms,
            licence,
            signature: String::new(),
        };
        check_in.signature = base16::encode(&key.sign(&check_in.digest()).to_bytes());
        check_in
    }

    /// Checks the shape of every field and the signature. Says nothing about the chain.
    pub(crate) fn verify(&self) -> Result<(), MessageError> {
        if self.version != 1 {
            return Err(MessageError::Version(self.version));
        }
        if self.licence.is_empty()
            || self.licence.len() > MAX_LICENCE_LEN
            || !self
                .licence
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(MessageError::Field("licence"));
        }
        if self.block_id.is_empty()
            || self.block_id.len() > MAX_BLOCK_ID_LEN
            || !self
                .block_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b':')
        {
            return Err(MessageError::Field("blockId"));
        }
        let key_bytes = base16::decode_fixed::<32>(&self.node_key)
            .map_err(|_| MessageError::Field("nodeKey"))?;
        let key = Ed25519PublicKey::from_bytes(&key_bytes).map_err(|_| MessageError::NodeKey)?;
        let signature = base16::decode_fixed::<64>(&self.signature)
            .map_err(|_| MessageError::Field("signature"))?;
        key.verify(&self.digest(), &Ed25519Signature::from_bytes(signature))
            .map_err(|_| MessageError::Signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aletheia_crypto::Secret;
    use proptest::prelude::*;

    fn key(seed: u8) -> Ed25519SigningKey {
        Ed25519SigningKey::from_seed(&Secret::new([seed; 32]))
    }

    fn sample() -> CheckIn {
        CheckIn::signed(
            &key(7),
            7771,
            120,
            "alt:Babc".to_owned(),
            1_000,
            "AGV-EOI-2026-0001".to_owned(),
        )
    }

    #[test]
    fn a_signed_check_in_verifies() {
        assert_eq!(sample().verify(), Ok(()));
    }

    #[test]
    fn every_signed_field_is_bound() {
        let edits: [fn(&mut CheckIn); 6] = [
            |c| c.chain_id = 7770,
            |c| c.height = 121,
            |c| c.block_id = "alt:Babd".to_owned(),
            |c| c.sent_at_ms = 1_001,
            |c| c.licence = "AGV-EOI-2026-0002".to_owned(),
            |c| c.node_key = base16::encode(&key(8).public_key().to_bytes()),
        ];
        for edit in edits {
            let mut c = sample();
            edit(&mut c);
            assert_eq!(c.verify(), Err(MessageError::Signature));
        }
    }

    #[test]
    fn a_signature_by_another_key_is_refused() {
        let mut c = sample();
        c.signature = base16::encode(&key(9).sign(&c.digest()).to_bytes());
        assert_eq!(c.verify(), Err(MessageError::Signature));
    }

    #[test]
    fn malformed_fields_are_refused_before_the_signature() {
        let mut c = sample();
        c.version = 2;
        assert_eq!(c.verify(), Err(MessageError::Version(2)));
        let mut c = sample();
        c.licence = "has space".to_owned();
        assert_eq!(c.verify(), Err(MessageError::Field("licence")));
        let mut c = sample();
        c.licence = "x".repeat(MAX_LICENCE_LEN + 1);
        assert_eq!(c.verify(), Err(MessageError::Field("licence")));
        let mut c = sample();
        c.block_id = "alt:B<script>".to_owned();
        assert_eq!(c.verify(), Err(MessageError::Field("blockId")));
        let mut c = sample();
        c.node_key = "zz".to_owned();
        assert_eq!(c.verify(), Err(MessageError::Field("nodeKey")));
        let mut c = sample();
        c.signature = "00".to_owned();
        assert_eq!(c.verify(), Err(MessageError::Field("signature")));
    }

    #[test]
    fn json_round_trip_and_unknown_fields_refused() {
        let c = sample();
        let text = serde_json::to_string(&c).unwrap_or_default();
        let back: Result<CheckIn, _> = serde_json::from_str(&text);
        assert_eq!(back.ok(), Some(c));
        let extra = text.replacen('{', "{\"extra\":1,", 1);
        assert!(serde_json::from_str::<CheckIn>(&extra).is_err());
    }

    proptest! {
        #[test]
        fn digest_separates_licence_and_block_id(a in "[a-z]{1,8}", b in "[a-z]{1,8}") {
            // Moving a byte from one length-prefixed field to the next changes the digest.
            let mut one = sample();
            one.block_id = format!("{a}{b}");
            one.licence = "L".to_owned();
            let mut two = sample();
            two.block_id = a.clone();
            two.licence = format!("{b}L");
            prop_assert_ne!(one.digest(), two.digest());
        }
    }
}
