// Deployment events decode to the contract the node reports, and the names given to known code
// agree with the published ABS deployment record.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { CONTRACT_MODULE, KNOWN_CODE, addressTopic, codeName, deploymentOf } from "../src/lib/contracts.ts";

// The receipt event of the ABS-014 deployment on Mainnet Beta (block 6,537,224).
const ABS014_EVENT = {
  emitter: CONTRACT_MODULE,
  data: "96045fb3419987ef81939ed053c4447a21515c7ce189934c6416ecf43504f4c423d431066ba205d5139f560e338a135b23cd34ce",
};

test("a deployment event names the new contract with its checksummed address and code hash", () => {
  assert.deepEqual(deploymentOf(ABS014_EVENT, "mainnet"), {
    address: "alt:96045fb3419987eF81939Ed053c4447A21515c7c",
    codeHash: "e189934c6416ecf43504f4c423d431066ba205d5139f560e338a135b23cd34ce",
  });
});

test("events from other emitters, or of another length, are not deployments", () => {
  assert.equal(deploymentOf({ ...ABS014_EVENT, emitter: "alt:96045fb3419987eF81939Ed053c4447A21515c7c" }, "mainnet"), null);
  assert.equal(deploymentOf({ ...ABS014_EVENT, data: ABS014_EVENT.data.slice(2) }, "mainnet"), null);
  assert.equal(deploymentOf({ ...ABS014_EVENT, data: ABS014_EVENT.data.toUpperCase() }, "mainnet"), null);
});

test("the address topic is the address left-padded to 32 bytes in lowercase", () => {
  assert.equal(addressTopic("alt:96045fb3419987eF81939Ed053c4447A21515c7c"), "00000000000000000000000096045fb3419987ef81939ed053c4447a21515c7c");
});

test("every named code hash is the one in the Mainnet Beta deployment record", () => {
  const record = readFileSync(new URL("../../aletheia-node/deploy/abs/mainnet-beta-2026-12-10.md", import.meta.url), "utf8");
  const rows = [...record.matchAll(/^\| (\d{3}) \| alt:\S+ \| ([0-9a-f]{64}) \|/gm)].map((m) => [m[2]!, Number(m[1])] as const);
  assert.equal(rows.length, 19);
  assert.deepEqual(Object.fromEntries(rows), Object.fromEntries(Object.entries(KNOWN_CODE).map(([hash, known]) => [hash, known.standard])));
  assert.equal(codeName("e189934c6416ecf43504f4c423d431066ba205d5139f560e338a135b23cd34ce"), "ABS-014 Institutional Registry");
  assert.equal(codeName("00".repeat(32)), null);
});
