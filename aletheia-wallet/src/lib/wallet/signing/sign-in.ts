// "Sign in with Aletheia Wallet" (wallet ADR-0007). A website asks who somebody is; the wallet signs
// a short text that names the site, the account, the network and a number used once. The digest has a
// tag of its own, so this signature can never be read as a transfer, nor a transfer as this.

import { ed25519 } from "@noble/curves/ed25519.js";
import type { CanonicalAddress } from "$lib/types/brand";
import { ed25519Address } from "$lib/stablechain/addresses/derive";
import { fromHex, toHex } from "$lib/stablechain/encoding/hex";
import { DOMAIN_TAGS, domainHash, type NetworkBinding } from "$lib/stablechain/network/domain";

/** What the site chooses. It keeps all three and checks the answer against its own copy. */
export interface SignInRequest {
  /** The origin of the site, such as `https://e-residency.stateofaletheia.org`. */
  readonly site: string;
  /** Random, used once: 22 to 86 characters of base64url. */
  readonly nonce: string;
  /** When the site asked, as `Date.toISOString()` writes it. */
  readonly issued: string;
}
export interface SignInAnswer {
  /** 32 bytes in hex. The address follows from it. */
  readonly publicKey: string;
  /** 64 bytes in hex. */
  readonly signature: string;
}

const LOCAL = new Set(["localhost", "127.0.0.1"]);

/** Whether the request can be signed at all. Every field is checked, so no field can hold a line break. */
export function validSignInRequest(request: SignInRequest): boolean {
  let url: URL;
  try {
    url = new URL(request.site);
  } catch {
    return false;
  }
  if (url.origin !== request.site) return false;
  if (url.protocol !== "https:" && !(url.protocol === "http:" && LOCAL.has(url.hostname))) return false;
  if (!/^[A-Za-z0-9_-]{22,86}$/.test(request.nonce)) return false;
  const time = Date.parse(request.issued);
  return Number.isFinite(time) && new Date(time).toISOString() === request.issued;
}

/** The text that is signed, exactly as the wallet shows it. */
export function signInMessage(request: SignInRequest, address: string, network: NetworkBinding): string {
  if (!validSignInRequest(request)) throw new Error("the sign-in request is not valid");
  return [
    "Aletheia sign-in, version 1",
    `Site: ${request.site}`,
    `Account: ${address}`,
    `Network: ${network.chainId} ${network.kind}`,
    `Once: ${request.nonce}`,
    `Asked: ${request.issued}`,
  ].join("\n");
}

export function signInDigest(message: string, network: NetworkBinding): Uint8Array {
  return domainHash(DOMAIN_TAGS.signIn, network, new TextEncoder().encode(message));
}

export function signInWithKey(
  request: SignInRequest,
  key: Uint8Array,
  network: NetworkBinding,
): SignInAnswer & { address: CanonicalAddress; message: string } {
  const publicKey = ed25519.getPublicKey(key);
  const address = ed25519Address(network, publicKey);
  const message = signInMessage(request, address, network);
  const signature = ed25519.sign(signInDigest(message, network), key);
  return { publicKey: toHex(publicKey), signature: toHex(signature), address, message };
}

/** The account that answered this very request, or null. */
export function verifySignIn(
  request: SignInRequest,
  answer: SignInAnswer,
  network: NetworkBinding,
): CanonicalAddress | null {
  if (!/^[0-9a-f]{64}$/.test(answer.publicKey) || !/^[0-9a-f]{128}$/.test(answer.signature)) return null;
  if (!validSignInRequest(request)) return null;
  try {
    const publicKey = fromHex(answer.publicKey);
    const address = ed25519Address(network, publicKey);
    const digest = signInDigest(signInMessage(request, address, network), network);
    // Strict rules (RFC 8032): keys of small order are refused, as they accept signatures nobody made.
    return ed25519.verify(fromHex(answer.signature), digest, publicKey, { zip215: false }) ? address : null;
  } catch {
    return null;
  }
}
