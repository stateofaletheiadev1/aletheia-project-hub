// Deployed Arno contracts as the Explorer shows them.
//
// Every contract deployment emits one event from the contract module (address 19 zero bytes
// then 4). Its data is the new contract's 20-byte address followed by its 32-byte code hash,
// so the module's event index is the complete list of deployments, and a deploy transaction's
// receipt names the contract it created. The node also serves the deployed package's
// description at /api/v1/contracts/<address>.

import { renderIdentifier, type NetworkKind } from "./encoding/identifiers.ts";

export const CONTRACT_MODULE = "alt:0000000000000000000000000000000000000004";

export interface Deployment {
  readonly address: string;
  readonly codeHash: string;
}

export interface ContractRoutine {
  readonly kind: "constructor" | "entry" | "view" | string;
  readonly name: string;
  readonly params: number;
  readonly returns: boolean;
}

export interface ContractView {
  readonly address: string;
  readonly arnoVersion: string;
  readonly codeBytes: number;
  readonly codeHash: string;
  readonly deployer: string;
  readonly routines: readonly ContractRoutine[];
  /** The finalized height the answer was read at, not the deployment height. */
  readonly height: number;
}

function bytesOf(hex: string): Uint8Array | null {
  if (!/^(?:[0-9a-f]{2})*$/.test(hex)) return null;
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(2 * i, 2 * i + 2), 16);
  return out;
}

/** The contract a deployment event announces, or null for any other event. */
export function deploymentOf(
  event: { readonly emitter: string; readonly data: string },
  network: NetworkKind,
): Deployment | null {
  if (event.emitter !== CONTRACT_MODULE || event.data.length !== 2 * (20 + 32)) return null;
  const bytes = bytesOf(event.data);
  if (bytes === null) return null;
  return { address: renderIdentifier("address", network, bytes.subarray(0, 20)), codeHash: event.data.slice(40) };
}

/** The event-index topic that finds the deployment of `address`: its 20 bytes left-padded to 32. */
export function addressTopic(address: string): string {
  return "0".repeat(24) + address.slice("alt:".length).toLowerCase();
}

/**
 * Packages of the Aletheia Blockchain Standards, by code hash (compiled from commit 1756f06;
 * aletheia-node/deploy/abs/mainnet-beta-2026-12-10.md). The code hash names the code, not who
 * runs it: anyone deploying the same package gets the same name, and the page shows the
 * deployer beside it.
 */
export const KNOWN_CODE: Readonly<Record<string, { readonly standard: number; readonly name: string }>> = {
  "17e3dd7a72f6bc88b44de78377287918e5116881a6b534a7649c4327e56968a8": { standard: 6, name: "Payments" },
  "853dcee11df42a02c4409e3ce59a435644dd59b121205ea20c7404f3482a6298": { standard: 7, name: "Escrow" },
  "e6d0b41f6255e98a780f413fc18835345c8ad149f18edb06e592d4e46fce2126": { standard: 8, name: "Conditional Payment" },
  "05a7af4f3fa7552247f03dcde1340f6f1be1fed758cb5dd9c37576e52a8b2532": { standard: 9, name: "Settlement" },
  "25983e02445c1aa9031ac5a77294914114dfcefaddf17ee1010eaf557495a8de": { standard: 10, name: "Invoices" },
  "8dc4657a6bba0b4a3a68bb617f60f9006eb2673f162f7a9796e2a7835cf0a649": { standard: 11, name: "Refunds" },
  "f4ef6754dfe95551ce934ea3ef474f508a51d38dddf176a8363e8f5677f81635": { standard: 12, name: "Mandates" },
  "3f0327d283a6f5570d0a2d0f24e0df1311e17baedab071710a332fb8245e8ff4": { standard: 13, name: "Government Identity" },
  "e189934c6416ecf43504f4c423d431066ba205d5139f560e338a135b23cd34ce": { standard: 14, name: "Institutional Registry" },
  "709039264519d1fc301c3b3f13b5cc1b699949766486ab878a57579c3850debb": { standard: 15, name: "Authority Permission" },
  "a168ffce75f6f88ad950402711abe3486ad5cf01b846959599e362459bcfbf65": { standard: 16, name: "Government Document" },
  "32b58be5103a926ce61ec84d0bee2d0d7679fee02b358a113d30b73a57c36f65": { standard: 17, name: "Treasury" },
  "b9166f18b2723599a6e9d1698e56b68a6100db49ea91c3391baf18ef1a23dc45": { standard: 18, name: "Procurement" },
  "d3ac06e0effd5d952eeb3a7da00b224705164ac94b6b3832b6f39f9983efea2a": { standard: 19, name: "Revenue" },
  "4bfe62cb22765faa79f5cb84b33d780c6315300336bbfb20090d3e37f99dbb88": { standard: 20, name: "Agreement" },
  "127452fd5e43397727066a358af5ba076690f7afb53da726a65e5ae115e432bf": { standard: 21, name: "Disputes" },
  "b9577d250515517e1a75a4ba383f9151bb930f91e2c3110634d587f041b6ca60": { standard: 27, name: "Interface Registry" },
  "71c3fe3aa70386f9d275e18345b2a12b840ecde24f41067ac5a84f40e19a55ab": { standard: 28, name: "Contract Upgrade" },
  "90aa4562cdcdbcb1bf506ef6818c27c95f97c60f3053c530142306bf6c45aa17": { standard: 29, name: "Oracle Attestation" },
};

/** "ABS-014 Institutional Registry" for known code, otherwise null. */
export function codeName(codeHash: string): string | null {
  const known = KNOWN_CODE[codeHash];
  return known ? `ABS-${String(known.standard).padStart(3, "0")} ${known.name}` : null;
}
