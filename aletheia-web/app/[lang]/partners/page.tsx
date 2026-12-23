'use client';

import { useI18n } from '@/components/i18n/I18nProvider';
import Link from '@/components/i18n/Link';
import { StarOfTruth } from '@/components/brand/Logo';
import { HeroBackdrop } from '@/components/ui/HeroBackdrop';
import { Anchor, Factory, Landmark, CheckCircle2, ShieldCheck, Waves, Mail } from 'lucide-react';

// For governments and development partners: a shore base in a host country, under its law.
// The territory itself stays offshore (the seastead); nothing here asks a state for territory.

const BASE = [
  { icon: Factory, title: 'Fabrication yard', desc: 'A yard for building and assembling platform modules, using local steel, concrete and marine contractors wherever possible.' },
  { icon: Anchor, title: 'Port and logistics', desc: 'Quay space, storage and supply services for construction vessels, and the logistics of moving modules out to sea.' },
  { icon: Landmark, title: 'Engineering and operations office', desc: 'Design, project management, administration and training, staffed in large part from the host country.' },
];

const GAINS = [
  'Skilled jobs in fabrication, marine engineering, logistics and administration, with training for local staff.',
  'Contracts for local suppliers, builders and service firms.',
  'Investment in port and industrial infrastructure that stays in the country.',
  'Taxes, duties and social contributions paid in full, under the host country’s law.',
  'A lasting marine-engineering industry, with experience that carries over to offshore energy and port works.',
];

const KEEPS = [
  'Full sovereignty and jurisdiction over the base and everyone who works there.',
  'Its laws in full: labour, tax, customs, immigration, planning and environmental law.',
  'The ordinary powers of any state over an industrial site: permits, inspection and enforcement.',
];

const STANDARDS = [
  'An environmental and social impact assessment before any works, under national law and the IFC Performance Standards.',
  'Dredging only under permit, planned and monitored in line with the guidance of PIANC, the World Association for Waterborne Transport Infrastructure.',
  'Vessel operations under the IMO conventions, including MARPOL on pollution from ships.',
  'Monitoring results shared with the host authorities, and published where they agree.',
];

const STEPS = [
  { title: 'Introduction', desc: 'A first, confidential conversation with the ministry or agency concerned.' },
  { title: 'Feasibility study', desc: 'A joint study of sites, investment, jobs and environmental conditions. Its figures are agreed with the host before anything is announced.' },
  { title: 'Memorandum of understanding', desc: 'A non-binding framework setting out the roles, timing and commitments of each side.' },
  { title: 'Permits and assessment', desc: 'The impact assessment and every permit, through the host country’s ordinary procedures.' },
  { title: 'Construction', desc: 'The base is built in phases, with progress reported to the host authorities.' },
];

