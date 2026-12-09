# ADR-082: UInt128 constants of 2^127 or more (protocol version 4)
Status: Accepted
Date: 2026-12-09
Context: the verifier accepts any `UInt128` constant for a `UInt128` register, but `LOADK`
converts every integer constant through a signed 128-bit value first. A constant of 2^127 or
more therefore passes verification and deployment, and then raises `Trap::Internal` each time
it loads. Execution maps that trap to `VM_INTERNAL` (13112), class fail-stop: it is not a
transaction outcome, so it propagates out of block building, block execution and simulation.
The sandboxed executor reports it the same way after its one retry. The compiler never emits
such a constant from source; a hand-built package can. Contract deployment is open from
version 1.

Options considered:
  A. Fix `LOADK` in every version. History is unaffected, because no block can hold such a
     call, but the change is VM semantics outside a protocol version, against Section 44.2
     (class 3) and the continuity rule that every behaviour able to change a hash belongs to a
     protocol version. A node of the old release and a node of the new one would disagree on
     a block holding such a call.
  B. Refuse such constants in the verifier. This changes which deploys succeed, so it is also
     class 3, and it would refuse packages that version 4 can run correctly.
  C. Fix `LOADK` from protocol version 4, and keep such contracts out of blocks under
     versions 1 to 3 by node policy, which changes no hash.
Decision: C.
  1. **VM (class 3, with version 4).** `ChainInfo` gains `wide_constants`; the version 4
     rules set it, versions 1 to 3 do not. With it set, `LOADK` loads a `UInt128` constant as
     itself. Below 2^127 both paths give the same value, so contracts that run today run the
     same. The executor wire carries the flag; the node and `aletheia-arno-exec` ship together.
  2. **Admission (class 0).** While the next block's version is below 4, a node admits no
     deploy of a package holding an integer constant of 2^127 or more and no call to a
     deployed contract holding one (`VM_VERIFY_FAILED`). Versions 1 to 3 have no
     contract-to-contract calls, so a direct call is the only way to reach such code. A node
     never proposes what it never admits, so honest proposers never build such a block.
  3. **Simulation (class 0).** `VM_INTERNAL` in a simulation is answered as
     `BLK_INVALID_TRANSACTION` instead of ending the chain thread. The overlay is discarded
     either way; storage faults outside the VM keep their codes.
  4. **Compiler.** A literal or named constant of 2^127 or more is refused with A5033 and a
     way to compute it instead.
  5. **Test.** `crates/arno/tests/verified_packages.rs` mutates every reference and ABS
     contract (each integer constant at each type edge, plus random constants, instruction
     bytes and register types) and runs every mutant the verifier accepts: none may reach
     `Trap::Internal` under version 4 rules. With item 1 reverted the test fails at once.

Consequences: items 2 to 4 ship in an ordinary release with a rolling restart; they change no
block, receipt or state hash, so a node restarted on the new release continues from its last
block. Under versions 1 to 3 a validator that does not run the release could still propose
such a call, so every validator should run it. Item 1 takes effect when version 4 is scheduled
by the Council, with the rest of version 4. The admission policy is inert from version 4 on.
Other `Trap::Internal` sites are interpreter assertions the verifier guarantees; the mutation
test is their regression guard, and the executor's watchdog path remains a fail-stop by design
(Section 28.1).
Protocol impact: Section 28 (`LOADK`) gains the version 4 rule. Change class 0 for items 2 to
4, class 3 for item 1.
