// The workbench's letters (ADR 0013). Plain, specific and short: who did what, to what, when, and
// what the reader should do next. No letter asks for a password, a code or a payment, and every
// link points at ops.aletheiagov.org or aletheiagov.org, so a genuine letter is easy to tell
// from an impersonation. Times are given in UTC, which every official can convert.

import type { Letter } from "@/ports/mail";

export const TEAM = ["info@stateofaletheia.org", "emeka@stateofaletheia.org"];
const KICKER = "Government Operations";
const AUTOMATIC = { name: "Government Operations", role: "Sovereign Covenant State of Aletheia" };
const FOOTER = "Sent by the operations workbench of the Government of Aletheia. Replies reach info@stateofaletheia.org and emeka@stateofaletheia.org. We never ask for your password or sign-in code by email.";

export type Person = { name: string; email: string };

export function when(iso: string): string {
  const d = new Date(iso);
  const date = d.toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" });
  const time = d.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", timeZone: "UTC" });
  return `${date} at ${time} UTC`;
}

const first = (name: string) => name.trim().split(/\s+/)[0] || name;

/** An automatic notice to one official. */
function notice(to: Person, l: Omit<Letter, "to" | "kicker" | "greeting" | "signature" | "valediction" | "replyTo" | "footerNote"> & { kicker?: string }): Letter {
  return { kicker: KICKER, ...l, to: to.email, greeting: `Dear ${to.name},`, signature: AUTOMATIC, valediction: null, replyTo: TEAM, footerNote: FOOTER };
}

const reasonRow = (reason?: string | null): [string, string][] => (reason?.trim() ? [["Reason given", reason.trim()]] : []);

// ---------------------------------------------------------------- accounts

export function invitation(p: { to: Person; by: Person; access: string[]; link: string; expiresAt: string; pending: number; base: string }): Letter {
  return {
    to: p.to.email,
    replyTo: TEAM,
    subject: "Your account on the Aletheia operations workbench",
    preheader: `${p.by.name} has opened an account for you. Choose a password to start.`,
    kicker: KICKER,
    heading: "An account has been opened for you",
    greeting: `Dear ${p.to.name},`,
    paragraphs: [
      `${p.by.name} has opened an account for you on the operations workbench, where the founding government of Aletheia drafts, reviews and publishes its records.`,
      `To begin, choose your password with the button below. The link can be used once and expires on ${when(p.expiresAt)}. If it runs out, ask ${first(p.by.name)} for a new one.`,
      ...(p.pending
        ? [`${p.pending === 1 ? "One of your roles is" : `${p.pending} of your roles are`} privileged and must be confirmed by a second administrator. You will be told when that happens.`]
        : []),
    ],
    ...(p.access.length ? { details: { title: "Your access", rows: p.access.map((a) => ["Role", a] as [string, string]) } } : {}),
    action: { label: "Choose your password", href: p.link },
    closing: [`After that you can sign in at any time at ${p.base.replace(/^https:\/\//, "")} with this email address. If you were not expecting this letter, you can ignore it: nothing happens until a password is chosen.`],
    signature: { name: p.by.name, role: "Government of Aletheia" },
    valediction: "Yours sincerely,",
    footerNote: FOOTER,
  };
}

export function welcome(p: { to: Person; at: string; twoStep: boolean; base: string }): Letter {
  return notice(p.to, {
    subject: "Your workbench account is ready",
    preheader: "Your password is set and you are signed in.",
    heading: "Your account is ready",
    paragraphs: [
      `Your password was set on ${when(p.at)} and your account is now active. Sign in at any time with this email address.`,
      p.twoStep
        ? "Two-step sign-in is on, so you will be asked for a code from your authenticator app each time."
        : "We recommend turning on two-step sign-in, which asks for a code from an authenticator app as well as your password. You can do it under Your account.",
    ],
    action: { label: "Open the workbench", href: p.base },
  });
}

