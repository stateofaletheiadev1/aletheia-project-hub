# ADR-081: Contract results and aborts in receipts (protocol version 4)
Status: Accepted
Date: 2026-12-06
Context: a receipt has a `return_data` field (up to 4 KiB) that no rule set fills. A view
routine called by a transaction, or simulated before signing, gives its caller nothing back, so
wallets, the SDK and conformance suites cannot read contract state through the chain's own
interface. A contract that refuses a call with `ABORT` leaves only `VM_CONTRACT_ABORTED` (or
`VM_CALL_FAILED` when a callee refused): which contract refused, and with which of its declared
errors, is lost, though contract standards define their errors as part of their interface.

Options considered:
  A. A new receipt field.
  B. Fill `return_data`, which receipts already carry and hash, from version 4 on.
Decision: B. The receipt format does not change; versions 1 to 3 keep empty return data, so
their receipts and block hashes are unchanged.
  1. **Success.** When a contract call succeeds and its routine returns a value, `return_data`
     is the value's canonical encoding by the routine's return type. A result over 4 KiB fails
     the transaction with `VM_RETURN_TOO_LARGE` (13119): nothing is truncated.
  2. **Abort.** When the transaction fails with `VM_CONTRACT_ABORTED`, or with
     `VM_CALL_FAILED` because a callee (at any depth) executed `ABORT`, `return_data` is the
     aborting contract's address (20 bytes) followed by the error's index in that contract's
     package (`UInt16`). The index resolves to the error's name and message through the
     contract's code, which is on chain. A failure caught by `try` leaves nothing.
  3. **Everything else** (other failures, out of EU, deploys without a constructor result, other
     payloads) leaves `return_data` empty.
  4. Version 4 is not scheduled on any network, so this joins it before its rule set is frozen.

Consequences: `/transactions/simulate` reads any view routine. Contract errors are visible on
chain and decodable by explorers and SDKs, and standards' conformance suites can assert which
declared error a call fails with. Change class 3, scheduled with version 4.
Protocol impact: APS-0038 gains 13119. Section 28 (receipts of contract calls) gains items 1-3
for version 4.
