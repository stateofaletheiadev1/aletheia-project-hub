# ADR-079: Contract-to-contract calls (protocol version 4, package format 2)
Status: Accepted
Date: 2026-12-06
Context: Arno contracts cannot call one another. `CALL` reaches only functions of the same
package (ADR-046), the `Host` interface has no call, and the `calls contracts` effect parses but
nothing implements it. The national contract standards need composition: a payment contract
moving a token held by another contract, an escrow applying a court's decision, a treasury paying
through a payment contract, a registry asked whether an institution is active. Contracts also
cannot name their own address or the chain they run on, which signed-message domains need, nor
read another contract's code hash, which interface discovery needs.

Version 3 (ADR-074, ADR-075) is not scheduled on any network, but the binary on Mainnet Beta
already supports it. Changing version 3 would let that binary accept a version-3 schedule and
diverge instead of stopping with `PROTOCOL_UPGRADE_REQUIRED`. The change therefore belongs to a
new version.

Options considered:
  A. Calls by message passing (the callee runs after the caller, in a later step).
  B. Synchronous calls inside the caller's transaction, with one meter and nested rollback.
Decision: B, as protocol version 4 and package format 2.
  1. **Package format 2** is format 1 plus a `calls` table (≤ 256 call signatures: routine name,
     parameter types, optional return type), opcodes `XCALL` (114) and `XTRY` (115), and host
     functions `ChainId` (6, `UInt32`), `ContractAddress` (7, `Address`) and `CodeHashOf` (18,
     `Address` to `Optional of Hash`). A package that uses none of them is still written as
     format 1, so every existing package keeps its bytes and code hash.
  2. **Version gating.** The deploy-time verifier takes a level: protocol versions 1 to 3 accept
     format 1 only; version 4 accepts formats 1 and 2. Rules version 4 is version 3 with the
     version-4 contract rule. The test-only version moves from 4 to 5.
  3. **`XCALL A B C`**: R[A] holds the target address, R[A+1..] the arguments of call signature B,
     and the result goes to R[C]. The caller encodes the arguments canonically (the storage
     encoding) and sends the routine name, the arguments and the signature hash. The node finds
     the target's entry or view routine with exactly that name and computes the same hash from
     the target's own types. It decodes the arguments by the target's types, runs it, and
     returns the result encoded by the target's return type, which the caller decodes by its
     own. Unknown contract or routine: `VM_CALL_TARGET_UNKNOWN` (13114). Different hash:
     `VM_CALL_SIGNATURE_MISMATCH` (13115).
  4. **Signature hash.** BLAKE3 in key-derivation mode, context `ALETHEIA/ARNO-CALL/v1`, over the
     routine name and the structural descriptors of the parameter types after a leading
     `Signer`, a flag for that `Signer`, and the return type. Records describe their field names
     and types, enumerations their variant names. The hash never depends on type-table
     positions, so two packages that agree on the types agree on the hash.
  5. **Who is calling.** A callee whose first parameter is `Signer` receives the calling
     contract's address, never the transaction's sender. Authorisation in a callee is therefore
     always by the immediate caller.
  6. **Coins.** A signature may take at most one `Coins` parameter. The caller hands its register
     over (it is emptied, as by `TRANSFER`); the node moves the amount from the caller's account
     to the callee's account and passes the callee a `Coins` value. A signature cannot return
     coins, and `XTRY` cannot pass coins: a failed callee would leave them in the caller's
     account outside any vault or register. Passing coins needs `sends coins` in the caller's
     effect mask; every `XCALL` and
     `XTRY` needs `calls contracts`. Views declare no effects, so views cannot call.
  7. **Failure.** The callee's storage, coins, events and balance changes are undone whenever it
     fails. Under `XCALL` the caller then traps with `VM_CALL_FAILED` (13118); the receipt detail
     names the callee and its error. Under `XTRY` the caller continues: R[C] becomes `Nothing`
     (or `false` when the routine returns nothing), otherwise `some(result)` (or `true`). Failures
     of the call itself (13114 to 13117) are caught too, so a contract can probe whether another
     supports a routine. Running out of EU and `VM_INTERNAL` are never caught: both end the whole
     transaction as before.
  8. **Bounds.** At most 8 contracts on the call stack (`VM_CALL_DEPTH_EXCEEDED`, 13116); each
     keeps its own 16-frame limit for internal calls. A contract already on the stack can be
     entered again only through a routine marked `reentrant`; otherwise
     `VM_REENTRANCY_REFUSED` (13117). One EU meter spans the whole call tree: `XCALL`/`XTRY`
     cost 2,500 EU, loading the callee's code costs a storage read plus one EU per code byte,
     and the callee runs on the caller's remaining EU. One memory budget spans the tree too:
     the 32 MiB per transaction is counted across all callees; each callee has its own 4 MiB.
  9. **Events.** A callee's events carry the callee as emitter and take their place in the
     receipt at the point of the call. An undone callee leaves none.
 10. **Sandbox.** The worker sends the node a `Call` message and waits; the node runs the callee
     in another worker against the same overlay, under a nested checkpoint, and answers. Time
     spent in a callee does not count against the caller worker's watchdog. A worker failure
     reruns the call it interrupted in a fresh worker (Section 28.1): a callee alone if its worker
     failed, the caller with all its callees undone if the caller's worker failed. A second
     failure of the same call is `VM_INTERNAL`, a fail-stop, at any depth.
 11. **Language (Arno 0.2).** `interface Name { function f(T a, ...) returns R; ... }` declares the
     routines a contract calls. `Name(address)` gives a handle, `handle.f(args)` compiles to
     `XCALL`, `try handle.f(args)` to `XTRY`, and `handle.address` gives the address back.
     `Chain.id`, `Chain.contract` and `codeHashOf(address)` (`uses Contracts`) are new
     built-ins. Contracts that use none of these compile exactly as before.

Consequences: contracts compose within one transaction with all-or-nothing semantics by default
and explicit recovery with `try`. Each contract keeps its storage to itself: calls are the only
way across. The receipt still has one status per transaction. Change class 3: version 4 must be
scheduled by the Council (`ScheduleUpgrade`) after every validator runs a binary that supports it.
Protocol impact: APS-0038 gains codes 13114 to 13118. Section 27 (format), 28 (executor) and 29
(costs) gain the items above for version 4.
