// What the wallet's website and the Chrome extension say to each other (ADR-0008). Nothing secret
// passes: a sign-in request is public, and a keystore is sealed with its owner's password.

import type { Keystore } from "$lib/wallet/keystore/keystore";

export type ToExtension = { type: "hello" } | { type: "sign-in"; query: string } | { type: "add"; keystore: Keystore };
export interface FromExtension {
  ok: boolean;
  version: string;
  /** Whether the extension holds a wallet. */
  wallet: boolean;
}
/** Where the service worker leaves a sealed keystore for the extension's own page. Memory only, never disk. */
export const WAITING_KEYSTORE = "waiting-keystore";
export const MAX_KEYSTORE = 64 * 1024;