export default function PartnersPage() {
  const { t, tx } = useI18n();

  return (
    <div className="flex flex-col min-h-screen bg-parchment-canvas">

      {/* ── HERO ── */}
      <section className="guilloche-hero relative text-parchment overflow-hidden pt-24 pb-20 lg:pt-32 lg:pb-28 border-b border-gold/30">
        <HeroBackdrop image="containerPort" />
        <div className="relative max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
          <div className="max-w-3xl space-y-5">
            <div className="inline-flex items-center gap-2 px-3.5 py-1.5 border border-gold/40 bg-navy-deep/80 rounded-sm backdrop-blur-sm">
              <StarOfTruth size={14} />
              <span className="text-[11px] font-bold tracking-[0.2em] uppercase text-gold">{t("For Governments and Partners")}</span>
            </div>
            <h1 className="heading-hero hyphens-auto break-words">{t("A partnership proposal")}{' '}<span className="text-gold-metallic">{t("for host countries.")}</span></h1>
            <p className="text-base sm:text-lg text-parchment/75 leading-[1.85] font-light">{t("Aletheia is a new-country project in its founding phase. It is not a recognised state, and it asks no country for territory. Its long-term aim is a settlement on offshore platforms that it builds itself. That work begins on land, and Aletheia is looking for a host country in which to carry it out.")}</p>
          </div>
        </div>
      </section>

      {/* ── THE PROPOSAL ── */}
      <section className="py-20 lg:py-24 bg-parchment-light border-b border-navy/[0.08]">
        <div className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
          <div className="max-w-3xl mb-12 space-y-4">
            <span className="text-[10px] font-bold tracking-[0.22em] uppercase text-gold block">{t("The Proposal")}</span>
            <h2 className="text-3xl sm:text-4xl font-bold tracking-tight text-navy leading-tight">{t("A shore base, under your law.")}</h2>
            <p className="text-navy/70 leading-relaxed">{t("Building at sea depends on a working base on land. Aletheia proposes to establish one in a partner country, through a company incorporated there and subject to that country’s law in every respect.")}</p>
          </div>
          <div className="grid md:grid-cols-3 gap-5">
            {BASE.map(({ icon: Icon, title, desc }) => (
              <div key={title} className="bg-white border border-navy/[0.07] rounded-[4px] p-6">
                <div className="w-10 h-10 bg-navy/[0.05] rounded-[3px] flex items-center justify-center mb-4">
                  <Icon className="w-5 h-5 text-gold-shadow" />
                </div>
                <h3 className="text-[15px] font-bold text-navy mb-2">{tx(title)}</h3>
                <p className="text-[13px] text-navy/65 leading-relaxed">{tx(desc)}</p>
              </div>
            ))}
          </div>
        </div>
      </section>

      {/* ── GAINS AND SOVEREIGNTY ── */}
      <section className="py-20 lg:py-24 bg-white border-b border-navy/[0.08]">
        <div className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8 grid lg:grid-cols-2 gap-12">
          <div className="space-y-5">
            <span className="text-[10px] font-bold tracking-[0.22em] uppercase text-gold block">{t("Mutual Benefit")}</span>
            <h2 className="text-3xl font-bold tracking-tight text-navy leading-tight">{t("What the host country gains.")}</h2>
            <ul className="space-y-3">
              {GAINS.map((g) => (
                <li key={g} className="flex gap-3 text-[14px] text-navy/75 leading-relaxed">
                  <CheckCircle2 className="w-4 h-4 text-laurel shrink-0 mt-1" />{tx(g)}
                </li>
              ))}
            </ul>
          </div>
          <div className="space-y-5">
            <span className="text-[10px] font-bold tracking-[0.22em] uppercase text-gold block">{t("Sovereignty")}</span>
            <h2 className="text-3xl font-bold tracking-tight text-navy leading-tight">{t("What the host country keeps.")}</h2>
            <ul className="space-y-3">
              {KEEPS.map((k) => (
                <li key={k} className="flex gap-3 text-[14px] text-navy/75 leading-relaxed">
                  <ShieldCheck className="w-4 h-4 text-navy shrink-0 mt-1" />{tx(k)}
                </li>
              ))}
            </ul>
            <p className="text-[14px] text-navy font-semibold leading-relaxed border-l-2 border-gold pl-4">{t("Aletheia asks for no special zone, no exemption from national law and no transfer of territory. It would take part in any investment programme the country already offers, on the same terms as other investors.")}</p>
          </div>
        </div>
      </section>

      {/* ── STANDARDS ── */}
      <section className="py-20 lg:py-24 bg-parchment-light border-b border-navy/[0.08]">
        <div className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8 grid lg:grid-cols-[1fr_1.4fr] gap-12">
          <div className="space-y-4">
            <span className="text-[10px] font-bold tracking-[0.22em] uppercase text-gold block">{t("Safeguards")}</span>
            <h2 className="text-3xl font-bold tracking-tight text-navy leading-tight">{t("Environmental and engineering standards.")}</h2>
            <p className="text-navy/70 leading-relaxed">{t("Aletheia would hold itself to the host country’s law and to recognised international practice.")}</p>
          </div>
          <ol className="space-y-4">
            {STANDARDS.map((s, i) => (
              <li key={s} className="flex gap-4 bg-white border border-navy/[0.07] rounded-[4px] p-5">
                <span className="font-mono text-[12px] text-gold-shadow font-bold pt-0.5">{String(i + 1).padStart(2, '0')}</span>
                <span className="text-[14px] text-navy/75 leading-relaxed">{tx(s)}</span>
              </li>
            ))}
          </ol>
        </div>
      </section>

      {/* ── AT SEA ── */}
      <section className="py-20 lg:py-24 bg-navy text-parchment border-b border-gold/20">
        <div className="max-w-4xl mx-auto px-4 sm:px-6 lg:px-8 space-y-5">
          <div className="flex items-center gap-3">
            <Waves className="w-5 h-5 text-gold" />
            <span className="text-[10px] font-bold tracking-[0.22em] uppercase text-gold">{t("The Offshore Programme")}</span>
          </div>
          <h2 className="text-3xl font-bold tracking-tight leading-tight">{t("What happens at sea.")}</h2>
          <p className="text-parchment/75 leading-relaxed">{t("The platforms are a long-term engineering programme, planned to begin with a single pilot platform of modest size. They would be sited beyond any state’s exclusive economic zone, under the freedoms that the United Nations Convention on the Law of the Sea grants to all. Platforms of this kind have no territorial sea, only safety zones of up to 500 metres, and Aletheia would claim nothing from the host country or its waters.")}</p>
          <p className="text-parchment/75 leading-relaxed">{t("Recognition as a state is something Aletheia must earn from other states over time. It is not part of this proposal.")}</p>
          <Link href="/development#seastead" className="inline-block text-[13px] font-semibold text-gold underline underline-offset-4 decoration-gold/40 hover:decoration-gold">{t("Read the seastead plan")}</Link>
        </div>
      </section>

      {/* ── PROCESS ── */}
      <section className="py-20 lg:py-24 bg-parchment-canvas border-b border-navy/[0.08]">
        <div className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8">
          <div className="max-w-2xl mb-12 space-y-3">
            <span className="text-[10px] font-bold tracking-[0.22em] uppercase text-gold block">{t("The Process")}</span>
            <h2 className="text-3xl sm:text-4xl font-bold tracking-tight text-navy">{t("How a partnership would proceed.")}</h2>
          </div>
          <div className="grid md:grid-cols-2 lg:grid-cols-5 gap-6">
            {STEPS.map((s, i) => (
              <div key={s.title} className="space-y-3">
                <div className="w-12 h-12 bg-navy rounded-[4px] flex items-center justify-center border border-gold/20">
                  <span className="text-[12px] text-gold font-mono">{String(i + 1).padStart(2, '0')}</span>
                </div>
                <h3 className="text-[14px] font-bold text-navy">{tx(s.title)}</h3>
                <p className="text-[13px] text-navy/65 leading-relaxed">{tx(s.desc)}</p>
              </div>
            ))}
          </div>
        </div>
      </section>

      {/* ── WHO WE ARE ── */}
      <section className="py-20 lg:py-24 bg-white border-b border-navy/[0.08]">
        <div className="max-w-3xl mx-auto px-4 sm:px-6 lg:px-8 space-y-4">
          <span className="text-[10px] font-bold tracking-[0.22em] uppercase text-gold block">{t("Who We Are")}</span>
          <h2 className="text-3xl font-bold tracking-tight text-navy leading-tight">{t("The founding team.")}</h2>
          <p className="text-navy/70 leading-relaxed">{t("Aletheia is led by its founding team. The details of the team, the legal structure of the operating company and the financing of each phase are shared with partner governments directly, at the feasibility stage.")}</p>
          <p className="text-navy/70 leading-relaxed">{t("Aletheia takes no money through this website and offers no investment to the public.")}</p>
        </div>
      </section>

      {/* ── CONTACT ── */}
      <section className="bg-navy text-parchment py-16">
        <div className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8 text-center space-y-4">
          <StarOfTruth size={36} className="mx-auto" />
          <h2 className="text-2xl sm:text-3xl font-bold tracking-tight">{t("Start a conversation.")}</h2>
          <p className="text-sm text-parchment/70 max-w-xl mx-auto leading-relaxed">{t("Ministries, agencies and development partners are welcome to write. Enquiries are treated in confidence.")}</p>
          <div className="flex flex-wrap justify-center gap-4 pt-2">
            <a href="mailto:info@stateofaletheia.org" className="inline-flex items-center gap-2 px-6 py-2.5 bg-gold text-navy font-bold text-xs uppercase tracking-wider rounded-sm hover:bg-gold-tint transition-all">
              <Mail className="w-4 h-4" />info@stateofaletheia.org
            </a>
            <Link href="/contact" className="px-6 py-2.5 border border-gold/30 text-parchment font-semibold text-xs uppercase tracking-wider rounded-sm hover:border-gold/60 transition-colors">{t("Contact")}</Link>
          </div>
        </div>
      </section>
    </div>
  );
}
