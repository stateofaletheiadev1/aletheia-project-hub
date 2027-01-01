'use client';

import { useI18n } from '@/components/i18n/I18nProvider';
import React from 'react';
import Link from '@/components/i18n/Link';
import { E_RESIDENCY } from '@/lib/services';
import Image from 'next/image';
import { StarOfTruth } from '@/components/brand/Logo';
import { StatusBadge } from '@/components/ui/StatusBadge';
import {
  ArrowRight,
  CheckCircle,
  Globe,
  Shield,
  FileText,
  Star,
  Award,
  BookOpen,
  Landmark,
  Coins,
} from 'lucide-react';

const RIGHTS = [
  'Right to vote in Covenant Assembly elections',
  'Right to hold elected or appointed public office',
  'Right to a travel document, once Aletheia may lawfully issue one',
  'Right to reside on Aletheian territory, once it is built',
  'Right to access all civic services without fee',
  'Right to education and healthcare under the Covenant',
  'Freedom of expression, assembly, and conscience',
  'Protection under Aletheian law anywhere in the world',
];

const OBLIGATIONS = [
  'Uphold the Covenant and constitutional order',
  'Pay the applicable civic contribution schedule (no income tax)',
  'Complete the Civic Integration Programme',
  'Register biometric identity on the National Identity Registry',
  'Participate in democratic processes in good faith',
];

const PATHWAYS = [
  {
    title: 'Citizenship by Birth',
    desc: 'A child born to an Aletheian citizen would be a citizen by birth, and would swear the Covenant Oath on coming of age.',
    status: 'Proposed' as const,
    detail: 'Requires statehood and a lawful register of citizens.',
  },
  {
    title: 'Naturalisation by Residence',
    desc: 'After 5 years of lawful, continuous physical residence in an Aletheian territory, residents could apply for citizenship through naturalisation.',
    status: 'Proposed' as const,
    detail: 'Requires a built platform. Physical residence required.',
  },
];

