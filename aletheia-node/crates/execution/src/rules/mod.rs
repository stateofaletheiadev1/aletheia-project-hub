//! Versioned rule sets (Section 44.3, ADR-029).
//!
//! One variant per protocol version. Dispatch is an exhaustive match, not a trait object:
//! adding a version is a compile error everywhere a version-specific decision is made, which
//! is the point. A forgotten branch must not compile.
//!
//! Version 1 is not frozen yet: no production network has activated it, so it may still gain
//! transaction types before mainnet genesis. Once it appears in `frozen.toml` for a production
//! network it never changes again (rule 1).

use aletheia_core::{AletheiaError, AssetId, ErrorCode, ProtocolVersion, TxType};
use aletheia_state::StateOverlay;

use crate::context::BlockContext;
use crate::model::Records;
use crate::receipt::Receipt;
use crate::stateless::VerifiedTransaction;

#[cfg(feature = "test-protocol-v2")]
pub mod test_v2;
pub mod v1;
pub mod v2;
pub mod v3;
pub mod v4;

/// Size, window and fee-asset limits a rule set enforces during stateless validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxLimits {
    pub max_tx_bytes: usize,
    /// The largest `eu_limit` a transaction may set. Bounds how long any one transaction can
    /// run, far below the contract worker's watchdog, whatever the hardware (ADR-061).
    pub max_eu_limit: u64,
    pub max_validity_slots: u64,
    pub fee_assets: &'static [AssetId],
    pub body_versions: &'static [u16],
}

/// Per-block limits (Section 14.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockLimits {
    pub max_block_bytes: usize,
    pub max_block_txs: u32,
    pub max_block_eu: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rules {
    V1,
    /// Validator registry and epoch transitions (ADR-069).
    V2,
    /// Validator key rotation (ADR-074).
    V3,
    /// Contract-to-contract calls (ADR-079).
    V4,
    /// Test-only version 5 (feature `test-protocol-v2`): version 4 plus `TestRemark`.
    #[cfg(feature = "test-protocol-v2")]
    TestV2,
}

/// Highest protocol version this binary can execute.
#[cfg(not(feature = "test-protocol-v2"))]
pub const MAX_SUPPORTED_VERSION: u16 = 4;
#[cfg(feature = "test-protocol-v2")]
pub const MAX_SUPPORTED_VERSION: u16 = 5;

impl Rules {
    pub fn for_version(version: ProtocolVersion) -> Result<Rules, AletheiaError> {
        match version.get() {
            1 => Ok(Rules::V1),
            2 => Ok(Rules::V2),
            3 => Ok(Rules::V3),
            4 => Ok(Rules::V4),
            #[cfg(feature = "test-protocol-v2")]
            5 => Ok(Rules::TestV2),
            other => Err(AletheiaError::new(
                ErrorCode::ProtocolVersionUnsupported,
                format!(
                    "protocol version {other} is newer than this binary (supports 1..={MAX_SUPPORTED_VERSION})"
                ),
            )),
        }
    }

    pub fn version(self) -> ProtocolVersion {
        match self {
            Rules::V1 => ProtocolVersion::new(1),
            Rules::V2 => ProtocolVersion::new(2),
            Rules::V3 => ProtocolVersion::new(3),
            Rules::V4 => ProtocolVersion::new(4),
            #[cfg(feature = "test-protocol-v2")]
            Rules::TestV2 => ProtocolVersion::new(5),
        }
    }

    pub fn tx_type_active(self, tx_type: TxType) -> bool {
        match self {
            Rules::V1 => v1::TX_TYPES.contains(&tx_type),
            Rules::V2 => v2::tx_type_active(tx_type),
            Rules::V3 => v3::tx_type_active(tx_type),
            Rules::V4 => v4::tx_type_active(tx_type),
            #[cfg(feature = "test-protocol-v2")]
            Rules::TestV2 => test_v2::tx_type_active(tx_type),
        }
    }

    pub fn tx_limits(self) -> TxLimits {
        match self {
            Rules::V1 | Rules::V2 | Rules::V3 | Rules::V4 => v1::TX_LIMITS,
            #[cfg(feature = "test-protocol-v2")]
            Rules::TestV2 => v1::TX_LIMITS,
        }
    }

    pub fn block_limits(self) -> BlockLimits {
        match self {
            Rules::V1 | Rules::V2 | Rules::V3 | Rules::V4 => v1::BLOCK_LIMITS,
            #[cfg(feature = "test-protocol-v2")]
            Rules::TestV2 => v1::BLOCK_LIMITS,
        }
    }

