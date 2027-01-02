// Builds the Chrome extension (ADR-0008) from the same pages as the website.
//   node scripts/build-extension.mjs          build-extension/, to load from a folder in Chrome
//   node scripts/build-extension.mjs --store  the same, and aletheia-wallet-extension-<version>.zip for the Chrome Web Store
import { spawnSync } from "node:child_process";
import { copyFileSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { build } from "esbuild";

const OUT = process.env.EXTENSION_OUT ?? "build-extension";
const store = process.argv.includes("--store");
// Set before wallet.config.js is read. Signing is on, as on the website (owner's decision, 2026-11-12).
process.env.WALLET_TARGET = "extension";
process.env.PUBLIC_MAINNET_SIGNING ??= "enabled";
const { walletConfig } = await import("../wallet.config.js");
const { manifest } = await import("../extension/manifest.mjs");
const { version } = JSON.parse(readFileSync("package.json", "utf8"));

rmSync(OUT, { recursive: true, force: true });
const made = spawnSync(process.execPath, ["node_modules/vite/bin/vite.js", "build", "--logLevel", "warn"], {
  stdio: "inherit",
  env: { ...process.env, KIT_OUT_DIR: ".svelte-kit-extension" },
});
if (made.status !== 0) process.exit(made.status ?? 1);

// Chrome runs no script that stands inside a page, so the router's start moves to a file of its own.
// The page's policy is in the manifest.
let html = readFileSync(join(OUT, "index.html"), "utf8");
const inline = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)];
if (inline.length !== 1) throw new Error(`expected one inline script in index.html, found ${inline.length}`);
writeFileSync(join(OUT, "start.js"), inline[0][1]);
html = html
  .replace(inline[0][0], () => '<script src="/start.js"></script>')
  .replace(/<meta http-equiv="content-security-policy"[^>]*>/i, "")
  .replace(/<link rel="manifest"[^>]*>/, "")
  .replace('<script src="/theme-boot.js">', '<script src="/boot.js"></script>\n    <script src="/theme-boot.js">');
if (!html.includes("/boot.js")) throw new Error("boot.js was not added to index.html");
if (/<script(?![^>]*\bsrc=)/.test(html)) throw new Error("an inline script is left in index.html");
writeFileSync(join(OUT, "index.html"), html);
copyFileSync("extension/boot.js", join(OUT, "boot.js"));
for (const unused of ["manifest.webmanifest", "og.png", "apple-touch-icon.png"])
  rmSync(join(OUT, unused), { force: true });

await build({
  entryPoints: ["extension/background.ts"],
  outfile: join(OUT, "background.js"),
  bundle: true,
  format: "esm",
  target: "chrome116",
  minify: true,
  alias: { $lib: "./src/lib" },
  define: { __WALLET_CONFIG__: JSON.stringify(walletConfig) },
  logLevel: "warning",
});
writeFileSync(
  join(OUT, "manifest.json"),
  `${JSON.stringify(manifest({ version, config: walletConfig, store }), null, 2)}\n`,
);

const refused = readdirSync(OUT).filter((name) => name.startsWith("_") || name.startsWith("."));
if (refused.length) throw new Error(`Chrome refuses these names: ${refused.join(", ")}`);
console.log(`${OUT}/ is version ${version}${store ? " for the store" : ""}, signing in to ${walletConfig.signInSites}`);

if (store) {
  const zip = `aletheia-wallet-extension-${version}.zip`;
  rmSync(zip, { force: true });
  // Windows has a tar that writes zip files; elsewhere there is zip itself.
  const windows = process.platform === "win32";
  const names = readdirSync(OUT);
  const packed = windows
    ? spawnSync(`${process.env.SystemRoot}\\System32\\tar.exe`, ["-a", "-c", "-f", zip, "-C", OUT, ...names])
    : spawnSync("zip", ["-q", "-r", `../${zip}`, ...names], { cwd: OUT });
  if (packed.status !== 0) throw new Error(`the zip file could not be written: ${packed.stderr}`);
  console.log(`${zip} is ready to upload`);
}