export function invitationAccepted(p: { to: Person; who: Person; at: string; base: string; whoId: string }): Letter {
  return notice(p.to, {
    subject: `${p.who.name} has joined the workbench`,
    preheader: `${p.who.name} accepted your invitation.`,
    heading: "Your invitation was accepted",
    paragraphs: [`${p.who.name} accepted your invitation and set a password on ${when(p.at)}. Their account is now active.`],
    action: { label: `View ${first(p.who.name)}'s access`, href: `${p.base}/officials/${p.whoId}` },
  });
}

export function accessChanged(p: { to: Person; by: Person; kind: "grant" | "remove"; role: string; at: string; reason?: string; confirmedBy?: Person }): Letter {
  const granted = p.kind === "grant";
  return notice(p.to, {
    subject: "Your access on the workbench has changed",
    preheader: granted ? `You have been given the role of ${p.role}.` : `Your role of ${p.role} has been removed.`,
    heading: granted ? "You have a new role" : "A role has been removed",
    paragraphs: [
      granted ? `${p.by.name} has given you the role of ${p.role}.` : `${p.by.name} has removed your role of ${p.role}.`,
      ...(p.confirmedBy ? [`As the role is privileged, the change was confirmed by ${p.confirmedBy.name} on ${when(p.at)}.`] : []),
      "The change applies from your next sign-in. If you are signed in now, you will be asked to sign in again.",
    ],
    details: { title: "The change", rows: [[granted ? "Role given" : "Role removed", p.role], ...reasonRow(p.reason)] },
  });
}

export function confirmationNeeded(p: { to: Person; by: Person; target: Person; kind: "grant" | "remove"; role: string; reason?: string; link: string }): Letter {
  return notice(p.to, {
    subject: `Please confirm: a role change for ${p.target.name}`,
    preheader: `${p.by.name} proposes a privileged role change that needs a second administrator.`,
    heading: "A role change needs your confirmation",
    paragraphs: [
      `${p.by.name} proposes to ${p.kind === "grant" ? "give" : "remove"} ${p.target.name}${p.kind === "grant" ? " the role of " : "'s role of "}${p.role}.`,
      "The role is privileged, so the change does not take effect until a second administrator confirms it. You can confirm or reject it from the official's page.",
    ],
    details: { title: "Proposed change", rows: [["Official", p.target.name], [p.kind === "grant" ? "Role to give" : "Role to remove", p.role], ...reasonRow(p.reason)] },
    action: { label: "Review the change", href: p.link },
  });
}

export function proposalDecided(p: { to: Person; by: Person; target: Person; role: string; confirmed: boolean; reason?: string | null }): Letter {
  return notice(p.to, {
    subject: p.confirmed ? `Confirmed: the role change for ${p.target.name}` : `Not confirmed: the role change for ${p.target.name}`,
    preheader: `${p.by.name} ${p.confirmed ? "confirmed" : "rejected"} the change you proposed.`,
    heading: p.confirmed ? "Your proposal was confirmed" : "Your proposal was not confirmed",
    paragraphs: [
      p.confirmed
        ? `${p.by.name} confirmed the change you proposed for ${p.target.name} (${p.role}). It applies from their next sign-in.`
        : `${p.by.name} did not confirm the change you proposed for ${p.target.name} (${p.role}). Nothing has changed.`,
    ],
    ...(p.reason?.trim() ? { details: { title: "Their note", rows: [["Reason", p.reason.trim()]] as [string, string][] } } : {}),
  });
}

