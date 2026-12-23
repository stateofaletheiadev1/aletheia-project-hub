# ADR-084: Checker node installer and signed check-ins
Status: Proposed (test chain only)
Date: 2026-12-23
Context: The founder plans a test with 50 to 100 checker nodes run by outside people, and later
licences for many more. A checker node is a full node with no consensus key: it fetches and
re-executes every block and never votes (ADR-069 item 10 calls it an observer). Two things were
missing. Installing a node meant building from source and writing `node.toml` by hand, and there
was no way for the State to tell whether a licensed node was really running and in sync. P2P
peer lists cannot answer that: each node keeps at most 64 inbound and 16 outbound peers, so the
State's node is connected to only some checkers.
Options considered:
  A. Count the checkers connected to the State's nodes. Free, but it misses every node not
     peered with them and grows harder as the network grows.
  B. On-chain heartbeats: each checker submits a transaction. Proof everyone can audit, but it
     costs fees, adds state per node per slot and needs a protocol change for a reward rule that
     has not been decided.
  C. Off-chain signed check-ins. Each checker signs its finalized height and block id with its
     node key and posts it to a collector the State runs beside its own node. The collector
     accepts it only if the block id at that height equals the one the State's node finalized.
Decision: C, with no consensus change.
  1. **Check-in message** (`apps/checkin/src/message.rs`): version, chain id, node key, height,
     block id, the node's clock, licence id; Ed25519 over a BLAKE3 `derive_key` digest with the
     context `AletheiaChain checker node check-in v1 2026-12-23`, every variable field length
     prefixed. The context is used for nothing else, so the signature cannot be replayed as a
     handshake or an on-chain signature made with the same node key.
  2. **Acceptance** (`collector.rs`): valid signature; chain id of the register; node key in the
     licence file and the licence id matching; clock within 120 s; newer than the node's last
     accepted check-in (no replays); height not above the State's finalized tip and at most 120
     blocks (one minute) below it; block id at that height equal to the State's.
  3. **Uptime** (`register.rs`): time is cut into slots (default 5 minutes). A slot counts if
     at least one check-in was accepted in it. Uptime is slots seen over slots elapsed since
     the first check-in, in basis points. The register is a JSON file replaced atomically.
  4. **Licence file**: licence id, node key, a public label. No personal data.
  5. **Installer** (`deploy/checker/install-checker-node.sh`) and bundle
     (`scripts/package-checker-node.sh`): checks the machine and the bundle's checksums, makes
     the node key in an encrypted keystore on the machine, writes a checker `node.toml`,
     installs systemd units (or, with `--prefix`, runs everything under one directory for
     tests) and prints the node key for the licence register.
Consequences: the State can see which licensed nodes are online and in sync, with no change to
the chain. The proof is only as good as the State's own node and the collector, which the State
runs; buyers have to trust the register, as they do today. A node that copies another node's
answers could pass if it holds a licensed key, so a check-in proves "this key's operator can
read a node in sync", not "this machine re-executed every block"; that is enough for a test and
must be revisited before any reward depends on it. The collector speaks plain HTTP; it goes
behind a TLS proxy when it faces the internet. Rewards, prices and any on-chain record of
uptime are out of scope until the founder decides them.
Protocol impact: none. No consensus, state or wire format changes.
