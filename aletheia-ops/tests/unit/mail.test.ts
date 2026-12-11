import { createHash, createHmac } from "node:crypto";
import { beforeEach, describe, expect, it } from "vitest";
import { MemoryStore } from "@/adapters/memory/memory-store";
import { PortalMail } from "@/adapters/mail/portal-mail";
import { currentCode } from "@/lib/totp";
import type { Delivery, Letter, Mailer } from "@/ports/mail";
import { ensureAuditHead } from "@/services/audit";
import {
  bootstrapAdministrators,
  changePassword,
  choosePassword,
  confirmAuthenticator,
  inviteOfficial,
  proposeAccessChange,
  resolveSession,
  setOfficialState,
  signInWithPassword,
  type IdentityDeps,
} from "@/services/identity/identity";
import { dispatchMail, SYSTEM_ACTOR } from "@/services/mail/dispatch";
import * as L from "@/services/mail/letters";

// Letters (ADR 0013): the dispatcher turns audit events into the right letters for the right
// people, once each; the signed client reports what the portal said.

let clock = new Date("2026-12-11T09:00:00Z");
const tick = (ms: number) => (clock = new Date(clock.getTime() + ms));
const keys = { data: Buffer.alloc(32, 1), index: Buffer.alloc(32, 2) };
const BASE = "https://ops.test";
const PASSWORD = "harbour lantern quiet 2026";
let store: MemoryStore;
let deps: IdentityDeps;

class FakeMailer implements Mailer {
  letters: { letter: Letter; actor: string }[] = [];
  answer: Delivery = "sent";
  async send(letter: Letter, actor: string) {
    if (this.answer === "sent") this.letters.push({ letter, actor });
    return this.answer;
  }
  to(email: string) {
    return this.letters.filter((l) => l.letter.to === email).map((l) => l.letter.subject);
  }
}

beforeEach(async () => {
  clock = new Date("2026-12-11T09:00:00Z");
  store = new MemoryStore();
  deps = { store, now: () => clock, correlationId: "test", keys };
  await ensureAuditHead(store);
});

async function accept(token: string): Promise<string> {
  const r = await choosePassword(deps, token, PASSWORD);
  if (r.kind !== "enrol") throw new Error("expected enrolment");
  tick(31_000);
  return (await confirmAuthenticator(deps, token, currentCode(r.secret, clock.getTime()), "test")).sessionToken;
}

async function founders() {
  const [a, b] = await bootstrapAdministrators(deps, [
    { name: "Ada Founder", email: "ada@example.org" },
    { name: "Ben Founder", email: "ben@example.org" },
  ]);
  return { a: (await resolveSession(deps, await accept(a!.token)))!, b: (await resolveSession(deps, await accept(b!.token)))! };
}

describe("the dispatcher", () => {
  it("starts at the end of the register: history is not mailed", async () => {
    await founders();
    const m = new FakeMailer();
    expect(await dispatchMail(deps, m, BASE)).toBe(0);
    expect(await dispatchMail(deps, m, BASE)).toBe(0);
    expect(m.letters).toHaveLength(0);
  });

  it("writes to the right people for account events, once each", async () => {
    const { a } = await founders();
    const m = new FakeMailer();
    await dispatchMail(deps, m, BASE); // start the cursor
    const inv = await inviteOfficial(deps, a.actor, { name: "Tobias Aldridge", email: "tobias@example.org", grants: [{ role: "author", institution: "treasury", clearance: "internal" }], reason: "Founding author" });
    const t = await accept(inv.token);
    await dispatchMail(deps, m, BASE);
    expect(m.to("tobias@example.org")).toEqual(["Your workbench account is ready"]);
    expect(m.to("ada@example.org")).toEqual(["Tobias Aldridge has joined the workbench"]);

    const s = (await resolveSession(deps, t))!;
    tick(60_000);
    await changePassword(deps, s, PASSWORD, "a new harbour lantern 2026", "test");
    await proposeAccessChange(deps, a.actor, { kind: "grant", target: inv.officialId, grant: { role: "reviewer", institution: "treasury", clearance: "internal" } }, "Second reviewer needed");
    await setOfficialState(deps, a.actor, inv.officialId, "suspended", "On leave");
    await dispatchMail(deps, m, BASE);
    expect(m.to("tobias@example.org")).toEqual([
      "Your workbench account is ready",
      "Your workbench password was changed",
      "Your access on the workbench has changed",
      "Your workbench account has been suspended",
    ]);
    const suspended = m.letters.at(-1)!.letter;
    expect(suspended.details?.rows).toEqual([["Reason given", "On leave"]]);
    expect(suspended.replyTo).toEqual(["info@stateofaletheia.org", "emeka@stateofaletheia.org"]);
    expect(m.letters.at(-1)!.actor).toBe(a.official.id);

    // Nothing is sent twice.
    const count = m.letters.length;
    await dispatchMail(deps, m, BASE);
    expect(m.letters).toHaveLength(count);
  });

  it("tells an official when their account is locked", async () => {
    await founders();
    const m = new FakeMailer();
    await dispatchMail(deps, m, BASE);
    for (let i = 0; i < 10; i++) await signInWithPassword(deps, "ada@example.org", "wrong password here", "t").catch(() => undefined);
    await dispatchMail(deps, m, BASE);
    expect(m.to("ada@example.org")).toEqual(["Your workbench account was locked"]);
  });

  it("keeps a letter that could not be sent for the next run", async () => {
    const { a } = await founders();
    const m = new FakeMailer();
    await dispatchMail(deps, m, BASE);
    await setOfficialState(deps, a.actor, (await founders2(a)).id, "suspended", "Test");
    m.answer = "unavailable";
    expect(await dispatchMail(deps, m, BASE)).toBe(0);
    m.answer = "sent";
    await dispatchMail(deps, m, BASE);
    expect(m.to("carl@example.org")).toContain("Your workbench account has been suspended");
  });

  it("tells someone whose invitation is withdrawn, not that they were signed out", async () => {
    const { a } = await founders();
    const m = new FakeMailer();
    const inv = await inviteOfficial(deps, a.actor, { name: "Dora Draft", email: "dora@example.org", grants: [{ role: "author", institution: "treasury", clearance: "internal" }], reason: "Clerk" });
    await dispatchMail(deps, m, BASE);
    await setOfficialState(deps, a.actor, inv.officialId, "revoked", "Sent in error");
    await dispatchMail(deps, m, BASE);
    expect(m.to("dora@example.org")).toContain("Your invitation to the workbench has been withdrawn");
    expect(m.to("dora@example.org")).not.toContain("Your access to the workbench has ended");
  });

  it("does not run twice at the same moment", async () => {
    await founders();
    const m = new FakeMailer();
    await dispatchMail(deps, m, BASE);
    const cursor = (await store.findOne<{ _id: string; _rev: number }>("counters", { name: "mail.audit_seq" }))!;
    await store.commit([{ op: "update", collection: "counters", id: cursor._id, expectedRev: cursor._rev, update: { $set: { leaseUntil: clock.getTime() + 30_000 } } }]);
    expect(await dispatchMail(deps, m, BASE)).toBe(0);
  });

  async function founders2(a: Awaited<ReturnType<typeof founders>>["a"]) {
    const inv = await inviteOfficial(deps, a.actor, { name: "Carl Clerk", email: "carl@example.org", grants: [{ role: "author", institution: "treasury", clearance: "internal" }], reason: "Clerk" });
    await accept(inv.token);
    return { id: inv.officialId };
  }
});