export default function CitizenshipPage() {
  const { t, tx } = useI18n();
  return (
    <div className="flex flex-col min-h-screen">

      {/* ── HERO ── */}
      <section className="relative guilloche-bg text-parchment overflow-hidden pt-24 pb-32 lg:pt-36 lg:pb-44">
        {/* Layered ambient orbs */}
        <div className="absolute inset-0 pointer-events-none">
          <div className="absolute top-0 left-1/4 w-96 h-96 bg-gold/10 rounded-full blur-[120px]" />
          <div className="absolute bottom-0 right-1/4 w-80 h-80 bg-burgundy/12 rounded-full blur-[100px]" />
        </div>

        {/* Coat of arms watermark */}
        <div className="absolute right-8 top-1/2 -translate-y-1/2 opacity-[0.06] pointer-events-none hidden lg:block">
          <Image
            src="/coat_of_arms_transparent.png"
            alt=""
            width={480}
            height={560}
            className="object-contain"
          />
        </div>

        <div className="relative max-w-screen-xl mx-auto px-4 sm:px-6 lg:px-8 z-10">
          <div className="max-w-3xl space-y-8">
            {/* Breadcrumb pill */}
            <div className="flex items-center gap-3">
              <div className="pill-sovereign gold-glow-sm">
                <StarOfTruth size={12} />
                <span>{t("Proposed Citizenship Standards")}</span>
              </div>
              <StatusBadge asset="citizenship" size="sm" />
            </div>

            <div className="space-y-4">
              <h1 className="text-5xl sm:text-6xl lg:text-7xl font-extrabold tracking-tight leading-[1.04] text-parchment">{t("Membership by")}{' '}
                <span className="text-gold-metallic">{t("covenant,")}</span>
                <br />{t("not by accident of birth.")}</h1>
              <p className="text-base sm:text-xl text-parchment/70 leading-relaxed font-light max-w-2xl">{t("Aletheian citizenship is proposed as a voluntary, bilateral covenant between the individual and the Sovereign Covenant State. Citizenship will be conferred only by birth or naturalisation, once Aletheia is established as a state. It is never sold, and no citizenship applications are accepted.")}</p>
            </div>

            <div className="flex flex-wrap gap-4 pt-2">
              <Link href="/founding-members" className="btn-sovereign-gold px-8 py-3.5 rounded-sm flex items-center gap-2.5 group text-sm">
                <span>{t("Register interest as a Founding Member")}</span>
                <ArrowRight className="w-4 h-4 group-hover:translate-x-1 transition-transform" />
              </Link>
              <Link href="/development#seastead" className="btn-sovereign-ghost px-8 py-3.5 rounded-sm text-sm">{t("The Seastead")}</Link>
            </div>

            {/* Key stat strip */}
            <div className="pt-6 border-t border-parchment/10 grid grid-cols-3 gap-8">
              {[
                { num: '5', label: 'Official Languages' },
                { num: '2', label: 'Paths: Birth & Naturalisation' },
                { num: '8', label: 'Proposed Rights' },
              ].map((s) => (
                <div key={s.label} className="space-y-1">
                  <div className="text-3xl font-extrabold text-gold tabular-nums">{tx(s.num)}</div>
                  <div className="text-[10px] font-semibold uppercase tracking-[0.18em] text-parchment/50">{tx(s.label)}</div>
                </div>
              ))}
            </div>
          </div>
        </div>
      </section>

      {/* ── CIVIC COMPACT CALLOUT BAR ── */}
      <div className="bg-navy-deep border-y border-gold/20 py-5">
        <div className="max-w-screen-xl mx-auto px-4 sm:px-6 lg:px-8">
          <div className="flex flex-col md:flex-row items-center justify-between gap-4">
            <div className="flex items-center gap-4">
              <div className="w-9 h-9 rounded-sm bg-gold/10 border border-gold/25 flex items-center justify-center shrink-0">
                <Shield className="w-4 h-4 text-gold" />
              </div>
              <p className="text-sm text-parchment/80 font-light">
                <span className="font-bold text-parchment">{t("The Covenant Principle:")}</span>{' '}{t("Under the draft Constitution, citizenship rights would be enforceable before the High Court of Aletheia, and no emergency decree could suspend them.")}</p>
            </div>
            <Link href="/constitution#part-iv" className="text-[11px] font-bold uppercase tracking-wider text-gold hover:text-gold-tint transition-colors whitespace-nowrap flex items-center gap-1.5">{t("Constitution, Part IV")}{' '}<ArrowRight className="w-3 h-3" />
            </Link>
          </div>
        </div>
      </div>

      {/* ── PATHWAYS TO CITIZENSHIP ── */}
      <section className="py-24 lg:py-32 guilloche-parchment border-b border-navy/[0.08]">
        <div className="max-w-screen-xl mx-auto px-4 sm:px-6 lg:px-8">
          <div className="mb-14 max-w-2xl">
            <span className="label-sovereign block mb-3">{t("Naturalisation Framework")}</span>
            <h2 className="text-4xl sm:text-5xl font-bold tracking-tight text-navy leading-tight">{t("Two paths to")}{' '}
              <span className="text-gold-metallic">{t("citizenship.")}</span>
            </h2>
            <div className="rule-gold mt-5 max-w-xs" />
            <p className="text-navy/60 mt-4 text-sm leading-relaxed">{t("Citizenship will be conferred only by birth or naturalisation, once Aletheia is established as a state, as set out in the proposed Nationality & Naturalisation Act. It can never be bought.")}</p>
          </div>

          <div className="grid md:grid-cols-2 gap-6">
            {PATHWAYS.map((p, idx) => (
              <div key={p.title} className="feature-card rounded-sm p-7 group">
                <div className="flex items-start justify-between mb-5">
                  <div className="flex items-center gap-3">
                    <div className="icon-sovereign">
                      {tx(idx === 0 && <Award className="w-5 h-5 text-gold" />)}
                      {tx(idx === 1 && <Landmark className="w-5 h-5 text-gold" />)}
                      {tx(idx === 2 && <Coins className="w-5 h-5 text-gold" />)}
                      {tx(idx === 3 && <Star className="w-5 h-5 text-gold" />)}
                      {tx(idx === 4 && <Globe className="w-5 h-5 text-gold" />)}
                    </div>
                    <span className="text-[10px] font-bold uppercase tracking-widest text-gold/70">{t("Pathway")}{' '}{String(idx + 1).padStart(2, '0')}
                    </span>
                  </div>
                  <StatusBadge status={p.status} size="sm" />
                </div>
                <h3 className="text-lg font-bold text-navy mb-2">{tx(p.title)}</h3>
                <p className="text-sm text-navy/65 leading-relaxed mb-5">{tx(p.desc)}</p>
                <div className="pt-4 border-t border-navy/[0.07] flex items-center gap-2">
                  <div className="w-1.5 h-1.5 rounded-full bg-gold/50 shrink-0" />
                  <span className="text-[11px] text-navy/45 font-light">{tx(p.detail)}</span>
                </div>
              </div>
            ))}
          </div>
        </div>
      </section>

      {/* ── RIGHTS & OBLIGATIONS ── */}
      <section className="py-24 lg:py-32 bg-navy text-parchment border-b border-gold/20">
        <div className="max-w-screen-xl mx-auto px-4 sm:px-6 lg:px-8">
          <div className="mb-14 max-w-2xl">
            <span className="label-parchment block mb-3">{t("The Bilateral Covenant")}</span>
            <h2 className="text-4xl sm:text-5xl font-bold tracking-tight text-parchment leading-tight">{t("Rights that are real.")}{' '}
              <span className="text-gold-metallic">{t("Obligations that are fair.")}</span>
            </h2>
            <div className="rule-gold-center mt-5 max-w-xs" />
          </div>

          <div className="grid lg:grid-cols-2 gap-8">
            {/* Constitutional Rights */}
            <div className="sovereign-card-dark rounded-sm p-8 space-y-5">
              <div className="flex items-center gap-3 pb-4 border-b border-gold/15">
                <div className="icon-sovereign">
                  <BookOpen className="w-5 h-5 text-gold" />
                </div>
                <div>
                  <h3 className="text-base font-bold text-parchment">{t("Constitutional Rights")}</h3>
                  <p className="text-[11px] text-parchment/45 mt-0.5">{t("Proposed in the draft Constitution · Part V")}</p>
                </div>
              </div>
              <div className="space-y-3">
                {RIGHTS.map((right) => (
                  <div key={right} className="flex items-start gap-3 group">
                    <div className="w-5 h-5 rounded-sm bg-laurel/20 border border-laurel/30 flex items-center justify-center shrink-0 mt-0.5">
                      <CheckCircle className="w-3 h-3 text-laurel" />
                    </div>
                    <span className="text-sm text-parchment/80 group-hover:text-parchment transition-colors leading-relaxed">{tx(right)}</span>
                  </div>
                ))}
              </div>
            </div>

            {/* Civic Obligations */}
            <div className="space-y-5">
              <div className="sovereign-card-dark rounded-sm p-8 space-y-5">
                <div className="flex items-center gap-3 pb-4 border-b border-gold/15">
                  <div className="icon-sovereign">
                    <Shield className="w-5 h-5 text-gold" />
                  </div>
                  <div>
                    <h3 className="text-base font-bold text-parchment">{t("Civic Obligations")}</h3>
                    <p className="text-[11px] text-parchment/45 mt-0.5">{t("Draft Constitution Art. 82")}</p>
                  </div>
                </div>
                <div className="space-y-3">
                  {OBLIGATIONS.map((obl) => (
                    <div key={obl} className="flex items-start gap-3 group">
                      <div className="w-5 h-5 rounded-full border border-gold/35 flex items-center justify-center shrink-0 mt-0.5">
                        <div className="w-2 h-2 rounded-full bg-gold" />
                      </div>
                      <span className="text-sm text-parchment/80 group-hover:text-parchment transition-colors leading-relaxed">{tx(obl)}</span>
                    </div>
                  ))}
                </div>
              </div>

              {/* No Income Tax callout */}
              <div className="stat-card rounded-sm p-6">
                <div className="flex items-start gap-4">
                  <div className="icon-sovereign shrink-0">
                    <span className="text-gold font-extrabold text-lg">∅</span>
                  </div>
                  <div>
                    <span className="label-sovereign block mb-1.5">{t("Zero Personal Income Tax")}</span>
                    <p className="text-sm text-parchment/75 leading-relaxed">{t("Proposed: citizens would pay a flat civic contribution, not a personal income tax. A future State would be funded by institutional fees, settlement revenue and the Covenant Endowment Fund, not by individual earnings.")}</p>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </section>

      {/* ── E-RESIDENCY CTA ── */}
      <section className="py-24 lg:py-32 guilloche-parchment">
        <div className="max-w-screen-xl mx-auto px-4 sm:px-6 lg:px-8">
          <div className="max-w-3xl mx-auto text-center space-y-8">
            <div className="inline-flex items-center justify-center w-16 h-16 rounded-sm bg-navy/10 border border-navy/15 animate-float">
              <StarOfTruth size={36} />
            </div>
            <div className="space-y-4">
              <h2 className="text-4xl sm:text-5xl font-bold tracking-tight text-navy leading-tight">{t("Want to take part now?")}{' '}
                <span className="text-gold-metallic">{t("Join the founding community.")}</span>
              </h2>
              <p className="text-navy/65 leading-relaxed text-base max-w-xl mx-auto">{t("Registering interest as a Founding Member is free and confers no status. e-Residency, a digital identity and status issued by the State, is open to the public now; citizenship is not.")}</p>
            </div>
            <div className="flex flex-wrap items-center justify-center gap-4">
              <Link
                href="/founding-members"
                className="btn-sovereign-gold px-10 py-4 rounded-sm flex items-center gap-2.5 group text-sm"
              >
                <span>{t("Register interest as a Founding Member")}</span>
                <ArrowRight className="w-4 h-4 group-hover:translate-x-1 transition-transform" />
              </Link>
              <a
                href={E_RESIDENCY.apply}
                className="inline-flex items-center gap-2 px-6 py-4 text-[11px] font-bold uppercase tracking-wider text-navy border border-gold/60 rounded-sm hover:bg-gold/10 transition-all"
              >
                <span>{t("Apply for e-Residency")}</span>
                <ArrowRight className="w-3.5 h-3.5 text-gold" />
              </a>
              <Link
                href="/design/travel-document"
                className="inline-flex items-center gap-2 px-6 py-4 text-[11px] font-bold uppercase tracking-wider text-navy border border-navy/20 rounded-sm hover:border-gold/50 hover:bg-navy/5 transition-all"
              >
                <FileText className="w-3.5 h-3.5 text-gold" />
                <span>{t("Travel Document Design Concept")}</span>
              </Link>
            </div>
          </div>
        </div>
      </section>

    </div>
  );
}


