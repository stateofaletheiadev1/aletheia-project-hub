# ADR-084: a vault is set to empty only once
Status: Accepted
Date: 2027-01-01
Context: `safe = Vault.Empty;` compiles to `VEMPTY`, which writes a zero balance into the
vault's storage slot. Nothing looked at where it stands. In a public function it zeroes a vault
that holds coins: the transaction succeeds, no coin moves, and the coins stay at the contract's
address, where only a vault balance can release them. They are lost for ever, although coins
are linear in Arno and the linear checker refuses every other way of dropping them. The
verifier accepts the same code in a hand-built package. Every reference contract, example and
ABS contract uses `Vault.Empty` only in its constructor.

The rule wanted: `VEMPTY` only in the constructor, never in a loop, and never after something
may have been paid into that vault (directly, in a function the constructor calls, or in a
`reentrant` function another contract can call back into).

Options considered:
  A. Put the rule in the verifier. This changes which deploys succeed, so it is class 3, and
     version 4 is authorised for Mainnet already: nodes of two releases would disagree on a
     block holding such a deploy. The worker also verifies every deployed package before it
     runs it, so a contract already on chain would become `Trap::Internal`, a fail-stop.
  B. Make `VEMPTY` trap on a vault that holds coins, in a later protocol version. Right as
     the last line of defence, but it waits for an activation and does nothing until then.
  C. Refuse the source in the compiler and the package in node admission now.
Decision: C, with B or the deploy rule to join the next protocol version as an open item.
  1. **Compiler.** A2015 refuses `Vault.Empty` outside the constructor, A2016 refuses it in the
     constructor where the vault may already hold coins (`crates/arno/src/vaults.rs`).
  2. **Package check.** `aletheia_vm::vaults_start_empty` applies the same rule to bytecode. It
     is not part of `verify_with`. `arno compile` runs it on its own output, `aletheia-cli
     contract deploy` refuses on it, and `arno inspect` prints a warning.
  3. **Admission (class 0).** Under every protocol version a node admits no deploy of a package
     that breaks the rule (`VM_VERIFY_FAILED`), so it never proposes one. Calls to contracts
     already on chain are admitted: one may be the only way to take coins out of another vault.

Consequences: no opcode, package byte, gas charge, block, receipt or state hash changes, and
the golden hashes are as they were. A validator on an older release can still propose such a
deploy; the block is valid and every node executes it. Until the next protocol version the
chain itself therefore does not refuse these contracts. The rule reads code in order, so it also
refuses a reset in one branch after a deposit in another; no contract needs that. A contract
already deployed with the fault keeps it, and its users should withdraw with its own functions.
Protocol impact: none now. Change class 0. Enforcing the rule in consensus is class 3 and needs
its own decision and activation.