describe("the letters", () => {
  it("an invitation names who invited, the access, the button and when it expires", () => {
    const l = L.invitation({ to: { name: "Ada Seasteader", email: "ada@example.org" }, by: { name: "Emeka Iwuagwu", email: "" }, access: ["Author, Treasury (Internal clearance)"], link: `${BASE}/invitation/x`, expiresAt: "2026-12-14T09:00:00Z", pending: 0, base: BASE });
    expect(l.paragraphs[0]).toContain("Emeka Iwuagwu has opened an account for you");
    expect(l.paragraphs[1]).toContain("14 December 2026 at 09:00 UTC");
    expect(l.action).toEqual({ label: "Choose your password", href: `${BASE}/invitation/x` });
    expect(l.details?.rows).toEqual([["Role", "Author, Treasury (Internal clearance)"]]);
  });

  it("no letter asks for a password or a code to be sent back", () => {
    const all = [
      L.passwordChanged({ to: { name: "A", email: "a@x.org" }, at: clock.toISOString() }),
      L.twoStep({ to: { name: "A", email: "a@x.org" }, at: clock.toISOString(), on: false }),
      L.accountLocked({ to: { name: "A", email: "a@x.org" }, at: clock.toISOString() }),
    ];
    for (const l of all) expect(JSON.stringify(l)).not.toMatch(/send (us )?your (password|code)/i);
  });
});

describe("the signed client", () => {
  const SECRET = "p".repeat(40);
  it("signs the letter and says what the portal answered", async () => {
    const seen: string[] = [];
    const fake = (async (url: string, init: RequestInit) => {
      const body = init.body as string;
      const m = /ts=(\d+), sig=([0-9a-f]{64})$/.exec((init.headers as Record<string, string>).Authorization ?? "")!;
      const expected = createHmac("sha256", SECRET).update(`POST\n/api/mail\n${m[1]}\n${createHash("sha256").update(body).digest("hex")}`).digest("hex");
      seen.push(JSON.parse(body).actor);
      if (m[2] !== expected) return new Response("{}", { status: 401 });
      return new Response(JSON.stringify({ sent: true }), { status: url.endsWith("/api/mail") ? 202 : 404 });
    }) as unknown as typeof fetch;
    const letter = L.passwordChanged({ to: { name: "A", email: "a@x.org" }, at: clock.toISOString() });
    expect(await new PortalMail({ base: "https://portal.test", keyId: "ops-1", secret: SECRET, fetch: fake }).send(letter, SYSTEM_ACTOR)).toBe("sent");
    expect(await new PortalMail({ base: "https://portal.test", keyId: "ops-1", secret: "x".repeat(40), fetch: fake }).send(letter, SYSTEM_ACTOR)).toBe("unavailable");
    expect(seen[0]).toBe(SYSTEM_ACTOR);
    const refuse = (async () => new Response("{}", { status: 400 })) as unknown as typeof fetch;
    expect(await new PortalMail({ base: "https://portal.test", keyId: "ops-1", secret: SECRET, fetch: refuse }).send(letter, SYSTEM_ACTOR)).toBe("refused");
  });
});
