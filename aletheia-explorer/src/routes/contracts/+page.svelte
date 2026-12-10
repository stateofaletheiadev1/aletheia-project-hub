<script lang="ts">
  import CodeBlock from "$lib/components/CodeBlock.svelte";
  import Facts from "$lib/components/Facts.svelte";
  import Flow from "$lib/components/Flow.svelte";
  import Topic from "$lib/components/Topic.svelte";
  import TopicHero from "$lib/components/TopicHero.svelte";
  import Ident from "$lib/components/Ident.svelte";
  import { ESCROW_ARNO } from "$lib/docs/escrow";
  import { grouped } from "$lib/format/display";

  let { data } = $props();
</script>

<svelte:head>
  <title>Arno Contracts · Aletheia Explorer</title>
  <meta name="description" content="Arno, the contract language of AletheiaChain: readable code, money that cannot be copied or lost, declared effects and metered execution." />
</svelte:head>

<TopicHero
  eyebrow="Assets & Payments"
  title="Arno Contracts"
  lede="Arno is AletheiaChain's own contract language, written to read like plain English with the shape of Java. It is built for public money: coins in an Arno contract can be moved but never copied or silently lost, and every contract states up front what it is allowed to do."
  keys={[
    { icon: "shield", label: "Money safety", value: "Coins move; they never duplicate" },
    { icon: "layers", label: "Effects", value: "Declared on every function" },
    { icon: "activity", label: "Execution", value: "Metered in execution units" },
  ]}
/>

{#if data.deployed}
  <section class="container">
    <article class="panel deployed" id="deployed">
      <header>
        <h2>Deployed contracts</h2>
        <span class="note">Every contract on this network, newest first</span>
      </header>
      {#if data.deployed.length > 0}
        <div class="table" role="table" aria-label="Deployed contracts">
          <div class="tr th" role="row">
            <span role="columnheader">Contract</span>
            <span role="columnheader">Address</span>
            <span role="columnheader">Block</span>
            <span role="columnheader">Deploy transaction</span>
          </div>
          {#each data.deployed as c (c.address)}
            <div class="tr" role="row">
              <span role="cell" class="name">{c.name ?? "Arno contract"}</span>
              <span role="cell"><a class="link" href="/address/{encodeURIComponent(c.address)}"><Ident value={c.address} head={6} tail={4} /></a></span>
              <span role="cell"><a class="link num" href="/blocks/{c.height}">{grouped(c.height)}</a></span>
              <span role="cell"><a class="link" href="/tx/{encodeURIComponent(c.txId)}"><Ident value={c.txId} head={6} tail={4} /></a></span>
            </div>
          {/each}
        </div>
        {#if data.next}
          <a class="more" href="?before={encodeURIComponent(data.next)}#deployed" data-sveltekit-noscroll>Older contracts</a>
        {/if}
      {:else}
        <p class="empty">No contracts deployed yet.</p>
      {/if}
    </article>
  </section>
{/if}

<div class="container grid">
  <Topic n={1} title="Why a new language">
    <Facts
      columns={1}
      items={[
        ["Coins are things, not numbers", "A value of type Coins must be used exactly once: deposited, transferred or returned. Forgetting coins, or spending them twice, is a compile error, not a runtime surprise."],
        ["Effects are stated", "Each function declares what it does: changes storage, receives coins, sends coins, emits events. The compiler refuses code that does more than it declares."],
        ["Readable rules", "Checks read as sentences: require state is Funded otherwise WrongPhase. Errors carry the message a user will see."],
      ]}
    />
  </Topic>

  <Topic n={2} title="From source to chain">
    <Flow
      steps={[
        { name: "Written", text: "The contract is written in Arno." },
        { name: "Compiled", text: "The compiler checks types, coins and effects, then emits bytecode." },
        { name: "Verified", text: "The chain verifies the bytecode again before accepting it." },
        { name: "Deployed", text: "A deploy transaction installs it at its own address.", tone: "ok" },
      ]}
    />
    <p>
      A contract runs only when a transaction calls one of its public functions. It runs in a sandbox, metered in execution
      units: when the units run out, it stops at exactly that point and everything it did is undone, except the fee.
    </p>
  </Topic>

  <Topic n={3} title="An example: escrow" wide>
    <p>
      This contract holds AEY for a buyer until an arbiter releases it to the seller, or refunds the buyer after a deadline. It is one
      of the reference contracts the Arno compiler is tested against. Note how the deposit is <strong>moved</strong> into the vault and
      can never be touched again, and how each function lists its effects.
    </p>
    <CodeBlock label="escrow.arno" lang="arno" code={ESCROW_ARNO} />
  </Topic>

  <Topic n={4} title="On the ledger" wide>
    <Facts
      columns={2}
      items={[
        ["Deploy", "A contract-deploy transaction carries the verified package and may attach coins; the contract receives its own address."],
        ["Call", "A contract-call transaction names the contract, the function and its arguments, and may attach coins."],
        ["Events", "Contracts emit typed events that appear in the receipt of the calling transaction, under the Logs tab."],
        ["Views", "Functions marked view only read the contract's storage; they can never change it, move coins or emit events."],
      ]}
    />
  </Topic>
</div>

<style>
  .deployed {
    margin-bottom: 1.25rem;
    padding: 1.25rem;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
    padding: 0.25rem 0.25rem 1rem;
    margin-bottom: 0.5rem;
    border-bottom: 1px solid rgb(196 154 78 / 0.28);
  }
  h2 {
    font-size: var(--fs-md);
    font-weight: 800;
  }
  .note {
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }
  .tr {
    display: grid;
    grid-template-columns: minmax(12rem, 1.4fr) 1fr 0.6fr 1fr;
    gap: 1rem;
    align-items: center;
    padding: 0.7rem 0.25rem;
    font-size: var(--fs-sm);
    border-bottom: 1px solid rgb(255 255 255 / 0.06);
  }
  .th {
    font-size: var(--fs-2xs);
    font-weight: 800;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--text-faint);
  }
  .name {
    font-weight: 700;
  }
  .link {
    color: var(--brand-gold-bright);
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
  @media (max-width: 48rem) {
    .tr {
      grid-template-columns: 1fr 1fr;
    }
  }
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 1.25rem;
  }
  @media (max-width: 64rem) {
    .grid {
      grid-template-columns: 1fr;
    }
  }
</style>
