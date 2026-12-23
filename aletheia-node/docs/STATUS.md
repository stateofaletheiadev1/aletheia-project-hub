# Implementation status

Spec Section 1.2: one row per module. "Implemented" means code exists on `main`. "Tested"
means unit and property tests run in `cargo test --workspace`. Nothing below is described as
done unless it is.

Current phase: **Phase 11 (APN on-chain payments)**, in progress (table below). Phase 10 exit criteria met. Phase 9 met except the 7-day fuzz campaign (scheduled `node:fuzz-vm` job, not yet run); Phases 6-8 met.
partly written; see the end of this file.

## crates/core

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Strong types (`types.rs`) | 3.2 | yes | yes | unit | no | rustdoc | no |
| Errors and code registry (`error.rs`, `error_codes.rs`) | APS-0038 | yes | yes | unit, registry match | n/a | registry TOML | n/a |
| ACE reader/writer (`ace.rs`) | APS-0041 | yes | yes | unit, property | **no** | rustdoc | no |
| Network identity, `H_domain` (`network.rs`) | APS-0001 | yes | yes | unit | n/a | rustdoc | no |
| Base16 text codec (`base16.rs`) | APS-0048 | yes | yes | unit, property | **no** | rustdoc | no |
| EIP-55 checksum casing (`text_id.rs`, ADR-062; replaced the Bech32m engine) | APS-0002 | yes | yes | EIP-55 vectors, property | **no** | rustdoc | no |
| `alt:` addresses, 20 bytes, EIP-55 checksum (`address.rs`, ADR-062) | APS-0002 | yes | yes | unit, property | **no** | rustdoc | no |
| `alt:T` / `alt:B` identifiers (`ids.rs`, ADR-062) | 12, 12.1 | yes | yes | unit, property | **no** | rustdoc | no |
| Transaction wire format (`tx.rs`) | APS-0003 | yes (+ ERRATA E-10, E-12) | yes | unit, property, vectors | target written, smoke only | rustdoc | no |
| Block wire format, QC, TC, signer bitmap (`block.rs`) | APS-0004, APS-0009 | yes (+ ERRATA E-11) | yes | unit, property, vectors | target written, smoke only | rustdoc | no |

## crates/execution

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `Rules` registry, V1 limits and types (`rules/`) | 44.3 | yes | yes (V1 not frozen) | unit | n/a | rustdoc | n/a |
| Stateless validator (`stateless.rs`) | APS-0003, R.4 | yes | yes | one integration test per step, vectors | target written, smoke only | rustdoc | no |

## crates/p2p and node networking (Phase 4)

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Frame codec and channels (`p2p/frame.rs`) | APS-0029, 36 | yes | yes | unit, property (chunking, bounded buffering) | target `p2p_frames` (smoke) | rustdoc | no |
| Channel messages (`p2p/message.rs`) | 36 | yes | yes | round trip, bounds | target `p2p_frames` (smoke) | rustdoc | n/a |
| TLS 1.3 mutual auth (`p2p/tls.rs`) | ADR-016 | yes | yes (ring provider, P-256 certs, pinning) | localhost TLS tests | n/a | rustdoc | no |
| Signed handshake (`p2p/handshake.rs`) | 36 (+ E-19) | yes | yes | wrong network, versions, pinned key, self, timeout | **no** | rustdoc | n/a |
| Network service: peers, budgets, scoring, bans, limits (`p2p/network.rs`) | 36, 46.2 | yes | yes | peering, priority, simultaneous dial, bans, rate limit, handshake cap | n/a | rustdoc | no |
| Mempool (`node/mempool.rs`) | 21 | yes | yes (eviction of non-ready low-fee txs not yet) | via network tests | n/a | rustdoc | no |
| Chain thread (`node/chain.rs`) | 46A.1 | yes | yes | via network tests | n/a | rustdoc | n/a |
| Block propagation, block sync, tx gossip (`node/sync.rs`) | 36 | yes | yes | 7-node convergence, late joiner (80+ blocks), restart | n/a | rustdoc | no |
| Devnet producer (feature `devnet-producer`) | 62 (stand-in) | n/a | yes, devnet/regtest only | refused on mainnet | n/a | rustdoc | n/a |
| Snapshot bootstrap (ADR-072: proven anchor, verified restore, snapshots written by running nodes) | 42.4 | yes | yes (from a directory or from peers) | forged set, missing epoch changes, damaged chunk, restored node follows the chain | no | ADR-072, runbook | no |
| Snapshot fetch over P2P (ADR-073, SnapshotSync channel) | 36, 42.4 | yes | yes (`restore_snapshot = "peers"`; parts of 4 MiB, per-chunk checks, failover, resume) | forged higher offer refused, multi-part reassembly, end to end over TLS | no | ADR-073, runbook | no |
| Validator key rotation (ADR-074, protocol version 3: types 67-68, governance action 18, next signer, prepared certificates) | 19.2, 34 | yes | yes (activates by `ScheduleUpgrade` like version 2) | admission gate before version 3, end to end: operator and Council rotations switch keys at the epoch change, certificate rotation with grace, taken key refused | no | ADR-074, runbook | no |
| Equivocation evidence (ADR-075, protocol version 3: type 69, suspension, node evidence files, `validator submit-evidence`) | 19.8, 34 | yes | yes (slashing disabled, Section 34) | admission gate, forged signature refused, vote evidence suspends, duplicate refused, last validator stays | no | ADR-075, runbook | no |
| WAL compaction and streaming recovery (ADR-077: `Wal::open_with`, checkpoint + prune at start-up and on every segment rotation) | 24, 46A | yes | yes (WAL kept at 2-3 segments; recovery memory bounded by one segment) | streaming equals collecting, visitor error stops the open, long WAL compacted on open with safety data kept | no | ADR-077 | no |
| Slot clock: protocol time follows UTC (ADR-078: leader builds at its slot start, catch-up after a minute behind via `Input::CatchUp` and a TC; mainnet and private validation) | 12, 19, 24.3 | yes | yes (devnet and regtest keep relative pacing) | pacemaker jump, 4-validator catch-up with 3 jumping, single validator, no-ops, clock maths, end to end six days behind and after a restart | no | ADR-078 | no |
| Peer exchange, address book, validator mesh, verified consensus relay (`p2p/peer_book.rs`, `network.rs`, ADR-070) | 36 | yes | yes | message and book units, relay memory, 3-validator discovery run | no | rustdoc | no |
| Persistent transport certificate; validator connections pinned to the registered hash (`tls.rs`, `network.rs`, ADR-071) | 36 | yes | yes | restart and mismatched pair, wrong vs registered hash, end-to-end pinned operator | no | rustdoc | no |
| Keepalive pings, peer-version reporting | 36 | yes | **no** | no | no | no | no |

## Checker nodes (ADR-084, test chain only)

| Item | Spec | State |
| --- | --- | --- |
| Installer `deploy/checker/install-checker-node.sh` and bundle `scripts/package-checker-node.sh` | 46A.2 | Implemented: machine and checksum checks, node key in a keystore made on the host, checker `node.toml`, systemd units or `--prefix` test mode. Exercised by hand in test mode (5 nodes on one host, `scripts/checker-test-network.sh`); the systemd path is **not yet** run on a real VPS |
| Signed check-ins and uptime register (`apps/checkin`) | ADR-084 | Implemented: message, acceptance rules, uptime slots, collector HTTP and status page. Unit tests for every refusal; end to end on the 5-node test network (offline detection and recovery) |
| Tested at 50 to 100 nodes | 62 | **No** |

## apps/aletheiad

| Item | Spec | State |
| --- | --- | --- |
| Strict TOML config, plaintext keys refused outside devnet/regtest | 46A.2, 19.2 | Implemented; exit 78 on refusal |
| Start-up order and operator log lines | 46A.2, 46A.4 | Implemented for the components that exist (no RPC yet) |
| Validator consensus key (`consensus_key_file`, `[signer]`) | 19.2 | Plaintext key material on devnet and regtest; every network through the `aletheia-signer` daemon (ADR-063); node key in an encrypted keystore (`node_keystore`) |
| Exit codes 0 / 64 / 70 / 75 / 78 | 46A.1, 44.4 | Implemented; `docs/operations/exit-codes.md` |
| Crash recovery on real RocksDB | 24.3 | Verified by hand: killed at height 8, restarted at height 8 and continued |
| Graceful SIGTERM shutdown order | 46A.3 | Implemented; not yet exercised on Linux (Windows `timeout` kills without a signal) |
| Binary compressed logs, systemd notify and watchdog, metrics | 45, 46.5, 47 | **Not yet**: stderr lines stand in for the log backend |

## Phase 4 exit criteria (spec Section 62)

| Criterion | State |
| --- | --- |
| 7-node private validation network syncs | Met in-process over real TLS: all 7 nodes hold the producer's identical block and state root at height 20; transactions submitted to one node reach the producer by gossip and are all included. |
| Fuzzed framing | Target written and in the smoke run; the 24-hour campaign is the scheduled `node:fuzz` job. |
| DoS limits tested | Met: oversized/unknown frames, invalid messages (ban), channel floods (rate-limit ban), pending-handshake cap, handshake deadline. |

