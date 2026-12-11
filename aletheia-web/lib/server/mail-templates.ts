import 'server-only';
import { renderLetter } from './mail-letter';

// Letters to founding members and to the founding team (layout in mail-letter.ts).

const SITE = {
  name: 'The Sovereign Covenant State of Aletheia',
  url: 'https://stateofaletheia.org',
  host: 'stateofaletheia.org',
  arms: 'https://stateofaletheia.org/brand/email-arms.png',
};

export type FoundingMember = { name: string; email: string; country: string; contribution: string };

/** To the person who registered. */
export function foundingMemberWelcome(m: FoundingMember) {
  return renderLetter({
    to: m.email,
    subject: 'Welcome to the founding community of Aletheia',
    preheader: 'Your registration as a founding member has been recorded.',
    kicker: 'Founding Community',
    heading: 'Welcome to the founding community',
    greeting: `Dear ${m.name},`,
    paragraphs: [
      'Thank you for registering your interest as a founding member of the Sovereign Covenant State of Aletheia. Your registration has been recorded, and you are now among the first people helping to build a nation founded on truth, covenant and the rule of law.',
    ],
    details: {
      title: 'Your registration',
      rows: [
        ['Name', m.name],
        ['Country', m.country],
        ...(m.contribution ? ([['How you would like to help', m.contribution]] as [string, string][]) : []),
      ],
    },
    steps: {
      title: 'What happens next',
      items: [
        'We will write to you as the founding community forms, with news of the Constitution, the seastead and the first platform.',
        'When positions open in the founding government, they are published at aletheiagov.org/opportunities.',
        'Registering is free and creates no obligation. It does not confer citizenship, and nothing is ever sold.',
      ],
    },
    closing: ['You may ask us to erase your details at any time by writing to info@stateofaletheia.org.'],
    signature: { name: 'Emeka Iwuagwu', role: 'Founder, on behalf of the Founding Team' },
    site: SITE,
  });
}

/** To the founding team. */
export function foundingMemberNotice(m: FoundingMember, notify: string) {
  return renderLetter({
    to: notify,
    subject: `New founding member: ${m.name} (${m.country})`,
    preheader: `${m.name} from ${m.country} registered on stateofaletheia.org.`,
    kicker: 'Founding Community · Notice',
    heading: 'A new founding member has registered',
    greeting: 'To the Founding Team,',
    paragraphs: ['A new founding-member registration was recorded on stateofaletheia.org.'],
    details: {
      title: 'Registration',
      rows: [
        ['Name', m.name],
        ['Email', m.email],
        ['Country', m.country],
        ...(m.contribution ? ([['How they would like to help', m.contribution]] as [string, string][]) : []),
      ],
    },
    signature: { name: 'stateofaletheia.org', role: 'Automatic notice' },
    valediction: null,
    site: SITE,
  });
}

/**
 * A personal letter from an official of the founding government to someone who registered
 * (written in the operations workbench). Replies go to info@stateofaletheia.org.
 */
export function personalLetter(l: { to: string; name: string; subject: string; message: string; signer: string }) {
  const paragraphs = l.message
    .split(/\r?\n\s*\r?\n/)
    .map((p) => p.replace(/\s*\r?\n\s*/g, ' ').trim())
    .filter(Boolean);
  return renderLetter({
    to: l.to,
    subject: l.subject,
    preheader: paragraphs[0]?.slice(0, 120) ?? l.subject,
    kicker: 'Founding Community',
    heading: l.subject,
    greeting: `Dear ${l.name},`,
    paragraphs,
    closing: ['To answer, simply reply to this email: it reaches the Founding Team at info@stateofaletheia.org and emeka@stateofaletheia.org.'],
    signature: { name: l.signer, role: 'On behalf of the Founding Government' },
    footerNote: 'Replies to this letter reach info@stateofaletheia.org and emeka@stateofaletheia.org. Aletheia never asks for payment, passwords or identity documents by email.',
    site: SITE,
  });
}

/** To the founding team, when someone submits an e-residency or citizenship application. */
export function applicationNotice(a: { reference: string; kind: string; nationality: string }, notify: string) {
  return renderLetter({
    to: notify,
    subject: `New ${a.kind} application: ${a.reference}`,
    preheader: `${a.reference} was submitted on stateofaletheia.org and is waiting for review.`,
    kicker: 'Registry · Notice',
    heading: `A new ${a.kind} application`,
    greeting: 'To the Founding Team,',
    paragraphs: [`Application ${a.reference} was submitted on stateofaletheia.org. Review it in the operations workbench under Residents.`],
    reference: { label: 'Reference', value: a.reference },
    details: { title: 'Application', rows: [['Kind', a.kind], ['Nationality', a.nationality]] },
    signature: { name: 'stateofaletheia.org', role: 'Automatic notice' },
    valediction: null,
    site: SITE,
  });
}

/** To someone whose founding-member registration was erased at their request. */
export function erasureConfirmation(m: { to: string; name: string }) {
  return renderLetter({
    to: m.to,
    subject: 'Your details have been erased',
    preheader: 'As you asked, we no longer hold your registration.',
    kicker: 'Founding Community',
    heading: 'Your details have been erased',
    greeting: `Dear ${m.name},`,
    paragraphs: [
      'As you asked, we have erased your registration as a founding member. Your name, email address, country and anything you wrote to us have been destroyed, together with the key that protected them, and cannot be recovered.',
      'This is the last letter you will receive from us about it. If you would like to take part again in future, you are welcome to register afresh at stateofaletheia.org.',
    ],
    signature: { name: 'The Founding Team', role: 'Sovereign Covenant State of Aletheia' },
    footerNote: 'Sent once, to confirm an erasure you asked for. Aletheia never asks for payment, passwords or identity documents by email.',
    site: SITE,
  });
}

/** A notification from the citizen portal, as a letter (lib/server/mail.ts sends it). */
export function portalLetter(m: { to: string; name: string; title: string; message: string; link: string | null }) {
  return renderLetter({
    to: m.to,
    subject: m.title,
    preheader: m.message.slice(0, 140),
    kicker: 'Citizen Portal',
    heading: m.title,
    greeting: m.name ? `Dear ${m.name},` : 'Dear applicant,',
    paragraphs: m.message.split(/\n\s*\n/).map((p) => p.trim()).filter(Boolean),
    ...(m.link ? { action: { label: 'Open the portal', href: m.link } } : {}),
    signature: { name: 'Registry of Citizens and Residents', role: 'Sovereign Covenant State of Aletheia' },
    valediction: null,
    footerNote: 'You receive these letters because email notices are on in your portal profile; you can turn them off under Profile Settings. Aletheia never asks for payment, passwords or identity documents by email.',
    site: SITE,
  });
}
