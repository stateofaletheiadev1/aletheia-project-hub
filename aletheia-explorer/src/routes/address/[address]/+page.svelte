<script lang="ts">
  import BackLink from "$lib/components/BackLink.svelte";
  import Hash from "$lib/components/Hash.svelte";
  import TxRow from "$lib/components/TxRow.svelte";
  import ProofCheck from "$lib/components/ProofCheck.svelte";
  import Icon from "$lib/components/Icon.svelte";
  import Ident from "$lib/components/Ident.svelte";
  import Overview from "$lib/components/Overview.svelte";
  import Row from "$lib/components/Row.svelte";
  import { useLive } from "$lib/context";
  import { amountText, grouped } from "$lib/format/display";

  let { data } = $props();
  const live = useLive();
  const address = $derived(data.account.address);
  // The first page keeps following the chain while it is open: new transfers join the top.
  const history = $derived.by(() => {
    if (data.paged) return data.history;
    const seen = new Set(data.history.map((t) => t.txId));
    const fresh = live.txs.filter((t) => (t.sender === address || t.recipient === address) && !seen.has(t.txId));
    return data.complete ? [...fresh, ...data.history] : live.txs.length > 0 ? live.txs.filter((t) => t.sender === address || t.recipient === address) : data.history;
  });
  const names: Record<string, string> = { AEY: "Aletheian Guilder", ALnT: "Aletheia Talent" };
</script>

<svelte:head><title>{data.contract ? "Contract" : "Address"} {address.slice(0, 12)}… · Aletheia Explorer</title></svelte:head>

<BackLink href="/transactions" label="All transactions" />

