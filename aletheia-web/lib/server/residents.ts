import 'server-only';
import type { Doc } from '@aletheia/aletheiadb';
import { applications, applicationView, decideApplication } from './registry';
import { kycStatus } from './documents';
import { ERASED, openFields, sealFields, shredSubjectKey } from './envelope';
import { fail } from './http';
import { interest, type InterestRegistration } from './interest';
import { sendNow, transporter } from './mail';
import { erasureConfirmation, personalLetter } from './mail-templates';
import type { OpsActor } from './ops-api';
import { audit } from './records';

// Residents for the operations workbench (aletheia-ops ADR 0012): the founding-interest
// registrations and the e-residency and citizenship applications, read and acted on from
// ops.aletheiagov.org through the signed routes under /api/ops. The records stay here, sealed per
// person as before; the workbench keeps no copy. Every read and change is in the audit trail
// against `ops:<official id>`, never by name.

export const INTEREST_STATUSES = ['new', 'contacted', 'invited', 'applied', 'not_interested'] as const;
export type InterestStatus = (typeof INTEREST_STATUSES)[number];
export const isInterestStatus = (v: unknown): v is InterestStatus => (INTEREST_STATUSES as readonly unknown[]).includes(v);

export type InterestPii = { name: string; email: string; country: string; contribution: string };
const ERASED_INTEREST: InterestPii = { name: ERASED, email: '', country: '', contribution: '' };

/** What an official sees of one registration. */
export type InterestRow = {
  id: string;
  rev: number;
  registeredAt: string;
  updatedAt: string;
  status: InterestStatus;
  source: string | null;
  name: string;
  email: string;
  country: string;
  contribution: string;
  notes: { text: string; at: string; byName: string }[];
  history: { status: InterestStatus; at: string; byName: string }[];
  emails: { subject: string; at: string; byName: string }[];
};

const opsId = (a: OpsActor) => `ops:${a.id}`;

async function row(r: Doc<InterestRegistration>): Promise<InterestRow> {
  const pii = await openFields(r.subject, r.pii, 'founding-interest', ERASED_INTEREST);
  const notes = await Promise.all(
    (r.notes ?? []).map(async (n) => ({ text: (await openFields(r.subject, n.sealed, 'founding-interest-note', { text: ERASED })).text, at: n.at, byName: n.byName })),
  );
  return {
    id: r._id,
    rev: r._rev,
    registeredAt: r.createdAt,
    updatedAt: r.updatedAt ?? r.createdAt,
    status: isInterestStatus(r.status) ? r.status : 'new',
    source: r.source ?? null,
    name: pii.name,
    email: pii.email,
    country: pii.country,
    contribution: pii.contribution,
    notes,
    history: r.statusHistory ?? [],
    emails: r.emails ?? [],
  };
}

export async function listInterest(actor: OpsActor, status?: InterestStatus): Promise<InterestRow[]> {
  // Small collection (one row per person who registered): read whole, newest first.
  const { documents } = await interest().find(status && status !== 'new' ? { status } : {}, { limit: 1000 });
  const filtered = status === 'new' ? documents.filter((d) => !d.status || d.status === 'new') : documents;
  filtered.sort((a, b) => b.createdAt.localeCompare(a.createdAt));
  await audit({ category: 'Accounts', actor: opsId(actor), actorId: null, action: `Workbench listed founding-interest registrations (${status ?? 'all'}, ${filtered.length})` });
  return Promise.all(filtered.map(row));
}

async function load(id: string): Promise<Doc<InterestRegistration>> {
  const r = await interest().findById(id);
  return r ?? fail(404, 'This registration no longer exists.');
}

function expect(r: Doc<InterestRegistration>, rev: unknown) {
  if (r._rev !== rev) fail(409, 'Someone else changed this registration since you opened it. Reload and try again.');
}

export async function getInterest(actor: OpsActor, id: string): Promise<InterestRow> {
  const r = await load(id);
  await audit({ category: 'Accounts', actor: opsId(actor), actorId: null, action: `Workbench opened founding-interest registration ${id}` });
  return row(r);
}

export async function setInterestStatus(actor: OpsActor, id: string, status: InterestStatus, rev: unknown): Promise<InterestRow> {
  const r = await load(id);
  expect(r, rev);
  const from = isInterestStatus(r.status) ? r.status : 'new';
  if (from === status) return row(r);
  const at = new Date().toISOString();
  const next = await interest().updateOne(r._id, r._rev, { $set: { status, updatedAt: at, statusHistory: [...(r.statusHistory ?? []), { status, at, byName: actor.name }] } });
  await audit({ category: 'Accounts', actor: opsId(actor), actorId: null, action: `Workbench set founding-interest registration ${id} from ${from} to ${status}` });
  return row(next);
}

