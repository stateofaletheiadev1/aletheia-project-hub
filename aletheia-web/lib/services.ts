/**
 * The State's services that run as their own applications, outside this website. This site
 * describes them and links to them; it takes no applications or orders for them itself.
 *
 * e-Residency: a digital identity and status issued by the Sovereign Covenant State of Aletheia,
 * open to the public. It is not citizenship, nationality, residence, a right of entry, a travel
 * document or tax residence; the holder is an e-resident, and the card is a digital ID card.
 * e-Business: company registration and the Business Register, for e-residents.
 */
export const E_RESIDENCY = {
  name: 'e-Residency',
  url: 'https://e-residency.stateofaletheia.org',
  apply: 'https://e-residency.stateofaletheia.org/apply',
  guide: 'https://e-residency.stateofaletheia.org/how-to',
  /** As the e-Residency site states it. */
  price: { launch: '€60', launchResidents: 500, standard: '€135' },
} as const;

/**
 * The opening announcement shown once to each visitor of stateofaletheia.org
 * (components/layout/EResidencyAnnouncement.tsx): three weeks from the opening, in UTC.
 * It switches itself off at `until`, with no deploy needed.
 */
export const E_RESIDENCY_ANNOUNCEMENT = {
  from: Date.parse('2027-01-01T00:00:00Z'),
  until: Date.parse('2027-01-22T00:00:00Z'),
  /** Changing the key shows a new announcement to people who closed this one. */
  storageKey: 'aletheia:e-residency-opening-2027-01',
} as const;

export const E_BUSINESS = {
  name: 'e-Business',
  url: 'https://e-business.stateofaletheia.org',
  register: 'https://e-business.stateofaletheia.org/register',
} as const;

/** Arno, the smart contract language of AletheiaChain: its documentation website. */
export const ARNO_DOCS = {
  name: 'Arno documentation',
  url: 'https://arno.stateofaletheia.org/index.html',
} as const;
