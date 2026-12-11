import type { Metadata } from "next";
import Link from "next/link";
import { EmptyRegister, InlineAlert, PageHeader, SectionMark } from "@/components/ui/feedback";
import { Timestamp } from "@/components/ui/Timestamp";
import { RESIDENCY_KIND_LABEL } from "@/domain/residents";
import { residents } from "@/server/runtime";
import { requirePermission } from "@/server/session";
import { DecisionMark } from "../StatusMark";

// E-residency and citizenship applications (ADR 0012), held on stateofaletheia.org. Those waiting
// for a decision come first.

export const metadata: Metadata = { title: "Residency applications" };

export default async function ResidencyApplicationsPage() {
  const { official, actor } = await requirePermission("resident.read");
  const gw = residents();
  const rows = gw ? await gw.listApplications(actor.id) : { unavailable: "the connection to stateofaletheia.org is not configured here" };
  const tz = official.timezone;
  const sorted = Array.isArray(rows) ? [...rows].sort((a, b) => Number(b.status === "Pending") - Number(a.status === "Pending") || b.submittedAt.localeCompare(a.submittedAt)) : [];
  const waiting = sorted.filter((r) => r.status === "Pending").length;

  return (
    <div className="mx-auto grid max-w-7xl gap-6">
      <PageHeader
        overline={<SectionMark n="P2">Residents</SectionMark>}
        title="Residency applications"
        lede="E-residency and citizenship applications made on stateofaletheia.org. Open one to approve or reject it; the applicant is told at once, and an approval issues their certificate."
        meta={Array.isArray(rows) ? <p className="text-meta text-ink-2">{waiting === 0 ? "None waiting for a decision." : `${waiting} waiting for a decision.`}</p> : undefined}
      />
      {!Array.isArray(rows) ? (
        <InlineAlert tone="danger" title="Applications cannot be shown just now">
          The workbench could not read them: {rows.unavailable}. Nothing has been lost; they are held on stateofaletheia.org. Try again shortly.
        </InlineAlert>
      ) : sorted.length === 0 ? (
        <EmptyRegister title="No applications yet.">
          <p>When someone applies for e-residency or citizenship on stateofaletheia.org, the application appears here.</p>
        </EmptyRegister>
      ) : (
        <ol className="grid border-t border-rule-strong">
          {sorted.map((a) => (
            <li key={a.id} className="group relative border-b border-rule py-4 hover:bg-sheet">
              <div className="grid gap-1 md:grid-cols-12 md:gap-6">
                <div className="md:col-span-5">
                  <Link href={`/residents/applications/${a.id}`} className="font-semibold text-ink after:absolute after:inset-0 group-hover:text-authority">
                    {a.applicant}
                  </Link>
                  <p className="tnum text-meta text-ink-2">{a.reference}</p>
                </div>
                <p className="text-meta text-ink md:col-span-3">{RESIDENCY_KIND_LABEL[a.route]}</p>
                <p className="text-meta text-ink-2 md:col-span-2">
                  <Timestamp at={a.submittedAt} mode="date" timeZone={tz} />
                </p>
                <p className="md:col-span-2">
                  <DecisionMark status={a.status} />
                </p>
              </div>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
