<script lang="ts">
  // The extension receives the sealed wallet of the website (ADR-0008). The password proves that the
  // person here owns it; only then is it kept.
  import { onMount } from "svelte";
  import { goto } from "$app/navigation";
  import CeremonyShell from "$lib/layouts/CeremonyShell.svelte";
  import Identifier from "$lib/components/data/Identifier.svelte";
  import PasswordField from "$lib/components/inputs/PasswordField.svelte";
  import Button from "$lib/components/inputs/Button.svelte";
  import InlineStatus from "$lib/components/feedback/InlineStatus.svelte";
  import { config } from "$lib/config";
  import { WAITING_KEYSTORE } from "$lib/connect/messages";
  import { session } from "$lib/state/session.svelte";
  import { parseKeystore, type Keystore } from "$lib/wallet/keystore/keystore";
  import { WalletWorkerError } from "$lib/wallet/worker/client";

  let keystore = $state.raw<Keystore | null>(null);
  let looked = $state(false);
  let password = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);
  let done = $state(false);

  const address = $derived(
    !keystore ? null : keystore.version === 2 ? (keystore.accounts[0]?.address ?? null) : keystore.address,
  );
  /** Another wallet is never overwritten: its phrase may not be written down. */
  const another = $derived(!done && session.accounts.length > 0 && session.accounts[0]?.address !== address);

  onMount(async () => {
    if (!config.extension) return goto("/", { replaceState: true });
    try {
      const { [WAITING_KEYSTORE]: text } = await chrome.storage.session.get<Record<string, string>>(WAITING_KEYSTORE);
      if (text) keystore = parseKeystore(JSON.parse(text));
    } catch {
      keystore = null;
    }
    looked = true;
  });

  async function add(event: SubmitEvent) {
    event.preventDefault();
    if (!keystore || !password || another) return;
    busy = true;
    error = null;
    try {
      const created = await session.worker.request({
        op: "importKeystore",
        file: keystore,
        password,
        network: session.network,
      });
      await session.adoptCreated(created);
      await chrome.storage.session.remove(WAITING_KEYSTORE);
      done = true;
    } catch (e) {
      error =
        e instanceof WalletWorkerError && e.kind === "wrong-password"
          ? "That password does not open this wallet."
          : "The wallet could not be added. Nothing was stored.";
    } finally {
      password = "";
      busy = false;
    }
  }
</script>

<svelte:head><title>Add your wallet · Aletheia Wallet</title></svelte:head>

<CeremonyShell>
  <section class="add settle">
    <p class="eyebrow">Chrome extension</p>
    {#if done}
      <h1>Your wallet is here too</h1>
      <p class="lede">
        The extension and the website now hold the same accounts. Click the arms in Chrome’s toolbar to open the wallet
        beside any page.
      </p>
      <div><Button variant="primary" onclick={() => window.close()}>Close this window</Button></div>
    {:else if !looked}
      <h1>Add your wallet</h1>
    {:else if !keystore || !address}
      <h1>Nothing is waiting</h1>
      <p class="lede">On the wallet website, open Security and choose “Add to the Chrome extension” again.</p>
    {:else if another}
      <h1>This extension holds another wallet</h1>
      <InlineStatus tone="rejected" title="Nothing was changed">
        Remove that wallet first, in the extension under Security. Make sure its recovery phrase is written down.
      </InlineStatus>
    {:else}
      <h1>Add your wallet to the extension?</h1>
      <p class="lede">The wallet website sent a sealed copy of this wallet. Enter the same password to open it here.</p>
      <div class="who"><Identifier value={address} label="Address" truncate copy={false} /></div>
      <form onsubmit={add} novalidate>
        <PasswordField label="Wallet password" bind:value={password} {error} />
        <Button variant="primary" type="submit" icon="plus" {busy} disabled={!password}
          >{busy ? "Opening…" : "Add this wallet"}</Button
        >
      </form>
    {/if}
  </section>
</CeremonyShell>

<style>
  .add,
  form {
    display: grid;
    gap: var(--space-5);
  }

  .add {
    max-width: 480px;
  }

  h1 {
    font-size: var(--type-display);
    font-weight: var(--type-display-weight);
    letter-spacing: var(--type-display-track);
    line-height: var(--leading-tight);
  }

  .lede {
    color: var(--ink-secondary);
  }

  .who {
    padding: var(--space-4) 0;
    border-top: var(--hairline) solid var(--rule-hairline);
    border-bottom: var(--hairline) solid var(--rule-hairline);
  }
</style>
