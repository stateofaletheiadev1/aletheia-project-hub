'use client';

import { useEffect, useState, useSyncExternalStore } from 'react';
import { ArrowRight, X } from 'lucide-react';
import { useI18n } from '@/components/i18n/I18nProvider';
import { usePathname } from '@/lib/i18n/navigation';
import { E_RESIDENCY, E_RESIDENCY_ANNOUNCEMENT } from '@/lib/services';

/**
 * Newsflash: e-Residency is open. A card that slides in on public pages during the three weeks
 * set in lib/services.ts, once per visitor: closing it (or following "Apply") hides it for good
 * in this browser. It never blocks the page, and it is not shown on the portal or officer pages.
 */

const { from, until, storageKey } = E_RESIDENCY_ANNOUNCEMENT;
const HIDDEN_ON = ['/portal', '/admin', '/officer', '/login'];
const listeners = new Set<() => void>();
// When storage is blocked, closing still holds for this visit.
let closedInMemory = false;

function readClosed(): boolean {
  if (closedInMemory) return true;
  try {
    return window.localStorage.getItem(storageKey) === 'closed';
  } catch {
    return false;
  }
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function close() {
  closedInMemory = true;
  try {
    window.localStorage.setItem(storageKey, 'closed');
  } catch {
    // Storage unavailable: the in-memory flag covers this visit.
  }
  listeners.forEach((l) => l());
}

export function EResidencyAnnouncement() {
  const { t } = useI18n();
  const path = usePathname();
  const closed = useSyncExternalStore(subscribe, readClosed, () => true);
  const [shown, setShown] = useState(false);

  const hiddenHere = HIDDEN_ON.some((p) => path === p || path.startsWith(`${p}/`));

  // Slides in a moment after the page has loaded, only inside the three weeks.
  useEffect(() => {
    if (closed || hiddenHere) return;
    const now = Date.now();
    if (now < from || now >= until) return;
    const timer = window.setTimeout(() => setShown(true), 1200);
    return () => window.clearTimeout(timer);
  }, [closed, hiddenHere]);

  useEffect(() => {
    if (!shown || closed) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [shown, closed]);

  if (closed || hiddenHere || !shown) return null;

  return (
    <aside
      role="region"
      aria-label={t('Newsflash')}
      aria-live="polite"
      className="animate-fade-in-up fixed z-[60] inset-x-3 bottom-3 sm:inset-x-auto sm:right-6 sm:bottom-6 sm:w-[24rem] bg-navy text-parchment border border-gold/50 rounded-sm shadow-[0_18px_48px_-12px_rgba(6,12,20,0.65)] overflow-hidden"
    >
      <div className="h-1 bg-gradient-to-r from-gold via-gold-tint to-gold" aria-hidden="true" />
      <div className="p-5 pr-12 space-y-3">
        <p className="flex items-center gap-2 text-[10px] font-bold tracking-[0.22em] uppercase text-gold">
          <span className="relative flex w-2 h-2" aria-hidden="true">
            <span className="absolute inline-flex w-full h-full rounded-full bg-gold opacity-75 motion-safe:animate-ping" />
            <span className="relative inline-flex w-2 h-2 rounded-full bg-gold" />
          </span>
          {t('Newsflash')}
        </p>
        <p className="text-lg font-bold leading-snug">{t('e-Residency is open to the public.')}</p>
        <p className="text-[13px] text-parchment/75 leading-relaxed">
          {t('Apply online for a digital identity and status issued by the Sovereign Covenant State: €60 for the first 500 e-residents, then €135.')}
        </p>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 pt-1">
          <a
            href={E_RESIDENCY.apply}
            onClick={close}
            className="inline-flex items-center gap-1.5 px-4 py-2 bg-gold text-navy text-[12px] font-bold uppercase tracking-wider rounded-sm hover:bg-gold-tint transition-colors"
          >
            {t('Apply for e-Residency')} <ArrowRight className="w-3.5 h-3.5" aria-hidden="true" />
          </a>
          <a href={E_RESIDENCY.url} className="text-[12px] font-semibold text-parchment/80 underline underline-offset-2 hover:text-gold">
            {t('Learn more')}
          </a>
        </div>
      </div>
      <button
        type="button"
        onClick={close}
        aria-label={t('Close the newsflash')}
        className="absolute top-3 right-3 p-1.5 rounded-sm text-parchment/70 hover:text-parchment hover:bg-parchment/10 focus-visible:outline focus-visible:outline-2 focus-visible:outline-gold"
      >
        <X className="w-4 h-4" aria-hidden="true" />
      </button>
    </aside>
  );
}
