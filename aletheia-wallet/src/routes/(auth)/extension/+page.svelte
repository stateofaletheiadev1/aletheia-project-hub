<script lang="ts">
  // The first page of the Chrome extension (ADR-0008) while it holds no wallet.
  import { goto } from "$app/navigation";
  import CeremonyShell from "$lib/layouts/CeremonyShell.svelte";
  import Button from "$lib/components/inputs/Button.svelte";
  import { config } from "$lib/config";
  import { session } from "$lib/state/session.svelte";

  $effect(() => {
    if (!config.extension) void goto("/", { replaceState: true });
    else if (session.phase === "locked") void goto("/unlock", { replaceState: true });
    else if (session.phase === "unlocked") void goto("/dashboard", { replaceState: true });
  });
</script>

<svelte:head><title>Aletheia Wallet</title></svelte:head>

<CeremonyShell>
  <section class="welcome settle">
    <p class="eyebrow">Private ledger</p>
    <h1>Your wallet, beside every page</h1>
    <div class="choice">
      <h2>I already use the wallet website</h2>
      <p>
        Open it, go to Security and choose “Add to the Chrome extension”. Your sealed wallet is copied here. The
        password stays the same.
      </p>
      <a class="site" href="{config.siteUrl}/settings/security" target="_blank" rel="noopener noreferrer"
        >Open the wallet website ↗</a
      >
    </div>
    <div class="choice">
      <h2>I have a recovery phrase</h2>
      <Button href="/import">Restore a wallet</Button>
    </div>
    <div class="choice">
      <h2>I am new here</h2>
      <Button variant="primary" href="/create">Create a wallet</Button>
    </div>
  </section>
</CeremonyShell>

<style>
  .welcome {
    display: grid;
    gap: var(--space-6);
    max-width: 480px;
  }

  h1 {
    font-size: var(--type-display);
    font-weight: var(--type-display-weight);
    letter-spacing: var(--type-display-track);
    line-height: var(--leading-tight);
  }

  h2 {
    font-size: 1rem;
    font-weight: 650;
  }

  .choice {
    display: grid;
    gap: var(--space-3);
    justify-items: start;
    padding-top: var(--space-5);
    border-top: var(--hairline) solid var(--rule-hairline);
  }

  .choice p {
    color: var(--ink-secondary);
  }

  .site {
    display: inline-flex;
    align-items: center;
    min-height: var(--target-touch);
    font-weight: 600;
  }
</style>
