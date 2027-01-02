// What a website asks when it sends somebody here to sign in (ADR-0007), and where the answer goes.
// The answer only ever goes to the site that is named in the signed text, so another website that
// copies a request receives nothing.

import { validSignInRequest, type SignInAnswer, type SignInRequest } from "$lib/wallet/signing/sign-in";

export interface ConnectRequest {
  readonly request: SignInRequest;
  /** The site as people know it. */
  readonly name: string;
  /** The page of that site which receives the answer. */
  readonly back: string;
}
export type Sites = ReadonlyMap<string, string>;

/** `origin=name` pairs separated by commas (wallet.config.js). */
export function parseSites(text: string): Sites {
  const sites = new Map<string, string>();
  for (const pair of text.split(",")) {
    const at = pair.indexOf("=");
    if (at > 0) sites.set(pair.slice(0, at).trim(), pair.slice(at + 1).trim());
  }
  return sites;
}

/** Null when anything about the request is not as it has to be. Unknown sites are refused. */
export function readConnectRequest(query: URLSearchParams, sites: Sites): ConnectRequest | null {
  const one = (name: string) => (query.getAll(name).length === 1 ? query.get(name)! : "");
  const request: SignInRequest = { site: one("site"), nonce: one("nonce"), issued: one("issued") };
  const back = one("back");
  const name = sites.get(request.site);
  if (!name || !validSignInRequest(request)) return null;
  if (!/^\/[A-Za-z0-9/_-]{1,200}$/.test(back) || back.includes("//")) return null;
  return { request, name, back };
}

/** The same request as an address of this wallet, for the extension's window. */
export function connectQuery({ request, back }: ConnectRequest): URLSearchParams {
  return new URLSearchParams({ site: request.site, nonce: request.nonce, issued: request.issued, back });
}

/** Where the browser goes with the answer, or with the news that there is none. */
export function answerAddress({ request, back }: ConnectRequest, answer: SignInAnswer | null): string {
  const to = new URL(back, request.site);
  to.search = new URLSearchParams(
    answer
      ? { nonce: request.nonce, key: answer.publicKey, signature: answer.signature }
      : { nonce: request.nonce, cancelled: "1" },
  ).toString();
  return to.href;
}