    /// Every `(account, asset)` balance applying `tx` can change. The supply check after each
    /// block (Section 18.4, I7) recomputes the net balance change over exactly these.
    pub fn touched_balances(
        self,
        tx: &VerifiedTransaction,
    ) -> Vec<(aletheia_core::Address, AssetId)> {
        match self {
            Rules::V1 => v1::touched_balances(tx),
            Rules::V2 => v2::touched_balances(tx),
            Rules::V3 => v3::touched_balances(tx),
            Rules::V4 => v4::touched_balances(tx),
            #[cfg(feature = "test-protocol-v2")]
            Rules::TestV2 => v4::touched_balances(tx),
        }
    }

    /// The protocol's own work after a block's transactions (Section 40B.7 scheduled
    /// payments), reporting the balances it moved.
    /// Whether the version has validator epochs (ADR-069): the registry, set changes and the
    /// epoch rules for headers.
    pub fn has_validator_epochs(self) -> bool {
        match self {
            Rules::V1 => false,
            Rules::V2 | Rules::V3 | Rules::V4 => true,
            #[cfg(feature = "test-protocol-v2")]
            Rules::TestV2 => true,
        }
    }

    pub fn end_block(
        self,
        records: &Records,
        overlay: &mut StateOverlay<'_>,
        ctx: &BlockContext,
    ) -> Result<v1::Touched, AletheiaError> {
        match self {
            Rules::V1 => v1::end_block(records, overlay, ctx),
            Rules::V2 => v2::end_block(records, overlay, ctx),
            Rules::V3 => v3::end_block(records, overlay, ctx),
            Rules::V4 => v4::end_block(records, overlay, ctx),
            #[cfg(feature = "test-protocol-v2")]
            Rules::TestV2 => v4::end_block(records, overlay, ctx),
        }
    }

    pub fn apply_transaction(
        self,
        records: &Records,
        overlay: &mut StateOverlay<'_>,
        tx: &VerifiedTransaction,
        ctx: &BlockContext,
        index: u32,
    ) -> Result<(Receipt, v1::Touched), AletheiaError> {
        match self {
            Rules::V1 => v1::apply_transaction(records, overlay, tx, ctx, index),
            Rules::V2 => v2::apply_transaction(records, overlay, tx, ctx, index),
            Rules::V3 => v3::apply_transaction(records, overlay, tx, ctx, index),
            Rules::V4 => v4::apply_transaction(records, overlay, tx, ctx, index),
            #[cfg(feature = "test-protocol-v2")]
            Rules::TestV2 => test_v2::apply_transaction(records, overlay, tx, ctx, index),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_versions_are_refused_by_name() {
        assert_eq!(Rules::for_version(ProtocolVersion::new(1)), Ok(Rules::V1));
        assert_eq!(Rules::for_version(ProtocolVersion::new(2)), Ok(Rules::V2));
        assert_eq!(Rules::for_version(ProtocolVersion::new(3)), Ok(Rules::V3));
        assert_eq!(Rules::for_version(ProtocolVersion::new(4)), Ok(Rules::V4));
        let error = Rules::for_version(ProtocolVersion::new(6)).unwrap_err();
        assert_eq!(error.code(), ErrorCode::ProtocolVersionUnsupported);
        assert!(error.detail().contains("protocol version 6"));
    }

    #[test]
    fn version_round_trips() {
        assert_eq!(Rules::for_version(Rules::V1.version()), Ok(Rules::V1));
        assert_eq!(Rules::for_version(Rules::V2.version()), Ok(Rules::V2));
        assert!(!Rules::V1.has_validator_epochs());
        assert!(Rules::V2.has_validator_epochs());
        assert!(!Rules::V1.tx_type_active(TxType::new(64)));
        assert!(Rules::V2.tx_type_active(TxType::new(64)));
        assert_eq!(Rules::for_version(Rules::V3.version()), Ok(Rules::V3));
        assert!(Rules::V3.has_validator_epochs());
        assert!(!Rules::V2.tx_type_active(TxType::new(67)));
        assert!(!Rules::V2.tx_type_active(TxType::new(68)));
        assert!(Rules::V3.tx_type_active(TxType::new(67)));
        assert!(Rules::V3.tx_type_active(TxType::new(68)));
        assert!(Rules::V3.tx_type_active(TxType::new(64)));
        assert_eq!(Rules::for_version(Rules::V4.version()), Ok(Rules::V4));
        assert!(Rules::V4.has_validator_epochs());
        assert!(Rules::V4.tx_type_active(TxType::new(69)));
        assert!(Rules::V4.tx_type_active(TxType::CONTRACT_CALL));
    }
}
