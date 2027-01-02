import { sveltekit } from "@sveltejs/kit/vite";
import { defineConfig } from "vitest/config";
import { walletConfig } from "./wallet.config.js";

export default defineConfig({
  plugins: [sveltekit()],
  // The devnet dev server (KIT_OUT_DIR set) keeps its own dependency cache; sharing one with the
  // main dev server makes each re-optimise the other's copy of Svelte mid-session.
  cacheDir: process.env.KIT_OUT_DIR ? "node_modules/.vite-devnet" : "node_modules/.vite",
  define: { __WALLET_CONFIG__: JSON.stringify(walletConfig) },
  worker: { format: "es" },
  build: { target: "es2022", sourcemap: false },
  server: {
    port: 5180,
    strictPort: true,
    // Development and tests only: a local aletheiad sends no CORS headers (production nginx does),
    // so the dev server forwards /__devnet/* to it. Never part of a build.
    proxy: process.env.DEVNET_PROXY
      ? {
          "/__devnet": {
            target: process.env.DEVNET_PROXY,
            ws: true,
            rewrite: (path) => path.replace(/^\/__devnet/, ""),
          },
        }
      : {},
  },
  preview: { port: 4180, strictPort: true },
  test: {
    include: ["tests/unit/**/*.test.ts"],
    environment: "node",
    coverage: {
      provider: "v8",
      include: [
        "src/lib/wallet/**",
        "src/lib/stablechain/**",
        "src/lib/formatting/**",
        "src/lib/validation/**",
        "src/lib/security/**",
      ],
      exclude: ["**/*.svelte", "**/worker/wallet.worker.ts", "**/worker/client.ts", "**/*.svelte.ts"],
      thresholds: { lines: 95, branches: 90, functions: 95, statements: 95 },
    },
  },
});
