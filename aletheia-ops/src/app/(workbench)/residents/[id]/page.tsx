import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { ActionForm } from "@/components/patterns/ActionForm";
import { InlineAlert, PageHeader, SectionMark } from "@/components/ui/feedback";
import { Choice, Field, TextInput, Textarea } from "@/components/ui/form";
import { Timestamp } from "@/components/ui/Timestamp";
import { INTEREST_STATUSES, INTEREST_STATUS_LABEL, invitationDraft } from "@/domain/residents";
import { can } from "@/policy/roles";
import { residents } from "@/server/runtime";
import { requirePermission } from "@/server/session";
import { addNoteAction, emailAction, eraseAction, setInterestStatusAction } from "../actions";
import { InterestMark } from "../StatusMark";

export const metadata: Metadata = { title: "Founding interest" };

export default async function InterestPage({ params }: { params: Promise<{ id: string }> }) {
  const { official, actor } = await requirePermission("resident.read");
  const { id } = await params;
  if (!/^[0-9a-f-]{32,36}$/i.test(id)) notFound();
  const gw = residents();
  const p = gw ? await gw.getInterest(actor.id, id) : { unavailable: "the connection to stateofaletheia.org is not configured here" };
  if (p === null) notFound();
  const tz = official.timezone;
  const back = (
    <p className="text-meta">
      <Link href="/residents" className="link font-semibold">
        ← Everyone who registered
      </Link>
    </p>
  );
  if ("unavailable" in p) {
    return (
      <div className="mx-auto grid max-w-7xl gap-6">
        {back}
        <InlineAlert tone="danger" title="This registration cannot be shown just now">
          The workbench could not read it: {p.unavailable}. It is held on stateofaletheia.org and nothing has been lost. Try again shortly.
        </InlineAlert>
      </div>
    );
  }
  const mayAct = can(actor, "resident.update");
  const draft = invitationDraft(p.name, official.name);
  const hidden = (
    <>
      <input type="hidden" name="id" value={p.id} />
      <input type="hidden" name="rev" value={p.rev} />
    </>
  );
  const row = (label: string, value: React.ReactNode) => (
    <div className="grid gap-1 border-b border-rule py-3 sm:grid-cols-12 sm:gap-6">
      <dt className="caps text-ink-2 sm:col-span-3">{label}</dt>
      <dd className="text-ui text-ink sm:col-span-9">{value}</dd>
    </div>
  );
  // The story of this person, oldest first: status changes, letters and notes together.
  const timeline = [
    ...p.history.map((h) => ({ at: h.at, text: `Status set to ${INTEREST_STATUS_LABEL[h.status]}`, by: h.byName })),
    ...p.emails.map((m) => ({ at: m.at, text: `Letter sent: “${m.subject}”`, by: m.byName })),
  ].sort((a, b) => a.at.localeCompare(b.at));

  return (
    <div className="mx-auto grid max-w-7xl gap-6">
      {back}
      <PageHeader
        overline={<SectionMark n="P1">Founding interest</SectionMark>}
        title={p.name}
        lede={p.email ? <a href={`mailto:${p.email}`} className="link">{p.email}</a> : undefined}
        meta={
          <p className="text-meta text-ink-2">
            <InterestMark status={p.status} /> · Registered <Timestamp at={p.registeredAt} mode="date" timeZone={tz} /> · Held on stateofaletheia.org
          </p>
        }
      />

      <div className="grid gap-10 xl:grid-cols-12">
        <div className="grid content-start gap-10 xl:col-span-8">
          <dl className="border-t border-rule-strong">
            {row("Country", p.country)}
            {row("How they would help", p.contribution ? <span className="whitespace-pre-line">{p.contribution}</span> : <span className="text-ink-3">Not given</span>)}
            {row("Came from", p.source ?? <span className="text-ink-3">Unknown (no campaign link)</span>)}
            {row(
              "Notes",
              p.notes.length ? (
                <ul className="grid gap-3">
                  {p.notes.map((n, i) => (
                    <li key={i}>
                      <p className="whitespace-pre-line">{n.text}</p>
                      <p className="mt-1 text-meta text-ink-2">
                        {n.byName} · <Timestamp at={n.at} timeZone={tz} />
                      </p>
                    </li>
                  ))}
                </ul>
              ) : (
                <span className="text-ink-3">None</span>
              ),
            )}
            {row(
              "History",
              timeline.length ? (
                <ol className="grid gap-1">
                  {timeline.map((t, i) => (
                    <li key={i}>
                      <span className="font-semibold">{t.text}</span>
                      <span className="text-meta text-ink-2">
                        {" "}
                        · {t.by} · <Timestamp at={t.at} timeZone={tz} />
                      </span>
                    </li>
                  ))}
                </ol>
              ) : (
                <span className="text-ink-3">Registered; nothing done yet</span>
              ),
            )}
          </dl>

          {mayAct ? (
            <section aria-labelledby="write" className="border-t-2 border-authority pt-4">
              <h2 id="write" className="text-h3 text-ink">
                Write to {p.name.split(/\s+/)[0]}
              </h2>
              <p className="mt-1 text-meta text-ink-2">
                Sent from the State&apos;s address in the house letter, signed with your name. Replies go to info@stateofaletheia.org, and info@ and emeka@ get a hidden copy. A first letter moves
                New to Contacted.
              </p>
              <ActionForm action={emailAction} submit="Send letter" variant="primary" pendingLabel="Sending…" className="mt-4">
                {hidden}
                <Field id="subject" label="Subject">
                  <TextInput id="subject" name="subject" defaultValue={draft.subject} maxLength={140} required />
                </Field>
                <Field id="message" label="Message" hint="Leave an empty line between paragraphs.">
                  <Textarea id="message" name="message" defaultValue={draft.message} rows={12} maxLength={6000} required />
                </Field>
              </ActionForm>
            </section>
          ) : null}
        </div>

        {mayAct ? (
          <div className="grid content-start gap-10 xl:col-span-4">
            <section aria-labelledby="status" className="border-t-2 border-authority pt-4">
              <h2 id="status" className="text-h3 text-ink">
                Status
              </h2>
              <ActionForm action={setInterestStatusAction} submit="Save status" variant="primary" className="mt-4">
                {hidden}
                <input type="hidden" name="from" value={p.status} />
                <fieldset className="grid gap-2">
                  <legend className="sr-only">Status</legend>
                  {INTEREST_STATUSES.map((s) => (
                    <Choice key={s} type="radio" name="status" value={s} defaultChecked={p.status === s} label={INTEREST_STATUS_LABEL[s]} />
                  ))}
                </fieldset>
              </ActionForm>
            </section>

            <section aria-labelledby="note" className="border-t border-rule-strong pt-4">
              <h2 id="note" className="text-h3 text-ink">
                Add a note
              </h2>
              <p className="mt-1 text-meta text-ink-2">Only officials see notes. They are encrypted with the person&apos;s details.</p>
              <ActionForm action={addNoteAction} submit="Save note" className="mt-4">
                {hidden}
                <Field id="text" label="Note">
                  <Textarea id="text" name="text" rows={4} maxLength={2000} required />
                </Field>
              </ActionForm>
            </section>

            <section aria-labelledby="erase" className="border-t border-rule-strong pt-4">
              <h2 id="erase" className="text-h3 text-ink">
                Erase on request
              </h2>
              <p className="mt-1 text-meta text-ink-2">
                Only when the person asks. Their details, notes and key are destroyed on stateofaletheia.org and cannot be recovered.
              </p>
              <ActionForm action={eraseAction} submit="Erase permanently" variant="danger" pendingLabel="Erasing…" className="mt-4">
                {hidden}
                <Choice name="confirm" label="The person asked for their details to be erased." />
              </ActionForm>
            </section>
          </div>
        ) : null}
      </div>
    </div>
  );
}
