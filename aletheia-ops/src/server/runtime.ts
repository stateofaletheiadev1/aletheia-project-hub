import "server-only";
import { randomUUID } from "node:crypto";
import { headers } from "next/headers";
import { after } from "next/server";
import { PortalMail } from "@/adapters/mail/portal-mail";
import type { Mailer } from "@/ports/mail";
import { dispatchMail } from "@/services/mail/dispatch";
import { AletheiaDBStore } from "@/adapters/aletheiadb/aletheiadb-store";
import { DevelopmentGateway } from "@/adapters/publication/development-gateway";
import { PortalGateway } from "@/adapters/publication/portal-gateway";
import { PortalApplications } from "@/adapters/applications/portal-applications";
import { WebResidents } from "@/adapters/residents/web-residents";
import type { ResidentsGateway } from "@/ports/residents";
import { env } from "@/lib/env";
import type { ApplicationsGateway } from "@/ports/applications";
import type { PublicationGateway } from "@/ports/publication";
import type { DocumentStore } from "@/ports/store";
import type { IdentityDeps } from "@/services/identity/identity";

// Wires services to the configured adapters for one request. Only the AletheiaDB adapter is
// ever used here; the in-memory store exists for tests and is never imported by app code.

let store: DocumentStore | null | undefined;

function configuredStore(): DocumentStore | null {
  if (store !== undefined) return store;
  const url = env().ALETHEIADB_URL;
  store = url ? new AletheiaDBStore(url) : null;
  return store;
}

/** True when the database and keys are configured; pages say so plainly when they are not. */
export function isConnected(): boolean {
  const e = env();
  return Boolean(e.ALETHEIADB_URL && e.DATA_ENCRYPTION_KEY && e.EMAIL_INDEX_KEY);
}

export async function correlationId(): Promise<string> {
  const h = await headers();
  const id = h.get("x-correlation-id");
  return id && /^[a-f0-9-]{36}$/.test(id) ? id : randomUUID();
}

/** Services' dependencies for this request, or null when the workbench is not connected. */
export async function deps(): Promise<IdentityDeps | null> {
  const s = configuredStore();
  const e = env();
  if (!s || !e.DATA_ENCRYPTION_KEY || !e.EMAIL_INDEX_KEY) return null;
  return {
    store: s,
    now: () => new Date(),
    correlationId: await correlationId(),
    keys: { data: Buffer.from(e.DATA_ENCRYPTION_KEY, "base64"), index: Buffer.from(e.EMAIL_INDEX_KEY, "base64") },
    mfa: e.AUTH_MFA,
  };
}

export async function requireDeps(): Promise<IdentityDeps> {
  const d = await deps();
  if (!d) throw new Error("The workbench is not connected to its database.");
  scheduleMail(d);
  return d;
}

/**
 * Letters (ADR 0013), through aletheiagov.org with the publication key. Null without the key, or
 * with simulated publication (development), where nothing is sent.
 */
export function mailer(): Mailer | null {
  const e = env();
  if (e.PUBLICATION_MODE !== "portal" || !e.PORTAL_HMAC_KEY_ID || !e.PORTAL_HMAC_SECRET) return null;
  return new PortalMail({ base: e.PORTAL_BASE_URL, keyId: e.PORTAL_HMAC_KEY_ID, secret: e.PORTAL_HMAC_SECRET });
}

/**
 * After the response of any request that used the database, sends the letters its changes call
 * for (services/mail/dispatch.ts). A run that finds nothing new costs one read; the lease in the
 * dispatcher keeps simultaneous runs from sending a letter twice.
 */
function scheduleMail(d: IdentityDeps): void {
  const m = mailer();
  if (!m) return;
  try {
    after(async () => {
      try {
        await dispatchMail(d, m, env().APP_BASE_URL.replace(/\/$/, ""));
      } catch (err) {
        console.error("[mail] dispatch failed:", err);
      }
    });
  } catch {
    // outside a request (scripts, tests): the next request or the daily job sends
  }
}

/**
 * The publication gateway for this environment (brief §31): signed requests to aletheiagov.org,
 * or, with PUBLICATION_MODE=development, the simulated adapter, which production refuses.
 */
export function gateway(): PublicationGateway | null {
  const e = env();
  if (e.PUBLICATION_MODE === "development") return devGateway(e.PORTAL_BASE_URL);
  if (e.PORTAL_HMAC_KEY_ID && e.PORTAL_HMAC_SECRET) return new PortalGateway({ base: e.PORTAL_BASE_URL, keyId: e.PORTAL_HMAC_KEY_ID, secret: e.PORTAL_HMAC_SECRET });
  return null;
}

let dev: DevelopmentGateway | undefined;
function devGateway(base: string) {
  dev ??= new DevelopmentGateway(base);
  return dev;
}

/**
 * Applications on aletheiagov.org (ADR 0011), through the same signed connection as publication.
 * Null without the portal keys (for example in development with simulated publication).
 */
export function applications(): ApplicationsGateway | null {
  const e = env();
  if (!e.PORTAL_HMAC_KEY_ID || !e.PORTAL_HMAC_SECRET) return null;
  return new PortalApplications({ base: e.PORTAL_BASE_URL, keyId: e.PORTAL_HMAC_KEY_ID, secret: e.PORTAL_HMAC_SECRET });
}

/**
 * Residents on stateofaletheia.org (ADR 0012), through that site's signed API. Null until the two
 * sites are paired (RESIDENTS_HMAC_KEY_ID and RESIDENTS_HMAC_SECRET).
 */
export function residents(): ResidentsGateway | null {
  const e = env();
  if (!e.RESIDENTS_HMAC_KEY_ID || !e.RESIDENTS_HMAC_SECRET) return null;
  return new WebResidents({ base: e.RESIDENTS_BASE_URL, keyId: e.RESIDENTS_HMAC_KEY_ID, secret: e.RESIDENTS_HMAC_SECRET });
}
