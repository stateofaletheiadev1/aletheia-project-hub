//! Protocol error codes (APS-0038).
//!
//! The registry `docs/aps/APS-0038-error-codes.toml` is the source of truth. This table must
//! match it row for row; `error_codes_match_registry` below enforces that, so adding a code
//! means editing both files in the same change.

/// What the node does after an error of this code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass {
    /// The input is refused; the node continues.
    Reject,
    /// The node stops after durable safety state is written (Section 46.3).
    FailStop,
}

macro_rules! error_codes {
    ($( $variant:ident = $code:literal, $name:literal, $class:ident; )+) => {
        /// A stable protocol error code. Codes are never reused (Section 57).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[non_exhaustive]
        pub enum ErrorCode {
            $( $variant, )+
        }

        impl ErrorCode {
            /// Every code, in registry order.
            pub const ALL: &'static [ErrorCode] = &[ $( ErrorCode::$variant, )+ ];

            /// The numeric code, as written into receipts and RPC errors.
            pub const fn get(self) -> u32 {
                match self { $( ErrorCode::$variant => $code, )+ }
            }

            /// The stable symbolic name used in RPC errors, e.g. `TX_NONCE_TOO_LOW`.
            pub const fn name(self) -> &'static str {
                match self { $( ErrorCode::$variant => $name, )+ }
            }

            pub const fn class(self) -> ErrorClass {
                match self { $( ErrorCode::$variant => ErrorClass::$class, )+ }
            }

            /// Looks up a numeric code, for decoding receipts and RPC errors.
            pub const fn from_code(code: u32) -> Option<ErrorCode> {
                match code { $( $code => Some(ErrorCode::$variant), )+ _ => None }
            }
        }
    };
}

