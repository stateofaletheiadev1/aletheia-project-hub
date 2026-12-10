# ABS architecture

The Aletheia Blockchain Standards (ABS) are the national contract standards of AletheiaChain,
written in Arno. This document fixes what every ABS contract shares: how shared code is built,
the data types, names, events, errors, identifiers and digests, and how a contract is checked
before it is deployed. Each standard's own specification is in `standards/ABS-NNN.md`.

## 1. Platform the standards run on

| Capability | Where it comes from |
| --- | --- |
| Contracts calling contracts, the caller as the callee's `Signer`, `try` | Protocol version 4, ADR-079 |
| `Chain.id`, `Chain.contract`, `codeHashOf(address)` | Protocol version 4, ADR-079 |
| `hashOf(value)`: the digest of any plain value | Protocol version 4, ADR-080 |
| A call's result, or the aborting contract and error, in the receipt | Protocol version 4, ADR-081 |
| Reading a view without a transaction | `/transactions/simulate`, whose receipt carries the result (ADR-081) |

ABS contracts are Arno 0.2 (`version 0.2;`). They deploy only where protocol version 4 is
active.

## 2. Shared code

Arno has no imports: a contract is one source file, and one contract cannot run another's code
except by calling it. The ABS core is therefore built two ways (ABS Part 4.3, rule 4):

1. **Conventions carried in every contract's source.** Each contract declares its own error
   codes, event envelope, `absInfo()` and `supportsInterface()`, approval and history
   bookkeeping, following sections 3 to 8 below. The `aletheia-abs` crate
   (`abs/kit`) checks every compiled contract against them before anything else runs
   (`conventions::check`), so a contract that drifts fails the build, not an audit.
2. **Shared state behind published interfaces.** Behaviour that must be the same for everyone
   (which institutions exist, who represents them, which providers attest) lives in one
   deployed contract and is reached by contract calls through its published interface: ABS-014
   for institutions, ABS-015 for permissions, ABS-027 for interface discovery, ABS-029 for
   attestations.

A shared module never holds privileged state for a standard: each contract owns its storage.

## 3. Types

| ABS type | Arno type | Notes |
| --- | --- | --- |
| `Address` | `Address` | The zero address (an unassigned `Address`) is never a valid owner, recipient or authority. |
| `Amount` | `UInt128` | Smallest unit of the asset. |
| `Bps` | `UInt16`, 0 to 10,000 | |
| `Hash32` | `Hash` | BLAKE3 throughout. |
| `RecordId` | `Hash` | `hashOf` of a record that starts with a domain tag and names the contract (section 7). |
| `Reference` | `record Reference { Hash digest; Text max 200 uri; Text max 64 schema; }` | The digest is authoritative; the URI only says where to look. |
| `BlockRef` | `UInt64` height | Arno heights do not do arithmetic, so deadlines are `UInt64` heights; field names end in `Height`, durations in `Blocks`. |
| `InstitutionId` | `Hash` | Issued by ABS-014. |
| `RoleId` | `Hash` | `blake3("abs.role.<domain>.<action>")`. |
| `InterfaceId` | `Hash` | Section 6. |
| `Version` | `UInt64` | `major * 2^32 + minor * 2^16 + patch`; 1.0.0 is 4294967296. |

## 4. Names

| ABS rule | Arno form |
| --- | --- |
| Contract `Abs<NNN><ShortName>` | The same, as the contract name and the file name: `Abs014InstitutionalRegistry.arno`. |
| Functions verb first, `create_*`, `get_*`, `is_*` | lowerCamelCase: `register`, `get`, `isRepresentative`. |
| Roles `abs.role.<domain>.<action>` | Unchanged, as the text hashed into a `RoleId`. |
| Event envelope `version`, `record` | `implVersion`, `subject`: `version` and `record` are reserved words in Arno. |

Contracts live in `abs/contracts/standards/abs-NNN-<short-name>/`.

## 5. Events

Every ABS event starts with the envelope, then its own fields:

```text
event Name(UInt16 abs, UInt64 implVersion, Hash subject, Address actor, UInt64 seq, ...)
    topics abs, subject, actor;
```

`abs` is the standard number, `implVersion` the packed implementation version, `subject` the
record the event concerns (zero if none), `actor` the address that caused it, and `seq` a
per-contract counter that increases by one with every event the contract emits. The event's
name is its kind: the receipt's event type is `arno.<Name>` and its emitter is the contract.
Events are emitted after the state change they report and are undone with it.

