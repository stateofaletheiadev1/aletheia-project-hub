import { createHash, createHmac } from "node:crypto";
import { beforeEach, describe, expect, it } from "vitest";
import { MemoryStore } from "@/adapters/memory/memory-store";
import { WebResidents } from "@/adapters/residents/web-residents";
import { INTEREST_STATUSES, invitationDraft, type InterestRegistration } from "@/domain/residents";
import { navigationFor } from "@/components/frame/navigation";
import { can, type Actor, type Role } from "@/policy/roles";
import { ensureAuditHead, verifyChain } from "@/services/audit";
import { Refused } from "@/services/identity/identity";
import { decideApplication, emailInterest, eraseInterest, setInterestStatus } from "@/services/residents/residents";

// Residents on stateofaletheia.org (ADR 0012): the statuses both sides share, who may act, the
// signed client and how it reports refusals, and the workbench's own audit of each change.

const SECRET = "r".repeat(40);
const ID = "0b4a6c1e-8f2d-4a3b-9c5e-7d1f2a3b4c5d";
const PERSON = "6f1d2c3b4a5e6f708192a3b4c5d6e7f8";
const actor = (role: Role): Actor => ({ id: ID, state: "active", mfa: true, grants: [{ role, institution: "*", clearance: "confidential" }] });

const grace: InterestRegistration = {
  id: PERSON,
  rev: 2,
  registeredAt: "2026-12-01T10:00:00.000Z",
  updatedAt: "2026-12-01T10:00:00.000Z",
  status: "new",
  source: "fb-dec",
  name: "Grace Hopper",
  email: "grace@example.org",
  country: "United States",
  contribution: "Engineering",
  notes: [],
  history: [],
  emails: [],
};

/** A fake stateofaletheia.org that checks signatures as aletheia-web lib/server/ops-api.ts does. */
function site(behaviour: (method: string, path: string, body: string) => Response) {
  const calls: { method: string; path: string; body: string }[] = [];
  const fake = (async (url: string, init: RequestInit) => {
    const u = new URL(url);
    const path = u.pathname + u.search;
    const body = (init.body as string | undefined) ?? "";
    const m = /^AGV-HMAC keyId=(\S+), ts=(\d+), sig=([0-9a-f]{64})$/.exec((init.headers as Record<string, string>).Authorization ?? "");
    const expected = m && createHmac("sha256", SECRET).update(`${init.method}\n${path}\n${m[2]}\n${createHash("sha256").update(body).digest("hex")}`).digest("hex");
    calls.push({ method: init.method!, path, body });
    if (!m || m[1] !== "res-1" || m[3] !== expected) return Response.json({ error: "signature does not match" }, { status: 401 });
    return behaviour(init.method!, path, body);
  }) as unknown as typeof fetch;
  return { fake, calls };
}
const client = (f: typeof fetch) => new WebResidents({ base: "https://web.test", keyId: "res-1", secret: SECRET, fetch: f });

describe("statuses", () => {
  it("are stateofaletheia.org's list (aletheia-web lib/server/residents.ts)", () => {
    expect(INTEREST_STATUSES).toEqual(["new", "contacted", "invited", "applied", "not_interested"]);
  });
});

describe("who may see and act on residents", () => {
  it("founders and government administrators; nobody else", () => {
    for (const r of ["founder", "government_administrator"] as const) {
      expect(can(actor(r), "resident.read")).toBe(true);
      expect(can(actor(r), "resident.update")).toBe(true);
      expect(navigationFor(actor(r)).find((g) => g.label === "Residents")?.items.map((i) => i.href)).toEqual(["/residents", "/residents/applications"]);
    }
    for (const r of ["author", "reviewer", "approving_officer", "publishing_officer", "auditor", "system_administrator", "institutional_administrator"] as const) {
      expect(can(actor(r), "resident.read")).toBe(false);
      expect(can(actor(r), "resident.update")).toBe(false);
      expect(navigationFor(actor(r)).some((g) => g.label === "Residents")).toBe(false);
    }
  });
});

