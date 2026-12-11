import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { ActionForm } from "@/components/patterns/ActionForm";
import { InlineAlert, PageHeader, SectionMark } from "@/components/ui/feedback";
import { Choice, Field, Textarea } from "@/components/ui/form";
import { Timestamp } from "@/components/ui/Timestamp";
import { RESIDENCY_KIND_LABEL } from "@/domain/residents";
import { can } from "@/policy/roles";
import { residents } from "@/server/runtime";
import { requirePermission } from "@/server/session";
import { decideAction } from "../../actions";
import { DecisionMark } from "../../StatusMark";

export const metadata: Metadata = { title: "Residency application" };

export default async function ResidencyApplicationPage({ params }: { params: Promise<{ id: string }> }) {
  const { official, actor } = await requirePermission("resident.read");
  const { id } = await params;
  if (!/^[0-9a-f-]{32,36}$/i.test(id)) notFound();
  const gw = residents();
  const rows = gw ? await gw.listApplications(actor.id) : { unavailable: "the connection to stateofaletheia.org is not configured here" };
  const back = (
    <p className="text-meta">
      <Link href="/residents/applications" className="link font-semibold">
        ← All residency applications
      </Link>
    </p>
  );
  if (!Array.isArray(rows)) {
    return (
      <div className="mx-auto grid max-w-7xl gap-6">
        {back}
        <InlineAlert tone="danger" title="This application cannot be shown just now">
          The workbench could not read it: {rows.unavailable}. It is held on stateofaletheia.org and nothing has been lost. Try again shortly.
        </InlineAlert>
      </div>
    );
  }
  const a = rows.find((r) => r.id === id);
  if (!a) notFound();
  const tz = official.timezone;
  const row = (label: string, value: React.ReactNode) => (
    <div className="grid gap-1 border-b border-rule py-3 sm:grid-cols-12 sm:gap-6">
      <dt className="caps text-ink-2 sm:col-span-3">{label}</dt>
      <dd className="text-ui text-ink sm:col-span-9">{value}</dd>
    </div>
  );

  return (
    <div className="mx-auto grid max-w-7xl gap-6">
      {back}
      <PageHeader
        overline={<SectionMark n="P2">{a.reference}</SectionMark>}
        title={a.applicant}
        lede={a.email ? <a href={`mailto:${a.email}`} className="link">{a.email}</a> : undefined}
        meta={
          <p className="text-meta text-ink-2">
            <DecisionMark status={a.status} /> · Submitted <Timestamp at={a.submittedAt} mode="date" timeZone={tz} /> · Held on stateofaletheia.org
          </p>
        }
      />
      <div className="grid gap-10 xl:grid-cols-12">
        <dl className="border-t border-rule-strong xl:col-span-8">
          {row("Applying for", RESIDENCY_KIND_LABEL[a.route])}
          {row("Nationality", a.nationality)}
          {row("Date of birth", a.dob)}
          {row("Passport number", <span className="tnum">{a.passportNumber}</span>)}
          {row("Purpose", a.purpose)}
          {a.intendedEntity ? row("Intended company", a.intendedEntity) : null}
          {row("Identity documents", `${a.documentCount} uploaded · ${a.kycStatus}`)}
          {a.status !== "Pending"
            ? row(
                "Decision",
                <>
                  <DecisionMark status={a.status} />
                  {a.decidedAt ? (
                    <span className="text-meta text-ink-2">
                      {" "}
                      · <Timestamp at={a.decidedAt} timeZone={tz} />
                    </span>
                  ) : null}
                  {a.decisionNote ? <p className="mt-1 whitespace-pre-line">{a.decisionNote}</p> : null}
                </>,
              )
            : null}
        </dl>

        {a.status === "Pending" && can(actor, "resident.update") ? (
          <section aria-labelledby="decide" className="border-t-2 border-authority pt-4 xl:col-span-4">
            <h2 id="decide" className="text-h3 text-ink">
              Decision
            </h2>
            <p className="mt-1 text-meta text-ink-2">
              {a.documentCount === 0 ? "No identity documents have been uploaded yet. " : ""}An approval grants {a.type === "e-residency" ? "e-residency for three years and issues the certificate" : "citizenship, which takes effect when the oath is sworn"}. The applicant is told either way. This cannot be undone here.
            </p>
            <ActionForm action={decideAction} submit="Record decision" variant="primary" className="mt-4">
              <input type="hidden" name="id" value={a.id} />
              <input type="hidden" name="reference" value={a.reference} />
              <fieldset className="grid gap-2">
                <legend className="sr-only">Decision</legend>
                <Choice type="radio" name="decision" value="approve" label="Approve" />
                <Choice type="radio" name="decision" value="reject" label="Reject" />
              </fieldset>
              <Field id="note" label="Note to the applicant" hint="Required when rejecting; the applicant reads it." optional>
                <Textarea id="note" name="note" rows={4} maxLength={500} />
              </Field>
            </ActionForm>
          </section>
        ) : null}
      </div>
    </div>
  );
}
