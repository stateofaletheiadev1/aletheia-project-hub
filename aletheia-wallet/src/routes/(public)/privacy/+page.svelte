<script lang="ts">
  import Editorial from "$lib/layouts/Editorial.svelte";
  import { config } from "$lib/config";
</script>

<Editorial
  eyebrow="Privacy · 2 January 2027"
  title="What stays with you, and what does not"
  lede="This is the privacy policy of Aletheia Wallet, both the website and the Chrome extension. There is no account to open with us, no advertising and no analytics."
  sections={[
    { id: "device", label: "On your device" },
    { id: "network", label: "To the network" },
    { id: "signing-in", label: "Signing in" },
    { id: "extension", label: "The extension" },
    { id: "use", label: "Use and sharing" },
    { id: "removing", label: "Removing it" },
  ]}
>
  <section id="device">
    <h2>What stays on your device</h2>
    <p>Your browser keeps these, and the wallet sends none of them to us:</p>
    <ul>
      <li>Your recovery phrase, encrypted with your password. We never receive the phrase, a key or the password.</li>
      <li>Your address book and your settings.</li>
      <li>A list of the transfers this wallet has seen.</li>
    </ul>
  </section>
  <section id="network">
    <h2>What goes to the network</h2>
    <p>
      To show balances and history, and to send a transfer, the wallet talks over an encrypted connection to
      AletheiaChain's servers at <strong>{new URL(config.rpcUrl).host}</strong>. They receive your account addresses and
      the transfers you sign. Those servers are run by the Sovereign Covenant State of Aletheia.
    </p>
    <p>
      The servers of the wallet and the network also record each request: your internet address, the time, what was
      asked for, which can include an account address, and the kind of browser. This protects them from misuse and helps
      to find faults. The records are deleted after about 14 days.
    </p>
    <p>
      A transfer is written to a public ledger. Its addresses, amount, fee and memo can be read by anybody and can never
      be deleted. Do not put personal information in a memo.
    </p>
  </section>
  <section id="signing-in">
    <h2>When you sign in to a service</h2>
    <p>
      If you use the wallet to sign in to a service of Aletheia, such as e-Residency, that service receives your
      account's public key and a signature, and only after you agree. What the service does with them is in its own
      privacy policy.
    </p>
  </section>
  <section id="extension">
    <h2>The Chrome extension</h2>
    <p>
      The extension asks Chrome for two permissions: to open in the side panel, and to store data on your device. It
      cannot read the pages you visit or your browsing history. Only the wallet's own website can send it a message. If
      you choose “Add to the Chrome extension”, your encrypted wallet is copied from the website to the extension inside
      your browser.
    </p>
  </section>
  <section id="use">
    <h2>How information is used and shared</h2>
    <p>
      We use what the servers receive only to run the wallet and the network and to keep them safe. We do not sell it,
      use it for advertising or use it to judge anybody's credit. The servers are hosted by Amazon Web Services in
      Stockholm, Sweden. We share information with others only when the law requires it.
    </p>
    <p>
      The use of information received from Google APIs will adhere to the Chrome Web Store User Data Policy, including
      the Limited Use requirements.
    </p>
  </section>
  <section id="removing">
    <h2>Removing your data</h2>
    <p>
      Removing the extension deletes everything it stored. For the website, clear the data of this site in your browser.
      Keep your recovery phrase first: without it nobody can restore the wallet, and we cannot either.
    </p>
    <p>Questions: <a href="mailto:info@stateofaletheia.org">info@stateofaletheia.org</a>.</p>
  </section>
</Editorial>
