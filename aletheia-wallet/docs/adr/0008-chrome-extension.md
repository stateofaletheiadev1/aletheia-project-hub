# ADR-0008: The wallet as a Chrome extension

Status: Accepted

**Context.** The wallet is a website. People also want it beside every page in Chrome, and it has to work
together with the website rather than become a second product.

**Decision.**

- The extension is the same pages, built by `scripts/build-extension.mjs` with a static adapter and opened in
  Chrome's side panel. There is one code base, one vault and one version number.
- The website and the extension keep their own sealed copy of the wallet. **Security → Add to the Chrome
  extension** hands the sealed copy over; the extension asks for its password before it keeps it. The phrase
  and keys are never sent.
- On `/connect` the website offers the extension when it is installed and holds a wallet. The extension
  approves in a window of its own and sends the original tab back to the service.
- It asks Chrome for the side panel and for storage only. It has no access to any website, no content scripts
  and injects nothing. Only the wallet's own website may write to it, and the extension checks each message
  again.
- Its content policy allows its own files and the three addresses of the node.

**Rejected.** An object such as `window.ethereum` in every page: it needs permission to read every website a
person visits, and no service needs it.

**Consequences.** Adding, renaming or removing an account in one copy does not change the other. The Chrome
Web Store gives the extension its own id, which must be added to `PUBLIC_EXTENSION_IDS` before the website can
find the store's version.
