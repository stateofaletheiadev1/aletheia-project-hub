import { NextResponse, type NextRequest } from "next/server";
import { relayMail } from "@/server/services/mail-relay";

// POST /api/mail: a letter from the operations workbench, laid out and sent here (aletheia-ops
// ADR 0013). Signed requests only.

export const dynamic = "force-dynamic";

export async function POST(request: NextRequest) {
  const answer = await relayMail(await request.text(), request.headers.get("authorization"));
  return NextResponse.json(answer.body, { status: answer.status, headers: { "Cache-Control": "no-store" } });
}