## crates/execution (Phase 3)

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| State records (`model.rs`) | 15, 18.3, 23, 44.4 | yes | yes | via execution scenarios | n/a | rustdoc | n/a |
| Receipts and events (`receipt.rs`) | APS-0031/0032 (+ E-17) | yes | yes | via execution scenarios | **no** | rustdoc | n/a |
| Canonical ordering (`ordering.rs`) | APS-0011, R.12 | yes | yes | order, gap, repeat, replay | n/a | rustdoc | no |
| Rules v1: lifecycle, transfer, batch, fees (`rules/v1/`) | 13, 23, 29 | yes | yes (not frozen) | 13 scenarios | n/a | rustdoc | no |
| Block executor (`executor.rs`) | APS-0012 | yes | yes | scenarios, determinism corpus | n/a | rustdoc | no |
| Protocol schedule and clean halt (`continuity.rs`) | 44.4 | yes | yes | mixed-version, replay, clean halt (feature `test-protocol-v2`) | n/a | rustdoc | n/a |
| Genesis (`genesis.rs`) | APS-0035 | partly: chain, fees, assets, schedule, allocations, epoch-0 validators, supply ledgers | yes for that part | harness, determinism, `genesis_validators.rs` | **no** | rustdoc | n/a |
| Supply check after every block (`executor.rs::check_supply`) | 18.4 | yes | yes | `supply_invariants.rs` (property, forged blocks) | n/a | rustdoc | no |
| Test-only protocol version 2 (`rules/test_v2.rs`) | 62.1 | yes | yes, feature-gated | continuity tests | n/a | rustdoc | n/a |

## crates/monetary

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Monetary arithmetic (`arith.rs`) | APS-0020, R.7 | yes | yes | property: division identity, native agreement | **no** | rustdoc | no |
| Supply ledger and invariants I1-I8 (`ledger.rs`) | 18.4, R.8 | yes | yes | unit per invariant, property (I7, encoding) | **no** | rustdoc | no |
| Asset framework: registry (decimals, transferable), AEY and ALnT records, genesis supply | 18.3, 18.7 | yes | yes | via execution and supply tests | n/a | rustdoc | n/a |
| AEY operations: mint (M-of-N authority), burn, lock and release (types 18-19), redeem (agent co-signed), reserve attestations, I9 at issuance (`execution/rules/v1/monetary.rs`) | 18.5, 18.8 (+ E-23, E-24) | yes | yes | `tests/harness/tests/monetary.rs`: 14 scenarios incl. attacks | **no** | rustdoc | no |
| Monetary payloads and digests (`core/monetary.rs`) | 13, 18.5, 18.8 | yes | yes | round trip, canonical signer lists, digest binding | **no** | rustdoc | n/a |
| Governed capacity changes (`MonetaryPolicyUpdate`), `max_capacity_increase_per_epoch` | 18.1, 35 | yes | **no** (governance, Phase 10) | no | no | no | no |

## crates/node

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Ledger: validator re-execution and finalize path (`ledger.rs`) | 20, 24.2 | yes | yes | follow a proposer, wrong root, wrong parent | n/a | rustdoc | no |
| Crash recovery (`ledger.rs`) | 24.3 | yes (single node) | yes | crash after FINALIZE_BEGIN, archive append, KV commit; damaged archive; wrong genesis; lock | n/a | rustdoc | no |
| Speculative execution and building on uncommitted parents (`ledger.rs`, `storage/layered.rs`) | 19.3 | yes | yes | chained state, fork pruning, unknown parent, wrong root, wrong validator set | n/a | rustdoc | no |
| Safety data in the WAL, finality proofs with the block (`ledger.rs`) | 24.2, 24.3 | yes | yes | via the restart test | n/a | rustdoc | n/a |
| Chain thread, sync service, DSP driver, P2P wiring (`chain.rs`, `sync.rs`, `consensus.rs`, `runtime.rs`) | 46A, 19 | yes | yes | 4 validators over TLS, restart, observer, refusals; 7-node producer network | n/a | rustdoc | no |
| RPC | 12 | yes | **no** (Phase 12) | no | no | no | no |

## crates/consensus and crates/signer (Phase 5)

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Validator set, Q = N − F (`validator_set.rs`) | 19.1 (+ E-20, E-21) | yes | yes | unit | n/a | rustdoc | n/a |
| Epoch transitions: closing block, empty suffix block, next epoch's engine (`engine.rs`, `consensus.rs`, ADR-069) | 19.1 | yes | yes | `epoch_boundary.rs` (closing, suffix, refusal, next epoch), `validator_epochs.rs` (TLS, 1→2→1 validators, restart) | n/a | rustdoc | no |
| Validator registry: register (bond), withdraw, exit; Council activate, reject, suspend, reinstate, policy (`rules/v2/validators.rs`, protocol version 2) | 34, 35 | yes | yes | `validator_epochs.rs`, record round trips | no | rustdoc | no |
| Validator rewards: fees + reward pool, daily, split by work, state share to the beneficiary (`rules/v2/rewards.rs`) | ADR-069 | yes | yes | credit and record units, `validator_epochs.rs` (operator paid) | no | rustdoc | no |
| Leader schedule (`schedule.rs`) | 19.6 (+ E-22) | yes | yes | unit, property (permutation) | n/a | rustdoc | n/a |
| Safety rules V2-V5 (`safety.rs`) | 19.5, R.11 | yes | yes | unit, property | n/a | rustdoc | n/a |
| QC/TC verification and collectors (`certificate.rs`) | APS-0009 (+ E-11) | yes | yes | unit | **no** | rustdoc | no |
| Pacemaker (`pacemaker.rs`) | 19.4 | yes | yes | unit | n/a | rustdoc | n/a |
| Engine, 2-chain finality, evidence (`engine.rs`, `finality.rs`) | 19 | yes | yes | Byzantine simulator | n/a | rustdoc | no |
| Local signer with persistent high-water marks (`signer`) | 19.2, R.10 | yes | yes | equivocation, lower round, restart, crash, lock, corruption | n/a | rustdoc | n/a |
| Signer daemon and remote protocol, software backend (`apps/signerd`, `signer::protocol`) | 19.2 | yes (+ ADR-063) | yes | protocol round trip, refusals over the socket, restart, reconnect, bad signature, node with remote key finalizes, wrong key refused | no | rustdoc | no |
| HSM backend and monotonic-counter check | 19.2 | yes | **no** | no | no | no | no |
| Activation at an epoch boundary, readiness signalling | 62.1 | yes | **no** | no | no | no | no |

## Phase 5 exit criteria (spec Sections 62, 62.1)

| Criterion | State |
| --- | --- |
| Simulator Byzantine suite green (10k seeds) | Green at 25 seeds in release (10 scenarios: silent, equivocating proposer, double voter, invalid proposer, partitions, loss, random faults). The 10k-seed run is the scheduled `node:sim` job, not yet run. |
| Chaos 24 h, no safety violation | **Not yet run.** |
| Activation with readiness just above and below threshold | **Not yet**: epoch transitions exist (ADR-069); readiness signalling does not. |

## crates/arno, crates/vm, apps/arno (Phase 8)

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Lexer, parser, diagnostics (`arno/lexer.rs`, `parser.rs`, `diagnostics.rs`); Java/Solidity-shaped syntax with English operators | 25.6, 25.7, 26 | yes (+ `docs/arno/grammar.ebnf`, ADR-049, ADR-054, E-27, E-32) | yes | reference contracts, recovery, property | `arno_compile` | rustdoc | no |
| Names, types, coins, effects, bounds, recursion (`check.rs`, `linear.rs`, `effects.rs`) | 25 | yes (+ E-25) | yes | `tests/arno/diagnostics` (26 golden files), clean contracts, property | `arno_compile` | rustdoc | no |
| Code generation and packaging (`codegen.rs`) | 26, 27 | yes | yes | reference packages verified, byte-identical, golden hashes, 400 random well-typed programs | `arno_compile` | rustdoc | no |
| Bytecode format and verifier (`vm/opcode.rs`, `package.rs`, `verifier.rs`) | 27, APS-0014 | yes (+ ADR-046) | yes | one test per rule, property | `arnobc_verify` | rustdoc | no |
| `arno` command: check, compile, inspect | 26 | yes | yes | by hand | n/a | usage text | n/a |
| Arno 0.2 (ADR-079): `interface`, handles `Name(address)`, `handle.f(...)`, `try handle.f(...)`, `handle.address`, `Chain.id`, `Chain.contract`, `codeHashOf`, `hashOf` (ADR-080), event `topics` clauses (ADR-083); package format 2 only when used, so 0.1 contracts keep their bytes | 25, 26, 27 | yes (+ `docs/arno/grammar.ebnf`, ADR-079, ADR-080, ADR-083) | yes | eleven diagnostics files (A1114 twice, A2014, A3005, A5031, A5032, A5034, A5035, A5036, A6017, A6018), event topics and their cost in `crates/arno/tests/run.rs`, `hashOf` against the off-chain digest in `crates/arno/tests/run.rs`, golden hashes unchanged, end to end in `tests/harness/tests/contract_calls.rs` | `arno_compile` (with a 0.2 seed) | rustdoc | no |
| SSA IR with CSE, `arno fmt`, `arno-test` | 26 | yes | **no**: code is generated from the checked tree with fixed registers; formatter and test runner not yet built | no | no | no | no |

