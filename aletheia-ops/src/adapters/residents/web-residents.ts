import { portalAuthorization } from "@/adapters/publication/portal-gateway";
import type { InterestRegistration, InterestStatus, ResidencyApplication } from "@/domain/residents";
import type { Official, Refusal, ResidentsGateway, Unavailable } from "@/ports/residents";

// Residents held on stateofaletheia.org (ADR 0012), through its signed API:
//   GET  /api/ops/interest?actor=&status=
//   GET  /api/ops/interest/{id}?actor=
//   POST /api/ops/interest/{id}                       { action, actor, rev, ... }
//   GET  /api/ops/residency-applications?actor=
//   POST /api/ops/residency-applications/{id}/decision { decision, note, actor }
// The same signature as with aletheiagov.org (ADR 0003), with its own key. The site records every
// read and change in its audit trail against the official's id and is the only store.

type Fetch = typeof fetch;
const SITE = "stateofaletheia.org";

export class WebResidents implements ResidentsGateway {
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

  private async call(method: "GET" | "POST", path: string, data?: unknown): Promise<Response | Unavailable> {
    const body = data === undefined ? "" : JSON.stringify(data);
    try {
      return await this.fetchImpl(this.base + path, {
        method,
        headers: { Authorization: portalAuthorization(this.keyId, this.secret, method, path, body), ...(method === "POST" ? { "Content-Type": "application/json" } : {}) },
        body: method === "POST" ? body : undefined,
        signal: AbortSignal.timeout(20_000),
        redirect: "error",
        cache: "no-store",
      });
    } catch (e) {
      return { unavailable: (e as Error).name === "TimeoutError" ? `${SITE} did not answer in time` : `${SITE} could not be reached` };
    }
  }

  private static async error(res: Response): Promise<string> {
    const json = (await res.json().catch(() => ({}))) as { error?: unknown };
    return typeof json.error === "string" ? json.error : `HTTP ${res.status}`;
  }

  /** 401 and 5xx mean the connection is broken; other refusals are answers the official can act on. */
  private static async outcome<T>(res: Response | Unavailable): Promise<T | Refusal | Unavailable> {
    if ("unavailable" in res) return res;
    if (res.ok) return (await res.json()) as T;
    const message = await WebResidents.error(res);
    if (res.status === 401 || res.status >= 500) return { unavailable: `${SITE} refused the request (${message})` };
    return { refused: message, ...(res.status === 409 ? { conflict: true } : {}) };
  }

  async listInterest(actorId: string, status?: InterestStatus) {
    const q = new URLSearchParams({ actor: actorId, ...(status && { status }) });
    const res = await this.call("GET", `/api/ops/interest?${q}`);
    if ("unavailable" in res) return res;
    if (!res.ok) return { unavailable: `${SITE} refused the request (${await WebResidents.error(res)})` };
    return ((await res.json()) as { rows: InterestRegistration[] }).rows;
  }

  async getInterest(actorId: string, id: string) {
    const res = await this.call("GET", `/api/ops/interest/${encodeURIComponent(id)}?actor=${encodeURIComponent(actorId)}`);
    if ("unavailable" in res) return res;
    if (res.status === 404 || res.status === 400) return null;
    if (!res.ok) return { unavailable: `${SITE} refused the request (${await WebResidents.error(res)})` };
    return (await res.json()) as InterestRegistration;
  }

  private change(actor: Official, id: string, action: string, rev: number, extra: Record<string, unknown>) {
    return this.call("POST", `/api/ops/interest/${encodeURIComponent(id)}`, { action, actor, rev, ...extra });
  }

  async setInterestStatus(actor: Official, id: string, status: InterestStatus, rev: number) {
    return WebResidents.outcome<InterestRegistration>(await this.change(actor, id, "status", rev, { status }));
  }

  async addInterestNote(actor: Official, id: string, text: string, rev: number) {
    return WebResidents.outcome<InterestRegistration>(await this.change(actor, id, "note", rev, { text }));
  }

  async emailInterest(actor: Official, id: string, letter: { subject: string; message: string }, rev: number) {
    return WebResidents.outcome<InterestRegistration>(await this.change(actor, id, "email", rev, letter));
  }

  async eraseInterest(actor: Official, id: string, rev: number) {
    return WebResidents.outcome<{ erased: true }>(await this.change(actor, id, "erase", rev, {}));
  }

  async listApplications(actorId: string) {
    const res = await this.call("GET", `/api/ops/residency-applications?actor=${encodeURIComponent(actorId)}`);
    if ("unavailable" in res) return res;
    if (!res.ok) return { unavailable: `${SITE} refused the request (${await WebResidents.error(res)})` };
    return ((await res.json()) as { rows: ResidencyApplication[] }).rows;
  }

  async decide(actor: Official, id: string, decision: "approve" | "reject", note: string) {
    const r = await WebResidents.outcome<{ application: { reference: string; status: string } }>(
      await this.call("POST", `/api/ops/residency-applications/${encodeURIComponent(id)}/decision`, { decision, note, actor }),
    );
    return "application" in r ? r.application : r;
  }
}
