// Letters from the audit register (ADR 0013). Every change in the workbench is written to the
// audit chain with who did it, to what and why; this dispatcher reads the chain in order and
// writes the letters each event calls for. Because it follows the chain, no action is missed,
// and a letter that cannot be sent now is sent on the next run.
//
// Its place in the chain is kept in `counters` as "mail.audit_seq", with a short lease so that two
// runs at the same moment cannot send the same letter twice. On first use it starts at the end of
// the chain: history is not mailed.

import { REGISTER } from "@/domain/registers";
import { grantLabel, institutionName } from "@/domain/labels";
import { can, type Grant, type Role } from "@/policy/roles";
import type { Letter, Mailer } from "@/ports/mail";
import { StoreConflict, type Doc } from "@/ports/store";
import type { AuditEvent } from "../audit";
import { activeOfficials, contactOf, sessionOwner, type Contact, type IdentityDeps } from "../identity/identity";
import type { PendingChange } from "../identity/types";
import { offersFor } from "../records/records";
import type { RecordDoc, VersionDoc } from "../records/types";
import type { Action } from "@/workflow/types";
import * as L from "./letters";

const CURSOR = "mail.audit_seq";
const LEASE_MS = 60_000;
/** aletheiagov.org records letters against an official; events made by the system use this id. */
export const SYSTEM_ACTOR = "00000000-0000-0000-0000-000000000000";

type Cursor = { name: string; value: number; leaseUntil?: number };

export const describeGrant = (g: Grant): string => grantLabel(g);

const grantFrom = (d: AuditEvent["details"]): string =>
  d && typeof d.role === "string" ? describeGrant({ role: d.role as Role, institution: String(d.institution ?? "*"), clearance: String(d.clearance ?? "public") } as Grant) : "a role";

// What the next official is asked to do, best first.
const STEP: Partial<Record<Action, string>> = {
  take_for_review: "review it",
  approve: "approve it",
  adopt: "record its adoption",
  verify: "verify the appointment",
  authorise_publication: "authorise its publication",
  publish: "publish it",
  retry_publication: "send it for publication again",
  submit: "finish it and submit it",
};
const STEP_ORDER = Object.keys(STEP) as Action[];

// Which record events tell the next officials, and in what words ("X submitted the document …").
const NEXT: Record<string, string> = {
  "record.submit": "submitted",
  "record.approve": "approved",
  "record.adopt": "recorded the adoption of",
  "record.verify": "verified",
  "record.authorise_publication": "authorised publication of",
  "record.start_correction": "started a correction of",
  "record.reopen": "reopened",
  "publication.refused": "could not publish",
};

// Which record events tell the authors.
const AUTHOR: Record<string, Parameters<typeof L.forAuthor>[0]["news"]> = {
  "record.request_revision": "returned",
  "record.reject": "rejected",
  "record.approve": "approved",
  "publication.confirmed": "published",
  "publication.refused": "publication_failed",
  "record.withdraw": "withdrawn",
  "withdrawal.confirmed": "removed",
  "record.start_correction": "correction",
  "record.archive": "archived",
  "record.reopen": "reopened",
};

const person = (c: Contact): L.Person => ({ name: c.name, email: c.email });

