// Residents (ADR 0012). Held on stateofaletheia.org; this service checks the official's
// permission, asks the site, and records each change in the workbench's own audit register too
// (the site records it in its trail, against the same official's id).

import type { InterestStatus } from "@/domain/residents";
import { can, type Actor } from "@/policy/roles";
import type { Refusal, ResidentsGateway, Unavailable } from "@/ports/residents";
import { audit, type UnitOfWork } from "../audit";
import { Refused } from "../identity/identity";

type Who = { actor: Actor; name: string };

function settle<T>(r: T | Refusal | Unavailable, what: string): T {
  if (r && typeof r === "object" && "unavailable" in r) throw new Refused(`${what}: ${r.unavailable}.`);
  if (r && typeof r === "object" && "refused" in r) throw new Refused(r.refused);
  return r as T;
}

function mayUpdate(actor: Actor) {
  if (!can(actor, "resident.update")) throw new Refused("You may not act on residents.");
}

const target = (id: string) => ({ type: "interest", id });

export async function setInterestStatus(uow: UnitOfWork, gw: ResidentsGateway, who: Who, input: { id: string; status: InterestStatus; from: InterestStatus; rev: number }) {
  mayUpdate(who.actor);
  settle(await gw.setInterestStatus({ id: who.actor.id, name: who.name }, input.id, input.status, input.rev), "The status was not changed");
  await audit(uow, { actorId: who.actor.id, action: "resident.status", target: target(input.id), details: { from: input.from, to: input.status } });
}

export async function addInterestNote(uow: UnitOfWork, gw: ResidentsGateway, who: Who, input: { id: string; text: string; rev: number }) {
  mayUpdate(who.actor);
  settle(await gw.addInterestNote({ id: who.actor.id, name: who.name }, input.id, input.text, input.rev), "The note was not saved");
  await audit(uow, { actorId: who.actor.id, action: "resident.note", target: target(input.id) });
}

export async function emailInterest(uow: UnitOfWork, gw: ResidentsGateway, who: Who, input: { id: string; subject: string; message: string; rev: number }) {
  mayUpdate(who.actor);
  settle(await gw.emailInterest({ id: who.actor.id, name: who.name }, input.id, { subject: input.subject, message: input.message }, input.rev), "The email was not sent");
  await audit(uow, { actorId: who.actor.id, action: "resident.email", target: target(input.id) });
}

export async function eraseInterest(uow: UnitOfWork, gw: ResidentsGateway, who: Who, input: { id: string; rev: number }) {
  mayUpdate(who.actor);
  settle(await gw.eraseInterest({ id: who.actor.id, name: who.name }, input.id, input.rev), "Nothing was erased");
  await audit(uow, { actorId: who.actor.id, action: "resident.erase", target: target(input.id) });
}

export async function decideApplication(uow: UnitOfWork, gw: ResidentsGateway, who: Who, input: { id: string; reference: string; decision: "approve" | "reject"; note: string }) {
  mayUpdate(who.actor);
  const r = settle(await gw.decide({ id: who.actor.id, name: who.name }, input.id, input.decision, input.note), "No decision was recorded");
  await audit(uow, { actorId: who.actor.id, action: input.decision === "approve" ? "residency.approve" : "residency.reject", target: { type: "residency_application", id: input.reference } });
  return r;
}
