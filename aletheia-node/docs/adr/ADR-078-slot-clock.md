# ADR-078: Protocol time follows the slot clock
Status: Accepted
Date: 2026-11-28
Context: Protocol time is derived from the slot (`genesis_time_ms + slot × slot_duration_ms`,
Section 12) and DSP paces rounds with "synchronized chrono-slots" (Section 19); a restarting
node "enters the current slot" (Section 24.3, step 11). The node did neither: the leader built
one slot duration after entering its round, so every round took 500 ms plus processing, and
after downtime the chain resumed at the slot where it stopped. On 2026-11-28 Mainnet Beta's
protocol time was six days behind UTC (about three days of outages and three of accumulated
processing time): blocks made that evening were stamped 22 November, and slot-counted periods
(the daily reward period, governance timelocks) ran slow by the same amount.

Decision:
  1. **The slot clock.** On mainnet and private-validation networks, slot `s` starts at
     `genesis_time_ms + s × slot_duration_ms` UTC by the host clock (chrony or NTP keeps it
     to UTC). The leader builds at its slot's start, at once if that has passed, and waits at
     most one slot if the host clock is behind. Devnet and regtest keep relative pacing.
  2. **Catch-up.** A validator whose round is more than 120 slots (one minute) behind the
     clock moves to the current slot rounded down to a multiple of 32 (so validators with
     slightly different clocks choose the same round) and times that round out at once
     (`Input::CatchUp`, `Pacemaker::jump`). With 2f + 1 timeouts the TC lets the next leader
     propose at the current slot. This uses the existing rules: a validator may always stop
     taking part in lower rounds, and a TC-justified proposal is voted for exactly as after any
     timeout (V2/V3 unchanged). Observers never catch up; a validator also waits while an epoch
     change is in flight (its closing block needs a suffix in the next slot) and while it is
     behind its peers on blocks (block sync first).
  3. Consensus semantics are untouched: the engine stays free of clocks (the node feeds the
     catch-up in), block validity is unchanged, and safety never depends on the clock. A host
     clock far in the future can only make that validator time out ahead of the others: it
     abstains until the network reaches its round.

Consequences: protocol time stays within a minute of UTC, and after downtime the first block
carries the current time; the slots in between are empty. Slot-counted periods follow the
calendar again. A reward period skipped over is paid once, by the first block after it (the
version 2 rule pays when the period number changes). A catch-up moves at most about a minute of
slots, far less than a transaction's validity window (1,000 slots); only the first catch-up on
an existing chain moves further (six days on Mainnet Beta), which expires transactions signed
in the minutes before it. Change class 1 (node behaviour; no consensus rule, block format or
storage change). Tests: pacemaker jumps forward only; four validators of which three catch up
form a TC at the new round and keep finalizing, a single validator catches up alone, a round
not ahead and an observer do nothing (`crates/consensus/tests/slot_clock.rs`); the clock maths
and network gating (`crates/node/src/consensus.rs`); end to end, a mainnet validator with a
genesis six days old stamps the current time, and again after a restart following downtime
(`crates/node/tests/slot_clock.rs`).
