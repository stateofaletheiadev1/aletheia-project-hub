# Deployment

The live wallet runs as a Node server on our own machines: `../aletheia-node/deploy/own-servers/README.md`.

## Chrome extension

1. `npm run test:extension`, then `npm run build:extension -- --store`. This writes
   `build-extension/` and `aletheia-wallet-extension-<version>.zip`.
2. To try it: Chrome → `chrome://extensions` → Developer mode → Load unpacked → `build-extension/`.
3. To publish: upload the zip in the Chrome Web Store developer dashboard. Raise `version` in
   `package.json` for every upload.
4. After the first upload the store shows the extension's id. Put it in `PUBLIC_EXTENSION_IDS` and build and
   deploy the website again; until then the website does not find the store's version.

## Vercel (earlier)

1. Create a Vercel project with root `aletheia-wallet/`, framework SvelteKit, Node 22.
2. Production environment variables: see `.env.example` (all public). Leave `PUBLIC_MAINNET_SIGNING`
   unset until the protocol owner confirms the coin type and mnemonic rule.
3. Preview deployments should point at a test network (`PUBLIC_STABLECHAIN_NETWORK=devnet` and its RPC),
   never at mainnet with signing enabled.
4. Deploy: `vercel deploy --prod --yes` from `aletheia-wallet/` (builds on Vercel's Linux; a local
   Windows build skips the adapter because it needs symlinks).
5. Domain: add `wallet.mainnet.stateofaletheia.org` in the Vercel project, then at the DNS host a
   `CNAME wallet.mainnet → cname.vercel-dns.com` (confirm the target Vercel shows for the project). The
   domain is live only after Vercel reports it verified.
6. After deploy: check `/`, `/network`, `robots.txt`, `sitemap.xml`, response headers, and that the seal
   shows the live height.
