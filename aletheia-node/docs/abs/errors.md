# ABS error codes

Generated from `abs/registry/errors.toml` by `aletheia-abs`; edit that file, not this one. A contract declares an error as `error <Name> "ABS <code>: <message>";`. A call it refuses ends with receipt code `VM_CONTRACT_ABORTED` (or `VM_CALL_FAILED` through a caller), and the receipt's return data names the aborting contract and the error's index in its package (ADR-081). Codes are stable within a major version.

## Generic

| Code | Name | Meaning |
| --- | --- | --- |
| 1 | `Unauthorized` | The caller lacks the permission the function requires. |
| 2 | `InvalidInput` | An argument is out of range, empty where it must not be, or malformed. |
| 3 | `ZeroAddress` | The zero address was given as an owner, recipient or authority. |
| 4 | `ZeroAmount` | An amount that must be positive is zero. |
| 5 | `Overflow` | A result would exceed its type. |
| 6 | `Underflow` | A result would fall below zero. |
| 7 | `Paused` | The function group is paused. |
| 8 | `Reentrancy` | The contract was entered again while a call was in progress. |
| 9 | `NotFound` | The referenced record does not exist. |
| 10 | `AlreadyExists` | The record, approval or entry already exists. |
| 11 | `InvalidState` | The record's state does not allow this transition. |
| 12 | `Expired` | A deadline or validity window has passed. |
| 13 | `NotYetValid` | A validity window has not started. |
| 14 | `LimitExceeded` | A configured limit would be exceeded. |
| 15 | `InvalidSignature` | A signature does not verify over the expected digest. |
| 16 | `Replay` | The reference, nonce or action has already been used. |
| 17 | `InsufficientBalance` | The balance is below the amount. |
| 18 | `InsufficientAllowance` | The allowance is below the amount. |
| 19 | `BoundExceeded` | A bounded list or text would exceed its bound. |
| 20 | `Unsupported` | The operation or interface is not supported. |

## Authority modules

| Code | Name | Meaning |
| --- | --- | --- |
| 100 | `RoleMissing` | The caller does not hold the role the function requires. |
| 101 | `DelegationExpired` | The delegation the caller relies on has expired. |
| 102 | `ThresholdNotMet` | Fewer approvals than the threshold. |
| 103 | `TimelockActive` | The timelock delay has not passed. |

## ABS-001

| Code | Name | Meaning |
| --- | --- | --- |
| 1001 | `AllowanceChanged` | The allowance is not the value the caller expected (compare-and-set). |
| 1002 | `SupplyCapExceeded` | Issuing would take the supply above the asset's cap. |
| 1003 | `AssetRetired` | The asset has been retired to its successor and accepts no changes. |
| 1004 | `IssuanceDisabled` | The asset has no issuance capability: fixed at deployment or renounced. |
| 1005 | `DestructionDisabled` | The deployment does not allow this kind of destruction. |
| 1006 | `SelfTransfer` | The deployment refuses transfers to the sender. |
| 1007 | `SuccessorUnverified` | The successor is not an ABS-001 asset of the same major version, with the code named, that names this asset as its predecessor. |

## ABS-002

| Code | Name | Meaning |
| --- | --- | --- |
| 2001 | `RecipientNotListed` | The account is not a listed treasury or reserve account of the monetary register. |
| 2002 | `CeilingExceeded` | Executing the issuance would exceed the period issuance ceiling. |
| 2003 | `ReservesInsufficient` | The attested reserves do not cover the AEY outstanding after the issuance at the configured coverage. |
| 2004 | `ProposerCannotApprove` | The proposer of an issuance order cannot approve it. |
| 2005 | `SettlementMismatch` | The attested settlement does not name this order, its native transaction and its amount. |
| 2006 | `InfrastructureNotListed` | A contract exercised the monetary executor role without being listed as monetary infrastructure. |
| 2007 | `DestructionExceedsSupply` | The destruction order exceeds the AEY outstanding by settled orders. |

## ABS-003

| Code | Name | Meaning |
| --- | --- | --- |
| 3001 | `TokenIdUsed` | The token id has been minted before in this collection or its predecessor; ids are never reused. |
| 3002 | `RecipientNotReceiver` | A safe transfer's recipient contract does not declare the ABS-003 receiver interface. |
| 3003 | `TokenCapReached` | The collection has minted the most tokens its cap allows. |
| 3004 | `CollectionRetired` | The collection has been retired to its successor and accepts no changes. |
| 3005 | `MintingDisabled` | The collection has no minting capability: none at deployment or renounced. |
| 3006 | `BurnDisabled` | The deployment does not allow this kind of burn. |
| 3007 | `SuccessorInvalid` | The successor is not an ABS-003 collection of the same major version, with the code named, that names this collection as its predecessor and has room for its tokens. |

## ABS-004

