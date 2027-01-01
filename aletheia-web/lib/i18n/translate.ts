import type { Locale } from '@/lib/i18n/config';

/** English source string → translation. English needs no dictionary. */
export type Messages = Record<string, string>;

export type Vars = Record<string, string | number>;

function interpolate(template: string, vars?: Vars): string {
  if (!vars) return template;
  return template.replace(/\{(\w+)\}/g, (m, k) => (vars[k] !== undefined ? String(vars[k]) : m));
}

/** Normalises whitespace so JSX-wrapped and data strings share one key. */
export function normalizeKey(source: string): string {
  return source.replace(/\s+/g, ' ').trim();
}

/**
 * Keeps the State's e-service names on one line: a word joiner (U+2060, zero-width) after the
 * hyphen of e-Residency, e-Business and e-residents, in any case, so a line never breaks as
 * "e-" / "Residency". Web addresses (e-residency.stateofaletheia.org) are left as they are, so
 * they copy cleanly. The e-Residency website spells its name the same way.
 */
const E_SERVICE = /\b([eE])-(?=(?:[Rr]esiden|[Bb]usiness)(?![A-Za-z]*\.[a-z]))/g;
export function keepServiceNamesTogether(text: string): string {
  return text.replace(E_SERVICE, '$1-\u2060');
}

export interface Translator {
  locale: Locale;
  /** Translate an English source string; falls back to English. Supports {var} placeholders. */
  t: (source: string, vars?: Vars) => string;
  /** Translate any rendered value: strings are looked up, everything else passes through. */
  tx: <T>(value: T) => T;
}

/**
 * `display` (the default) is for text people read on the page; metadata (titles, descriptions,
 * Open Graph) asks for `display: false` and gets the text exactly as translated.
 */
export function createTranslator(locale: Locale, messages: Messages, { display = true }: { display?: boolean } = {}): Translator {
  const translate = (source: string, vars?: Vars) => {
    if (locale === 'en') return interpolate(source, vars);
    const key = normalizeKey(source);
    const hit = messages[key];
    if (hit === undefined) return interpolate(source, vars);
    // Preserve the source's outer whitespace (JSX spacing between inline elements).
    const lead = source.match(/^\s*/)?.[0] ?? '';
    const trail = source.match(/\s*$/)?.[0] ?? '';
    return lead + interpolate(hit, vars) + trail;
  };
  const t = display ? (source: string, vars?: Vars) => keepServiceNamesTogether(translate(source, vars)) : translate;
  const tx = <T,>(value: T): T => (typeof value === 'string' ? (t(value) as T) : value);
  return { locale, t, tx };
}
