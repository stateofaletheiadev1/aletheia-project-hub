// Residents on stateofaletheia.org (ADR 0012). One adapter: signed requests to that site.

import type { InterestRegistration, InterestStatus, ResidencyApplication } from "@/domain/residents";

export type Unavailable = { unavailable: string };
export type Refusal = { refused: string; conflict?: boolean };
export type Official = { id: string; name: string };

export interface ResidentsGateway {
  listInterest(actorId: string, status?: InterestStatus): Promise<InterestRegistration[] | Unavailable>;
  getInterest(actorId: string, id: string): Promise<InterestRegistration | null | Unavailable>;
  /** Every change carries the revision the official saw; a stale one is refused as a conflict. */
  setInterestStatus(actor: Official, id: string, status: InterestStatus, rev: number): Promise<InterestRegistration | Refusal | Unavailable>;
  addInterestNote(actor: Official, id: string, text: string, rev: number): Promise<InterestRegistration | Refusal | Unavailable>;
  emailInterest(actor: Official, id: string, letter: { subject: string; message: string }, rev: number): Promise<InterestRegistration | Refusal | Unavailable>;
  eraseInterest(actor: Official, id: string, rev: number): Promise<{ erased: true } | Refusal | Unavailable>;
  listApplications(actorId: string): Promise<ResidencyApplication[] | Unavailable>;
  decide(actor: Official, id: string, decision: "approve" | "reject", note: string): Promise<{ reference: string; status: string } | Refusal | Unavailable>;
}