error_codes! {
    DecodeNonCanonical = 1001, "DECODE_NON_CANONICAL", Reject;
    DecodeLengthExceeded = 1002, "DECODE_LENGTH_EXCEEDED", Reject;
    DecodeTrailingBytes = 1003, "DECODE_TRAILING_BYTES", Reject;
    EncPrefixedHexRejected = 1101, "ENC_PREFIXED_HEX_REJECTED", Reject;
    EncUppercaseHex = 1102, "ENC_UPPERCASE_HEX", Reject;
    EncOddLength = 1103, "ENC_ODD_LENGTH", Reject;
    EncWrongLength = 1104, "ENC_WRONG_LENGTH", Reject;
    EncInvalidCharacter = 1105, "ENC_INVALID_CHARACTER", Reject;
    AddrMalformed = 1201, "ADDR_MALFORMED", Reject;
    AddrWrongNetwork = 1202, "ADDR_WRONG_NETWORK", Reject;
    AddrNonCanonical = 1203, "ADDR_NON_CANONICAL", Reject;
    IdMalformed = 1211, "ID_MALFORMED", Reject;
    IdWrongNetwork = 1212, "ID_WRONG_NETWORK", Reject;
    IdNonCanonical = 1213, "ID_NON_CANONICAL", Reject;
    NetworkKindUnknown = 1301, "NETWORK_KIND_UNKNOWN", Reject;
    TxTooLarge = 2001, "TX_TOO_LARGE", Reject;
    TxVersionUnsupported = 2002, "TX_VERSION_UNSUPPORTED", Reject;
    TxNonceTooLow = 2003, "TX_NONCE_TOO_LOW", Reject;
    TxWrongChain = 2004, "TX_WRONG_CHAIN", Reject;
    TxWrongNetwork = 2005, "TX_WRONG_NETWORK", Reject;
    TxFieldOutOfRange = 2006, "TX_FIELD_OUT_OF_RANGE", Reject;
    TxValidityWindowInvalid = 2007, "TX_VALIDITY_WINDOW_INVALID", Reject;
    TxAuthMalformed = 2008, "TX_AUTH_MALFORMED", Reject;
    TxThresholdNotMet = 2009, "TX_THRESHOLD_NOT_MET", Reject;
    TxNonceTooHigh = 2010, "TX_NONCE_TOO_HIGH", Reject;
    TxKeyMismatch = 2011, "TX_KEY_MISMATCH", Reject;
    TxExpired = 2012, "TX_EXPIRED", Reject;
    TxNotYetValid = 2013, "TX_NOT_YET_VALID", Reject;
    TxFeeUnaffordable = 2014, "TX_FEE_UNAFFORDABLE", Reject;
    TxMaxFeeInsufficient = 2015, "TX_MAX_FEE_INSUFFICIENT", Reject;
    TxAssetUnknown = 2016, "TX_ASSET_UNKNOWN", Reject;
    TxContractUnknown = 2017, "TX_CONTRACT_UNKNOWN", Reject;
    TxRoutineUnknown = 2018, "TX_ROUTINE_UNKNOWN", Reject;
    TxAttachmentInvalid = 2019, "TX_ATTACHMENT_INVALID", Reject;
    TxTypeNotActive = 2020, "TX_TYPE_NOT_ACTIVE", Reject;
    TxArgsInvalid = 2021, "TX_ARGS_INVALID", Reject;
    BlkNotCanonicalOrder = 3001, "BLK_NOT_CANONICAL_ORDER", Reject;
    BlkVersionMismatch = 3002, "BLK_VERSION_MISMATCH", Reject;
    BlkLimitExceeded = 3003, "BLK_LIMIT_EXCEEDED", Reject;
    BlkRootMismatch = 3004, "BLK_ROOT_MISMATCH", Reject;
    BlkParentMismatch = 3005, "BLK_PARENT_MISMATCH", Reject;
    BlkTimeMismatch = 3006, "BLK_TIME_MISMATCH", Reject;
    BlkInvalidTransaction = 3007, "BLK_INVALID_TRANSACTION", Reject;
    BlkValidatorSetMismatch = 3008, "BLK_VALIDATOR_SET_MISMATCH", Reject;
    BlkEpochMismatch = 3009, "BLK_EPOCH_MISMATCH", Reject;
    SigInvalid = 4001, "SIG_INVALID", Reject;
    SigMalformed = 4002, "SIG_MALFORMED", Reject;
    KeyMalformed = 4003, "KEY_MALFORMED", Reject;
    KeyWeak = 4004, "KEY_WEAK", Reject;
    BlsPopInvalid = 4010, "BLS_POP_INVALID", Reject;
    BlsAggregateEmpty = 4011, "BLS_AGGREGATE_EMPTY", Reject;
    CryptoAlgorithmUnsupported = 4020, "CRYPTO_ALGORITHM_UNSUPPORTED", Reject;
    KeyGenerationFailed = 4030, "KEY_GENERATION_FAILED", Reject;
    ProofInvalid = 4040, "PROOF_INVALID", Reject;
    StateNoCheckpoint = 5001, "STATE_NO_CHECKPOINT", FailStop;
    ApnParticipantUnknown = 6001, "APN_PARTICIPANT_UNKNOWN", Reject;
    ApnParticipantInactive = 6002, "APN_PARTICIPANT_INACTIVE", Reject;
    ApnSchemeNotCertified = 6003, "APN_SCHEME_NOT_CERTIFIED", Reject;
    ApnLimitExceeded = 6004, "APN_LIMIT_EXCEEDED", Reject;
    ApnNotParticipant = 6005, "APN_NOT_PARTICIPANT", Reject;
    ApnPaymentUnknown = 6006, "APN_PAYMENT_UNKNOWN", Reject;
    ApnReturnExceeds = 6007, "APN_RETURN_EXCEEDS", Reject;
    ApnAanMalformed = 6008, "APN_AAN_MALFORMED", Reject;
    ApnAanCheckDigits = 6009, "APN_AAN_CHECK_DIGITS", Reject;
    PayDuplicate = 6010, "PAY_DUPLICATE", Reject;
    ApnIllegalTransition = 6011, "APN_ILLEGAL_TRANSITION", Reject;
    ApnAicMalformed = 6012, "APN_AIC_MALFORMED", Reject;
    ApnRoutingMismatch = 6013, "APN_ROUTING_MISMATCH", Reject;
    ApnAlreadyExists = 6014, "APN_ALREADY_EXISTS", Reject;
    ApnRecordUnknown = 6015, "APN_RECORD_UNKNOWN", Reject;
    ApnRequestClosed = 6016, "APN_REQUEST_CLOSED", Reject;
    ApnMandateNotUsable = 6017, "APN_MANDATE_NOT_USABLE", Reject;
    ApnMandateLimit = 6018, "APN_MANDATE_LIMIT", Reject;
    ApnStandingExhausted = 6019, "APN_STANDING_EXHAUSTED", Reject;
    BridgeRouteUnknown = 6101, "BRIDGE_ROUTE_UNKNOWN", Reject;
    BridgeRoutePaused = 6102, "BRIDGE_ROUTE_PAUSED", Reject;
    BridgeAssetNotOnRoute = 6103, "BRIDGE_ASSET_NOT_ON_ROUTE", Reject;
    BridgeLimitExceeded = 6104, "BRIDGE_LIMIT_EXCEEDED", Reject;
    BridgeAmountNotConvertible = 6105, "BRIDGE_AMOUNT_NOT_CONVERTIBLE", Reject;
    BridgeAttestationInvalid = 6106, "BRIDGE_ATTESTATION_INVALID", Reject;
    BridgeSequenceGap = 6107, "BRIDGE_SEQUENCE_GAP", Reject;
    BridgeMessageExpired = 6108, "BRIDGE_MESSAGE_EXPIRED", Reject;
    BridgeWrongDestination = 6109, "BRIDGE_WRONG_DESTINATION", Reject;
    BridgeMessageUnknown = 6110, "BRIDGE_MESSAGE_UNKNOWN", Reject;
    BridgeMessageHeld = 6111, "BRIDGE_MESSAGE_HELD", Reject;
    BridgeGuardianSetUnknown = 6112, "BRIDGE_GUARDIAN_SET_UNKNOWN", Reject;
    StoIo = 7001, "STO_IO", FailStop;
    StoCorrupt = 7002, "STO_CORRUPT", FailStop;
    StoWalChecksum = 7003, "STO_WAL_CHECKSUM", FailStop;
    StoWalSequenceGap = 7004, "STO_WAL_SEQUENCE_GAP", FailStop;
    StoDataDirWrongChain = 7010, "STO_DATA_DIR_WRONG_CHAIN", FailStop;
    StoDataDirTooNew = 7011, "STO_DATA_DIR_TOO_NEW", FailStop;
    StoDataDirLocked = 7012, "STO_DATA_DIR_LOCKED", FailStop;
    StoDataDirMissing = 7013, "STO_DATA_DIR_MISSING", FailStop;
    StoArchiveMismatch = 7020, "STO_ARCHIVE_MISMATCH", FailStop;
    StoMigrationFailed = 7030, "STO_MIGRATION_FAILED", FailStop;
    P2pFrameTooLarge = 8001, "P2P_FRAME_TOO_LARGE", Reject;
    P2pUnknownChannel = 8002, "P2P_UNKNOWN_CHANNEL", Reject;
    P2pMalformedMessage = 8003, "P2P_MALFORMED_MESSAGE", Reject;
    P2pHandshakeFailed = 8004, "P2P_HANDSHAKE_FAILED", Reject;
    P2pWrongNetwork = 8005, "P2P_WRONG_NETWORK", Reject;
    P2pVersionMismatch = 8006, "P2P_VERSION_MISMATCH", Reject;
    P2pRateLimited = 8007, "P2P_RATE_LIMITED", Reject;
    P2pPeerBanned = 8008, "P2P_PEER_BANNED", Reject;
    P2pConnectionLimit = 8009, "P2P_CONNECTION_LIMIT", Reject;
    ArithmeticOverflow = 9001, "ARITHMETIC_OVERFLOW", Reject;
    InsufficientBalance = 9002, "INSUFFICIENT_BALANCE", Reject;
    ArithmeticDivisionByZero = 9003, "ARITHMETIC_DIVISION_BY_ZERO", Reject;
    MonetaryInvariantViolated = 9010, "MONETARY_INVARIANT_VIOLATED", Reject;
    MonetaryInvariantViolatedFinalized = 9011, "MONETARY_INVARIANT_VIOLATED_FINALIZED", FailStop;
    MonetaryAuthorizationInvalid = 9020, "MONETARY_AUTHORIZATION_INVALID", Reject;
    MintAuthorizationConsumed = 9021, "MINT_AUTHORIZATION_CONSUMED", Reject;
    MintAuthorizationExpired = 9022, "MINT_AUTHORIZATION_EXPIRED", Reject;
    MonetaryCapacityExceeded = 9023, "MONETARY_CAPACITY_EXCEEDED", Reject;
    EpochIssuanceCapExceeded = 9024, "EPOCH_ISSUANCE_CAP_EXCEEDED", Reject;
    ReserveAttestationStale = 9025, "RESERVE_ATTESTATION_STALE", Reject;
    ReserveRatioInsufficient = 9026, "RESERVE_RATIO_INSUFFICIENT", Reject;
    AssetNotIssuable = 9027, "ASSET_NOT_ISSUABLE", Reject;
    InsufficientLocked = 9028, "INSUFFICIENT_LOCKED", Reject;
    AttestationRejected = 9029, "ATTESTATION_REJECTED", Reject;
    FinalizeOutOfOrder = 11001, "FINALIZE_OUT_OF_ORDER", FailStop;
    FinalizeParentMismatch = 11002, "FINALIZE_PARENT_MISMATCH", FailStop;
    FinalizeStateDiverged = 11003, "FINALIZE_STATE_DIVERGED", FailStop;
    ProtocolVersionUnsupported = 12001, "PROTOCOL_VERSION_UNSUPPORTED", Reject;
    ProtocolUpgradeRequired = 12002, "PROTOCOL_UPGRADE_REQUIRED", FailStop;
    VmPackageMalformed = 13001, "VM_PACKAGE_MALFORMED", Reject;
    VmVerifyFailed = 13002, "VM_VERIFY_FAILED", Reject;
    VmOutOfEu = 13100, "VM_OUT_OF_EU", Reject;
    VmOverflow = 13101, "VM_OVERFLOW", Reject;
    VmDivisionByZero = 13102, "VM_DIVISION_BY_ZERO", Reject;
    VmIndexOutOfRange = 13103, "VM_INDEX_OUT_OF_RANGE", Reject;
    VmListFull = 13104, "VM_LIST_FULL", Reject;
    VmNothingToUnwrap = 13105, "VM_NOTHING_TO_UNWRAP", Reject;
    VmConversionOutOfRange = 13106, "VM_CONVERSION_OUT_OF_RANGE", Reject;
    VmLoopBoundExceeded = 13107, "VM_LOOP_BOUND_EXCEEDED", Reject;
    VmInsufficientVault = 13108, "VM_INSUFFICIENT_VAULT", Reject;
    VmInsufficientCoins = 13109, "VM_INSUFFICIENT_COINS", Reject;
    VmMemoryLimit = 13110, "VM_MEMORY_LIMIT", Reject;
    VmContractAborted = 13111, "VM_CONTRACT_ABORTED", Reject;
    VmInternal = 13112, "VM_INTERNAL", FailStop;
    VmStorageValueTooLarge = 13113, "VM_STORAGE_VALUE_TOO_LARGE", Reject;
    VmCallTargetUnknown = 13114, "VM_CALL_TARGET_UNKNOWN", Reject;
    VmCallSignatureMismatch = 13115, "VM_CALL_SIGNATURE_MISMATCH", Reject;
    VmCallDepthExceeded = 13116, "VM_CALL_DEPTH_EXCEEDED", Reject;
    VmReentrancyRefused = 13117, "VM_REENTRANCY_REFUSED", Reject;
    VmCallFailed = 13118, "VM_CALL_FAILED", Reject;
    VmReturnTooLarge = 13119, "VM_RETURN_TOO_LARGE", Reject;
    RegNotAuthorized = 14001, "REG_NOT_AUTHORIZED", Reject;
    RegIssuerUnknown = 14002, "REG_ISSUER_UNKNOWN", Reject;
    RegOutOfScope = 14003, "REG_OUT_OF_SCOPE", Reject;
    RegAlreadyExists = 14004, "REG_ALREADY_EXISTS", Reject;
    RegNotFound = 14005, "REG_NOT_FOUND", Reject;
    RegInvalidTransition = 14006, "REG_INVALID_TRANSITION", Reject;
    RegParcelLocked = 14007, "REG_PARCEL_LOCKED", Reject;
    RegCosignRequired = 14008, "REG_COSIGN_REQUIRED", Reject;
    GovNotCouncil = 14009, "GOV_NOT_COUNCIL", Reject;
    GovProposalState = 14010, "GOV_PROPOSAL_STATE", Reject;
    GovAlreadyVoted = 14011, "GOV_ALREADY_VOTED", Reject;
    GovOutOfBounds = 14012, "GOV_OUT_OF_BOUNDS", Reject;
    GovNoCouncil = 14013, "GOV_NO_COUNCIL", Reject;
    ValNotFound = 14014, "VAL_NOT_FOUND", Reject;
    ValInvalidTransition = 14015, "VAL_INVALID_TRANSITION", Reject;
    ValAlreadyRegistered = 14016, "VAL_ALREADY_REGISTERED", Reject;
    ValBondTooLow = 14017, "VAL_BOND_TOO_LOW", Reject;
    ValSetBound = 14018, "VAL_SET_BOUND", Reject;
    ValKeyInvalid = 14019, "VAL_KEY_INVALID", Reject;
    ValEvidenceInvalid = 14020, "VAL_EVIDENCE_INVALID", Reject;
    ValEvidenceKnown = 14021, "VAL_EVIDENCE_KNOWN", Reject;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[derive(serde::Deserialize)]
    struct Registry {
        code: Vec<RegistryRow>,
    }

    #[derive(serde::Deserialize)]
    struct RegistryRow {
        code: u32,
        name: String,
        variant: String,
        class: String,
    }

    const REGISTRY: &str = include_str!("../../../docs/aps/APS-0038-error-codes.toml");

    #[test]
    fn error_codes_match_registry() {
        let registry: Registry = toml::from_str(REGISTRY).expect("registry parses");
        assert_eq!(
            registry.code.len(),
            ErrorCode::ALL.len(),
            "row count differs from Rust table"
        );
        for (row, &code) in registry.code.iter().zip(ErrorCode::ALL) {
            assert_eq!(row.code, code.get(), "{}", row.name);
            assert_eq!(row.name, code.name());
            assert_eq!(row.variant, format!("{code:?}"));
            let class = match code.class() {
                ErrorClass::Reject => "reject",
                ErrorClass::FailStop => "fail-stop",
            };
            assert_eq!(row.class, class, "{}", row.name);
        }
    }

    #[test]
    fn codes_and_names_are_unique() {
        let numbers: BTreeSet<u32> = ErrorCode::ALL.iter().map(|c| c.get()).collect();
        let names: BTreeSet<&str> = ErrorCode::ALL.iter().map(|c| c.name()).collect();
        assert_eq!(numbers.len(), ErrorCode::ALL.len());
        assert_eq!(names.len(), ErrorCode::ALL.len());
    }

    #[test]
    fn from_code_inverts_get() {
        for &code in ErrorCode::ALL {
            assert_eq!(ErrorCode::from_code(code.get()), Some(code));
        }
        assert_eq!(ErrorCode::from_code(0), None);
    }
}