/** The letters one audit event calls for. Exported for tests. */
export async function lettersFor(deps: IdentityDeps, e: AuditEvent, base: string): Promise<Letter[]> {
  if (e.outcome === "denied" || (e.outcome === "failure" && e.action !== "publication.refused")) return [];
  const actor = await contactOf(deps, e.actorId);
  const targetId = e.target?.id;
  const self = actor && actor.state !== "revoked" ? person(actor) : null;

  switch (e.action) {
    case "official.activate": {
      if (!self || !actor) return [];
      const me = await deps.store.findOne<{ totpSealed?: string; invitedBy: string | null }>("officials", { id: actor.id });
      const out = [L.welcome({ to: self, at: e.at, twoStep: Boolean(me?.totpSealed), base })];
      const inviter = await contactOf(deps, me?.invitedBy);
      if (inviter?.state === "active") out.push(L.invitationAccepted({ to: person(inviter), who: self, whoId: actor.id, at: e.at, base }));
      return out;
    }
    case "role.grant":
    case "role.remove": {
      const target = await contactOf(deps, targetId);
      if (!target || !actor || target.state === "revoked" || target.state === "invited") return [];
      return [L.accessChanged({ to: person(target), by: person(actor), kind: e.action === "role.grant" ? "grant" : "remove", role: grantFrom(e.details), at: e.at, reason: e.reason })];
    }
    case "role.propose": {
      const target = await contactOf(deps, targetId);
      const change = await deps.store.findOne<PendingChange>("pending_changes", { target: targetId, proposedBy: e.actorId, status: "pending" });
      if (!target || !actor || !change || change.change.kind === "workflow_policy") return [];
      const inst = change.change.grant.institution === "*" ? undefined : change.change.grant.institution;
      const confirmers = (await activeOfficials(deps)).filter((o) => o.contact.id !== actor.id && can(o.actor, "role.confirm", { institution: inst }));
      return confirmers.map((o) =>
        L.confirmationNeeded({ to: person(o.contact), by: person(actor), target: person(target), kind: change.change.kind === "revoke_grant" ? "remove" : "grant", role: grantFrom(e.details), reason: e.reason, link: `${base}/officials/${target.id}` }),
      );
    }
    case "role.confirm":
    case "role.reject": {
      const target = await contactOf(deps, targetId);
      const proposer = await contactOf(deps, typeof e.details?.proposedBy === "string" ? e.details.proposedBy : null);
      if (!actor || !target) return [];
      const confirmed = e.action === "role.confirm";
      const role = grantFrom(e.details);
      const out: Letter[] = [];
      if (confirmed && target.state !== "revoked" && target.state !== "invited") {
        out.push(L.accessChanged({ to: person(target), by: proposer ? person(proposer) : person(actor), confirmedBy: person(actor), kind: e.details?.kind === "revoke_grant" ? "remove" : "grant", role, at: e.at }));
      }
      if (proposer && proposer.state === "active" && proposer.id !== actor.id) out.push(L.proposalDecided({ to: person(proposer), by: person(actor), target: person(target), role, confirmed, reason: e.reason }));
      return out;
    }
    case "official.suspend":
    case "official.reinstate":
    case "official.revoke": {
      const target = await contactOf(deps, targetId);
      if (!target || !actor) return [];
      const state = e.action === "official.suspend" ? "suspend" : e.action === "official.reinstate" ? "reinstate" : e.details?.from === "invited" ? "withdraw" : "revoke";
      return [L.accountState({ to: person(target), by: person(actor), state, at: e.at, reason: e.reason, base })];
    }
    case "auth.password_change":
      return self ? [L.passwordChanged({ to: self, at: e.at })] : [];
    case "auth.mfa_enrol":
      // Set up while accepting an invitation, the welcome letter already says so.
      return self && e.details?.via === "account" ? [L.twoStep({ to: self, at: e.at, on: true })] : [];
    case "auth.mfa_disable":
      return self ? [L.twoStep({ to: self, at: e.at, on: false })] : [];
    case "auth.lock":
      return self ? [L.accountLocked({ to: self, at: e.at, until: new Date(new Date(e.at).getTime() + 15 * 60_000).toISOString() })] : [];
    case "auth.session_revoke": {
      if (e.details?.own !== false || !actor || !targetId) return [];
      const owner = await contactOf(deps, await sessionOwner(deps, targetId));
      return owner && owner.id !== actor.id && owner.state === "active" ? [L.sessionEnded({ to: person(owner), by: person(actor), at: e.at })] : [];
    }
  }

  if (e.target?.type === "record" && (e.action in NEXT || e.action in AUTHOR)) return recordLetters(deps, e, actor, base);
  return [];
}