## Aletheia Blockchain Standards (ABS, in progress)

| Item | Spec | Spec'd | Implemented | Tests | Fuzz | Docs | Deployed |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Shared conventions, error registry, InterfaceIds (`abs/kit`, `abs/registry/errors.toml`) | `docs/abs/architecture.md` | yes | yes | registry rules, convention checker cases, every contract built twice and checked (`abs/kit/tests/contracts.rs`); `docs/abs/errors.md` generated | no | rustdoc | n/a |
| ABS-001 Fungible Asset (`Abs001FungibleAsset.arno`) | `docs/abs/standards/ABS-001.md` | yes (Draft) | yes | C01-C12 on a version-4 devnet: exact supply accounting, single-use transfer references, compare-and-set allowances with optional unlimited allowance, issuance by issuer M-of-N within a cap, holder and authority destruction by setting, disjoint governor and issuer sets, renunciation, retirement to a verified successor after a cancellable delay with holder-by-holder migration, seeded supply model run, cost bounds; 1.1.0 adopts ABS-005 (optional compliance controller screening transfers, issuance and holder destruction, controller-only `recover`) (`abs/kit/tests/abs001.rs`) | no | spec | no (needs version 4) |
| ABS-002 National Currency (`Abs002NationalCurrency.arno`) | `docs/abs/standards/ABS-002.md` | yes (Draft) | yes | C01-C13 on a version-4 devnet with ABS-014 and ABS-029: AEY issuance-order register (decision D-1 (a)): proposer, M-of-N approvers other than the proposer, timelock, single execution by an executor, order id as the native MintAuthorization id, period ceiling, optional attested reserve coverage, destruction within the outstanding, settlement reconciled from an ABS-029 attestation observed after execution, contracts execute only if listed as monetary infrastructure, governors without order power, seeded totals model run, cost bounds (`abs/kit/tests/abs002.rs`) | no | spec | no (needs version 4) |
| ABS-003 Non-Fungible Asset (`Abs003NonFungibleAsset.arno`) | `docs/abs/standards/ABS-003.md` | yes (Draft) | yes | C01-C13 on a version-4 devnet: minting by minter M-of-N in batches of up to 16 with a basis, ids never reused after a burn (cap counts every id ever minted), fixed metadata digest, transfers, per-token approvals cleared on every transfer, operators, safe transfers that reach only contracts declaring and accepting the receiver interface (refusal and reentry undo the transfer), holder and authority burns by setting, disjoint governor and minter sets, renunciation, retirement to a verified successor with token-by-token migration keeping id, owner and reference, successor minting only after confirmation, seeded ownership model run, cost bounds; 1.1.0 adopts ABS-005 (screening and controller-only `recover`) (`abs/kit/tests/abs003.rs`) | no | spec | no (needs version 4) |
| ABS-004 Multi-Asset (`Abs004MultiAsset.arno`) | `docs/abs/standards/ABS-004.md` | yes (Draft) | yes | C01-C14 on a version-4 devnet: fungible and unique classes created by issuer M-of-N with fixed kind, decimals, cap and metadata digest; unique classes issued once ever; single and batch transfers of up to 16 items, all or nothing; batched balance reads; operators; every transfer or issuance to a contract needs the receiver interface and acceptance (refusal and reentry undo it); holder and authority destruction by setting; disjoint governor and issuer sets; renunciation; retirement to a verified successor that copies each class on first claim and reserves unclaimed units under its cap; seeded per-class supply model run; cost bounds; reproducible build; 1.1.0 adopts ABS-005 (screening of each batch item and controller-only `recover`) (`abs/kit/tests/abs004.rs`) | no | spec | no (needs version 4) |
| ABS-005 Regulated Asset (`Abs005Compliance.arno`) | `docs/abs/standards/ABS-005.md` | yes (Draft) | yes | C01-C13 on a version-4 devnet: compliance controller named by ABS-001/003/004 assets; fail-closed registration of ABS assets only; per-asset allow-list and per-transfer limit; freezes with a basis and optional expiry by officer M-of-N that stop sending only; allow-list kept by any one officer; recovery scheduled by agent M-of-N on the order of a listed ABS-014 authority, confirmed by its order representative, executed after a 2 to 30 day timelock and cancellable by one governor or the authority, reaching ABS-001 units, ABS-003 tokens and ABS-004 classes; disjoint governor, officer and agent sets; paged per-account history; seeded model run; cost bounds (`abs/kit/tests/abs005.rs`) | no | spec | no (needs version 4) |
| ABS-006 Universal Payment (`Abs006Payments.arno`) | `docs/abs/standards/ABS-006.md` | yes (Draft) | yes | C01-C11 on a version-4 devnet: payments in AEY and ALnT (attached), ABS-001 assets (allowance) and ABS-004 fungible classes (operator), settled in the call; (payer, reference) used once and giving the payment id; fixed fee of at most 10% taken out of the amount, exactly accounted; two-step payments held for payees that require confirmation, confirmed, rejected or taken back after the hold; failed delivery returns the amount; payer-signed intents by a registered Ed25519 key, bound to chain, contract, expiry and order, carried out once; no administrator; seeded accounting model run; cost bounds; reproducible build (`abs/kit/tests/abs006.rs`) | no | spec | no (needs version 4) |
| ABS-007 Universal Escrow (`Abs007Escrow.arno`) | `docs/abs/standards/ABS-007.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet: escrows of AEY, ALnT or an ABS-001 asset with distinct buyer, seller, optional beneficiary, agent and arbiter; up to 16 milestones with optional inspectors and condition references; funding pulled in before activation, in parts, by the buyer or anyone when open; seller acceptance or automatic activation; each milestone released or refunded once; disputes frozen until the arbiter divides exactly what is held; expiry to the buyer or by the terms, never while disputed; payouts credited and withdrawn; seeded model run (released + refunded <= funded, holdings = held + owed); cost bounds; reproducible build (`abs/kit/tests/abs007.rs`) | no | spec | no (needs version 4) |
| ABS-008 Conditional Payment (`Abs008ConditionalPayment.arno`) | `docs/abs/standards/ABS-008.md` | yes (Draft) | yes | C01-C10 on a version-4 devnet with a real ABS-029 oracle: immutable attestation (feed value, hash or bound, minimum agreeing providers, not-before), time, approval (M of named approvers) and AND/OR composite conditions of depth 2; one source only with a recorded reason; AEY, ALnT or ABS-001 amounts locked at creation; permissionless evaluation from on-chain data that fails closed; execution to the payee once met; payer cancellation only while the condition does not hold; expiry returns the amount; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs008.rs`) | no | spec | no (needs version 4) |
| ABS-009 Multi-Party Settlement (`Abs009Settlement.arno`) | `docs/abs/standards/ABS-009.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet: up to 32 recipients by fixed amount or basis points of the remainder, checked and computed when prepared; amounts round down with a named residual recipient; the funder executes in one call for AEY, ALnT or ABS-001 under its allowance; payouts an ABS-005 controller refuses are credited and claimed later, never paid in part silently; cancellation and deadline; seeded model run checking delivered plus residual equals the total; cost bounds; reproducible build (`abs/kit/tests/abs009.rs`) | no | spec | no (needs version 4) |
| ABS-010 Invoice and Payment Request (`Abs010Invoices.arno`) | `docs/abs/standards/ABS-010.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet: invoices and open payment requests in AEY, ALnT, ABS-001 and ABS-004 classes; id from issuer and payment reference, used once; payments straight from payer to payee, in full or in parts where allowed, overpayment and payment after cancellation or lapse refused; overdue and lapsed derived from protocol time; cancellation only before any payment; payments the asset refuses change nothing; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs010.rs`) | no | spec | no (needs version 4) |
| ABS-011 Refund and Reversal (`Abs011Refunds.arno`) | `docs/abs/standards/ABS-011.md` | yes (Draft) | yes | C01-C07 on a version-4 devnet: refunds of settled ABS-006 payments in AEY, ALnT, ABS-001 and ABS-004 as new linked payments; original read from ABS-006 contracts fixed at deployment; payer requests, payee or a resolver citing an ABS-021 resolution or ABS-005 recovery approves or rejects; payee or resolver pays; cumulative refunds capped at the original amount, checked at request and payment; unique references; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs011.rs`) | no | spec | no (needs version 4) |
| ABS-012 Recurring Payment (`Abs012Mandates.arno`) | `docs/abs/standards/ABS-012.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet: payer mandates collecting ABS-001 and ABS-004 on a fixed schedule in protocol time; permissionless execution paying the most recent owed periods under Skip or Accrue up to 12, never a period twice, never past the maximum total, before the start, at or after the end, while paused or after revocation; pause drops periods due meanwhile; paged history; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs012.rs`) | no | spec | no (needs version 4) |
| ABS-013 Government Identity (`Abs013GovernmentIdentity.arno`) | `docs/abs/standards/ABS-013.md` | yes (Draft) | yes | C01-C16 on a version-4 devnet: credential types, issuance by ABS-014 issuer representatives with the institution key, salted commitments, verification, status machine, governor revocation, approvals, permissions, seeded model run, cost bounds (`abs/kit/tests/abs013.rs`) | no | spec | no (needs version 4) |
| ABS-014 Institutional Registry (`Abs014InstitutionalRegistry.arno`) | `docs/abs/standards/ABS-014.md` | yes (Draft) | yes | C01-C17 on a version-4 devnet: approvals, replay, expiry, epochs, registration, representatives, status machine, `hasKey`, key rotation, permissions, seeded invariant run, cost bounds (`abs/kit/tests/abs014.rs`) | no | spec | no (needs version 4) |
| ABS-015 Authority and Permission (`Abs015AuthorityPermission.arno`) | `docs/abs/standards/ABS-015.md` | yes (Draft) | yes | C01-C17 on a version-4 devnet: roles and namespaces, scoped grants, expiry, immediate revocation, critical roles, institutional roles via ABS-014, delegation chains and their revocation, configured M-of-N actions consumed by a contract, permissions, seeded model run, cost bounds (`abs/kit/tests/abs015.rs`) | no | spec | no (needs version 4) |
| ABS-016 Government Document (`Abs016GovernmentDocument.arno`) | `docs/abs/standards/ABS-016.md` | yes (Draft) | yes | C01-C15 on a version-4 devnet: hash-only issuance by ABS-014 document issuers, predictable ids, verification of copies, supersession with linked versions and paged history, validity window, status machine, governor revocation, approvals, permissions, seeded model run, cost bounds (`abs/kit/tests/abs016.rs`) | no | spec | no (needs version 4) |
| ABS-017 Public Treasury (`Abs017Treasury.arno`) | `docs/abs/standards/ABS-017.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet with ABS-014 and an ABS-001 asset: governor-opened accounts of ABS-014 institutions in AEY, ALnT or ABS-001 units; deposits by anyone; allocation by budget officers to period lines within the unallocated balance, citing the appropriation; disbursements proposed by disbursing officers, approved M-of-N by approvers other than the proposer, every approver re-checked in ABS-014 at execution, timelock, 90-day expiry, cancellation; period reports and paged lines; no issuance capability; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs017.rs`) | no | spec | no (needs version 4) |
| ABS-018 Public Procurement (`Abs018Procurement.arno`) | `docs/abs/standards/ABS-018.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet with ABS-014, ABS-013 and ABS-007: tenders drafted and published by ABS-014 procurement officers with ordered deadlines in protocol time; eligibility with an ABS-013 credential checked by call at registration and award; sealed commit-reveal bids bound to bidder and tender, void unless revealed; committee members, buyer and drafting officer cannot bid; committee M-of-N award with evaluators re-checked; award linked only to an ABS-007 escrow paying the winner the awarded price from the buyer; ordered milestones; time-derived and failed statuses; cancellation; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs018.rs`) | no | spec | no (needs version 4) |
| ABS-019 Government Revenue (`Abs019Revenue.arno`) | `docs/abs/standards/ABS-019.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet with ABS-014, ABS-017 and an ABS-001 asset: governor-defined fixed allocation rules to existing ABS-017 accounts by basis points; assessment by ABS-014 assessors with pseudonymous payer references; exact partial payments in AEY, ALnT or ABS-001 units held by the contract; permissionless allocation after the rule's hold, coins passed to ABS-017 by contract call and units by exact approval; M-of-N write-offs and refunds by approvers other than the assessor, re-checked at execution, refunds only to paying addresses from held collections; collected = allocated + held + refunded per authority, class and period; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs019.rs`) | no | spec | no (needs version 4) |
| ABS-020 Digital Agreement (`Abs020Agreement.arno`) | `docs/abs/standards/ABS-020.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet with ABS-007: agreements proposed by a party by document hash with 2-16 parties, roles and required flags, a signing deadline, effect and expiry; one signature per party, in its own transaction or by an Ed25519 key it registered, over a digest bound to chain, contract, agreement, document and party; executed on the last required signature before the deadline; elapsed derived from protocol time; amendments signed by every original party mark the original amended once; termination by mutual consent to the same reason, by the named resolver, or either; escrows linked only if they name the agreement between its parties; disputes linked by the resolver; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs020.rs`) | no | spec | no (needs version 4) |
| ABS-021 Dispute Resolution (`Abs021Disputes.arno`) | `docs/abs/standards/ABS-021.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet with ABS-014, ABS-007, ABS-020, ABS-006 and ABS-011: governor-configured forums and appeal routes; filing against up to 8 respondents with the amount in dispute; evidence by hash from parties only until the forum's deadline; registrars accept cases and assign 1-9 arbitrators holding the forum's role, none a party, with a majority quorum; decisions only on a quorum for the identical decision, arbitrators re-checked when it is reached; appeals within the window to an active higher forum, at most two; settlement after the window, once: ABS-007 escrow division, ABS-011 refund approval within the amount in dispute, ABS-020 termination; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs021.rs`) | no | spec | no (needs version 4) |
| ABS-022 Land and Property Registry (`Abs022LandRegistry.arno`) | `docs/abs/standards/ABS-022.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet with ABS-014: the land registry authority's registrars register parcels by survey hash and properties with 1-16 freehold owners whose shares sum to exactly 10,000; leaseholds, easements and mortgages need every owner's consent, charges rank in order; transfers need the holder's and every charge holder's consent to the exact terms, are blocked by restrictions and court orders, and split freeholds into successor and remainder; discharges with consent or after the term; named courts restrain, discharge and vest by order; no registrar records a change it is party to; paged append-only history; seeded model run keeping ownership at 10,000; cost bounds; reproducible build (`abs/kit/tests/abs022.rs`) | no | spec | no (needs version 4) |
| ABS-023 Business Registration (`Abs023BusinessRegistry.arno`) | `docs/abs/standards/ABS-023.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet with ABS-014 and ABS-016: the business registration authority's registrars register businesses with registered names unique among businesses not dissolved, legal form, incorporation instrument, officers commitment and 1-16 authorised signers; amendments and signer changes only on a filing for the exact terms by a current signer; no registrar records anything for a business it signs for; licences linked only if ABS-016 shows a licence or permit valid and in force; suspension, reinstatement, liquidation and final dissolution freeing the name; paged append-only history; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs023.rs`) | no | spec | no (needs version 4) |
| ABS-024 Legislative and Voting (`Abs024Legislature.arno`) | `docs/abs/standards/ABS-024.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet with ABS-014 and ABS-015: clerks table proposals for members with method, quorum, approval threshold, eligible set and window; refused while the member role is undefined or delegable; open ballots, one recorded vote per member checked in ABS-015 at voting; secret ballots by commit and reveal with Merkle eligibility of one-time Ed25519 ballot keys, key-signed seals and per-proposal nullifiers, counted only when revealed; result from quorum and strict approval; secrecy limited to the public, not the clerk, and no coercion resistance (documented); seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs024.rs`) | no | spec | no (needs version 4) |
| ABS-025 National Election (`Abs025Election.arno`), **not suitable for binding national elections** | `docs/abs/standards/ABS-025.md` | yes (Draft) | yes | C01-C09 on a version-4 devnet with ABS-014: officers of the election authority configure contests, timeline and trustees who are not officers; eligibility root of one-time Ed25519 ballot keys set during registration; ballots key-signed, sealed and submitted by any account, one per nullifier; opened after voting and counted on chain contest by contest; trustees M-of-N certify the exact result hash; publication and audit; suspension with a reason, resumption with trustee approval keeping past dates; seeded model run; cost bounds; reproducible build (`abs/kit/tests/abs025.rs`). Built only to the level blake3, hashOf and Ed25519 allow: no secrecy from the authority and no coercion resistance; must not be used for a real election before an independent cryptographic review | no | spec | no (needs version 4; never for binding elections) |
| ABS-027 Contract Interface registry (`Abs027InterfaceRegistry.arno`) | `docs/abs/standards/ABS-027.md` | yes (Draft) | yes | C01-C12 on a version-4 devnet: registration checked against code hash, `absInfo` and `supportsInterface` by contract call, refusals of false claims, revalidation, deprecation, bounded paging, publishers, permissions, seeded model run, cost bounds (`abs/kit/tests/abs027.rs`) | no | spec | no (needs version 4) |
| ABS-030 Cross-Contract Communication (protocol; `aletheia_abs::calls`, convention checks) | `docs/abs/standards/ABS-030.md` | yes (Draft) | yes | C01-C10 on a version-4 devnet: operation ids checked on every call, interface verification cached per code hash, typed refusals propagated or handled, reentrancy and depth bounds, immediate-caller authorisation, correlation ids across contracts, cost bounds; checker refuses `reentrant` routines and misplaced correlation ids (`abs/kit/tests/abs030.rs`, `abs/kit/tests/contracts.rs`) | no | spec | no (needs version 4) |
| ABS-026 Smart Account (`Abs026SmartAccount.arno`) | `docs/abs/standards/ABS-026.md` | yes (Draft) | yes | C01-C13 on a version-4 devnet: one contract per account, weighted Ed25519 signers and threshold, digest binding chain, account, signer epoch, nonce, expiry and operation, per-asset payment policies, atomic batches, approvals in ABS governor sets with typed nested refusals, signer changes voiding older signatures, scoped delegates, guardian recovery with delay and cancel, seeded policy model run, cost bounds (`abs/kit/tests/abs026.rs`) | no | spec | no (needs version 4) |
| ABS-028 Contract Upgrade (`Abs028ContractUpgrade.arno`) | `docs/abs/standards/ABS-028.md` | yes (Draft) | yes | C01-C14 on a version-4 devnet: deploy-new-and-migrate service register, council M-of-N upgrades with class timelocks and execution window, successor checks (code hash, standard and major version, storage layout, completed migration), immutability, cancellation, stale and voided proposals, emergency pause with expiry, member sets, seeded model run, cost bounds (`abs/kit/tests/abs028.rs`) | no | spec | no (needs version 4) |
| ABS-029 Oracle and Attestation (`Abs029OracleAttestation.arno`) | `docs/abs/standards/ABS-029.md` | yes (Draft) | yes | C01-C17 on a version-4 devnet: provider accreditation with ABS-014 by contract call, Ed25519 statement signatures, nonces, validity and maximum age, median, unanimous and threshold feeds, quorum failing closed, corrections, disputes, key changes, withdrawal, permissions, seeded model run, cost bounds (`abs/kit/tests/abs029.rs`) | no | spec | no (needs version 4) |
| ABS integration scenario S1, AEY issuance and transfer (ABS-001, ABS-002, ABS-006) | prompt Part 8 | n/a | yes | `abs/kit/tests/scenario_s1.rs` on a version-4 devnet with a native monetary authority: an ABS-002 order approved 2 of 3 and executed after its timelock, carried out by a native `MintAuthorization` under the order id and reconciled against its transaction id from ABS-029 attestations, register and native ledger agreeing; the treasury pays a citizen and the citizen a merchant through ABS-006. Refused: execution below threshold, before the timelock and a second time; a replayed native authorization; a duplicate payment reference; a payment contract holding the issuer role issuing through ABS-002 or an ABS-001 asset | no | rustdoc | no (needs version 4) |
| ABS integration scenario S2, commercial escrow with dispute (ABS-001, ABS-006, ABS-007, ABS-020, ABS-021) | prompt Part 8 | n/a | yes | `abs/kit/tests/scenario_s2.rs` on a version-4 devnet with ABS-014: a sale agreement signed by buyer and seller with the court as resolver; an advance paid through ABS-006 and a two-milestone escrow funded, all in one ABS-001 note; the escrow linked from the agreement; the first milestone released; the buyer's case filed and the escrow disputed; two of three assigned arbitrators decide 60/40; the settlement completes the escrow and both parties withdraw, every unit accounted for. Refused: a double release; a release after the dispute; decisions by an unassigned arbitrator; a division above the amount in dispute; a decided division above what the escrow holds | no | rustdoc | no (needs version 4) |
| ABS integration scenario S3, government procurement (ABS-014, ABS-017, ABS-018, ABS-020) | prompt Part 8 | n/a | yes | `abs/kit/tests/scenario_s3.rs` on a version-4 devnet: a ministry registered with its procurement and treasury officials; its treasury account opened, funded and a budget line allocated under the appropriation; a tender published with the treasury as buyer; three sealed bids committed and revealed; two of three evaluators support the lowest bid and the officer awards it with the drafted contract; ministry and supplier sign; the first milestone disbursed from the line after approval and timelock. Refused: a late bid; a reveal not matching its seal; a committee member bidding; an award below the committee threshold; a disbursement above the remaining allocation. ABS-017 and ABS-018 read roles from ABS-014, so ABS-015 is not exercised; the milestone is paid by treasury disbursement, not through ABS-018's escrow link | no | rustdoc | no (needs version 4) |
| ABS integration scenario S4, government revenue (ABS-010, ABS-017, ABS-019) | prompt Part 8 | n/a | yes | `abs/kit/tests/scenario_s4.rs` on a version-4 devnet with ABS-014: a licensing authority bills a licensee through ABS-010 and assesses the licence fee in ABS-019 citing the bill; the fee paid in part then in full; the approvers refund part of it; after the hold the rest is allocated 70/30 to two ABS-017 accounts; a withdrawn application's bill cancelled and its fee written off; totals reconcile (collected = allocated + held + refunded). Refused: an allocation rule whose shares do not reconcile; an overpayment; a refund above what was paid; payment to the cancelled bill and to the written-off fee; allocation before the hold. ABS-019 holds payments on the ABS-006 model without calling ABS-006, and an ABS-010 invoice cannot credit an ABS-019 item, so the invoice is the bill and the fee is paid through ABS-019 | no | rustdoc | no (needs version 4) |
| ABS integration scenario S5, certificate issuance and verification (ABS-013, ABS-014, ABS-016) | prompt Part 8 | n/a | yes | `abs/kit/tests/scenario_s5.rs` on a version-4 devnet: a university registered in ABS-014 issues a degree credential in ABS-013 and the certificate hash in ABS-016, both bound to one salted holder commitment; a verifier checks the copy, its binding to the holder and the credential's signature; the certificate is corrected, the old version reports Superseded and points to the new one, which verifies. Refused: issuing by a suspended institution (both registers); revocation by another institution's issuer, the verifier or a registrar (both registers); a second supersession of an old version. A copy with a different hash, or another commitment, does not verify | no | rustdoc | no (needs version 4) |
| ABS integration scenario S6, property transfer (ABS-014, ABS-020, ABS-022) | prompt Part 8 | n/a | yes | `abs/kit/tests/scenario_s6.rs` on a version-4 devnet: the registry authority's registrar registers a parcel and the seller's freehold; a bank's mortgage (with the owner's consent) and a tax lien are registered; seller and buyer sign the sale in ABS-020; the lien and the mortgage are discharged with their holders' consent; the registrar records the transfer citing the signed sale; the history lists every registration, release and the conveyance in order. Refused: shares not summing to 100%; a transfer while the lien is current; the transfer recorded by the seller, the buyer, the bank or a governor; a second conveyance of the same interest. ABS-022 reads its roles from ABS-014, so ABS-015 is not exercised | no | rustdoc | no (needs version 4) |
| ABS integration scenario S7, parliamentary vote (ABS-015, ABS-024) | prompt Part 8 | n/a | yes | `abs/kit/tests/scenario_s7.rs` on a version-4 devnet: the parliament is an ABS-014 institution whose seats and clerk are ABS-015 roles; the clerk tables a bill on an open ballot and a motion on a secret ballot; five of seven members vote on each, the bill passes and the motion is rejected; secret ballots are committed by keys in the members' Merkle tree with nullifiers and revealed after close; a seat revoked in ABS-015 loses its vote at once and a seat granted gains one. Refused: a proposal tabled by a non-clerk; votes by a non-member and by the clerk; a second vote; a reused nullifier; a key outside the tree; a reveal while voting is open; votes and commits after close; reveals that do not open the seal | no | rustdoc | no (needs version 4) |
| ABS integration scenario S8, externally verified conditional payment (ABS-007, ABS-008, ABS-029) | prompt Part 8 | n/a | yes | `abs/kit/tests/scenario_s8.rs` on a version-4 devnet: three providers registered in ABS-029 for a shipment's arrival, quorum two; the deposit in an ABS-007 escrow milestone, the balance an ABS-008 payment under a two-provider arrival condition; once two providers attest, anyone triggers the release and the seller collects both legs. The milestone's inspector is a test-only release agent bound to the milestone and the payment, because ABS-008 does not call ABS-007 itself. Refused: a single-provider condition with no reason; release, evaluation and execution before the condition holds or with one attestation; attestations past the feed's maximum age; a revoked provider's attestations and new statements; the seller releasing directly; a second release; the buyer cancelling once the condition holds | no | rustdoc | no (needs version 4) |

