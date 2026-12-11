import "server-only";
import { env } from "@/lib/config/env";
import { renderLetter, type Letter } from "@/server/mail/letter";
import { mailConfigured, sendMail } from "@/server/mail/mailer";
import { parseKeys, verify } from "@/server/publication/signature";
import { audit } from "./audit";

// POST /api/mail: letters from the operations workbench (aletheia-ops ADR 0013). The workbench
// has no mail account of its own; it sends the structured letter here, signed with the same key as
// publication, and this site lays it out in the house letter and sends it through the founding
// team's mail provider. Only plain-text fields are accepted (no HTML), links must be https, and a
// key may send at most 300 letters an hour. Each letter is recorded in the audit log against the
// official, without its content.

export type Answer = { status: number; body: unknown };

const SITE = { name: "The Government of Aletheia", url: "https://aletheiagov.org", host: "aletheiagov.org", arms: "https://aletheiagov.org/brand/email-arms.png" };
const EMAIL = /^[^\s@<>,;"]+@[^\s@<>,;"]+\.[^\s@<>,;"]+$/;
const ACTOR = /^[0-9a-f-]{36}$/;
const HOUR = 3_600_000;
const LIMIT = 300;
const sent = new Map<string, number[]>();

type Body = Record<string, unknown>;

const text = (v: unknown, max: number, required = true): string => {
  if (v === undefined && !required) return "";
  if (typeof v !== "string" || (required && !v.trim()) || v.length > max) throw new Bad();
  return v;
};
const list = (v: unknown, max: number, each: number): string[] => {
  if (v === undefined) return [];
  if (!Array.isArray(v) || v.length > max) throw new Bad();
  return v.map((x) => text(x, each));
};
const emails = (v: unknown, max: number): string[] => {
  const l = list(v, max, 254);
  if (!l.every((e) => EMAIL.test(e))) throw new Bad();
  return l;
};
class Bad extends Error {}
/** Label and value pairs, at most 12. */
const rows = (v: unknown): [string, string][] => {
  if (!Array.isArray(v) || v.length > 12) throw new Bad();
  return v.map((r) => {
    if (!Array.isArray(r) || r.length !== 2) throw new Bad();
    return [text(r[0], 60), text(r[1], 400)] as [string, string];
  });
};

/** Checks a letter's fields and returns it laid out, or throws Bad. Exported for tests. */
export function letterFrom(b: Body): Letter & { cc: string[]; replyTo: string[] } {
  const to = text(b.to, 254);
  if (!EMAIL.test(to)) throw new Bad();
  const sig = (b.signature ?? {}) as Body;
  const ref = b.reference as Body | undefined;
  const det = b.details as Body | undefined;
  const steps = b.steps as Body | undefined;
  const act = b.action as Body | undefined;
  const letter: Letter & { cc: string[]; replyTo: string[] } = {
    to,
    cc: emails(b.cc, 5),
    replyTo: emails(b.replyTo, 3),
    subject: text(b.subject, 160),
    preheader: text(b.preheader, 200),
    kicker: text(b.kicker, 60),
    heading: text(b.heading, 160),
    greeting: text(b.greeting, 160),
    paragraphs: list(b.paragraphs, 12, 2000),
    ...(ref ? { reference: { label: text(ref.label, 40), value: text(ref.value, 60) } } : {}),
    ...(det ? { details: { title: text(det.title, 60), rows: rows(det.rows) } } : {}),
    ...(steps ? { steps: { title: text(steps.title, 60), items: list(steps.items, 8, 600) } } : {}),
    ...(act ? { action: { label: text(act.label, 60), href: text(act.href, 800) } } : {}),
    closing: list(b.closing, 4, 1000),
    signature: { name: text(sig.name, 120), role: text(sig.role, 120) },
    ...(b.valediction === null ? { valediction: null } : b.valediction !== undefined ? { valediction: text(b.valediction, 80) } : {}),
    ...(b.footerNote !== undefined ? { footerNote: text(b.footerNote, 400) } : {}),
    site: SITE,
  };
  if (!letter.paragraphs.length) throw new Bad();
  if (letter.action && !/^https:\/\/[^\s"<>]+$/.test(letter.action.href)) throw new Bad();
  return letter;
}

export async function relayMail(raw: string, authorization: string | null): Promise<Answer> {
  const v = verify(authorization, parseKeys(env().PUBLICATION_HMAC_KEYS), "POST", "/api/mail", raw, Math.floor(Date.now() / 1000));
  if (!v.ok) return { status: 401, body: { error: v.reason } };
  if (raw.length > 48 * 1024) return { status: 413, body: { error: "the letter is too large" } };
  let b: Body;
  let letter: ReturnType<typeof letterFrom>;
  try {
    b = JSON.parse(raw) as Body;
    if (!ACTOR.test(String(b.actor ?? ""))) throw new Bad();
    letter = letterFrom(b);
  } catch {
    return { status: 400, body: { error: "the letter is incomplete or malformed" } };
  }
  if (!mailConfigured()) return { status: 503, body: { error: "mail is not configured on aletheiagov.org" } };
  const now = Date.now();
  const recent = (sent.get(v.keyId) ?? []).filter((t) => now - t < HOUR);
  if (recent.length >= LIMIT) return { status: 429, body: { error: "too many letters this hour" } };
  sent.set(v.keyId, [...recent, now]);
  const { html, text: plain } = renderLetter(letter);
  const ok = await sendMail({ to: letter.to, cc: letter.cc, subject: letter.subject, html, text: plain, ...(letter.replyTo.length ? { replyTo: letter.replyTo.join(", ") } : {}) });
  await audit({ actorId: `ops:${String(b.actor)}`, action: "mail.relay", target: null, outcome: ok ? "success" : "failure", details: { kicker: letter.kicker, recipients: 1 + letter.cc.length } }).catch(() => undefined);
  return ok ? { status: 202, body: { sent: true } } : { status: 502, body: { error: "the mail server did not accept the letter" } };
}