<section class="head container">
  <p class="eyebrow">{data.contract ? "Address · Arno contract" : "Address"}</p>
  <h1>{data.contract ? (data.contract.name ?? "Contract") : "Account"}</h1>
  <div class="id"><Hash value={address} /></div>
  <p class="lede">
    {#if data.contract}
      Arno {data.contract.arnoVersion} contract{#if data.deployment}, deployed in block <a class="link num" href="/blocks/{data.deployment.height}">{grouped(data.deployment.height)}</a>{/if}
    {:else if data.account.exists}
      Active account · {grouped(data.account.nonce)} {data.account.nonce === 1 ? "transaction" : "transactions"} sent
    {:else}
      No transactions sent yet. The address can still receive.
    {/if}
  </p>
</section>

<section class="container balances">
  {#each data.balances as balance (balance.asset)}
    {@const available = amountText(balance.available, balance.asset)}
    {@const locked = amountText(balance.locked, balance.asset)}
    <article class="panel balance">
      <div class="top">
        <span class="plate"><Icon name="vault" size={18} /></span>
        <div>
          <span class="label">{names[balance.asset] ?? balance.asset}</span>
          <p class="figure num" title="{available.exact} {balance.asset}">{available.text}<span class="asset">{balance.asset}</span></p>
        </div>
      </div>
      <p class="sub num">
        {#if balance.locked !== "0"}Locked {locked.text} {balance.asset} · {/if}At block {grouped(balance.height)}
      </p>
      {#if balance.asset === "AEY" || balance.asset === "ALnT"}
        <ProofCheck {address} asset={balance.asset} shown={balance.available} />
      {/if}
    </article>
  {/each}
</section>

{#if data.contract}
  {@const contract = data.contract}
  {@const entries = contract.routines.filter((r) => r.kind === "entry")}
  {@const views = contract.routines.filter((r) => r.kind === "view")}
  <section class="container">
    <article class="panel activity">
      <header>
        <h2>Contract</h2>
        <span class="note">The deployed package, read from finalized state</span>
      </header>
      <Overview>
        {#if contract.name}
          <Row label="Code" hint="The Aletheia Blockchain Standard this code implements, recognised by its code hash.">{contract.name}</Row>
        {/if}
        <Row label="Code Hash" hint="BLAKE3 hash of the verified package. The same package always has the same code hash.">
          <span class="mono wrap">{contract.codeHash}</span>
        </Row>
        <Row label="Deployer" hint="The account that signed the deploy transaction.">
          <a class="link" href="/address/{encodeURIComponent(contract.deployer)}"><Ident value={contract.deployer} full /></a>
        </Row>
        {#if data.deployment}
          <Row label="Deploy Transaction" hint="The transaction that created this contract.">
            <a class="link" href="/tx/{encodeURIComponent(data.deployment.txId)}"><Ident value={data.deployment.txId} /></a>
          </Row>
        {/if}
        <Row label="Arno Version" hint="The language version the package was compiled for.">{contract.arnoVersion}</Row>
        <Row label="Code Size" hint="Size of the deployed package."><span class="num">{grouped(contract.codeBytes)} bytes</span></Row>
        <hr />
        <Row label="Entry Routines" hint="Routines a transaction can call to change the contract's state.">
          <span class="routines">{#each entries as r (r.name)}<code>{r.name}</code>{:else}<span class="faint">None</span>{/each}</span>
        </Row>
        <Row label="View Routines" hint="Routines that only read the contract's storage.">
          <span class="routines">{#each views as r (r.name)}<code>{r.name}</code>{:else}<span class="faint">None</span>{/each}</span>
        </Row>
      </Overview>
    </article>
  </section>

  <section class="container">
    <article class="panel activity">
      <header>
        <h2>Events</h2>
        <span class="note">Every event this contract has emitted, newest first</span>
      </header>
      <div class="list">
        {#each data.emitted as event (`${event.txId}:${event.eventType}`)}
          <a class="event" href="/tx/{encodeURIComponent(event.txId)}?tab=logs">
            <span class="mono">{event.eventType.slice(0, 16)}…</span>
            <span class="faint">{event.topics} {event.topics === 1 ? "topic" : "topics"}</span>
            <span class="num">Block {grouped(event.height)}</span>
          </a>
        {:else}
          <p class="empty">No events emitted yet.</p>
        {/each}
      </div>
      {#if data.next}
        <a class="more" href="?before={encodeURIComponent(data.next)}" data-sveltekit-noscroll>Older events</a>
      {/if}
    </article>
  </section>
{:else}
<section class="container">
  <article class="panel activity">
    <header>
      <h2>{data.complete ? "Transactions" : "Recent activity"}</h2>
      <span class="note">{data.complete ? "Every finalized transaction, newest first" : "Seen by this explorer in the latest blocks"}</span>
    </header>
    <div class="list">
      {#each history as tx (tx.txId)}
        <TxRow {tx} fresh={live.fresh.has(tx.txId)} />
      {:else}
        <p class="empty">{data.complete ? "No transactions from or to this address yet." : "No transfers from or to this address in the latest blocks."}</p>
      {/each}
    </div>
    {#if data.next}
      <a class="more" href="?before={encodeURIComponent(data.next)}" data-sveltekit-noscroll>Older transactions</a>
    {/if}
  </article>
</section>
{/if}

<style>
  .wrap {
    overflow-wrap: anywhere;
    font-size: var(--fs-sm);
  }
  .faint {
    color: var(--text-faint);
  }
  .link {
    color: var(--brand-gold-bright);
  }
  .routines {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }
  .routines code {
    padding: 0.15rem 0.5rem;
    font-size: var(--fs-xs);
    border: 1px solid rgb(196 154 78 / 0.3);
    border-radius: 0.4rem;
  }
  .event {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    gap: 1rem;
    align-items: center;
    padding: 0.7rem 0.9rem;
    font-size: var(--fs-sm);
    border: 1px solid rgb(255 255 255 / 0.07);
    border-radius: 0.6rem;
  }
  .head {
    padding-top: 0.9rem;
    padding-bottom: 1.75rem;
  }
  .eyebrow {
    display: inline-flex;
    align-items: center;
    margin-bottom: 0.8rem;
    font-size: var(--fs-2xs);
    font-weight: 800;
    letter-spacing: 0.16em;
    text-transform: uppercase;
    color: var(--brand-gold-bright);
  }
  h1 {
    font-size: var(--fs-2xl);
    font-weight: 800;
    letter-spacing: -0.035em;
    line-height: 1.1;
  }
  .id {
    margin-top: 0.6rem;
  }
  .lede {
    margin-top: 0.6rem;
    font-size: var(--fs-sm);
    color: var(--text-soft);
  }
  .balances {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(18rem, 1fr));
    gap: 1rem;
  }
  .balance {
    padding: 1.3rem 1.4rem;
  }
  .top {
    display: flex;
    gap: 1rem;
    align-items: center;
  }
  .plate {
    display: grid;
    place-items: center;
    width: 2.875rem;
    height: 2.875rem;
    flex: none;
    border-radius: 0.75rem;
    color: var(--brand-gold-bright);
    background: linear-gradient(160deg, var(--brand-navy), var(--brand-navy-deep));
    border: 1px solid rgb(196 154 78 / 0.6);
  }
  .figure {
    margin-top: 0.2rem;
    font-size: var(--fs-xl);
    font-weight: 800;
    letter-spacing: -0.03em;
    line-height: 1.1;
  }
  .asset {
    margin-left: 0.45rem;
    font-size: var(--fs-xs);
    font-weight: 800;
    letter-spacing: 0.05em;
    color: var(--gold);
  }
  .sub {
    margin-top: 0.9rem;
    padding-top: 0.75rem;
    border-top: 1px solid rgb(255 255 255 / 0.07);
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }
  .activity {
    margin-top: 1.25rem;
    padding: 1.25rem;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
    padding: 0.25rem 0.25rem 1rem;
    margin-bottom: 1rem;
    border-bottom: 1px solid rgb(196 154 78 / 0.28);
  }
  h2 {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    font-size: var(--fs-md);
    font-weight: 800;
  }
  .note {
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }
  .list {
    display: grid;
    gap: 0.625rem;
  }
  .more {
    display: inline-block;
    margin-top: 1rem;
    font-size: var(--fs-sm);
    font-weight: 700;
    color: var(--brand-gold-bright);
  }
  .empty {
    padding: 2rem 1rem;
    text-align: center;
    font-size: var(--fs-sm);
    color: var(--text-faint);
  }
</style>
