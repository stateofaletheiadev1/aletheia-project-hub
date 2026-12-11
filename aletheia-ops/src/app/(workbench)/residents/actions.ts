"use server";

import { revalidatePath } from "next/cache";
import { redirect } from "next/navigation";
import type { ActionResult } from "@/components/patterns/ActionForm";
import { INTEREST_STATUS_LABEL, isInterestStatus } from "@/domain/residents";
import { Refused } from "@/services/identity/identity";
import { addInterestNote, decideApplication, emailInterest, eraseInterest, setInterestStatus } from "@/services/residents/residents";
import { requireDeps, residents } from "@/server/runtime";
import { requirePermission } from "@/server/session";

// Acting on residents (ADR 0012). Each change is made on stateofaletheia.org, where the person is
// held, with the revision this page was drawn from; a stale page is refused there.

const ID = /^[0-9a-f-]{32,36}$/i;
const NOT_PAIRED = "The connection to stateofaletheia.org is not configured here.";

async function run(fn: () => Promise<void>, done: string, path: string): Promise<ActionResult> {
  try {
    await fn();
  } catch (e) {
    if (e instanceof Refused) return { error: e.message };
    throw e;
  }
  revalidatePath(path);
  return { done };
}

async function context(form: FormData) {
  const { official, actor } = await requirePermission("resident.update");
  const id = String(form.get("id") ?? "");
  const rev = Number(form.get("rev"));
  return { who: { actor, name: official.name }, id, rev, ok: ID.test(id) && Number.isInteger(rev), gw: residents() };
}

export async function setInterestStatusAction(_prev: ActionResult, form: FormData): Promise<ActionResult> {
  const { who, id, rev, ok, gw } = await context(form);
  const status = String(form.get("status") ?? "");
  const from = String(form.get("from") ?? "");
  if (!ok || !isInterestStatus(status) || !isInterestStatus(from)) return { error: "Choose a status." };
  if (status === from) return { error: `It is already ${INTEREST_STATUS_LABEL[status]}.` };
  if (!gw) return { error: NOT_PAIRED };
  return run(async () => setInterestStatus(await requireDeps(), gw, who, { id, status, from, rev }), `Status set to ${INTEREST_STATUS_LABEL[status]}.`, `/residents/${id}`);
}

export async function addNoteAction(_prev: ActionResult, form: FormData): Promise<ActionResult> {
  const { who, id, rev, ok, gw } = await context(form);
  const text = String(form.get("text") ?? "").trim();
  if (!ok || !text) return { error: "Write the note first." };
  if (text.length > 2000) return { error: "Keep the note under 2,000 characters." };
  if (!gw) return { error: NOT_PAIRED };
  return run(async () => addInterestNote(await requireDeps(), gw, who, { id, text, rev }), "Note saved.", `/residents/${id}`);
}

export async function emailAction(_prev: ActionResult, form: FormData): Promise<ActionResult> {
  const { who, id, rev, ok, gw } = await context(form);
  const subject = String(form.get("subject") ?? "").trim();
  const message = String(form.get("message") ?? "").trim();
  if (!ok || !subject || !message) return { error: "Write a subject and a message." };
  if (subject.length > 140 || message.length > 6000) return { error: "The subject or message is too long." };
  if (!gw) return { error: NOT_PAIRED };
  return run(async () => emailInterest(await requireDeps(), gw, who, { id, subject, message, rev }), "Sent. Replies go to info@ and emeka@stateofaletheia.org.", `/residents/${id}`);
}

export async function eraseAction(_prev: ActionResult, form: FormData): Promise<ActionResult> {
  const { who, id, rev, ok, gw } = await context(form);
  if (!ok) return { error: "Reload the page and try again." };
  if (form.get("confirm") !== "on") return { error: "Confirm that the person asked to be erased." };
  if (!gw) return { error: NOT_PAIRED };
  const r = await run(async () => eraseInterest(await requireDeps(), gw, who, { id, rev }), "Erased.", "/residents");
  if (r.error) return r;
  redirect("/residents?erased=1");
}

export async function decideAction(_prev: ActionResult, form: FormData): Promise<ActionResult> {
  const { official, actor } = await requirePermission("resident.update");
  const id = String(form.get("id") ?? "");
  const reference = String(form.get("reference") ?? "");
  const decision = String(form.get("decision") ?? "");
  const note = String(form.get("note") ?? "").trim();
  if (!ID.test(id) || !/^[A-Z]{3,5}-\d{4}-\d{6}$/.test(reference) || (decision !== "approve" && decision !== "reject")) return { error: "Choose approve or reject." };
  if (decision === "reject" && !note) return { error: "Give the reason; the applicant is told it." };
  if (note.length > 500) return { error: "Keep the note under 500 characters." };
  const gw = residents();
  if (!gw) return { error: NOT_PAIRED };
  return run(
    async () => {
      await decideApplication(await requireDeps(), gw, { actor, name: official.name }, { id, reference, decision, note });
    },
    decision === "approve" ? `${reference} approved. The applicant has been told.` : `${reference} rejected. The applicant has been told.`,
    "/residents/applications",
  );
}
