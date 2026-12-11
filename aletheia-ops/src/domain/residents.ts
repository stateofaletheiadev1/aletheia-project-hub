// Residents (ADR 0012): people who registered their interest as founding members, and the
// e-residency and citizenship applications, all held on stateofaletheia.org. The workbench reads
// and acts on them through that site's signed API and keeps no copy. This list mirrors
// aletheia-web lib/server/residents.ts; tests/unit/residents.test.ts pins it.

export const INTEREST_STATUSES = ["new", "contacted", "invited", "applied", "not_interested"] as const;
export type InterestStatus = (typeof INTEREST_STATUSES)[number];

export const INTEREST_STATUS_LABEL: Record<InterestStatus, string> = {
  new: "New",
  contacted: "Contacted",
  invited: "Invited to apply",
  applied: "Applied",
  not_interested: "Not interested",
};

export function isInterestStatus(value: string): value is InterestStatus {
  return (INTEREST_STATUSES as readonly string[]).includes(value);
}

/** One registration of interest, as stateofaletheia.org returns it (decrypted there). */
export type InterestRegistration = {
  id: string;
  rev: number;
  registeredAt: string;
  updatedAt: string;
  status: InterestStatus;
  /** The campaign tag of the link they arrived by, e.g. "fb-dec"; null when none. */
  source: string | null;
  name: string;
  email: string;
  country: string;
  contribution: string;
  notes: { text: string; at: string; byName: string }[];
  history: { status: InterestStatus; at: string; byName: string }[];
  emails: { subject: string; at: string; byName: string }[];
};

export type ResidencyDecision = "Pending" | "Approved" | "Rejected";

/** One e-residency or citizenship application. */
export type ResidencyApplication = {
  id: string;
  reference: string;
  type: "e-residency" | "citizenship";
  route: "e-residency" | "naturalisation" | "investor";
  applicant: string;
  email: string;
  nationality: string;
  dob: string;
  passportNumber: string;
  purpose: string;
  intendedEntity: string;
  status: ResidencyDecision;
  submittedAt: string;
  decidedAt: string | null;
  decisionNote: string | null;
  kycStatus: string;
  documentCount: number;
};

export const RESIDENCY_KIND_LABEL: Record<ResidencyApplication["route"], string> = {
  "e-residency": "E-residency",
  naturalisation: "Citizenship by naturalisation",
  investor: "Citizenship, covenant investor",
};

/** The letter the workbench offers when writing to someone who registered. Edited before sending. */
export function invitationDraft(name: string, signer: string): { subject: string; message: string } {
  const first = name.trim().split(/\s+/)[0] || name;
  return {
    subject: "Your registration with the State of Aletheia",
    message: [
      `Thank you for registering your interest in the Sovereign Covenant State of Aletheia, ${first}. I am writing personally to welcome you and to learn a little more about you.`,
      "Could you tell us what drew you to Aletheia, and how you would most like to take part: as a future e-resident, a citizen, a contributor to the founding government, or in another way?",
      "Reply to info@stateofaletheia.org and we will answer you directly. You can follow our progress at stateofaletheia.org.",
      `With best regards,\n${signer}`,
    ].join("\n\n"),
  };
}
