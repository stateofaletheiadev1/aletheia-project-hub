# ADR-080: Hashing a structured value (`hashOf`, protocol version 4)
Status: Accepted
Date: 2026-12-06
Context: a contract can hash only bytes, text or a hash (`blake3`), and the VM has no way to join
bytes. Contracts cannot derive a record id from several fields (a domain tag, the contract, the
creator and a nonce), and cannot rebuild the digest of a signed message that binds chain id,
contract, routine, nonce and expiry, so they cannot check an Ed25519 signature over structured
data. The national contract standards need both: deterministic record ids, attestations signed
by providers, and replay-protected signed approvals.

Options considered:
  A. Byte operations in the VM (concatenate, encode integers) and hashing in the contract.
  B. One host function that hashes the canonical encoding of a plain value of any type.
Decision: B. It is one instruction instead of a family, the encoding is the one the VM already
uses for storage and events, and off-chain signers already have it.
  1. **Host function `HashOf` (19)**, package format 2: one argument of any type that holds no
     coins and no signer (maps and vaults are never register values), result `Hash`. The digest
     is BLAKE3 in derive-key mode with context `ALETHEIA/ARNO-HASH/v1` over the value's
     canonical encoding (ACE, Section 12.2): records field by field in declared order, lists
     with a `UInt32` length, optionals with a 0/1 tag, text and variable bytes length-prefixed.
     The type is not hashed: a contract that needs separation between kinds of values puts a
     domain tag in the record.
  2. **Cost** as `Blake3`: 30 EU plus 1 EU per 64 bytes of encoding, rounded up.
  3. **Version gating.** Format 2 is accepted from protocol version 4 (ADR-079). Version 4 is
     not scheduled on any network, so this joins it before its rule set is frozen.
  4. **Language (Arno 0.2).** `hashOf(value)` under `uses Crypto`. A value holding coins or a
     signer is `A5032`. Contracts that do not use it compile exactly as before.

Consequences: record ids, commitments and signed digests are computed the same way on chain and
in the SDK (`aletheia_vm::hash_of_encoding` over the ACE bytes). Signed messages hash a record
that carries the chain id, the contract address, the routine, a nonce and an expiry, and
`verifyEd25519` checks the signature over that digest. Change class 3, scheduled with version 4.
Protocol impact: Section 27 gains host function 19 for format 2; Section 29 gains its cost.