| Code | Name | Meaning |
| --- | --- | --- |
| 4001 | `ClassIdUsed` | The class id has been used before in this contract or its predecessor; class ids are never reused. |
| 4002 | `ClassSupplyExceeded` | The issuance would exceed the class's maximum supply (for a unique class, one unit ever). |
| 4003 | `ReceiverRejected` | A recipient contract does not declare the ABS-004 receiver interface. |
| 4004 | `RegistryRetired` | The multi-asset contract has been retired to its successor and accepts no changes. |
| 4005 | `NoIssuers` | The multi-asset contract has no issuers: none at deployment, or issuance renounced. |
| 4006 | `DestructionNotAllowed` | The deployment does not allow this kind of destruction. |
| 4007 | `SuccessorRejected` | The successor is not an ABS-004 contract of the same major version, with the code named, that names this contract as its predecessor. |
| 4008 | `BatchMismatch` | A batch's lists are empty or of different lengths. |

## ABS-005

| Code | Name | Meaning |
| --- | --- | --- |
| 5001 | `SenderFrozen` | The sending account is frozen by the asset's compliance controller. |
| 5002 | `NotEligible` | The sender or recipient is not on the allow-list the asset's restriction requires. |
| 5003 | `TransferLimitExceeded` | The amount is above the asset's per-transfer limit. |
| 5004 | `AssetNotRegistered` | The asset is not registered with the compliance controller. |
| 5005 | `AuthorityNotListed` | The institution is not listed as an authority whose recovery orders count. |
| 5006 | `OrderNotConfirmed` | The ordering authority has not confirmed the recovery on chain. |
| 5007 | `AssetStandardUnsupported` | The asset is not an ABS-001, ABS-003 or ABS-004 asset. |

## ABS-006

| Code | Name | Meaning |
| --- | --- | --- |
| 6001 | `PayeeTermsChanged` | The payee's confirmation terms differ from those the payment was made under. |
| 6002 | `AttachedAmountMismatch` | The coins attached to a payment differ from its stated amount. |
| 6003 | `IntentKeyMissing` | The payer has no intent key registered, so no signed intent of theirs can be accepted. |

## ABS-007

| Code | Name | Meaning |
| --- | --- | --- |
| 7001 | `MilestoneAlreadySettled` | The milestone has already been released, refunded or resolved; each is paid out once. |
| 7002 | `FundingExceedsTotal` | The funding would take the escrow above its total. |
| 7003 | `PartiesNotDistinct` | An escrow's parties, and a milestone's inspector and the seller's side, must be different accounts. |
| 7004 | `ResolutionMismatch` | A resolution must divide exactly what the escrow still holds. |
| 7005 | `NothingOwed` | Nothing of this asset is owed to the caller. |
| 7006 | `NoArbiter` | The escrow names no arbiter, so it cannot be disputed. |

## ABS-008

| Code | Name | Meaning |
| --- | --- | --- |
| 8001 | `ConditionNotMet` | The payment's condition does not hold now. |
| 8002 | `ConditionHolds` | The payment's condition holds, so the payer can no longer cancel it. |
| 8003 | `SingleSourceUnjustified` | One provider or one approver is enough only when the condition records why. |
| 8004 | `CompositeTooDeep` | A composite condition combines only attestation, time and approval conditions. |
| 8005 | `NotAnOracle` | The address does not answer as an ABS-029 oracle. |
| 8006 | `AttachedAmountDiffers` | The coins attached to a conditional payment differ from its amount. |

## ABS-009

| Code | Name | Meaning |
| --- | --- | --- |
| 9001 | `AllocationsDoNotReconcile` | Fixed amounts exceed the settlement total, or basis-point shares do not add up to 10,000. |
| 9002 | `DuplicateRecipient` | A recipient appears more than once in a settlement. |
| 9003 | `AttachmentNotTotal` | The coins attached to a settlement's execution are not exactly its total. |
| 9004 | `NoClaimableBalance` | Nothing of the asset is credited to the caller by any settlement. |

## ABS-010

| Code | Name | Meaning |
| --- | --- | --- |
| 10001 | `Overpayment` | The payment exceeds the amount still due on the invoice. |
| 10002 | `PartialPaymentNotAllowed` | The invoice does not accept partial payments; it must be paid in full in one payment. |
| 10003 | `InvoiceHasPayments` | The invoice has been paid in part, so the issuer can no longer cancel it. |

## ABS-011

| Code | Name | Meaning |
| --- | --- | --- |
| 11001 | `RefundExceedsOriginal` | Refunds of the original payment would add up to more than its amount. |
| 11002 | `OriginalNotSettled` | The original payment is pending, failed or cancelled; only a settled payment is refunded. |
| 11003 | `AttachmentNotRefund` | The coins attached to a refund's execution are not exactly its amount. |

## ABS-012

