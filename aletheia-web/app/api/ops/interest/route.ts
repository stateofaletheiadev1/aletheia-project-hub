import { json, route } from '@/lib/server/http';
import { opsReader, requireOps } from '@/lib/server/ops-api';
import { isInterestStatus, listInterest } from '@/lib/server/residents';

// GET /api/ops/interest?actor=<id>&status=: founding-interest registrations for the operations
// workbench (aletheia-ops ADR 0012). Signed requests only.
export const dynamic = 'force-dynamic';

export const GET = route(async (req) => {
  await requireOps(req);
  const q = req.nextUrl.searchParams;
  const status = q.get('status');
  return json({ rows: await listInterest(opsReader(q.get('actor')), isInterestStatus(status) ? status : undefined) });
});
