import { PublicFrame } from "@/components/navigation/PublicFrame";

// Pages read the public record from AletheiaDB. Publishing and withdrawing refresh them at once
// (server/services/publications.ts); the day covers what changes with time alone, such as the
// date in the colophon. Each regeneration counts against the host's allowance, so nothing shorter.
export const revalidate = 86400;

export default function PublicLayout({ children }: { children: React.ReactNode }) {
  return <PublicFrame>{children}</PublicFrame>;
}
