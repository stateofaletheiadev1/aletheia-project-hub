import { NextResponse, type NextRequest } from "next/server";
import { timingSafeEqual } from "node:crypto";
import { env } from "@/lib/env";
import { deliverAll } from "@/services/records/publication";
import { dispatchMail } from "@/services/mail/dispatch";
import { gateway, mailer, requireDeps } from "@/server/runtime";

// The durable retry (brief §31.4): Vercel Cron calls this; it sends every publication still
// pending, and reconciles every unclear one by asking the portal first; then sends any letters
// still owed (ADR 0013). Bearer CRON_SECRET only.

export const dynamic = "force-dynamic";

function authorised(request: NextRequest): boolean {
  const secret = env().CRON_SECRET;
  const given = request.headers.get("authorization") ?? "";
  if (!secret) return false;
  const a = Buffer.from(given);
  const b = Buffer.from(`Bearer ${secret}`);
  return a.length === b.length && timingSafeEqual(a, b);
}

export async function GET(request: NextRequest) {
  if (!authorised(request)) return NextResponse.json({ error: "unauthorised" }, { status: 401 });
  const g = gateway();
  if (!g) return NextResponse.json({ error: "publication is not configured" }, { status: 503 });
  const d = await requireDeps();
  const handled = await deliverAll(d, g);
  // The daily backstop for letters a request could not send (ADR 0013).
  const m = mailer();
  const letters = m ? await dispatchMail(d, m, env().APP_BASE_URL.replace(/\/$/, ""), { maxEvents: 500 }) : 0;
  return NextResponse.json({ handled, letters }, { headers: { "Cache-Control": "no-store" } });
}
