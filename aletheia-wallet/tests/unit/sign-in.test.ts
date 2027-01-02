import { ed25519 } from "@noble/curves/ed25519.js";
import { describe, expect, it } from "vitest";
import { signInMessage, signInWithKey, validSignInRequest, verifySignIn } from "$lib/wallet/signing/sign-in";
import { signingDigest } from "$lib/stablechain/transactions/body";
import { fromHex, toHex } from "$lib/stablechain/encoding/hex";

const devnet = { chainId: 7771, kind: "devnet" } as const;
const key = new Uint8Array(32).fill(0xa1);
const request = {
  site: "https://e-residency.stateofaletheia.org",
  nonce: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
  issued: "2027-01-02T09:00:00.000Z",
};

describe("sign in with a wallet", () => {
  const answer = signInWithKey(request, key, devnet);

  it("names the site and is accepted by it", () => {
    expect(answer.message.split("\n")).toEqual([
      "Aletheia sign-in, version 1",
      "Site: https://e-residency.stateofaletheia.org",
      `Account: ${answer.address}`,
      "Network: 7771 devnet",
      "Once: AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
      "Asked: 2027-01-02T09:00:00.000Z",
    ]);
    expect(verifySignIn(request, answer, devnet)).toBe(answer.address);
  });

  // The same vector stands in the SDK and in the wallet: both must write the same bytes.
  it("matches the fixed vector", () => {
    expect(answer.address).toBe("alt:a7c308Be39bA1F33fa045Dde6A90b4E623360162");
    expect(answer.signature).toBe(
      "aa0bf9542db9cbd32f24531bf7663160861bda4d0fba78add6badbe12107bfc8ba6dd42138d901b21f6f0163e16ab1921d5dd7c04ab7b7bf0c81520b26709908",
    );
  });

  it("is refused for another site, number, time, network or key", () => {
    expect(verifySignIn({ ...request, site: "https://evil.example" }, answer, devnet)).toBeNull();
    expect(verifySignIn({ ...request, nonce: "B".repeat(43) }, answer, devnet)).toBeNull();
    expect(verifySignIn({ ...request, issued: "2027-01-02T09:00:01.000Z" }, answer, devnet)).toBeNull();
    expect(verifySignIn(request, answer, { chainId: 7770, kind: "mainnet" })).toBeNull();
    const other = signInWithKey(request, new Uint8Array(32).fill(0xa2), devnet);
    expect(verifySignIn(request, { ...answer, publicKey: other.publicKey }, devnet)).toBeNull();
    expect(verifySignIn(request, { ...answer, signature: "00" }, devnet)).toBeNull();
    expect(verifySignIn(request, { publicKey: "zz", signature: answer.signature }, devnet)).toBeNull();
  });

  it("cannot stand in for a transfer, and refuses a key of small order", () => {
    const bytes = new TextEncoder().encode(answer.message);
    expect(ed25519.verify(fromHex(answer.signature), signingDigest(bytes, devnet), fromHex(answer.publicKey))).toBe(
      false,
    );
    const nobody = toHex(Uint8Array.of(1, ...new Uint8Array(31)));
    expect(verifySignIn(request, { publicKey: nobody, signature: nobody + "00".repeat(32) }, devnet)).toBeNull();
  });

  it("refuses requests that are not exactly a site, a number and a time", () => {
    for (const site of [
      "http://e-residency.stateofaletheia.org",
      "https://a.example/",
      "https://a.example/x",
      "nothing",
    ])
      expect(validSignInRequest({ ...request, site })).toBe(false);
    expect(validSignInRequest({ ...request, site: "http://localhost:5301" })).toBe(true);
    expect(validSignInRequest({ ...request, nonce: "short" })).toBe(false);
    expect(validSignInRequest({ ...request, nonce: `${"a".repeat(30)}\nSite: https://b.example` })).toBe(false);
    expect(validSignInRequest({ ...request, issued: "2027-01-02" })).toBe(false);
    expect(validSignInRequest({ ...request, issued: "soon" })).toBe(false);
    expect(() => signInMessage({ ...request, nonce: "x" }, answer.address, devnet)).toThrow();
  });
});
