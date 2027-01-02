import type { Metadata } from "next";
import { RecordPage } from "@/components/records/RecordPage";
import { getPublished } from "@/server/records/public-records";

// Rendered on first request, then refreshed daily and when a record is published or withdrawn.
export const revalidate = 86400;
export function generateStaticParams() {
  return [];
}

export async function generateMetadata(props: PageProps<"/dispatches/[slug]">): Promise<Metadata> {
  const record = await getPublished("dispatch", (await props.params).slug);
  if (!record || record === "unavailable") return {};
  return { title: record.title, description: record.summary ?? `${record.reference}` };
}

export default async function Page(props: PageProps<"/dispatches/[slug]">) {
  return <RecordPage kind="dispatch" slug={(await props.params).slug} back={{ href: "/dispatches", label: "All dispatches" }} />;
}
