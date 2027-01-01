/**
 * Feature flags, read on the server.
 *
 * FEATURE_APPLICATIONS — the Citizen Portal and its citizenship application flow, which
 * collect identity documents. Off unless set to "true": Aletheia does not accept citizenship
 * applications in its founding phase. The code stays in place behind this flag.
 */
export function applicationsOpen(): boolean {
  return process.env.FEATURE_APPLICATIONS === 'true';
}

/**
 * LEGACY_INSITE_INTAKE — the portal's own e-residency applications and company filings, from
 * before e-Residency and e-Business became their own applications (lib/services.ts). Off unless
 * set to "true": this site refuses both and points to those services. Records already made stay
 * readable, and reviewable from the operations workbench. Only the API tests turn it on, to keep
 * that review pipeline tested.
 */
export function legacyInsiteIntake(): boolean {
  return process.env.LEGACY_INSITE_INTAKE === 'true';
}
