import 'server-only';
import type { Locale } from '@/lib/i18n/config';
import { createTranslator, type Messages } from '@/lib/i18n/translate';

const loaders: Record<Exclude<Locale, 'en'>, () => Promise<Messages>> = {
  de: () => import('./messages/de.json').then((m) => m.default as Messages),
  nl: () => import('./messages/nl.json').then((m) => m.default as Messages),
  sr: () => import('./messages/sr.json').then((m) => m.default as Messages),
  it: () => import('./messages/it.json').then((m) => m.default as Messages),
};

export async function getMessages(locale: Locale): Promise<Messages> {
  // English is the source language: no dictionary needed.
  if (locale === 'en') return {};
  return loaders[locale]();
}

/**
 * For metadata (titles, descriptions) by default. A server component that renders text on the
 * page asks for `{ display: true }`, as the client translator always does.
 */
export async function getTranslator(locale: Locale, { display = false }: { display?: boolean } = {}) {
  return createTranslator(locale, await getMessages(locale), { display });
}
