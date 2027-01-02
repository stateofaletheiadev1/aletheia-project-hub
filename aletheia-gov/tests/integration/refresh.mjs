/**
 * The public pages are kept for a day, so this checks what must not wait: a publication and a
 * withdrawal show on the next visit, and a page made while the database was down is made again
 * after a minute. Against a real, throwaway AletheiaDB.
 *
 *   ALETHEIADB_URL=aletheiadb://probe:probe@127.0.0.1:59999/probe DATA_ENCRYPTION_MASTER_KEY=<any key> npm run build
 *   node tests/integration/refresh.mjs
 *   (the address answers nobody: the build makes the pages as if the database were down)
 *   (ALETHEIADB_BIN defaults to ../aletheia-db/target/release/aletheiadb)
 */
import { execFileSync, spawn } from "node:child_process";
import { createHash, createHmac, randomBytes } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "../..");
const bin = process.env.ALETHEIADB_BIN ?? path.resolve(root, "../aletheia-db/target/release/aletheiadb");
const DB = "http://127.0.0.1:7797";
const SITE = "http://127.0.0.1:3297";
const HMAC = randomBytes(24).toString("hex");
let failures = 0;
const check = (name, ok, detail = "") => {
  console.log(`  ${ok ? "ok  " : "FAIL"} ${name}${!ok ? `: ${detail}` : ""}`);
  if (!ok) failures++;
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function waitFor(url) {
  for (let i = 0; i < 120; i++) {
    if (await fetch(url).then((r) => r.status < 500, () => false)) return;
    await sleep(250);
  }
  throw new Error(`timeout waiting for ${url}`);
}
async function visit(page) {
  const r = await fetch(SITE + page);
  return { status: r.status, text: await r.text(), cache: r.headers.get("x-nextjs-cache"), control: r.headers.get("cache-control") ?? "" };
}
async function send(route, payload) {
  const body = JSON.stringify(payload);
  const ts = Math.floor(Date.now() / 1000);
  const sig = createHmac("sha256", HMAC).update(`POST\n${route}\n${ts}\n${createHash("sha256").update(body).digest("hex")}`).digest("hex");
  return fetch(SITE + route, { method: "POST", body, headers: { authorization: `AGV-HMAC keyId=ops-1, ts=${ts}, sig=${sig}`, "idempotency-key": randomBytes(12).toString("hex") } });
}

// The vector of tests/unit/publication.test.ts, whose content hash is known.
const TITLE = "Notice of the first public session of the Treasury";
const record = {
  register: "dispatches", reference: "AGV-DSP-2026-0001", slug: "agv-dsp-2026-0001", title: TITLE,
  summary: "When and where the Treasury will hold its first public session.",
  body: [
    { type: "paragraph", text: "The Treasury will hold its first public session on 1 November 2026 in Antioch." },
    { type: "heading", text: "Agenda" },
    { type: "list", items: ["Founding budget", "Questions from the public"] },
  ],
  facts: [{ label: "Date", value: "1 November 2026" }], version: 2, versionHash: "a".repeat(64), institution: "treasury",
  workbenchRecordId: "0b4a6c1e-8f2d-4a3b-9c5e-7d1f2a3b4c5d",
  contentHash: "efc3303cf11a1f442820dd3f969be6d2d7d823307890ed4eb2536f95983ddfed",
};

const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "gov-refresh-"));
const rootSecret = randomBytes(24).toString("hex");
const children = [];
try {
  children.push(spawn(bin, ["serve"], { env: { ...process.env, ALETHEIADB_LISTEN: DB.slice(7), ALETHEIADB_DATA_DIR: dataDir, ALETHEIADB_ROOT_KEY_SHA256: createHash("sha256").update(rootSecret).digest("hex"), RUST_LOG: "warn" }, stdio: "ignore" }));
  await waitFor(`${DB}/health`);
  const headers = { authorization: `Bearer root.${rootSecret}`, "content-type": "application/json" };
  await fetch(`${DB}/v1/databases/gov`, { method: "PUT", headers });
  const connection = async (role) => {
    const { key } = await (await fetch(`${DB}/v1/keys`, { method: "POST", headers, body: JSON.stringify({ name: role, database: "gov", role }) })).json();
    return `aletheiadb://${key.replace(".", ":")}@localhost:7797/gov?tls=false`;
  };
  const env = { ...process.env, APP_ENV: "local", APP_BASE_URL: SITE, ALETHEIADB_URL: await connection("readWrite"), DATA_ENCRYPTION_MASTER_KEY: randomBytes(32).toString("base64"), AUTH_SECRET: randomBytes(32).toString("hex"), PUBLICATION_HMAC_KEYS: `ops-1:${HMAC}` };
  execFileSync(process.execPath, ["scripts/db-bootstrap.mjs"], { cwd: root, env: { ...env, ALETHEIADB_ADMIN_URL: await connection("admin") }, stdio: "ignore" });
  children.push(spawn(process.execPath, ["scripts/start.mjs", "3297"], { cwd: root, env: { ...env, HOSTNAME: "127.0.0.1" }, stdio: ["ignore", "ignore", "inherit"] }));
  await waitFor(`${SITE}/api/health`);

  let page = await visit("/dispatches");
  for (let i = 0; i < 80 && page.text.includes("temporarily unavailable"); i++) {
    await sleep(1000);
    page = await visit("/dispatches");
  }
  check("a page made while the database was down recovers", !page.text.includes("temporarily unavailable"));
  page = await visit("/dispatches");
  check("a good page is then kept for a day", page.cache === "HIT" && page.control.includes("s-maxage=86400"), `${page.cache} ${page.control}`);
  check("nothing is listed yet", !page.text.includes(TITLE));
  check("the record has no page yet", (await visit(`/dispatches/${record.slug}`)).status === 404);

  const published = await send("/api/publications", record);
  check("publication accepted", published.status === 201, `${published.status} ${await published.text()}`);
  check("the list shows it on the next visit", (await visit("/dispatches")).text.includes(TITLE));
  check("its own page opens on the next visit", (await visit(`/dispatches/${record.slug}`)).text.includes("Founding budget"));
  check("the sitemap lists it", (await visit("/sitemap.xml")).text.includes(record.slug));

  const withdrawn = await send("/api/withdrawals", { register: record.register, reference: record.reference, workbenchRecordId: record.workbenchRecordId, reason: "Published by mistake." });
  check("withdrawal accepted", withdrawn.status === 201, `${withdrawn.status} ${await withdrawn.text()}`);
  check("the list drops it on the next visit", !(await visit("/dispatches")).text.includes(TITLE));
  const gone = await visit(`/dispatches/${record.slug}`);
  check("its page shows the notice, not the text", gone.text.includes("Published by mistake.") && !gone.text.includes("Founding budget"));
} finally {
  for (const c of children.reverse()) c.kill();
  await sleep(800);
  fs.rmSync(dataDir, { recursive: true, force: true, maxRetries: 5 });
}
console.log(failures ? `${failures} failed` : "all passed");
process.exit(failures ? 1 : 0);
