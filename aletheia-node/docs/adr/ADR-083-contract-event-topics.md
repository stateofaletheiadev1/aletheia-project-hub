# ADR-083: Topics on contract events (protocol version 4)
Status: Accepted
Date: 2026-12-10
Context: Section 39 gives every event up to four topics, and nodes index events by topic. Native
transfers fill them (sender, recipient, asset), but a contract's `EMIT` always leaves them empty.
The RPC can find a contract's events by emitter and event type only. A wallet cannot ask for
"every payment to this address", or an explorer for "every event about escrow 17", without
reading every event of the contract. Contract standards are meant to be deployed once and kept,
so the events they emit when they go live are the events they will always emit.

Options considered:
  A. A new opcode that takes topics from registers chosen by the code.
  B. The package declares, for each event, which of its fields are topics, and `EMIT` derives
     the topics from those fields. The code does not change.
  C. Leave topics out of version 4; add them in a later version.
Decision: B. Which fields are topics is part of the event's declared interface, readable from
the package on chain, and a contract cannot emit the same event with topics on one path and
without them on another. C was rejected because outside validators join on the new Mainnet:
a later version needs every operator to upgrade, and contracts already deployed would emit
untopiced events for ever.
  1. **Language (Arno 0.2).** An event declaration may end with `topics` and up to four of its
     field names: `event Paid(Address payer, UInt128 amount) topics payer;`. The fields must be
     the event's own, each named once (A5034, A5035), at most four (A5036). A 0.1 contract may
     not use it (A1114). `topics` is not a reserved word.
  2. **Package (format 2).** In a format-2 package each `EventDef` ends with
     `topics list<u8>` (at most 4): field indices, strictly increasing. A format-1 `EventDef`
     is unchanged, so format-1 bytes and code hashes are unchanged. The compiler writes format 2
     whenever an event has topics. The verifier refuses indices out of range, not increasing, or
     more than four.
  3. **Deriving a topic.** For each topic field in order, by the field's type:
     an `Address` is its 32-byte word (20 bytes left-padded with zeros, as native transfers do);
     a `Hash` is itself; any other value is its `hashOf` digest (ADR-080: BLAKE3 derive-key
     context `ALETHEIA/ARNO-HASH/v1` over the value's canonical encoding). Off-chain readers
     compute the same topic for a filter with the same rule.
  4. **Cost.** Each topic costs `EVENT_TOPIC` (100 EU); a topic derived by `hashOf` also pays
     the BLAKE3 cost of its encoding. The event's data and its per-byte cost are unchanged: a
     topic field is still in the data.
  5. **Hosts.** The host's `emit` receives the topics with the data; the sandbox wire carries
     them. Rule set 1 (protocol versions 1 to 3) runs only format-1 packages, whose events have
     no topics, and keeps writing none. Rule set 4 writes the topics it is given.
  6. Version 4 is not scheduled on any network, so this joins it before its rule set is frozen.

Consequences: contract events are found by topic through the existing RPC filters and the
node's topic index, with no RPC change. Every ABS contract that declares topics compiles to a
new package and code hash. Change class 3, scheduled with version 4.
Protocol impact: Section 25 (event declarations), Section 27 (format-2 `EventDef`), Section 29
(`EVENT_TOPIC`), Section 39 (contract topics) gain items 1 to 4 for version 4.
