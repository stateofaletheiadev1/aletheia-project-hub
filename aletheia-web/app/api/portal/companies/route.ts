import { legacyInsiteIntake } from '@/lib/features';
import { E_BUSINESS } from '@/lib/services';
import { body, fail, json, route } from '@/lib/server/http';
import { requireAccount } from '@/lib/server/accounts';
import { companies, companyInput, companyView, fileCompany } from '@/lib/server/companies';

export const GET = route(async (req) => {
  const { account } = await requireAccount(req);
  const { documents } = await companies().find({ accountId: account._id }, { sort: { submittedAt: -1 }, limit: 100 });
  return json({ companies: await Promise.all(documents.map(companyView)) });
});

export const POST = route(async (req) => {
  const { account } = await requireAccount(req);
  // Companies are registered through e-Business, for active e-Residency members.
  if (!legacyInsiteIntake()) return fail(410, `Companies are registered through e-Business: ${E_BUSINESS.register}`);
  const company = await fileCompany(account, companyInput(await body(req)));
  return json({ company: await companyView(company) }, 201);
});