export function accountState(p: { to: Person; by: Person; state: "suspend" | "reinstate" | "revoke" | "withdraw"; at: string; reason?: string; base: string }): Letter {
  if (p.state === "withdraw") {
    return notice(p.to, {
      subject: "Your invitation to the workbench has been withdrawn",
      preheader: "The link in your invitation no longer works.",
      heading: "Your invitation has been withdrawn",
      paragraphs: [
        `${p.by.name} withdrew your invitation on ${when(p.at)}. The link in it no longer works, and no account was opened in your name.`,
        "If you were expecting to join, reply to this letter and we will look into it.",
      ],
      ...(p.reason?.trim() ? { details: { title: "Details", rows: reasonRow(p.reason) } } : {}),
    });
  }
  if (p.state === "reinstate") {
    return notice(p.to, {
      subject: "Your workbench account has been reinstated",
      preheader: "You can sign in again.",
      heading: "Your account is active again",
      paragraphs: [`${p.by.name} reinstated your account on ${when(p.at)}. You can sign in again with your usual email address and password.`],
      ...(p.reason?.trim() ? { details: { title: "Details", rows: reasonRow(p.reason) } } : {}),
      action: { label: "Sign in", href: `${p.base}/sign-in` },
    });
  }
  const suspended = p.state === "suspend";
  return notice(p.to, {
    subject: suspended ? "Your workbench account has been suspended" : "Your access to the workbench has ended",
    preheader: suspended ? "You have been signed out." : "Your account has been closed.",
    heading: suspended ? "Your account is suspended" : "Your access has ended",
    paragraphs: [
      suspended
        ? `${p.by.name} suspended your account on ${when(p.at)}. You have been signed out everywhere and cannot sign in while it is suspended.`
        : `${p.by.name} closed your account on ${when(p.at)}. You have been signed out everywhere and can no longer sign in.`,
      "If you believe this is a mistake, reply to this letter.",
    ],
    ...(p.reason?.trim() ? { details: { title: "Details", rows: reasonRow(p.reason) } } : {}),
  });
}

// ---------------------------------------------------------------- security

const NOT_YOU = "If this was not you, reply to this letter straight away so that we can lock the account.";

export function passwordChanged(p: { to: Person; at: string }): Letter {
  return notice(p.to, {
    kicker: "Account security",
    subject: "Your workbench password was changed",
    preheader: `Changed on ${when(p.at)}.`,
    heading: "Your password was changed",
    paragraphs: [`The password for your workbench account was changed on ${when(p.at)}. Any other devices that were signed in have been signed out.`, NOT_YOU],
  });
}

export function twoStep(p: { to: Person; at: string; on: boolean }): Letter {
  return notice(p.to, {
    kicker: "Account security",
    subject: p.on ? "Two-step sign-in is now on" : "Two-step sign-in has been turned off",
    preheader: p.on ? "You will be asked for a code each time you sign in." : "Your account now asks for a password only.",
    heading: p.on ? "Two-step sign-in is on" : "Two-step sign-in is off",
    paragraphs: p.on
      ? [`You turned on two-step sign-in on ${when(p.at)}. From now on you will be asked for a code from your authenticator app each time you sign in. Keep the app on a phone only you use.`, NOT_YOU]
      : [`Two-step sign-in was turned off for your account on ${when(p.at)}. You now sign in with your password alone. You can turn it back on at any time under Your account.`, NOT_YOU],
  });
}

export function accountLocked(p: { to: Person; at: string; until?: string }): Letter {
  return notice(p.to, {
    kicker: "Account security",
    subject: "Your workbench account was locked",
    preheader: "Several sign-in attempts failed.",
    heading: "Your account was locked for a short time",
    paragraphs: [
      `Several attempts to sign in to your account failed, so on ${when(p.at)} it was locked for 15 minutes${p.until ? `, until ${when(p.until)}` : ""}. Nothing else has changed.`,
      "If it was you, simply wait and try again. If it was not, change your password once the lock ends and turn on two-step sign-in under Your account. You can also reply to this letter.",
    ],
  });
}

export function sessionEnded(p: { to: Person; by: Person; at: string }): Letter {
  return notice(p.to, {
    kicker: "Account security",
    subject: "One of your workbench sessions was ended",
    preheader: `${p.by.name} signed one of your devices out.`,
    heading: "A device was signed out",
    paragraphs: [`${p.by.name} ended one of your sessions on ${when(p.at)}, so that device has been signed out. You can sign in again as usual.`],
  });
}

// ---------------------------------------------------------------- records

export type RecordInfo = { noun: string; title: string; institution: string; link: string; reference?: string; publicUrl?: string };

const titled = (r: RecordInfo) => `“${r.title || `Untitled ${r.noun}`}”`;
const short = (r: RecordInfo) => r.title || `Untitled ${r.noun}`;

