import { describe, expect, it, vi } from "vitest";

vi.mock("server-only", () => ({}));
const sentMail: unknown[] = [];
vi.mock("@/server/mail/mailer", () => ({ mailConfigured: () => true, sendMail: async (m: unknown) => (sentMail.push(m), true) }));
vi.mock("@/server/services/audit", () => ({ audit: async () => undefined }));
process.env.PUBLICATION_HMAC_KEYS = `ops-1:${"k".repeat(40)}`;
const { sign } = await import("@/server/publication/signature");
const { letterFrom, relayMail } = await import("@/server/services/mail-relay");
const { renderLetter } = await import("@/server/mail/letter");

// The workbench's letters (aletheia-ops ADR 0013): only plain fields, https links, signed.

const ACTOR = "0b4a6c1e-8f2d-4a3b-9c5e-7d1f2a3b4c5d";
const letter = {
  actor: ACTOR,
  to: "new.official@example.org",
  replyTo: ["info@stateofaletheia.org", "emeka@stateofaletheia.org"],
  subject: "Your invitation to the operations workbench",
  preheader: "An account has been opened for you.",
  kicker: "Government Operations",
  heading: "You have been invited",
  greeting: "Dear Ada Seasteader,",
  paragraphs: ["An account has been opened for you."],
  details: { title: "Your access", rows: [["Role", "Author"]] },
  action: { label: "Accept the invitation", href: "https://ops.aletheiagov.org/invitation/abc" },
  signature: { name: "Emeka Iwuagwu", role: "Founder" },
};
const signed = (raw: string, secret = "k".repeat(40)) => {
  const ts = Math.floor(Date.now() / 1000);
  return `AGV-HMAC keyId=ops-1, ts=${ts}, sig=${sign(secret, "POST", "/api/mail", ts, raw)}`;
};

describe("the letter", () => {
  it("is laid out with its button and its link in the text version", () => {
    const out = renderLetter(letterFrom(letter));
    expect(out.html).toContain("Accept the invitation");
    expect(out.html).toContain('href="https://ops.aletheiagov.org/invitation/abc"');
    expect(out.text).toContain("Accept the invitation: https://ops.aletheiagov.org/invitation/abc");
    expect(out.text).toContain("Role: Author");
  });

  it("escapes what it is given, so no HTML can be injected", () => {
    const out = renderLetter(letterFrom({ ...letter, paragraphs: ['<script>alert("x")</script>'] }));
    expect(out.html).not.toContain("<script>");
    expect(out.html).toContain("&lt;script&gt;");
  });

  it("refuses a link that is not https, a bad address and an empty letter", () => {
    expect(() => letterFrom({ ...letter, action: { label: "Open", href: "javascript:alert(1)" } })).toThrow();
    expect(() => letterFrom({ ...letter, to: "not an address" })).toThrow();
    expect(() => letterFrom({ ...letter, paragraphs: [] })).toThrow();
    expect(() => letterFrom({ ...letter, cc: ["a@example.org", "b@example.org", "c@example.org", "d@example.org", "e@example.org", "f@example.org"] })).toThrow();
  });
});

describe("the endpoint", () => {
  it("sends a signed letter with replies to the team", async () => {
    const raw = JSON.stringify(letter);
    const r = await relayMail(raw, signed(raw));
    expect(r.status).toBe(202);
    expect(sentMail.at(-1)).toMatchObject({ to: "new.official@example.org", replyTo: "info@stateofaletheia.org, emeka@stateofaletheia.org" });
  });

  it("refuses an unsigned or wrongly signed letter, and one without an official", async () => {
    const raw = JSON.stringify(letter);
    expect((await relayMail(raw, null)).status).toBe(401);
    expect((await relayMail(raw, signed(raw, "x".repeat(40)))).status).toBe(401);
    const noActor = JSON.stringify({ ...letter, actor: "someone" });
    expect((await relayMail(noActor, signed(noActor))).status).toBe(400);
  });
});