| Code | Name | Meaning |
| --- | --- | --- |
| 12001 | `NothingDue` | Every period of the mandate due so far has already been paid or dropped. |

## ABS-013

| Code | Name | Meaning |
| --- | --- | --- |
| 13001 | `CommitmentReused` | The subject commitment is already used by another credential; commitments are salted per credential. |
| 13002 | `IssuerNotAllowed` | The institution is not an issuer of this credential type. |
| 13003 | `IssuerKeyUnknown` | The signing key is not a current key of the issuing institution in ABS-014. |

## ABS-014

| Code | Name | Meaning |
| --- | --- | --- |
| 14001 | `ShortCodeTaken` | Another institution, current or dissolved, has this short code. |
| 14002 | `ParentNotActive` | The parent institution is not active. |
| 14003 | `RotationPending` | The institution already has a key rotation pending. |
| 14004 | `LastKeyAdministrator` | The change would leave fewer key administrators than the rotation threshold. |

## ABS-015

| Code | Name | Meaning |
| --- | --- | --- |
| 15001 | `NotDelegable` | The role is not delegable, or the delegation does not allow further delegation. |
| 15002 | `LastCriticalHolder` | The last holder of a critical role on a resource cannot be removed without a replacement. |
| 15003 | `NamespaceMismatch` | A role's administrator role must be in the same namespace as the role. |
| 15004 | `ScopeExceeded` | A delegation would exceed the delegator's resource or validity. |

## ABS-016

| Code | Name | Meaning |
| --- | --- | --- |
| 16001 | `SubjectCommitmentReused` | The subject commitment is already used by another document; commitments are salted per document. |

## ABS-017

| Code | Name | Meaning |
| --- | --- | --- |
| 17001 | `InsufficientUnallocated` | The treasury account's unallocated balance is less than the amount to allocate. |
| 17002 | `ExceedsAllocation` | The budget line's uncommitted allocation is less than the amount. |

## ABS-018

| Code | Name | Meaning |
| --- | --- | --- |
| 18001 | `BidMismatch` | The revealed bid does not match its commitment. |
| 18002 | `PriceAboveCeiling` | The bid's price is above the tender's maximum price. |
| 18003 | `ConflictedBidder` | Committee members, the buyer and the tender's drafting officer cannot bid. |
| 18004 | `BidderNotEligible` | The bidder is not registered as eligible, or its credential is not current. |
| 18005 | `EscrowMismatch` | The escrow does not pay the awarded bidder the awarded price in the tender's asset from the tender's buyer. |

## ABS-019

| Code | Name | Meaning |
| --- | --- | --- |
| 19001 | `AmountExceedsOutstanding` | The payment is more than the revenue item's outstanding amount. |
| 19002 | `RefundExceedsAvailable` | The refund is more than the recipient paid less earlier refunds, or more than the item still holds. |
| 19003 | `NothingToAllocate` | The revenue item holds no collection to allocate. |
| 19004 | `RuleRetired` | The allocation rule is retired and takes no new assessments. |

## ABS-020

| Code | Name | Meaning |
| --- | --- | --- |
| 20001 | `NotAParty` | The account is not a party to the agreement. |
| 20002 | `AlreadySigned` | The party has already signed the agreement. |
| 20003 | `OriginalPartyOmitted` | An amendment does not name every party of the original as a required party. |
| 20004 | `TerminationNotAllowed` | The agreement's termination rule does not allow this termination. |
| 20005 | `SigningKeyMissing` | The party has no signing key registered. |
| 20006 | `EscrowNotForAgreement` | The escrow does not name the agreement, or its buyer and seller are not parties to it. |

## ABS-021

| Code | Name | Meaning |
| --- | --- | --- |
| 21001 | `NotAssignedArbitrator` | The caller is not an arbitrator assigned to the dispute. |
| 21002 | `SettlementExceedsDispute` | The settlement exceeds the amount in dispute. |
| 21003 | `InstructionMismatch` | The settlement instruction does not fit the dispute's subject. |
| 21004 | `AppealUnavailable` | The forum has no higher forum, or the dispute has been appealed as often as it may. |
| 21005 | `NotDisputant` | The caller is neither the claimant nor a respondent. |
| 21006 | `ForumNotActive` | The forum is not configured, or not active, to hear disputes. |
| 21007 | `ArbitratorConflicted` | A party to the dispute was named as its arbitrator. |
| 21008 | `RefundNotForDispute` | The refund is not a requested refund of the disputed payment. |

## ABS-022

