import type { Metadata } from "next";
import { RecordPage } from "@/components/records/RecordPage";
import { getPublished } from "@/server/records/public-records";

// Rendered on first request, then refreshed daily and when a record is published or withdrawn.
export const revalidate = 86400;
export function generateStaticParams() {
  return [];
}

export async function generateMetadata(props: PageProps<"/appointments/[slug]">): Promise<Metadata> {
  const record = await getPublished("appointment", (await props.params).slug);
  if (!record || record === "unavailable") return {};
  return { title: record.title, description: record.summary ?? `${record.reference}` };
}

export default async function Page(props: PageProps<"/appointments/[slug]">) {
  return <RecordPage kind="appointment" slug={(await props.params).slug} back={{ href: "/appointments", label: "The register of appointments" }} />;
}
