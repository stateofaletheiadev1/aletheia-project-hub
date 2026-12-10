# Authorisation: node release 1756f06, protocol versions 3 and 4, and ABS contracts on Mainnet Beta

- Release: commit 1756f06 (aletheiad and aletheia-arno-exec built together).
- Network: Mainnet Beta, chain 7770.
- Authorised by: Emeka Iwuagwu, founder.
- Date: 2026-12-10.
- How given: in a Claude Code session, after being told that the contracts need protocol
  version 4, that version 3 must be scheduled with it, and that an activated version cannot be
  undone on this chain, in these words: "Install on mainnet Beta. and deploy the smart contracts".
- Recorded by: Claude (the agent carrying out the deployment), on the founder's instruction.

Scope:
1. Install the release on every Mainnet Beta validator, with the previous binaries kept for
   rollback; no genesis or configuration change.
2. The Council proposes ScheduleUpgrade for protocol versions 3 and 4 at one activation height,
   and executes both after the governance timelock.
3. After activation, deploy the ABS contracts in dependency order and verify each on chain.
   Mainnet Beta is the rehearsal; the final deployment is on the Mainnet validators.
