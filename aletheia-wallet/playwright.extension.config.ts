// The Chrome extension and the website together, in a real Chromium (ADR-0007, ADR-0008). Needs no node:
// signing in writes nothing to the ledger. Build the extension first: `npm run test:extension` does both.
import { defineConfig } from "@playwright/test";
import { SITE, SITE_OUT } from "./tests/extension/env.mjs";

export default defineConfig({
  testDir: "tests/extension",
  timeout: 75_000,
  expect: { timeout: 10_000 },
  workers: 2,
  fullyParallel: true,
  reporter: [["list"]],
  use: { screenshot: "only-on-failure" },
  // The website as our own server runs it, not the development server, which reloads pages when it likes.
  webServer: {
    command: `node ${SITE_OUT}/index.js`,
    url: SITE,
    reuseExistingServer: false,
    timeout: 30_000,
    env: { HOST: "127.0.0.1", PORT: new URL(SITE).port, ORIGIN: SITE },
  },
});
