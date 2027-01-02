# ADR-0007: Signing in to Aletheia's services with the wallet

Status: Accepted

**Context.** People who hold a wallet should be able to sign in to e-Residency, and through it to
e-Business, without another password. The service must learn which account they hold and nothing more.

**Decision.**

- The service sends the browser to `/connect?site&nonce&issued&back`. The wallet shows who asks, asks for
  the wallet password, and signs. The browser goes back to `site + back` with the nonce, the public key and
  the signature, or with `cancelled=1`.
- What is signed is a short text that the page can show in full: the site, the account, the network, the
  nonce and the time. It is hashed under its own domain tag, `ALETHEIA/SIGNIN/v1`, so a sign-in can never
  be read as a transfer, nor a transfer as a sign-in.
- Only the sites in `PUBLIC_SIGN_IN_SITES` are answered. The answer goes only to the site named in the
  signed text, at a plain path. A copied request therefore gives another website nothing.
- The password is asked every time, also when the wallet is open. The key is used inside the worker, as for
  a transfer.
- The service makes the nonce, ties it to the browser with a cookie, accepts it once and for a few minutes,
  and checks the answer with `verifySignIn` from `@aletheia/aletheiachain` 0.2.0. The same fixed example is
  tested in the SDK and here.

**Consequences.** Signing in costs nothing and writes nothing to the ledger. The address becomes known to the
service, which is the purpose. A new service needs a line of configuration and a new build of the wallet.
