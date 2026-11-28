# ADR-077: WAL compaction and streaming recovery
Status: Accepted
Date: 2026-11-28
Context: The consensus WAL (Section 24) rotates into 64 MiB segments, and `Wal::prune_before`
deleted old segments, but nothing called it: the Mainnet Beta WAL had grown to 16 segments
(about 1 GiB, every record since genesis, about 240 bytes a block). At start-up `Wal::open`
collected every record into memory before the ledger looked at them, although recovery needs
only the last safety data and whether the last finalization finished. On the 1 GiB host the
node then needed 1.6 GiB at start-up and could not finish opening; the watchdog restarted it
every 15 minutes and the chain stopped (2026-11-28, finalized height 4,477,605).

Decision:
  1. `Wal::open_with(dir, config, visit)` hands each intact record to `visit` in order, one
     segment in memory at a time. `Wal::open` keeps its contract by collecting through it.
  2. `Ledger::open` folds the records as they are read: the last `SafetyData`, and the last
     `FinalizeBegin` without its `FinalizeCommitted` (step 7 of Section 24.3, unchanged).
  3. The ledger compacts the WAL at start-up and each time the WAL moves to a new segment:
     a `Checkpoint` at the tip (already durable in the state database), the current safety
     data written again after it, a sync, then `prune_before(checkpoint)`, which keeps at
     least two segments. The last safety data is therefore never among the records deleted,
     and no finalization is open at the checkpoint. Segments are deleted oldest first, so a
     crash part way leaves a consecutive log.

Consequences: the WAL stays at two or three segments (at most about 200 MiB, a day or two
of blocks) and recovery memory is bounded by one segment. The first start of this release
reads the old log once as a stream and cuts it down. Change class 1 (node behaviour; no
consensus rule or storage schema change: the record and segment formats are unchanged and
an older binary can still open the compacted log). Tests: streaming open visits the same
records as collecting, a visitor error stops the open (`crates/storage/tests/wal.rs`); a
ledger with a long WAL is compacted on open, keeps its safety data and finalizes on top
(`crates/node/tests/recovery.rs`).