## Phase 11: Aletheia Payment Network, on-chain (in progress)

| Module | Spec | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| AIC, AAN (MOD 97-10), payment legs, de-duplication key, APN payloads (`core/apn.rs`) | 40B.2, 40B.3.1, 40D.5 | yes (+ ADR-050, E-28) | yes | unit | via `tx_decode` | rustdoc | no |
| Participant directory under governance (`apn_model.rs`, `rules/v1/registry.rs`) | 40B.2 | yes | yes | `tests/harness/tests/apn.rs` | n/a | rustdoc | no |
| Payment, batch, return, recall, anchors, account numbers, proxies (`rules/v1/apn.rs`; types 128, 129, 137-143) | 40B.6, 40B.7 | yes | yes | harness: routing, limits, schemes, suspension, duplicates, returns, recalls, batches | n/a | rustdoc | no |
| Request-to-pay, mandates, direct debit (130-135; `rules/v1/apn.rs`, `apn_model.rs`) | 40B.7 | yes (+ E-29) | yes | harness: accept, decline, expiry, routing; maximum, frequency, window, suspend, cancel; calendar periods | n/a | rustdoc | no |
| Scheduled payments (136) and the end-of-block step (`rules/v1/apn.rs`, `executor.rs`) | 40B.7 | yes (+ E-30) | yes | harness: runs on its day only, once; unfunded and duplicate fail without moving; future days only; idle-chain catch-up | n/a | rustdoc | no |
| External-leg escrow and inbound credits (144-147), invariants I13-I15 (`rules/v1/apn.rs`, shared issuance in `monetary.rs`) | 40C.7 | yes (+ E-31) | yes | harness: lock, settle (burn as redemption), release, I13 transitions, I15 no release by time, per-gateway limit; inbound mint once, standing cap, signatures, gateway only | n/a | rustdoc | no |
| Canonical payment model: bounded texts, IBAN/BIC/LEI/UETR, exact cent-AEY conversion (`crates/rails-model`) | 40C.2, 40C.6 | yes (+ ADR-051) | yes | unit, property (conversion exact, render/parse) | no | rustdoc | no |
| Rail profiles (7 drafts), reason table, validation layers 2-3 (`crates/rails`) | 40C.3, 40C.4, 40C.10 | yes | yes (profiles draft: `docs/apn/profile-verification/`) | integration per rule and rail, generated reason table | no | rustdoc | no |
| ISO 20022 layer 1: hardened reader, `pacs.008` and `pacs.002` parse/render (`crates/rails/src/iso/`) | 40, 40C.4 | yes (+ ADR-052) | yes, except XSD validation against pinned schemas | hostile-input refusals, round trip (property), version/count/field checks, status classification; hand-written messages, operator sample packs not yet | reader property test | rustdoc | no |
| Gateway core: hash-chained audit ledger, inbox/outbox, pipeline with layer 4, screening (fail-closed), R2 hold, escrow lock/settle/release decisions (`crates/gateway`) | 40, 40C.7, 40C.8 | yes (+ ADR-053) | yes (in-memory stores; PostgreSQL store, mTLS transport and HSM signer not yet) | tamper detection, redelivery, rejections and holds, outbound lock and outbox, late ACSC after time-out, duplicates after settlement | no | rustdoc | no |
| `camt.052/053/054` statements; R1, R8, R9 reconciliation with typed breaks and the R2 freeze (`rails/src/iso/camt.rs`, `gateway/src/reconcile.rs`) | 40B.6, 40C.11 | yes | yes | clean statement, each break type, freeze threshold | no | rustdoc | no |
| Rail simulator and chaos against the chain (`tests/railsim`) | 40C.12 | yes | yes (test-only) | every behaviour once + 8 random mixes: I13-I15 on chain, R8-R9 against the statement; outage, clock skew and statement-first scenarios not yet | n/a | rustdoc | n/a |
| `pacs.004`, `pain.001`, XSD validation, operator conformance packs; PostgreSQL store, mTLS, HSM signer | 40, 40C | yes | **no** | no | no | no | no |

