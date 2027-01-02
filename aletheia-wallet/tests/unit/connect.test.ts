// What the wallet accepts from a website that wants to sign somebody in (ADR-0007, ADR-0008).
import { describe, expect, it, vi } from "vitest";
import { askExtension, findExtension } from "$lib/connect/extension";
import { answerAddress, connectQuery, parseSites, readConnectRequest } from "$lib/connect/request";
import { verifySignIn } from "$lib/wallet/signing/sign-in";
import * as vault from "$lib/wallet/worker/vault";
import { manifest } from "../../extension/manifest.mjs";
import { walletConfig } from "../../wallet.config.js";

const devnet = { chainId: 7771, kind: "devnet" } as const;
const SITE = "https://e-residency.stateofaletheia.org";
const sites = parseSites(`${SITE}=e-Residency,broken, http://localhost:5301=Local`);
const good = { site: SITE, nonce: "n".repeat(43), issued: "2027-01-02T09:00:00.000Z", back: "/account/wallet/back" };
const read = (over: Record<string, string> = {}) =>
  readConnectRequest(new URLSearchParams({ ...good, ...over }), sites);

describe("a website's request", () => {
  it("is read for known sites only", () => {
    expect([...sites.keys()]).toEqual([SITE, "http://localhost:5301"]);
    expect(read()).toMatchObject({ name: "e-Residency", back: good.back });
    for (const over of [
      { site: "https://evil.example" },
      { site: `${SITE}.evil.example` },
      { site: `${SITE}/` },
      { nonce: "" },
      { issued: "yesterday" },
      { back: "//evil.example" },
      { back: "/a//b" },
      { back: "https://evil.example" },
      { back: "/x?y=1" },
      { back: "/@evil" },
    ])
      expect(read(over), JSON.stringify(over)).toBeNull();
    expect(readConnectRequest(new URLSearchParams(`${new URLSearchParams(good)}&site=${SITE}`), sites)).toBeNull();
  });

  it("is answered to the site it names, and the site can check the answer", async () => {
    const asked = read()!;
    const session = vault.newSession();
    vault.generate(session);
    const { accounts } = await vault.createFromPending(session, "a strong test password", devnet, "Main");
    const answer = vault.signIn(session, asked.request, 0, devnet);
    const to = new URL(answerAddress(asked, answer));
    expect(to.origin + to.pathname).toBe(SITE + good.back);
    const given = { publicKey: to.searchParams.get("key")!, signature: to.searchParams.get("signature")! };
    expect(verifySignIn(asked.request, given, devnet)).toBe(accounts[0]!.address);
    expect(new URL(answerAddress(asked, null)).searchParams.get("cancelled")).toBe("1");
    expect(readConnectRequest(connectQuery(asked), sites)).toEqual(asked);

    expect(() => vault.signIn(session, { ...asked.request, nonce: "x" }, 0, devnet)).toThrow(/not valid/);
    expect(() => vault.signIn(session, asked.request, 7, devnet)).toThrow(/no such account/);
    expect(() => vault.signIn(session, asked.request, 0, { chainId: 7770, kind: "mainnet" })).toThrow(
      /another network/,
    );
    vault.wipeSession(session);
    expect(() => vault.signIn(session, asked.request, 0, devnet)).toThrow(/locked/);
  });
});

describe("the Chrome extension", () => {
  it("is found only where Chrome offers it", async () => {
    expect(await findExtension()).toBeNull();
    const sendMessage = vi.fn((_id: string, _message: unknown, reply: (r: unknown) => void) =>
      reply({ ok: true, version: "0.1.0", wallet: true }),
    );
    vi.stubGlobal("chrome", { runtime: { sendMessage } });
    const found = (await findExtension())!;
    // The store's copy comes before one loaded from a folder; either is found alone.
    const [store, unpacked] = walletConfig.extensionIds.split(",");
    expect(found).toMatchObject({ id: store, wallet: true });
    sendMessage.mockImplementation((id, _message, reply) =>
      reply(id === unpacked ? { ok: true, version: "0.1.0", wallet: true } : undefined),
    );
    expect(await findExtension()).toMatchObject({ id: unpacked });
    sendMessage.mockImplementation((_id, _message, reply) => reply({ ok: true, version: "0.1.0", wallet: true }));
    expect(await askExtension(found, { type: "sign-in", query: "x" })).toBe(true);
    sendMessage.mockImplementation((_id, _message, reply) => reply(undefined));
    expect(await findExtension()).toBeNull();
    sendMessage.mockImplementation(() => {
      throw new Error("not installed");
    });
    expect(await findExtension()).toBeNull();
    vi.unstubAllGlobals();
  });

  it("asks for no access to websites, and the store's copy has no key", () => {
    const made = manifest({ version: "1.2.3", config: walletConfig, store: false });
    expect(made.permissions).toEqual(["sidePanel", "storage"]);
    expect(made).not.toHaveProperty("host_permissions");
    expect(made).not.toHaveProperty("content_scripts");
    expect(made.externally_connectable.matches).toEqual(["https://wallet.mainnet.stateofaletheia.org/*"]);
    expect(made.content_security_policy.extension_pages).not.toContain("unsafe-eval' 'unsafe");
    expect(made).toHaveProperty("key");
    expect(manifest({ version: "1.2.3", config: walletConfig, store: true })).not.toHaveProperty("key");
  });
});
