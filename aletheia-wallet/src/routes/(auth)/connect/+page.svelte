<script lang="ts">
  // Signing in to a website with this wallet (ADR-0007). The site is named before anything is asked,
  // the password is needed every time, and the answer goes to that site and nowhere else. In the
  // extension's window (ADR-0008) the answer goes to the tab that asked.
  import { onMount } from "svelte";
  import { page } from "$app/state";
  import CeremonyShell from "$lib/layouts/CeremonyShell.svelte";
  import Identifier from "$lib/components/data/Identifier.svelte";
  import PasswordField from "$lib/components/inputs/PasswordField.svelte";
  import Button from "$lib/components/inputs/Button.svelte";
  import InlineStatus from "$lib/components/feedback/InlineStatus.svelte";
  import RuledSkeleton from "$lib/components/feedback/RuledSkeleton.svelte";
  import { config } from "$lib/config";
  import { askExtension, findExtension, type Extension } from "$lib/connect/extension";
  import { answerAddress, connectQuery, parseSites, readConnectRequest } from "$lib/connect/request";
  import { session } from "$lib/state/session.svelte";
  import { prefs } from "$lib/state/prefs.svelte";
  import { signInMessage } from "$lib/wallet/signing/sign-in";

  const asked = readConnectRequest(page.url.searchParams, parseSites(__WALLET_CONFIG__.signInSites));
  const host = asked ? new URL(asked.request.site).host : "";

  let chosen = $state<number | null>(null);
  const account = $derived(session.accounts.find((a) => a.index === (chosen ?? prefs.activeAccount)) ?? session.active);
  let password = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);
  let wait = $state(0);
  let extension = $state<Extension | null>(null);
  /** The extension's own window has taken over. */
  let handed = $state(false);

  function tick() {
    wait = Math.ceil(session.throttleWait() / 1000);
  }
  onMount(() => {
    tick();
    const timer = setInterval(tick, 500);
    if (!config.extension) void findExtension().then((found) => (extension = found));
    return () => clearInterval(timer);
  });

  async function leave(address: string) {
    if (!config.extension) return location.replace(address);
    const tab = Number(page.url.searchParams.get("tab"));
    try {
      await chrome.tabs.update(tab, { url: address, active: true });
      window.close();
    } catch {
      error = "The tab that asked was closed. Go back to the website and try again.";
    }
  }
  async function approve(event: SubmitEvent) {
    event.preventDefault();
    if (!asked || !account || !password || wait > 0) return;
    busy = true;
    error = null;
    const index = account.index;
    const opened = await session.unlock(password);
    password = "";
    if (!opened.ok) {
      busy = false;
      error = opened.kind === "throttled" ? "Too many attempts. Wait for the countdown." : opened.message;
      return tick();
    }
    try {
      const answer = await session.signIn(asked.request, index);
      await leave(answerAddress(asked, answer));
    } catch {
      error = "The wallet could not sign. Nothing was sent.";
    } finally {
      // One approval, one signature: the keys leave memory again at once.
      await session.worker.terminate();
      session.phase = "locked";
      busy = false;
    }
  }
  async function useExtension() {
    if (!asked || !extension) return;
    handed = await askExtension(extension, { type: "sign-in", query: connectQuery(asked).toString() });
    if (!handed) error = "The extension did not answer. Use the wallet in this browser, or try again.";
  }
</script>

<svelte:head><title>Sign in · Aletheia Wallet</title></svelte:head>

