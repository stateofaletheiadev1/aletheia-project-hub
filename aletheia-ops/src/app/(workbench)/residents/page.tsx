import type { Metadata } from "next";
import Link from "next/link";
import { FilterBar } from "@/components/patterns/FilterBar";
import { EmptyRegister, InlineAlert, PageHeader, SectionMark } from "@/components/ui/feedback";
import { Timestamp } from "@/components/ui/Timestamp";
import { INTEREST_STATUSES, INTEREST_STATUS_LABEL, isInterestStatus, type InterestStatus } from "@/domain/residents";
import { residents } from "@/server/runtime";
import { requirePermission } from "@/server/session";
import { InterestMark } from "./StatusMark";

// Founding interest (ADR 0012): people who registered on stateofaletheia.org. Held there and shown
// here through that site's signed API; the workbench keeps no copy.

export const metadata: Metadata = { title: "Founding interest" };

export default async function FoundingInterestPage({ searchParams }: { searchParams: Promise<{ status?: string; erased?: string }> }) {
  const { official, actor } = await requirePermission("resident.read");
  const sp = await searchParams;
  const status: InterestStatus | undefined = isInterestStatus(sp.status ?? "") ? (sp.status as InterestStatus) : undefined;
  const gw = residents();
  const rows = gw ? await gw.listInterest(actor.id, status) : { unavailable: "the connection to stateofaletheia.org is not configured here" };
  const tz = official.timezone;

  return (
    <div className="mx-auto grid max-w-7xl gap-6">
      <PageHeader
        overline={<SectionMark n="P1">Residents</SectionMark>}
        title="Founding interest"
        lede="People who registered their interest as founding members on stateofaletheia.org, newest first. Open a person to write to them, add a note, set where they are, or erase them on request."
      />
      {sp.erased ? (
        <InlineAlert tone="success" title="Erased">
          The registration and the person&apos;s key were removed from stateofaletheia.org. It cannot be recovered.
        </InlineAlert>
      ) : null}
      <FilterBar
        action="/residents"
        filters={[{ name: "status", label: "Status", options: INTEREST_STATUSES.map((s) => ({ value: s, label: INTEREST_STATUS_LABEL[s] })) }]}
        values={{ status }}
        noun={["person", "people"]}
        total={Array.isArray(rows) ? { shown: rows.length, of: rows.length } : undefined}
      />

      {!Array.isArray(rows) ? (
        <InlineAlert tone="danger" title="Registrations cannot be shown just now">
          The workbench could not read them: {rows.unavailable}. Nothing has been lost; they are held on stateofaletheia.org. Try again shortly.
        </InlineAlert>
      ) : rows.length === 0 ? (
        <EmptyRegister title={status ? "Nobody with this status." : "Nobody has registered yet."}>
          <p>When someone registers at stateofaletheia.org/founding-members, they appear here.</p>
        </EmptyRegister>
      ) : (
        <>
          <table className="hidden w-full table-fixed border-collapse text-ui md:table">
            <caption className="sr-only">Founding-interest registrations, newest first</caption>
            <thead>
              <tr className="border-b border-rule-strong">
                <th scope="col" className="caps h-10 pr-3 text-left text-ink-2">
                  Person
                </th>
                <th scope="col" className="caps h-10 w-40 px-3 text-left text-ink-2">
                  Country
                </th>
                <th scope="col" className="caps hidden h-10 px-3 text-left text-ink-2 lg:table-cell">
                  How they would help
                </th>
                <th scope="col" className="caps h-10 w-28 px-3 text-left text-ink-2">
                  Came from
                </th>
                <th scope="col" className="caps h-10 w-32 px-3 text-left text-ink-2">
                  Registered
                </th>
                <th scope="col" className="caps h-10 w-36 pl-3 text-left text-ink-2">
                  Status
                </th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.id} className="group relative border-b border-rule hover:bg-sheet">
                  <td className="py-3 pr-3 align-top">
                    <Link href={`/residents/${r.id}`} className="font-semibold text-ink after:absolute after:inset-0 group-hover:text-authority">
                      {r.name}
                    </Link>
                    <p className="truncate text-meta text-ink-2">{r.email}</p>
                  </td>
                  <td className="px-3 py-3 align-top text-meta text-ink">{r.country}</td>
                  <td className="hidden px-3 py-3 align-top text-meta text-ink-2 lg:table-cell">
                    <p className="line-clamp-2">{r.contribution || "—"}</p>
                  </td>
                  <td className="px-3 py-3 align-top text-meta text-ink-2">{r.source ?? <span className="text-ink-3">Unknown</span>}</td>
                  <td className="px-3 py-3 align-top text-meta text-ink-2">
                    <Timestamp at={r.registeredAt} mode="date" timeZone={tz} />
                  </td>
                  <td className="py-3 pl-3 align-top">
                    <InterestMark status={r.status} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <ol className="grid border-t border-rule-strong md:hidden">
            {rows.map((r) => (
              <li key={r.id} className="border-b border-rule py-4">
                <Link href={`/residents/${r.id}`} className="grid gap-1">
                  <span className="flex items-center justify-between gap-3">
                    <span className="font-semibold text-ink">{r.name}</span>
                    <InterestMark status={r.status} />
                  </span>
                  <span className="text-meta text-ink-2">
                    {r.country} · <Timestamp at={r.registeredAt} mode="date" timeZone={tz} />
                    {r.source ? ` · from ${r.source}` : ""}
                  </span>
                </Link>
              </li>
            ))}
          </ol>
        </>
      )}
    </div>
  );
}
