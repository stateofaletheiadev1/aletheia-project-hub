// Signing in to a service with the website's wallet, moving that wallet into the Chrome extension, and
// signing in with the extension. The service here is pretend and checks every answer as e-Residency does.
import { randomBytes } from "node:crypto";
import { resolve } from "node:path";
import { test as base, expect, chromium, type BrowserContext, type Page } from "@playwright/test";
import { verifySignIn } from "../../src/lib/wallet/signing/sign-in";
import { OUT, SERVICE, SITE } from "./env.mjs";

const PASSWORD = "ledger of the covenant 2027";
const WORDS = `${"abandon ".repeat(23)}art`;
const devnet = { chainId: 7771, kind: "devnet" } as const;
const SHOTS = "test-results/extension-screens";

const test = base.extend<{ context: BrowserContext; extensionId: string }>({
  // eslint-disable-next-line no-empty-pattern -- Playwright reads the names of the fixtures here
  context: async ({}, use) => {
    const path = resolve(OUT);
    const context = await chromium.launchPersistentContext("", {
      channel: "chromium",
      args: [`--disable-extensions-except=${path}`, `--load-extension=${path}`],
    });
    // The pretend service: any page of it shows its own address.
    await context.route(`${SERVICE}/**`, (route) =>
      route.fulfill({ contentType: "text/html", body: "<h1>The service</h1>" }),
    );
    await use(context);
    await context.close();
  },
  extensionId: async ({ context }, use) => {
    const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker", { timeout: 15_000 }));
    await use(new URL(worker.url()).host);
  },
});

const ask = () => {
  const request = { site: SERVICE, nonce: randomBytes(32).toString("base64url"), issued: new Date().toISOString() };
  const query = new URLSearchParams({ ...request, back: "/account/wallet/back" });
  return { request, url: `${SITE}/connect?${query}` };
};
/** What the service does with the address the browser came back to. */
async function answered(page: Page, request: ReturnType<typeof ask>["request"]) {
  await page.waitForURL(`${SERVICE}/account/wallet/back?**`, { timeout: 60_000 });
  const q = new URL(page.url()).searchParams;
  expect(q.get("nonce")).toBe(request.nonce);
  return verifySignIn(request, { publicKey: q.get("key")!, signature: q.get("signature")! }, devnet);
}
async function restore(page: Page, url: string) {
  await page.goto(url);
  const fields = page.locator(".form input");
  for (const [i, word] of WORDS.split(" ").entries()) await fields.nth(i).fill(word);
  await page.getByLabel("New password for this device").fill(PASSWORD);
  await page.getByLabel("Repeat password").fill(PASSWORD);
  await page
    .getByRole("button", { name: /Restore|Seal/ })
    .last()
    .click();
  await page.getByRole("button", { name: "Open the ledger" }).click({ timeout: 60_000 });
  return (await page.locator(".identity .value").first().getAttribute("title"))!;
}
const shot = (page: Page, name: string) => page.screenshot({ path: `${SHOTS}/${name}.png` });