| Code | Name | Meaning |
| --- | --- | --- |
| 22001 | `ShareSumInvalid` | Ownership shares on a property do not add up to exactly 10,000 basis points. |
| 22002 | `ConsentMissing` | A holder whose consent the change needs has not consented to it. |
| 22003 | `TransferBlocked` | A current lien, mortgage, restriction or court order blocks the transfer. |
| 22004 | `RegistrarConflicted` | The registrar is party to the change it would record. |
| 22005 | `NotACourt` | The institution is not a court named for the registry. |
| 22006 | `InterestNotCurrent` | The interest has been transferred or discharged, or its term has ended. |
| 22007 | `ParcelRetired` | The parcel is retired and takes no new properties. |

## ABS-023

| Code | Name | Meaning |
| --- | --- | --- |
| 23001 | `NameTaken` | Another business not dissolved has this registered name. |
| 23002 | `ChangeNotFiled` | No current authorised signer of the business has filed this change. |
| 23003 | `RegistrarInvolved` | A registrar cannot record a change to a business it signs for. |
| 23004 | `LicenceInvalid` | The document is not a licence or permit in force in the document register. |
| 23005 | `BusinessDissolved` | The business is dissolved. |
| 23006 | `NotASigner` | The account is not an authorised signer of the business. |
| 23007 | `LastSigner` | A business keeps at least one authorised signer. |

## ABS-024

| Code | Name | Meaning |
| --- | --- | --- |
| 24001 | `NotAMember` | The account is not a member of the body. |
| 24002 | `AlreadyVoted` | This member or ballot key has already voted on the proposal. |
| 24003 | `VotingNotOpen` | The proposal is not open for this step now. |
| 24004 | `MethodMismatch` | The proposal uses the other voting method. |
| 24005 | `MembershipProofInvalid` | The ballot key is not in the proposal's eligible set. |
| 24006 | `BallotSignatureInvalid` | The ballot is not signed by its key. |
| 24007 | `RevealMismatch` | The choice and salt do not open the ballot's seal. |
| 24008 | `MemberRoleDelegable` | The member role must be defined in ABS-015 and not delegable. |

## ABS-025

| Code | Name | Meaning |
| --- | --- | --- |
| 25001 | `WrongPhase` | The election is not in a phase that allows this. |
| 25002 | `NotATrustee` | The caller is not a trustee of the election. |
| 25003 | `BallotKeyIneligible` | The ballot key is not in the election's eligibility root. |
| 25004 | `BallotUnsigned` | The ballot is not signed by its key. |
| 25005 | `SealMismatch` | The choices and salt do not open the ballot's seal. |
| 25006 | `BallotAlreadyCast` | A ballot has already been cast with this key. |
| 25007 | `TimelineInvalid` | The timeline is out of order, out of range, or changes a past date. |
| 25008 | `ChoiceOutOfRange` | A choice is not an option of its contest. |
| 25009 | `TrusteeConflicted` | A trustee holds the election officer role. |
| 25010 | `ResultMismatch` | The result approved is not the election's current result. |

## ABS-026

| Code | Name | Meaning |
| --- | --- | --- |
| 26001 | `SignerUnknown` | A signature in the grant is by a key that is not one of the account's signers. |
| 26002 | `ThresholdUnreachable` | The threshold is zero or above the signers' total weight. |
| 26003 | `RecipientNotAllowed` | The asset's policy lists allowed recipients and this is not one of them. |
| 26004 | `NoPolicy` | The account has no payment policy for this asset; payments of it are refused. |
| 26005 | `OutsideDelegation` | The caller's delegation does not cover this call's kind or register. |

## ABS-027

| Code | Name | Meaning |
| --- | --- | --- |
| 27001 | `CodeHashMismatch` | The code at the address does not have the stated hash, or there is no code there. |
| 27002 | `InterfaceNotSupported` | The contract does not list the interface in absInfo or does not answer yes to supportsInterface for it. |

## ABS-028

| Code | Name | Meaning |
| --- | --- | --- |
| 28001 | `ServiceImmutable` | The service was registered immutable; it can never be upgraded. |
| 28002 | `LayoutIncompatible` | The successor's storage layout version is lower than the service's, differs from the proposal, or changes without a migration reference. |
| 28003 | `MigrationIncomplete` | The successor does not report its migration from the current contract as complete. |
| 28004 | `StandardMismatch` | The contract implements another standard, or another major version of it, than the service. |
| 28005 | `SuccessorCodeMismatch` | The contract's code hash is not the one the registration or proposal names. |
| 28006 | `ProposalStale` | The service was upgraded since the proposal was made; the proposal can no longer be executed. |

## ABS-029

| Code | Name | Meaning |
| --- | --- | --- |
| 29001 | `QuorumNotMet` | Fewer fresh, valid attestations from active providers than the feed's quorum. |
| 29002 | `ValuesDisagree` | The fresh attestations do not agree as the feed's aggregation requires. |
| 29003 | `OutOfScope` | The provider is not accredited for the topic. |
| 29004 | `ProviderNotActive` | The provider has been withdrawn. |
| 29005 | `NotCurrent` | A correction must name the provider's current attestation for the topic. |