Every event's topics (ADR-083) start with `abs`, `subject` and `actor`, so the RPC finds every
event of one standard, about one record, or caused by one address, across contracts. An event
that moves value to a party (`recipient`, `payee` or `beneficiary`) has that party as a fourth
topic, so a wallet finds every payment to an address. An address topic is the address as a
32-byte word, as native transfers write it; `subject` is itself; `abs` is its `hashOf` digest.
`aletheia_abs::conventions` refuses an event whose topics do not start with the envelope's.

## 6. Interfaces (ABS-027)

A routine's signature is `name(T1,T2)` or `name(T1,T2)->R`, each type spelled as Arno spells
it (`Text max 16`, `List of Address max 16`, `Optional of Hash`, record and enumeration names as
declared, `Signer` included). An interface is a standard number, a major version and its
signatures sorted by bytes. Its InterfaceId is `hashOf` of

```text
record InterfaceDescription {
    Text max 32 tag;                      // "abs.interface/v1"
    UInt16 standard;
    UInt16 major;
    List of Text max 160 max 64 routines; // sorted by bytes
}
```

Every ABS contract supports two interfaces: the core interface (standard 27:
`absInfo()->AbsInfo` and `supportsInterface(Hash)->Boolean`) and its standard's own interface
(every other public routine). The contract computes both ids in its constructor from literal
signatures; `aletheia_abs::interface` derives the same ids from the compiled package, and the
tests compare the two, so a contract cannot claim an interface its routines do not have.

```text
record AbsInfo {
    UInt16 standard;
    UInt64 specVersion;
    UInt64 implVersion;
    List of Hash max 4 interfaces;        // core first, then the standard's own
}
```

## 7. Digests and identifiers

`hashOf(value)` (ADR-080) is BLAKE3 in derive-key mode with context `ALETHEIA/ARNO-HASH/v1`
over the value's canonical encoding: integers little-endian at their width, addresses 20 bytes,
hashes 32 bytes, text and variable bytes with a `UInt32` length first, lists with a `UInt32`
count first, optionals with a 0/1 tag, enumeration values as `UInt16` positions, records field
by field. `aletheia_abs::digest::Encoder` builds the same bytes off chain.

The type is not part of the digest, so every hashed record starts with a domain tag
(`Text max 48`, for example `"abs014.institution"`) and, where it identifies something on
chain, the chain id and the contract's address. A RecordId is the `hashOf` of such a record;
each standard states its fields.

## 8. Multi-party approval (the `multisig` module)

A change that needs M of N approvers is approved by its hash, not by an on-chain proposal:

```text
record Action {
    Text max 48 kind;          // "abs014.register"
    UInt32 chain;
    Address registry;          // this contract
    UInt64 registrarEpoch;     // bumped when the approver set changes
    Hash params;               // hashOf the change's own record
    Hash reference;            // chosen by the proposer; makes the action single-use
}
```

Approvers call `approve(action)`. Within the approval window (in blocks, from the first
approval), any approver submits the change itself with its `reference`; the contract
recomputes the action hash from the submitted contents, checks the count, marks the action
used and carries it out. Approvals given under an earlier approver set cannot count, because
the epoch is part of the hash. An approver may revoke a standing approval. Approvers can check
the hash they sign with the contract's `actionHash` view.

## 9. Errors

Errors are declared as

```text
error <Name> "ABS <code>: <message>";
```

with `<code>` and `<Name>` exactly as registered in `abs/registry/errors.toml`, the single
source for contracts, SDK and `docs/abs/errors.md` (generated). Generic codes (1 to 99) and
authority codes (100 to 199) may be used by any standard; codes `N * 1000` to `N * 1000 + 999`
only by standard N. A refused call's receipt is `VM_CONTRACT_ABORTED` (or `VM_CALL_FAILED`
through a caller) with the aborting contract and the error's index in `return_data`
(ADR-081); the index names the declared error.

## 10. History (the `records` module)

Every state change that matters legally appends an entry to an append-only history:

```text
record Entry { UInt64 seq; UInt64 height; Address actor; UInt16 action; Hash subject;
               Hash basis; Hash previous; }
```

`previous` is `hashOf` the entry before it (zero for the first), and the contract keeps the
head. Anyone can verify the chain from the entries; ABS-014's tests do so after every step.

## 11. Checks every ABS contract passes

| Check | Where |
| --- | --- |
| Compiles with the real compiler; two builds give the same bytes (G3) | `abs/kit/tests/contracts.rs` |
| Name, error declarations against the registry, event envelope, `absInfo`, `supportsInterface` | `aletheia_abs::conventions` |
| InterfaceIds match the compiled routines | each standard's tests |
| Part 10.1 test types | each standard's tests, named after its conformance requirements |
