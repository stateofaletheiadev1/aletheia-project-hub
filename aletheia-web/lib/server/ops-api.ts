import 'server-only';
import { createHash, createHmac, timingSafeEqual } from 'node:crypto';
import type { NextRequest } from 'next/server';
import { fail } from './http';

// Signed service-to-service requests from the operations workbench (ops.aletheiagov.org,
// aletheia-ops ADR 0012). The same scheme the workbench already uses with aletheiagov.org:
//   METHOD \n PATH-WITH-QUERY \n TIMESTAMP \n SHA256(body), HMAC-SHA256,
//   Authorization: AGV-HMAC keyId=<id>, ts=<unix seconds>, sig=<hex>
// Keys are OPS_HMAC_KEYS = "id:secret[,id:secret]" (several during a rotation), secrets of 32+
// characters. Requests more than 300 seconds from now are refused. Without keys every request is
// refused, so the routes do nothing until the two sites are paired.

export const WINDOW_SECONDS = 300;

export function parseKeys(value: string | undefined): Map<string, string> {
  const keys = new Map<string, string>();
  for (const pair of (value ?? '').split(',')) {
    const i = pair.indexOf(':');
    if (i <= 0) continue;
    const id = pair.slice(0, i).trim();
    const secret = pair.slice(i + 1).trim();
    if (/^[A-Za-z0-9_-]{1,40}$/.test(id) && secret.length >= 32) keys.set(id, secret);
  }
  return keys;
}

export function sign(secret: string, method: string, path: string, ts: number, body: string): string {
  const bodyHash = createHash('sha256').update(body).digest('hex');
  return createHmac('sha256', secret).update(`${method.toUpperCase()}\n${path}\n${ts}\n${bodyHash}`).digest('hex');
}

export type Verdict = { ok: true; keyId: string } | { ok: false; reason: string };

export function verify(header: string | null, keys: Map<string, string>, method: string, path: string, body: string, nowSeconds: number): Verdict {
  if (keys.size === 0) return { ok: false, reason: 'the workbench connection is not configured on this site' };
  const m = /^AGV-HMAC keyId=([A-Za-z0-9_-]{1,40}), ts=(\d{1,12}), sig=([0-9a-f]{64})$/.exec(header ?? '');
  if (!m) return { ok: false, reason: 'missing or malformed signature' };
  const [, keyId, tsText, sig] = m;
  const secret = keys.get(keyId!);
  if (!secret) return { ok: false, reason: 'unknown key' };
  if (Math.abs(nowSeconds - Number(tsText)) > WINDOW_SECONDS) return { ok: false, reason: 'request too old or from the future' };
  const expected = Buffer.from(sign(secret, method, path, Number(tsText), body), 'hex');
  const given = Buffer.from(sig!, 'hex');
  if (expected.length !== given.length || !timingSafeEqual(expected, given)) return { ok: false, reason: 'signature does not match' };
  return { ok: true, keyId: keyId! };
}

/** The official named on a request: the workbench's id for them (a UUID) and their name. */
export type OpsActor = { id: string; name: string };

const ACTOR_ID = /^[0-9a-f-]{36}$/;

export function opsActor(value: unknown): OpsActor {
  const a = (value ?? {}) as { id?: unknown; name?: unknown };
  const id = String(a.id ?? '');
  const name = String(a.name ?? '').trim().slice(0, 120);
  if (!ACTOR_ID.test(id) || name.length < 2) fail(400, 'The request does not name the official.');
  return { id, name };
}

/** The official named by a read (`?actor=<id>`); reads record the id only. */
export function opsReader(id: string | null): OpsActor {
  if (!ACTOR_ID.test(id ?? '')) fail(400, 'The request does not name the official.');
  return { id: id!, name: 'workbench official' };
}

/** Checks the signature of a workbench request and returns its raw body (empty for GET). */
export async function requireOps(req: NextRequest): Promise<{ raw: string; keyId: string }> {
  const raw = req.method === 'GET' ? '' : await req.text();
  if (raw.length > 16 * 1024) fail(413, 'The request is too large.');
  const path = req.nextUrl.pathname + req.nextUrl.search;
  const v = verify(req.headers.get('authorization'), parseKeys(process.env.OPS_HMAC_KEYS), req.method, path, raw, Math.floor(Date.now() / 1000));
  if (!v.ok) fail(401, v.reason);
  return { raw, keyId: (v as { keyId: string }).keyId };
}

export function parseJson(raw: string): Record<string, unknown> {
  try {
    const v = JSON.parse(raw) as unknown;
    if (v && typeof v === 'object' && !Array.isArray(v)) return v as Record<string, unknown>;
  } catch {}
  return fail(400, 'The body is not a JSON object.');
}
