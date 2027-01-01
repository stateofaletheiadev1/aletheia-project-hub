/**
 * Keeps the State's e-service names on one line: a word joiner (U+2060, zero-width) after the
 * hyphen of e-Residency, e-Business and e-residents, in any case, so a line never breaks as
 * "e-" / "Residency". Web addresses (e-residency.stateofaletheia.org) and slugs are left as they
 * are. stateofaletheia.org and the e-Residency website spell the names the same way.
 *
 * Apply it to text people read on the page. Search normalises the joiner away, and metadata
 * (titles, descriptions) uses `plainText`.
 */
const E_SERVICE = /\b([eE])-(?=(?:[Rr]esiden|[Bb]usiness)(?![A-Za-z]*\.[a-z]))/g;

export function keepTogether(text: string): string {
  return text.replace(E_SERVICE, "$1-\u2060");
}

/** Text without the word joiners, for metadata and matching. */
export function plainText(text: string): string {
  return text.replace(/\u2060/g, "");
}
