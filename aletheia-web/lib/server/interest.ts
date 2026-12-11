import 'server-only';
import { randomUUID } from 'node:crypto';
import { ConflictError } from '@aletheia/aletheiadb';
import { collection } from './db';
import { blindIndex, sealFields, type Sealed } from './envelope';

// Founding-member interest: name, email, country and an optional note, nothing else. No
// identity documents, no payment. Personal fields are sealed under a per-registration key,
// so `npm run erase-person` style shredding works the same way as for accounts.

export const CONSENT_VERSION = '2026-10-20';

export type InterestRegistration = {
  subject: string;
  /** Blind index of the email, so a second registration with the same address is recognised. */
  emailIndex: string;
  pii: Sealed;
  consentVersion: string;
  createdAt: string;
  /** Where the person came from: the `src` or `utm_source` of the link they arrived by (e.g. "fb-dec"). */
  source?: string | null;
  // Follow-up from the operations workbench (lib/server/residents.ts). Missing on older records,
  // which read as New.
  status?: string;
  updatedAt?: string;
  statusHistory?: { status: 'new' | 'contacted' | 'invited' | 'applied' | 'not_interested'; at: string; byName: string }[];
  notes?: { sealed: Sealed; at: string; byName: string }[];
  emails?: { subject: string; at: string; byName: string }[];
};

export const interest = () => collection<InterestRegistration>('founding_interest');

/** A campaign tag from a link: letters, digits, dot, dash and underscore, at most 40. */
export function cleanSource(value: unknown): string | null {
  const s = typeof value === 'string' ? value.trim().toLowerCase().slice(0, 40) : '';
  return /^[a-z0-9._-]+$/.test(s) ? s : null;
}

/** Records a registration. Registering the same email twice is not an error: the first stands. */
export async function registerInterest(fields: { name: string; email: string; country: string; contribution: string }, source: string | null = null): Promise<'created' | 'exists'> {
  const emailIndex = blindIndex('interest-email', fields.email);
  if (await interest().findOne({ emailIndex })) return 'exists';
  const subject = `interest:${randomUUID()}`;
  try {
    await interest().insertOne({
      subject,
      emailIndex,
      pii: await sealFields(subject, fields, 'founding-interest'),
      consentVersion: CONSENT_VERSION,
      createdAt: new Date().toISOString(),
      source,
      status: 'new',
    });
    return 'created';
  } catch (e) {
    if (e instanceof ConflictError) return 'exists';
    throw e;
  }
}