/** To someone who can take the next step. `step` is what they can do, e.g. "review it". */
export function waitingForYou(p: { to: Person; by: Person | null; did: string; record: RecordInfo; step: string }): Letter {
  return notice(p.to, {
    subject: `Waiting for you: ${short(p.record)}`,
    preheader: `${p.record.institution}: ${p.step}.`,
    heading: `A ${p.record.noun} is waiting for you`,
    paragraphs: [
      `${p.by ? p.by.name : "The workbench"} ${p.did} the ${p.record.noun} ${titled(p.record)} in ${p.record.institution}. It is now with you to ${p.step}.`,
    ],
    ...(p.record.reference ? { reference: { label: "Reference", value: p.record.reference } } : {}),
    action: { label: `Open the ${p.record.noun}`, href: p.record.link },
  });
}

type AuthorNews = "returned" | "rejected" | "approved" | "published" | "publication_failed" | "withdrawn" | "removed" | "correction" | "archived" | "reopened";

/** To the authors of a record, about what happened to it. */
export function forAuthor(p: { to: Person; by: Person | null; news: AuthorNews; record: RecordInfo; reason?: string | null; version?: number }): Letter {
  const r = p.record;
  const who = p.by ? p.by.name : "The workbench";
  const text: Record<AuthorNews, { subject: string; heading: string; body: string[] }> = {
    returned: { subject: `Returned for revision: ${short(r)}`, heading: "Your draft was returned for revision", body: [`${who} returned the ${r.noun} ${titled(r)} to you for revision.`, "Make the changes asked for and submit it again."] },
    rejected: { subject: `Not approved: ${short(r)}`, heading: `Your ${r.noun} was not approved`, body: [`${who} rejected the ${r.noun} ${titled(r)}. It will not go further in its present form.`] },
    approved: { subject: `Approved: ${short(r)}`, heading: `Your ${r.noun} was approved`, body: [`${who} approved ${p.version ? `version ${p.version} of ` : ""}the ${r.noun} ${titled(r)}.`, "It now goes on to the next step; you will hear when it is published."] },
    published: { subject: `Published: ${short(r)}`, heading: `Your ${r.noun} is on the public record`, body: [`The ${r.noun} ${titled(r)} has been published on aletheiagov.org${r.reference ? ` under the reference ${r.reference}` : ""}.`] },
    publication_failed: { subject: `Not published: ${short(r)}`, heading: "Publication did not go through", body: [`aletheiagov.org did not accept the ${r.noun} ${titled(r)} for publication. The publishing officer has been told and it can be sent again once the problem is fixed.`] },
    withdrawn: { subject: `Withdrawn: ${short(r)}`, heading: `Your ${r.noun} was withdrawn`, body: [`${who} withdrew the ${r.noun} ${titled(r)}.`] },
    removed: { subject: `Removed from the public record: ${short(r)}`, heading: "Withdrawn from the public record", body: [`The ${r.noun} ${titled(r)} has been withdrawn from aletheiagov.org. Its page remains, with a notice that it was withdrawn.`] },
    correction: { subject: `Correction started: ${short(r)}`, heading: "A correction has been started", body: [`${who} started a correction of the ${r.noun} ${titled(r)}. The published version stays as it is until the corrected one is approved and published.`] },
    archived: { subject: `Archived: ${short(r)}`, heading: `Your ${r.noun} was archived`, body: [`${who} archived the ${r.noun} ${titled(r)}.`] },
    reopened: { subject: `Reopened: ${short(r)}`, heading: `Your ${r.noun} was reopened`, body: [`${who} reopened the ${r.noun} ${titled(r)}, so it can be worked on again.`] },
  };
  const t = text[p.news];
  return notice(p.to, {
    subject: t.subject,
    preheader: t.body[0]!.slice(0, 140),
    heading: t.heading,
    paragraphs: t.body,
    ...(r.reference ? { reference: { label: "Reference", value: r.reference } } : {}),
    ...(p.reason?.trim() ? { details: { title: "Their note", rows: [["Reason", p.reason.trim()]] as [string, string][] } } : {}),
    action: p.news === "published" && r.publicUrl ? { label: "See it on aletheiagov.org", href: r.publicUrl } : { label: `Open the ${r.noun}`, href: r.link },
  });
}