async function recordLetters(deps: IdentityDeps, e: AuditEvent, actor: Contact | null, base: string): Promise<Letter[]> {
  const r = await deps.store.findOne<RecordDoc>("records", { id: e.target!.id });
  if (!r) return [];
  const version = r.currentVersion ? await deps.store.findOne<VersionDoc>("record_versions", { recordId: r.id, number: r.currentVersion.number }) : null;
  const info: L.RecordInfo = {
    noun: REGISTER[r.register].noun,
    title: (version?.content.title || r.draft.title || "").trim(),
    institution: institutionName(r.institution),
    link: `${base}/records/${r.register}/${r.id}`,
    reference: r.reference ?? r.publication?.reference,
    publicUrl: r.publication?.url,
  };
  const by = actor ? person(actor) : null;
  const sent = new Set<string>(actor ? [actor.id] : []);
  const out: Letter[] = [];

  const news = AUTHOR[e.action];
  if (news) {
    for (const id of new Set([r.authorId, ...r.versionAuthors])) {
      if (sent.has(id)) continue;
      const c = await contactOf(deps, id);
      if (!c || c.state !== "active") continue;
      sent.add(id);
      out.push(L.forAuthor({ to: person(c), by, news, record: info, reason: e.reason, version: r.currentVersion?.number }));
    }
  }

  const did = NEXT[e.action];
  if (did) {
    for (const o of await activeOfficials(deps)) {
      if (sent.has(o.contact.id)) continue;
      const allowed = new Set((await offersFor(deps, o.actor, r)).filter((x) => x.allowed).map((x) => x.action));
      const step = STEP_ORDER.find((a) => allowed.has(a));
      if (!step) continue;
      sent.add(o.contact.id);
      out.push(L.waitingForYou({ to: person(o.contact), by, did, record: info, step: STEP[step]! }));
    }
  }
  return out;
}

/**
 * Sends the letters for audit events not yet handled, oldest first. Returns how many letters went.
 * Stops early (and resumes next time) if aletheiagov.org cannot take letters just now.
 */
export async function dispatchMail(deps: IdentityDeps, mailer: Mailer, base: string, opts: { maxEvents?: number } = {}): Promise<number> {
  const now = deps.now().getTime();
  let cursor = await deps.store.findOne<Cursor>("counters", { name: CURSOR });
  if (!cursor) {
    const last = (await deps.store.find<AuditEvent>("audit_events", {}, { sort: { seq: -1 }, limit: 1 })).documents[0];
    try {
      await deps.store.commit([{ op: "insert", collection: "counters", document: { name: CURSOR, value: last?.seq ?? 0 } }]);
    } catch (e) {
      if (!(e instanceof StoreConflict)) throw e;
    }
    return 0;
  }
  if ((cursor.leaseUntil ?? 0) > now) return 0;
  try {
    cursor = await take(deps, cursor, { leaseUntil: now + LEASE_MS });
  } catch (e) {
    if (e instanceof StoreConflict) return 0; // another run has it
    throw e;
  }

  let sent = 0;
  let done = cursor.value;
  try {
    const events = (await deps.store.find<AuditEvent>("audit_events", { seq: { $gt: cursor.value } }, { sort: { seq: 1 }, limit: opts.maxEvents ?? 50 })).documents;
    for (const e of events) {
      const letters = await lettersFor(deps, e, base);
      let stop = false;
      let here = 0;
      for (const letter of letters) {
        const result = await mailer.send(letter, e.actorId ?? SYSTEM_ACTOR);
        if (result === "unavailable") {
          stop = true;
          break;
        }
        if (result === "sent") here++;
        else console.error(`[mail] aletheiagov.org refused a letter for audit event ${e.seq} (${e.action})`);
      }
      sent += here;
      // Nothing of this event went: try it again next time. Partly sent: move on, because a
      // duplicate letter is worse than a missing one.
      if (stop && here === 0) break;
      done = e.seq;
      if (stop) break;
    }
  } finally {
    await take(deps, cursor, { value: done, leaseUntil: 0 }).catch((err) => console.error("[mail] could not save the mail cursor:", err));
  }
  return sent;
}

async function take(deps: IdentityDeps, c: Doc<Cursor>, set: Partial<Cursor>): Promise<Doc<Cursor>> {
  await deps.store.commit([{ op: "update", collection: "counters", id: c._id, expectedRev: c._rev, update: { $set: set } }]);
  return (await deps.store.findOne<Cursor>("counters", { name: CURSOR }))!;
}
