import { portalAuthorization } from "@/adapters/publication/portal-gateway";
import type { Delivery, Letter, Mailer } from "@/ports/mail";

// POST /api/mail on aletheiagov.org (ADR 0013), signed like publication (ADR 0003). The portal
// checks the letter's fields, lays it out and sends it through the founding team's mail account.
// 4xx: the letter itself was refused (do not retry). Network failure or 5xx: try again later.

type Fetch = typeof fetch;

export class PortalMail implements Mailer {
  private readonly base: string;
  private readonly keyId: string;
  private readonly secret: string;
  private readonly fetchImpl: Fetch;

  constructor(opts: { base: string; keyId: string; secret: string; fetch?: Fetch }) {
    this.base = opts.base.replace(/\/$/, "");
    this.keyId = opts.keyId;
    this.secret = opts.secret;
    this.fetchImpl = opts.fetch ?? fetch;
  }

  async send(letter: Letter, actorId: string): Promise<Delivery> {
    const body = JSON.stringify({ ...letter, actor: actorId });
    try {
      const res = await this.fetchImpl(`${this.base}/api/mail`, {
        method: "POST",
        headers: { Authorization: portalAuthorization(this.keyId, this.secret, "POST", "/api/mail", body), "Content-Type": "application/json" },
        body,
        signal: AbortSignal.timeout(20_000),
        redirect: "error",
        cache: "no-store",
      });
      if (res.ok) return "sent";
      // 401 means the pairing is broken, which a retry after the fix will cure.
      if (res.status === 401 || res.status === 429 || res.status >= 500) return "unavailable";
      return "refused";
    } catch {
      return "unavailable";
    }
  }
}