test("the website signs in, and the extension takes its wallet over and signs in too", async ({
  context,
  extensionId,
}) => {
  const errors: string[] = [];
  context.on("weberror", (e) => errors.push(e.error().message));
  const page = await context.newPage();

  // Nobody has a wallet yet.
  await page.goto(ask().url);
  await expect(page.getByText("There is no wallet in this browser yet")).toBeVisible();
  await expect(page.getByRole("button", { name: "Use the Chrome extension" })).toHaveCount(0);

  const address = await restore(page, `${SITE}/import`);
  expect(address).toMatch(/^alt:[0-9a-fA-F]{40}$/);

  // With the website alone.
  const first = ask();
  await page.goto(first.url);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Sign in to e-Residency?");
  await page.getByLabel("Wallet password").fill("not the password");
  await page.getByRole("button", { name: "Sign in to e-Residency" }).click();
  await expect(page.getByText("That password does not open this wallet.")).toBeVisible();
  await page.getByText("Show exactly what is signed").click();
  await expect(page.locator("pre")).toContainText(`Site: ${SERVICE}`);
  await shot(page, "website-connect");
  await page.getByLabel("Wallet password").fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in to e-Residency" }).click();
  expect(await answered(page, first.request)).toBe(address);

  // The sealed wallet goes to the extension.
  await page.goto(`${SITE}/unlock`);
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Unlock" }).click();
  await page.waitForURL(`${SITE}/dashboard`, { timeout: 60_000 });
  await page.locator('nav[aria-label="Wallet index"]').getByRole("link", { name: "Security", exact: true }).click();
  const adding = context.waitForEvent("page");
  await page.getByRole("button", { name: "Add to the Chrome extension" }).click();
  const add = await adding;
  expect(new URL(add.url()).host).toBe(extensionId);
  await expect(add.getByRole("heading", { level: 1 })).toHaveText("Add your wallet to the extension?");
  await shot(add, "extension-add");
  await add.getByLabel("Wallet password").fill("not the password");
  await add.getByRole("button", { name: "Add this wallet" }).click();
  await expect(add.getByText("That password does not open this wallet.")).toBeVisible();
  await add.getByLabel("Wallet password").fill(PASSWORD);
  await add.getByRole("button", { name: "Add this wallet" }).click();
  await expect(add.getByRole("heading", { level: 1 })).toHaveText("Your wallet is here too", { timeout: 60_000 });
  await add.close();

  // With the extension, started from the website.
  const second = ask();
  await page.goto(second.url);
  const opening = context.waitForEvent("page");
  await page.getByRole("button", { name: "Use the Chrome extension" }).click();
  const approve = await opening;
  await expect(approve.getByRole("heading", { level: 1 })).toHaveText("Sign in to e-Residency?");
  await shot(approve, "extension-connect");
  await approve.getByLabel("Wallet password").fill(PASSWORD);
  await approve.getByRole("button", { name: "Sign in to e-Residency" }).click();
  expect(await answered(page, second.request)).toBe(address);
  await expect.poll(() => approve.isClosed()).toBe(true);

  // Refusing goes back without an answer.
  const third = ask();
  await page.goto(third.url);
  await page.getByRole("button", { name: "Cancel" }).click();
  await page.waitForURL(/cancelled=1/);
  expect(page.url()).not.toContain("signature");

  // The side panel is the whole wallet.
  const panel = await context.newPage();
  await panel.setViewportSize({ width: 400, height: 780 });
  await panel.goto(`chrome-extension://${extensionId}/index.html`);
  await shot(panel, "extension-unlock");
  await panel.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await panel.getByRole("button", { name: "Unlock" }).click();
  const actions = panel.getByRole("navigation", { name: "Quick actions" });
  await expect(actions).toBeVisible({ timeout: 60_000 });
  await actions.getByRole("link", { name: "Receive" }).click();
  await expect(panel.getByRole("main").getByText(address.slice(4, 8)).first()).toBeVisible();
  await shot(panel, "extension-receive");
  await panel.keyboard.press("F5");
  await expect(panel.getByRole("heading", { level: 1 })).toHaveText("Unlock");
  expect(errors).toEqual([]);
});

test("other websites and altered requests get nothing", async ({ context, extensionId }) => {
  const page = await context.newPage();
  for (const change of [{ site: "https://evil.example" }, { back: "//evil.example" }, { nonce: "1" }]) {
    const url = new URL(ask().url);
    for (const [k, v] of Object.entries(change)) url.searchParams.set(k, v);
    await page.goto(url.href);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("This request cannot be answered");
  }
  // Chrome gives another website no way to reach the extension at all.
  await page.goto(`${SERVICE}/`);
  const reached = await page.evaluate(
    (id) =>
      new Promise((done) => {
        const runtime = (globalThis as { chrome?: { runtime?: typeof chrome.runtime } }).chrome?.runtime;
        if (!runtime?.sendMessage) return done("no way");
        runtime.sendMessage(id, { type: "hello" }, (r) => done(r ?? "no answer"));
      }),
    extensionId,
  );
  expect(["no way", "no answer"]).toContain(reached);

  const empty = await context.newPage();
  await empty.setViewportSize({ width: 400, height: 780 });
  await empty.goto(`chrome-extension://${extensionId}/index.html`);
  await expect(empty.getByRole("heading", { level: 1 })).toHaveText("Your wallet, beside every page");
  // Chrome would put its own font and a smaller size on the body of an extension page.
  const type = await empty.evaluate(() => {
    const { fontFamily, fontSize } = getComputedStyle(document.body);
    return { fontFamily, fontSize, loaded: document.fonts.check("16px Manrope") };
  });
  expect(type).toMatchObject({ fontFamily: expect.stringMatching(/^"?Manrope/), fontSize: "16px", loaded: true });
  await shot(empty, "extension-welcome");
});
