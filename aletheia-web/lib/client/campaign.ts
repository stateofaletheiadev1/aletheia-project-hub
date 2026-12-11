// Which advertisement or link brought a visitor: the `src` (or `utm_campaign`, `utm_source`) of
// the address they first arrived at, kept in this browser for 30 days and sent with the
// founding-member registration, so the workbench can tell which campaign works. Only a short
// tag like "fb-dec" is kept; nothing about the person.

const KEY = 'aletheia-campaign';
const DAYS = 30;

const clean = (v: string | null) => {
  const s = (v ?? '').trim().toLowerCase().slice(0, 40);
  return /^[a-z0-9._-]+$/.test(s) ? s : null;
};

/** Remembers the campaign tag of the current address, if there is one (first arrival wins). */
export function rememberCampaign(search: string): void {
  const q = new URLSearchParams(search);
  const tag = clean(q.get('src')) ?? clean(q.get('utm_campaign')) ?? clean(q.get('utm_source'));
  if (!tag) return;
  try {
    if (campaign()) return;
    localStorage.setItem(KEY, JSON.stringify({ tag, at: Date.now() }));
  } catch {}
}

/** The remembered campaign tag, or null. */
export function campaign(): string | null {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? 'null') as { tag?: string; at?: number } | null;
    if (!v?.tag || !v.at || Date.now() - v.at > DAYS * 86_400_000) return null;
    return clean(v.tag);
  } catch {
    return null;
  }
}
