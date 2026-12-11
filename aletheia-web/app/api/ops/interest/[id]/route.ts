import { fail, isId, json, route, str } from '@/lib/server/http';
import { opsActor, opsReader, parseJson, requireOps } from '@/lib/server/ops-api';
import { addInterestNote, emailInterest, eraseInterest, getInterest, isInterestStatus, setInterestStatus } from '@/lib/server/residents';

// One founding-interest registration, for the operations workbench (aletheia-ops ADR 0012).
//   GET  ?actor=<id>
//   POST { action: "status" | "note" | "email" | "erase", actor: { id, name }, rev, ... }
// Every change carries the revision the official saw; a stale one is refused with 409.
export const dynamic = 'force-dynamic';

type Ctx = { params: Promise<{ id: string }> };

export const GET = route<Ctx>(async (req, { params }) => {
  await requireOps(req);
  const { id } = await params;
  if (!isId(id)) fail(404, 'No such registration.');
  return json(await getInterest(opsReader(req.nextUrl.searchParams.get('actor')), id));
});

export const POST = route<Ctx>(async (req, { params }) => {
  const { raw } = await requireOps(req);
  const { id } = await params;
  if (!isId(id)) fail(404, 'No such registration.');
  const b = parseJson(raw);
  const actor = opsActor(b.actor);
  switch (b.action) {
    case 'status':
      if (!isInterestStatus(b.status)) fail(400, 'Unknown status.');
      return json(await setInterestStatus(actor, id, b.status as never, b.rev));
    case 'note':
      return json(await addInterestNote(actor, id, str(b, 'text', { max: 2000, label: 'Note' }), b.rev));
    case 'email':
      return json(await emailInterest(actor, id, str(b, 'subject', { max: 140, label: 'Subject' }), str(b, 'message', { max: 6000, label: 'Message' }), b.rev));
    case 'erase':
      await eraseInterest(actor, id, b.rev);
      return json({ erased: true });
    default:
      return fail(400, 'Unknown action.');
  }
});