<CeremonyShell>
  <section class="connect settle">
    {#if !asked}
      <p class="eyebrow">Sign in</p>
      <h1>This request cannot be answered</h1>
      <p class="lede">
        It is incomplete, or it comes from a website this wallet does not sign in to. Go back to the website and begin
        again there. Nothing was signed.
      </p>
    {:else}
      <p class="eyebrow">Sign in</p>
      <h1>Sign in to {asked.name}?</h1>
      <p class="lede">
        <strong class="host">{host}</strong> asks which account you hold. Your wallet answers with a signature. It moves no
        money and costs nothing.
      </p>

      {#if handed}
        <InlineStatus tone="pending" title="Continue in the extension">
          Its window is open. This page moves on by itself once you have approved.
        </InlineStatus>
      {:else}
        {#if extension?.wallet}
          <div class="actions">
            <Button variant={session.accounts.length ? "quiet" : "primary"} icon="external" onclick={useExtension}
              >Use the Chrome extension</Button
            >
          </div>
        {/if}
        {#if session.phase === "loading"}
          <RuledSkeleton rows={3} label="Looking for your wallet" />
        {:else if session.phase === "empty"}
          {#if !extension?.wallet}
            <InlineStatus tone="info" title="There is no wallet in this browser yet">
              Create one or restore yours. Then go back to {asked.name} and press the wallet button again.
            </InlineStatus>
            <div class="actions">
              <Button variant="primary" href="/create">Create a wallet</Button>
              <Button href="/import">Restore a wallet</Button>
            </div>
          {/if}
        {:else if account}
          <form onsubmit={approve} novalidate>
            {#if session.accounts.length > 1}
              <fieldset>
                <legend class="eyebrow">Account</legend>
                {#each session.accounts as a (a.index)}
                  <label class="account">
                    <input
                      type="radio"
                      name="account"
                      checked={a.index === account.index}
                      onchange={() => (chosen = a.index)}
                    />
                    <span class="name">{a.name}</span>
                    <Identifier value={a.address} label="Address of {a.name}" truncate copy={false} />
                  </label>
                {/each}
              </fieldset>
            {:else}
              <div class="who">
                <p class="eyebrow">{account.name}</p>
                <Identifier value={account.address} label="Address" truncate copy={false} />
              </div>
            {/if}
            <PasswordField label="Wallet password" bind:value={password} {error} autocomplete="current-password" />
            <div class="actions">
              <Button variant="primary" type="submit" icon="key" {busy} disabled={wait > 0 || !password}>
                {busy ? "Signing…" : wait > 0 ? `Try again in ${wait}s` : `Sign in to ${asked.name}`}
              </Button>
              <Button variant="plain" onclick={() => leave(answerAddress(asked, null))}>Cancel</Button>
            </div>
            <details>
              <summary>Show exactly what is signed</summary>
              <pre>{signInMessage(asked.request, account.address, session.network)}</pre>
            </details>
          </form>
        {/if}
        {#if error && session.phase === "empty"}<InlineStatus tone="rejected">{error}</InlineStatus>{/if}
      {/if}
    {/if}
  </section>
</CeremonyShell>

<style>
  .connect {
    display: grid;
    gap: var(--space-5);
    max-width: 560px;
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

  .host {
    color: var(--ink-heading);
    overflow-wrap: anywhere;
  }

  form {
    display: grid;
    gap: var(--space-5);
  }

  .who,
  .account {
    padding: var(--space-4) 0;
    border-top: var(--hairline) solid var(--rule-hairline);
    border-bottom: var(--hairline) solid var(--rule-hairline);
  }

  .who {
    display: grid;
    gap: var(--space-1);
  }

  fieldset {
    border: 0;
    padding: 0;
    margin: 0;
  }

  .account {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    gap: var(--space-3);
    align-items: center;
    min-height: var(--target-touch);
    cursor: pointer;
  }

  .account + .account {
    border-top: 0;
  }

  .name {
    font-weight: 600;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-4);
    align-items: center;
  }

  summary {
    cursor: pointer;
    color: var(--ink-secondary);
    font-size: var(--type-data);
    min-height: 24px;
  }

  pre {
    margin: var(--space-3) 0 0;
    padding: var(--space-4);
    background: var(--surface-sheet);
    border: var(--hairline) solid var(--rule-hairline);
    font-family: inherit;
    font-size: var(--type-micro);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
</style>
