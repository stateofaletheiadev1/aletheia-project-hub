// Builds the extension and the website for the tests, side by side, then runs them.
import { spawn } from "node:child_process";
import { SITE_OUT, TEST_ENV } from "./env.mjs";

const run = (args, env = {}) =>
  new Promise((done) => {
    const child = spawn(process.execPath, args, { stdio: "inherit", env: { ...process.env, ...env } });
    child.on("exit", (code) => done(code ?? 1));
  });
const built = await Promise.all([
  run(["scripts/build-extension.mjs"], TEST_ENV),
  run(["node_modules/vite/bin/vite.js", "build", "--logLevel", "warn"], {
    ...TEST_ENV,
    WALLET_TARGET: "node",
    KIT_OUT_DIR: ".svelte-kit-devnet",
    SITE_OUT,
  }),
]);
if (built.some((code) => code !== 0)) process.exit(1);
process.exit(
  await run([
    "node_modules/@playwright/test/cli.js",
    "test",
    "--config",
    "playwright.extension.config.ts",
    ...process.argv.slice(2),
  ]),
);