export async function addInterestNote(actor: OpsActor, id: string, text: string, rev: unknown): Promise<InterestRow> {
  const r = await load(id);
  expect(r, rev);
  const at = new Date().toISOString();
  // A note about a person is personal data: sealed under their key, shredded with them.
  const sealed = await sealFields(r.subject, { text }, 'founding-interest-note');
  const next = await interest().updateOne(r._id, r._rev, { $set: { updatedAt: at, notes: [...(r.notes ?? []), { sealed, at, byName: actor.name }] } });
  await audit({ category: 'Accounts', actor: opsId(actor), actorId: null, action: `Workbench added a note to founding-interest registration ${id}` });
  return row(next);
}

/**
 * Writes to the person from the State's address, with replies to info@. A first letter moves a
 * New registration to Contacted. The subject is kept in the history; the text is not stored.
 */
export async function emailInterest(actor: OpsActor, id: string, subject: string, message: string, rev: unknown): Promise<InterestRow> {
  if (!transporter()) fail(503, 'Email is not configured on stateofaletheia.org.');
  const r = await load(id);
  expect(r, rev);
  const pii = await openFields(r.subject, r.pii, 'founding-interest', ERASED_INTEREST);
  if (!pii.email) fail(410, 'This person asked for their details to be erased.');
  // The founding team keeps a copy of every letter, and replies reach the same addresses
  // (LETTER_COPY_TO, comma-separated).
  const team = (process.env.LETTER_COPY_TO ?? 'info@stateofaletheia.org,emeka@stateofaletheia.org').split(',').map((s) => s.trim()).filter(Boolean);
  const sent = await sendNow({ ...personalLetter({ to: pii.email, name: pii.name, subject, message, signer: actor.name }), bcc: team, replyTo: team });
  if (!sent) fail(502, 'The email could not be sent. Nothing was recorded; try again shortly.');
  const at = new Date().toISOString();
  const current: InterestStatus = isInterestStatus(r.status) ? r.status : 'new';
  const status: InterestStatus = current === 'new' ? 'contacted' : current;
  const next = await interest().updateOne(r._id, r._rev, {
    $set: {
      status,
      updatedAt: at,
      emails: [...(r.emails ?? []), { subject, at, byName: actor.name }],
      ...(status !== current ? { statusHistory: [...(r.statusHistory ?? []), { status, at, byName: actor.name }] } : {}),
    },
  });
  await audit({ category: 'Accounts', actor: opsId(actor), actorId: null, action: `Workbench emailed founding-interest registration ${id}` });
  return row(next);
}

/** Erasure on request: the person's key is shredded and the registration removed. */
export async function eraseInterest(actor: OpsActor, id: string, rev: unknown): Promise<void> {
  const r = await load(id);
  expect(r, rev);
  // Read the address before the key is destroyed, to confirm the erasure to the person.
  const pii = await openFields(r.subject, r.pii, 'founding-interest', ERASED_INTEREST);
  await shredSubjectKey(r.subject);
  await interest().deleteOne(r._id, r._rev);
  await audit({ category: 'Accounts', actor: opsId(actor), actorId: null, action: `Workbench erased founding-interest registration ${id} at the person's request` });
  if (pii.email && transporter()) await sendNow(erasureConfirmation({ to: pii.email, name: pii.name }));
}

// ---------------------------------------------------------------- applications

export type ResidencyApplicationRow = Awaited<ReturnType<typeof applicationView>> & { kycStatus: string; documentCount: number };

export async function listResidencyApplications(actor: OpsActor): Promise<ResidencyApplicationRow[]> {
  const { documents } = await applications().find({}, { sort: { submittedAt: -1 }, limit: 500 });
  const rows = await Promise.all(
    documents.map(async (a) => {
      const kyc = await kycStatus(a.accountId);
      return { ...(await applicationView(a)), kycStatus: kyc.status, documentCount: kyc.count };
    }),
  );
  await audit({ category: 'E-Residency', actor: opsId(actor), actorId: null, action: `Workbench listed residency and citizenship applications (${rows.length})` });
  return rows;
}

/** Approves or rejects, with the same effects as the officer console (certificates, citizenship). */
export async function decideFromOps(actor: OpsActor, id: string, decision: 'approve' | 'reject', note: string) {
  const app = await decideApplication(id, decision, note, { officerId: opsId(actor), _id: opsId(actor) });
  return { id: app._id, reference: app.reference, status: app.status };
}
