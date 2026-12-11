import { json, route } from '@/lib/server/http';
import { opsReader, requireOps } from '@/lib/server/ops-api';
import { listResidencyApplications } from '@/lib/server/residents';

// GET /api/ops/residency-applications?actor=<id>: e-residency and citizenship applications for
// the operations workbench (aletheia-ops ADR 0012). Signed requests only.
export const dynamic = 'force-dynamic';

export const GET = route(async (req) => {
  await requireOps(req);
  return json({ rows: await listResidencyApplications(opsReader(req.nextUrl.searchParams.get('actor'))) });
});