describe("the signed client", () => {
  it("signs the path with its query and names the official", async () => {
    const { fake, calls } = site(() => Response.json({ rows: [grace] }));
    expect(await client(fake).listInterest(ID, "new")).toEqual([grace]);
    expect(calls[0]!.path).toBe(`/api/ops/interest?actor=${ID}&status=new`);
  });

  it("sends a change with the revision and the official, and reports a conflict", async () => {
    const { fake, calls } = site(() => Response.json({ error: "Someone else changed this registration since you opened it." }, { status: 409 }));
    const r = await client(fake).setInterestStatus({ id: ID, name: "Ada Founder" }, PERSON, "invited", 2);
    expect(r).toEqual({ refused: "Someone else changed this registration since you opened it.", conflict: true });
    expect(calls[0]!.path).toBe(`/api/ops/interest/${PERSON}`);
    expect(JSON.parse(calls[0]!.body)).toEqual({ action: "status", actor: { id: ID, name: "Ada Founder" }, rev: 2, status: "invited" });
  });

  it("says plainly when the site cannot be reached or refuses the key", async () => {
    const down = (async () => {
      throw new TypeError("fetch failed");
    }) as unknown as typeof fetch;
    expect(await client(down).listApplications(ID)).toEqual({ unavailable: "stateofaletheia.org could not be reached" });
    const wrongKey = new WebResidents({ base: "https://web.test", keyId: "res-1", secret: "x".repeat(40), fetch: site(() => Response.json({})).fake });
    expect(await wrongKey.getInterest(ID, PERSON)).toEqual({ unavailable: "stateofaletheia.org refused the request (signature does not match)" });
    expect(await wrongKey.decide({ id: ID, name: "Ada" }, PERSON, "approve", "")).toEqual({ unavailable: "stateofaletheia.org refused the request (signature does not match)" });
  });

  it("treats an unknown registration as absent", async () => {
    const { fake } = site(() => Response.json({ error: "This registration no longer exists." }, { status: 404 }));
    expect(await client(fake).getInterest(ID, PERSON)).toBeNull();
  });

  it("returns the decided application", async () => {
    const { fake, calls } = site(() => Response.json({ application: { id: PERSON, reference: "ERES-2026-000001", status: "Approved" } }));
    expect(await client(fake).decide({ id: ID, name: "Ada" }, PERSON, "approve", "")).toEqual({ id: PERSON, reference: "ERES-2026-000001", status: "Approved" });
    expect(calls[0]!.path).toBe(`/api/ops/residency-applications/${PERSON}/decision`);
  });
});

describe("the workbench's own record", () => {
  let store: MemoryStore;
  const uow = () => ({ store, now: () => new Date("2026-12-11T12:00:00Z"), correlationId: "c0ffee00-0000-4000-8000-000000000000" });
  beforeEach(async () => {
    store = new MemoryStore();
    await ensureAuditHead(store);
  });
  const actions = async () => (await store.find<{ action: string; seq: number }>("audit_events", {}, { sort: { seq: 1 }, limit: 20 })).documents.map((e) => e.action);

  it("records each change made on stateofaletheia.org, in the audit chain", async () => {
    const { fake } = site((_m, path) => (path.includes("decision") ? Response.json({ application: { reference: "ERES-2026-000001", status: "Rejected" } }) : Response.json({ ...grace, rev: 3 })));
    const who = { actor: actor("founder"), name: "Ada Founder" };
    await setInterestStatus(uow(), client(fake), who, { id: PERSON, status: "invited", from: "new", rev: 2 });
    await emailInterest(uow(), client(fake), who, { id: PERSON, subject: "Hello", message: "Welcome.", rev: 3 });
    await eraseInterest(uow(), client(fake), who, { id: PERSON, rev: 4 });
    await decideApplication(uow(), client(fake), who, { id: PERSON, reference: "ERES-2026-000001", decision: "reject", note: "Incomplete" });
    expect(await actions()).toEqual(["resident.status", "resident.email", "resident.erase", "residency.reject"]);
    expect((await verifyChain(store)).ok).toBe(true);
  });

  it("refuses an official without the permission before asking the site", async () => {
    const { fake, calls } = site(() => Response.json(grace));
    await expect(setInterestStatus(uow(), client(fake), { actor: actor("author"), name: "Tobias" }, { id: PERSON, status: "invited", from: "new", rev: 2 })).rejects.toBeInstanceOf(Refused);
    await expect(decideApplication(uow(), client(fake), { actor: actor("reviewer"), name: "Rhea" }, { id: PERSON, reference: "ERES-2026-000001", decision: "approve", note: "" })).rejects.toBeInstanceOf(Refused);
    expect(calls).toHaveLength(0);
  });

  it("records nothing when the site refuses", async () => {
    const { fake } = site(() => Response.json({ error: "This application was already approved." }, { status: 409 }));
    await expect(decideApplication(uow(), client(fake), { actor: actor("founder"), name: "Ada" }, { id: PERSON, reference: "ERES-2026-000001", decision: "reject", note: "late" })).rejects.toThrow("already approved");
    expect(await actions()).toEqual([]);
  });
});

describe("the offered letter", () => {
  it("greets by first name and is signed by the official", () => {
    const d = invitationDraft("Grace Brewster Hopper", "Emeka Iwuagwu");
    expect(d.message).toContain(", Grace.");
    expect(d.message.endsWith("Emeka Iwuagwu")).toBe(true);
  });
});