## Phase 12: RPC, wallet, CLI (in progress)

| Module | Spec | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Service layer, JSON-RPC 2.0 dispatcher, REST routes (`crates/rpc`): status, head, params, blocks, finality proofs, submit, simulate, transactions, receipts, accounts, balances, assets, supply | 37.1, 37.2 | yes | yes (transport-independent) | round trip through JSON-RPC, REST/JSON-RPC parity on every shared query, every protocol rule, identifier errors | dispatcher property test | rustdoc | no |
| HTTP server (Axum), per-IP rate limit, 1 MiB bodies; node backend on the chain thread; `aletheiad` `[rpc]` section (`rpc/src/server.rs`, `node/src/rpc.rs`) | 37 | yes (+ ADR-056) | yes | `node/tests/rpc_http.rs`: transfer over HTTP to receipt, REST parity, escaped identifiers, 404, 429 | no | rustdoc | no |
| `getValidatorSet` / `GET /validators` (epoch, members, voting power; `single-producer` when no set is recorded) | 37, 19.1 | yes | yes | REST/JSON-RPC parity, explicit epoch, refusal of a future epoch | no | rustdoc | no |
| WebSocket `/ws/v1` (finalizedBlocks, transactionStatus, account), `getAccountHistory` with a node-local account index, unsigned simulation previews (ADR-064) | 37 | yes | yes | stateless preview tests; history paging + REST parity vs a scanning reference; WebSocket session; wallet integration against a live devnet | no | rustdoc, ADR-064 | no |
| `getStateProof` (account, balance, supply ledger; verified by the node before serving) and REST `/accounts/{a}/proof`, `/monetary/{asset}/supply/proof`; real `peers` and `syncing` in status (ADR-065) | 37 | yes | yes | proofs verified against the head root, forged value and absence refused, parity, strict params; HTTP proof vs the block's root on a running node; peers on two connected nodes | no | rustdoc, ADR-065 | no |
| API keys (BLAKE3-hashed, own budget, 401 on unknown), trusted proxies for `X-Forwarded-For`, `aletheia-cli api-key new`; OpenRPC 1.2.6 document via `rpc.discover` and `/api/v1/openrpc.json`, held to dispatch by one parameter table (ADR-066) | 37 | yes | yes | limiter units incl. spoofing; config refusals; CLI key against a running node over HTTP; OpenRPC contract test | no | rustdoc, ADR-066 | no |
| `getEvents` by emitter, event type and topic with a node-local index in the `Events` column family, backfilled once from receipts (ADR-067) | 37 | yes | yes | filters, paging, parity, strict params vs a scanning reference; running node incl. restart backfill | no | rustdoc, ADR-067 | no |
| `getStateProof` for contract, registry (identity, credential, residence, parcel, proposal) and bridge (route, transfer, escrow) records; `getContract` with callable routines; views via the unsigned preview (ADR-068) | 37 | yes | yes | deployed escrow routines and parity; proofs of present and absent records; per-record parameters | no | rustdoc, ADR-068 | no |
| Wallet: SLIP-0010 keys, Argon2id + XChaCha20-Poly1305 keystore, payment URIs, check-simulate-confirm-sign-submit-track flow (`crates/wallet`) | 41 | yes (+ ADR-057; coin type 7771, settled 2026-11-12) | yes | SLIP-0010 vectors, keystore password and tamper, URIs, flow to FINALIZED, refusals | no | rustdoc | no |
| `aletheia-cli`: status, keys, account, balance, transfer, tx, receipt, block; JSON output; network check (`apps/aletheia-cli`) | 56 | yes | yes (plain HTTP to local/private nodes) | the binary against a producing node: key, funding, transfer to FINALIZED, text and JSON output, wrong network and password | no | usage text | n/a |
| `aletheia-cli contract deploy | call | show`: package checked with the VM verifier before signing, address derived as the chain derives it, arguments as canonical base16 (`apps/aletheia-cli/src/contract.rs`) | 27, 56 | yes | yes; **no** view calls or typed arguments yet | the binary against a producing node: compile a contract, refuse a junk package, deploy and call to FINALIZED, `show` matches the derived address, a refused call stops before signing (`tests/contract_cli.rs`) | no | usage text | n/a |
| BIP-39 recovery phrases, TypeScript SDK (`aletheia-sdk`: identifiers, ACE, keys, signing, RPC/WebSocket, state-proof verification) and multisig assembly in the SDK (ADR-068) | 41, 62 | yes | yes | SDK vs node vectors: proofs, byte-identical 2-of-3 multisig; wallet unit, e2e and integration | no | README, ADR-068 | no |
| Hardware wallets, TLS client in the CLI | 41, 62 | yes | **no** | no | no | no | no |

