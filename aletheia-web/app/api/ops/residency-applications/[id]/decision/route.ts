import { fail, isId, json, oneOf, route, str } from '@/lib/server/http';
import { opsActor, parseJson, requireOps } from '@/lib/server/ops-api';
import { decideFromOps } from '@/lib/server/residents';

// POST /api/ops/residency-applications/{id}/decision { decision, note, actor }: approve or reject
// from the operations workbench, with the same effects as the officer console (ADR 0012).
export const dynamic = 'force-dynamic';

export const POST = route<{ params: Promise<{ id: string }> }>(async (req, { params }) => {
  const { raw } = await requireOps(req);
  const { id } = await params;
  if (!isId(id)) fail(404, 'No such application.');
  const b = parseJson(raw);
  const actor = opsActor(b.actor);
  const decision = oneOf(b, 'decision', ['approve', 'reject'] as const);
  const note = str(b, 'note', { max: 500, optional: true });
  if (decision === 'reject' && !note) fail(400, 'Give the reason for the rejection; the applicant is told it.');
  return json({ application: await decideFromOps(actor, id, decision, note) });
});