## Phase 12B: Bridge (in progress)

| Module | Spec | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Bridge messages, attestation and control digests, routes, guardian sets, payloads 112-117, exact conversion (`core/bridge.rs`) | 40A.5, 40A.6, 40A.10 | yes (+ ADR-058, E-33) | yes | unit | via `tx_decode` | rustdoc | no |
| Out, in, settle, flag, pause, resume; guardian quorum (Tier B); limits, delay, equivocation pause; governance of routes and sets; I10-I12 after every block (`rules/v1/bridge.rs`, `bridge_model.rs`) | 40A.4, 40A.8, 40A.9 | yes | yes | `tests/harness/tests/bridge.rs`: forged attestations, replay, wrong destination, sequence gaps, decimal mismatch, expiry, limits, pauses, equivocation, large-transfer delay and flags, governance bounds, I10-I12 under random flows | no | rustdoc | no |
| Light clients (119), issuer co-signatures, governance resolution of flagged messages, relayer, guardian daemon, remote endpoints, `getBridgeRoutes`/`getBridgeTransfer`, metrics | 40A.3, 40A.11 | yes | **no** | no | no | no | no |
## Phase 12C: Explorer (in progress)

| Module | Spec | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| SvelteKit app, design per ADR-060 (blue, the State's arms and flags), dashboard with live streams | 41A, ADR-060 | yes | yes | svelte-check strict, WCAG AA contrast check, library tests | n/a | README | no |
| Node follower and page loading over REST (`src/lib/server`), server-sent events | 41A.14, ADR-060 | yes | yes (in memory; no index database) | checked against a direct count of the chain | n/a | rustdoc-style comments | no |
| Blocks, block detail, transactions, transaction detail, address, search, error pages | 41A.8, 41A.9 | yes | yes | every page answered by the devnet | n/a | README | no |
| Devnet for the Explorer (`configs/devnet-explorer.toml`) and `apps/devnet-traffic` | ADR-060 | yes | yes | by hand | n/a | README | n/a |
| Treasury, validators, payments, directory, bridge, registries, chronicle, network pages; in-browser proofs (`crates/verify` WASM); translations; visual regression, axe and Lighthouse gates | 41A | yes | **no** | no | no | no | no |

## Phase 11B: PayNet integration

| Module | Spec | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Finalized Event Stream core: cursors, ordered resumable envelopes, gap fields, kind registry, inclusion proofs, heartbeats, bounded buffers (`crates/event-stream`) | 40D.3, APS-0058 | yes | yes (gRPC/WebSocket transport with the RPC in Phase 12) | order and linkage, proofs and forgery, filters, slow-consumer disconnect, consumer duplicate/gap/skip, resume at any cursor (property) | no | rustdoc | no |
| Reference PayNet: submitter with nonce reconciliation, HSM policy, simulate-before-sign, SETTLED only from proven stream events, exactly-once restarts, R4-R7 (`tests/paynet-reference`; harness `simulate`) | 40D.4, 40D.6, 40D.10 | yes (+ ADR-055) | yes (test-only) | wallet to merchant, re-signed duplicate on namespace 107, HSM limits, restart at every step, lost nonce write, R6/R7 breaks, stream disconnect convergence (property) | n/a | rustdoc | n/a |
| Stream network endpoints (gRPC, WebSocket), PayNet ledger joined with the gateway escrow path end to end | 40D.2, 40D.10 | yes | **no** (endpoints with the RPC, Phase 12) | no | no | no | no |

## Phase 10: native registries and governance

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Payloads and digests (`core/registry.rs`) | APS-0022..0026 (+ E-26) | yes | yes | via registry tests | via transaction decoding | rustdoc | n/a |
| Identity and credentials, revocation bitmaps | 31 (+ ADR-048) | yes | yes | permissions, scope, rotation, final revocation, inactive issuer | n/a | rustdoc | no |
| Residence with history and computed expiry | 32 | yes | yes | permissions, scope, transitions, history | n/a | rustdoc | no |
| Land: parcels, encumbrances, co-signed transfers, history | 33 | yes | yes | controller-only transfers, locks, co-signature (and replay), history proofs | n/a | rustdoc | no |
| Governance: council, proposals, timelocks, designated actions | 35 | yes | yes | threshold, timelock, rejection, expiry, bounds, capacity, upgrade scheduling | n/a | rustdoc | n/a |
| Separate `identity`, `residence`, `land`, `governance` crates (Section 5.5) | 5.5 | yes | **no**: implemented as modules of `execution`, beside the other native modules | n/a | n/a | n/a | n/a |
| Emergency validator suspension (timelock class 0) | 35 | yes | yes (`SuspendValidator`, protocol version 2) | `validator_epochs.rs` | no | rustdoc | no |

## Phase 10 exit criteria (spec Section 62)

| Criterion | State |
| --- | --- |
| Permission tests | Met: every registry operation is refused for every party but the one permitted (issuer, authority, controller, holder, council member), including deactivated issuers, out-of-scope schemas and classes, replayed co-signatures and outsiders proposing or voting (`tests/harness/tests/registry.rs`). |
| History proofs | Met: land and residence history entries are read back and proven with JMT state proofs against the block's state root; forged entries and false absence claims fail verification. |

## Phase 9: the Arno VM

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Interpreter, metering, memory limits, traps (`vm/interp.rs`, `value.rs`, `cost.rs`, `trap.rs`) | 28, 29 (+ ADR-047) | yes | yes | compiled contracts end to end, each trap, exact EU stop, 300 random programs (no internal error, deterministic) | `vm_run` | rustdoc | **no**: costs are the spec's devnet defaults, not yet calibrated |
| Contracts on chain: deploy (32), call (33), contract storage, coins (`execution/rules/v1/contract.rs`) | 11, 15, 27 | yes | yes | `tests/harness/tests/contracts.rs` (lifecycle, reverts, EU, errors, escapes) | via `vm_run` | rustdoc | no |
| Sandboxed executor: worker binary, protocol, watchdog, retry, fail-stop (`vm/wire.rs`, `vm/worker.rs`, `executor`, `apps/arno-exec`) | 28.1 | yes | yes, over pipes | `apps/arno-exec/tests/sandbox.rs` (identical results, crash, hang, garbage, a contract call across two workers) | `worker_frames` | rustdoc | no |
| Contract-to-contract calls, protocol version 4 (ADR-079): package format 2 (call table, `XCALL`/`XTRY`, host functions 6, 7, 18, and 19 `HashOf` from ADR-080), version-gated verifier, signature hashes, nested checkpoints, the caller as the callee's `Signer`, at most 8 contracts deep, reentry only into `reentrant` routines, coins passed with the call, one EU meter and memory budget across the tree, codes 13114 to 13119 (`vm/signature.rs`, `execution/rules/v4`); receipts carry a call's result or the aborting contract and error in `return_data` (ADR-081); contract events carry topics derived from their declared topic fields, from the format-2 topics table, at `EVENT_TOPIC` EU each (ADR-083) | 27, 28, 29, 39 | yes (ADR-079, ADR-081, ADR-083, APS-0038) | yes; **not scheduled** on any network | `crates/vm/tests/calls.rs` (format gate, signatures, `XCALL`/`XTRY` semantics, wire, `HashOf` digest and cost), `tests/harness/tests/contract_calls.rs` (Signer, nested revert, `try`, unknown target, signature mismatch, reentrancy, depth, coins, EU, receipt results and aborts), `tests/harness/tests/event_topics.rs`, topics table in `crates/vm/tests/verifier.rs`, topics over the wire in `apps/arno-exec/tests/sandbox.rs` | `arnobc_verify`, `vm_run`, `worker_frames` | rustdoc | no |
| Worker OS confinement (seccomp, landlock; shared-memory ring) | 28.1 | yes | **no**: worker has an empty environment and directory and only its pipes; the syscall filter and the ring transport are tracked for hardening (Phase 13) | no | no | no | no |

## Phase 9 exit criteria (spec Section 62)

| Criterion | State |
| --- | --- |
| VM conformance vectors | Met: `tests/vectors/APS-0015/vm-execution.json`, nine cases with package bytes, canonical arguments, expected results or trap codes, exact EU, final storage and events; checked against the implementation on every test run. |
| 7-day fuzz clean | **Not yet run**: the `node:fuzz-vm` CI job runs `vm_run`, `arnobc_verify` and `arno_compile` for 7 days each when scheduled with `FUZZ_CAMPAIGN=vm`; the same targets run in every smoke run. |
| Sandbox escape tests | Met for the contract and worker boundaries: contracts cannot reach other contracts' storage or coins, overdraw a vault, exceed memory or store oversized values; a crashed worker is replaced without doubled effects, and a hanging or lying worker ends in fail-stop. OS-level confinement tests arrive with the syscall filter. |

## Phase 8 exit criteria (spec Section 62)

| Criterion | State |
| --- | --- |
| Reference contracts compile byte-identically across machines | Met: Escrow, Payroll and a contract using most of the language compile to packages the VM verifier accepts; their code hashes are pinned in `tests/arno/golden-hashes.txt` (written on Windows), and the Linux CI test job compares them, so any machine or architecture difference fails the build. LF line endings are enforced for sources. |
| Compiler fuzzed | Targets `arno_compile` (accepted output must verify and be reproducible) and `arnobc_verify` (accepted packages are canonical) are written and in the smoke run, including 2,000 mutations of the Escrow source per run; the long campaign is the scheduled `node:fuzz` job. |

## Phase 7 exit criteria (spec Section 62)

| Criterion | State |
| --- | --- |
| Monetary attack tests | Met: replayed authorization; too few, unregistered, forged, tampered and cross-chain signatures; one authority signing twice; ALnT issuance; expired authorization; capacity (I3) and epoch cap (I4) with the epoch reset; minting without a fresh attestation and beyond the attested reserve (I9) while transfers continue; attestations from outsiders, from the future, not newer, and large moves without the higher threshold; redemptions without an agent, with a stolen or reused co-signature; unlocking more than locked; spending locked funds. Every block also passes the per-block supply check. |
| Invariant fail-stop tested | Met: a finalized supply ledger corrupted underneath a verifying JMT stops start-up with 9011 (`crates/node/tests/recovery.rs`). |

## Phase 6 exit criteria (spec Section 62)

| Criterion | State |
| --- | --- |
| Supply invariants property-tested | Met: random blocks of transfers and batch transfers in AEY and ALnT, failing payloads and fees in either asset, fully audited after every block (sum of all balances equals digital supply, I1-I8, issued supply unchanged); forged blocks that create value or record unbacked supply are refused. |

## Phase 3 exit criteria (spec Sections 62, 62.1)

| Criterion | State |
| --- | --- |
| Determinism test green | Met on x86-64: seeded 200-block corpus with golden hashes and a full state-dump hash; release and debug builds agree. aarch64 needs a CI runner. |
| Recovery tests green | Met for the single-node finalize path (three crash points, damaged archive, torn WAL tail). |
| `Rules` with V1 and a test-only V2; schedule namespace 66; clean halt exit 75 | Met in execution (halt error and message); the process exit code 75 arrives with the `aletheiad` binary. |
| Mixed-version and clean-halt tests | Met. |
| Replay of a 1M-block devnet history reproduces every root | **Not yet**: replay is tested across an upgrade on short histories; the 1M-block run needs the replay tool and a CI budget. |

## crates/storage

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `KvStore` contract (`kv.rs`) | 42.1 | yes | yes | conformance suite | n/a | rustdoc | n/a |
| Memory backend (`memory.rs`, NON-PRODUCTION) | 42.1 | yes | yes | conformance suite | n/a | rustdoc | n/a |
| RocksDB backend (`rocks.rs`, feature `rocksdb`) | 42.2 | yes (+ ERRATA E-16) | yes | conformance suite | n/a | rustdoc | no |
| Data directory and manifest (`datadir.rs`) | APS-0055 | yes | yes | decision table, lock, corruption, wrong chain, refuse-newer | **no** | rustdoc | n/a |
| Consensus WAL (`wal.rs`) | APS-0034 | yes | yes | torn tail at every offset, corruption, gaps, rotation, pruning | **no** | rustdoc | no |
| Block archive (`archive.rs`) | 42.3 | yes | yes | round trip, order, tamper, wrong network, torn tail | **no** | rustdoc | no |
| Migration framework (`migrate.rs`) | 44.5 | yes | yes | dummy 1->2 step: clean run, crash-and-resume from journal, rollback, failed tip check | n/a | rustdoc | no |
| Snapshots (`crates/state/src/snapshot.rs`) | 42.4 | yes | yes (written a page at a time; restore holds state in memory; streaming restore with state sync) | round trip, paged equals one-pass, tampered chunk, forged root | **no** | rustdoc | no |
| State sync over the network | 42.4 | yes | **no** (Phase 4) | no | no | no | no |

## crates/state

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| State keys and namespaces (`key.rs`) | APS-0005 | yes | yes | unit | n/a | rustdoc | n/a |
| `StateOverlay` (`overlay.rs`) | 15 | yes | yes | unit (nested checkpoints, stacking) | n/a | rustdoc | no |
| Jellyfish Merkle Tree (`jmt/`) | 16.1 (+ ERRATA E-15) | yes | yes | property: root == naive root over random histories; historical reads | **no** | rustdoc | no |
| State proofs (`jmt/proof.rs`) | 16.3, R.5 | yes | yes | property: inclusion, non-inclusion, wrong value, wrong network | **no** | rustdoc | no |
| JMT stale-node pruning (`prune_stale`) | 42.4 | yes | yes (rate-limited per call; the background task arrives with the node supervisor) | unit: newer versions and proofs intact | n/a | rustdoc | no |

## Phase 2 exit criteria (spec Section 62, 62.1)

| Criterion | State |
| --- | --- |
| KvStore conformance | Met: memory and RocksDB backends pass the same suite. |
| JMT root == naive root (property) | Met. |
| Power-loss suite green | Partly: WAL and archive truncation tests simulate torn writes at every offset. A dm-log-writes replay of the finalize path needs Linux and the node's finalize path (Phase 3). |
| DATADIR manifest, storage schema 1 | Met. |
| Migration framework, dummy 1->2 step, migration-crash test | Met (memory backend; the RocksDB checkpoint path is covered by the conformance suite). |
| Refuse-newer test | Met (decision table). |

## crates/crypto

| Module | APS | Specified | Implemented | Tested | Fuzzed | Documented | Benchmarked |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `Secret<T>` | CLAUDE.md 7 | yes | yes | compile-time no-Debug/no-Clone check | n/a | rustdoc | n/a |
| Algorithm IDs | APS-0037, ADR-039 | yes | yes | unit | n/a | ADR-039 | n/a |
| Ed25519 strict | ADR-003 | yes | yes | RFC 8032 KATs, non-canonical S, weak keys | **no** | rustdoc | no |
| BLS12-381 min-pk, PoP, aggregate | APS-0009 | yes | yes | consensus-spec KAT, PoP, aggregate | **no** | rustdoc | no |
| List Merkle trees and inclusion proofs | APS-0006 | yes | yes | unit, property | **no** | rustdoc | no |
| Address derivation (Ed25519, contract) | APS-0002 | yes | yes | unit | n/a | rustdoc | n/a |
| Address derivation (multisig, authorization) | APS-0002 | yes (ERRATA E-4 adopted) | yes | unit | n/a | rustdoc | n/a |

## Phase 1 exit criteria (spec Section 62)

| Criterion | State |
| --- | --- |
| KATs pass | Ed25519 (RFC 8032) and BLS (consensus-spec `sign` vector) pass. BLAKE3 is exercised through `H_domain` against the normative formula; upstream BLAKE3 KATs are not yet in the suite. |
| Round-trip property tests | ACE integers, lists and byte strings; base16; addresses; IDs. |
| Fuzzers 24 h clean | **Not met yet.** Fifteen targets in `fuzz/` (decoders, stateless validation, P2P frames and hello, consensus messages, finality proofs, Arno compiler, package verifier, VM, contract executor protocol, ISO 20022 reader and camt). A stable smoke run passes on every CI run. A first coverage-guided pass of 20 minutes per target (about 1.06 billion executions) found nothing (docs/audit/2026-10-13-node-security-audit.md); the 24-hour campaign runs in the `node:fuzz` GitLab job and has not been run yet. |
| Vectors published | Done: `tests/vectors/` APS-0001, 0002, 0003, 0004, 0006, 0009, 0041, 0048, checked against the implementation by `tests/conformance`. |
| Transaction and block structures (Sections 13, 14) | Done (wire format, IDs, digests, stateless validation). |

## Phase 0 documents (spec Section 65)

Written: `CLAUDE.md`, `docs/spec/MASTER.md`, `docs/spec/ERRATA.md`, `docs/STATUS.md`,
`docs/adr/ADR-000-template.md`, ADR-037 to ADR-039, `docs/aps/APS-0038-error-codes.toml`,
`rust-toolchain.toml`, `Cargo.toml`, `Cargo.lock`, `.cargo/config.toml`, `rustfmt.toml`,
`clippy.toml`, `deny.toml`, `scripts/check_banned.sh`, `scripts/check_no_0x.sh`,
`scripts/check_prose.sh`, `scripts/lint.sh`, `.gitlab-ci.yml` (repository root).

Not yet written: ADR-001 to ADR-036, the APS documents, `docs/architecture/*`,
`docs/security/*`, most of `docs/operations/*` (written: `exit-codes.md`, `building.md`,
`vps.md`, `recovery.md`), `docs/dsp/dsp-v0.1.md`, `docs/arno/*`, `docs/apn/*`,
`docs/rpc/openrpc.json`, `scripts/coverage.sh`, `coverage-gates.toml`, `tools/*`,
`scripts/check_ui_tells.sh`, `scripts/check_frozen_rules.sh`, rail profiles,
`crates/execution/src/rules/frozen.toml`.

Open decisions: none. ERRATA E-1 and E-4 were adopted on the project lead's instruction; the seats may still object.

## Security audit 2026-10-13

`docs/audit/2026-10-13-node-security-audit.md`: 16 findings (5 high), all fixed with tests;
rule corrections to the unfrozen version 1 in ADR-061. End-to-end crash recovery under load,
with and without swap, in `scripts/e2e_crash_recovery.sh`; VPS deployment in
`docs/operations/vps.md` and `deploy/`.

## alt: identifiers 2026-10-14

Addresses are 20 bytes (the last 20 of the account hash; native modules 19 zero bytes and the
id) written `alt:` + 40 hex digits; transaction and block IDs are `alt:T` / `alt:B` + 64. Letter
case is the EIP-55 checksum over Keccak-256 with the network folded in. The full 32-byte hash
stays the key commitment. Unfrozen version 1 changed in place (ADR-062, ERRATA E-34); vectors
and golden hashes regenerated; devnets restart from genesis.
