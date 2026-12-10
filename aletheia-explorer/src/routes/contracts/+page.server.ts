import { rpc } from "$lib/server/rpc";
import { CONTRACT_MODULE, codeName, deploymentOf } from "$lib/contracts";
import { NETWORKS } from "$lib/encoding/identifiers";
import type { PageServerLoad } from "./$types";

const PAGE = 50;

// The contract module's event index lists every deployment, newest first. The page explains
// Arno whether or not the node answers; only the list needs it.
export const load: PageServerLoad = async ({ url, setHeaders }) => {
  const before = url.searchParams.get("before") ?? undefined;
  setHeaders({ "cache-control": "public, max-age=5, stale-while-revalidate=30" });
  try {
    const [status, page] = await Promise.all([rpc.status(), rpc.eventPage(CONTRACT_MODULE, PAGE, before)]);
    const network = NETWORKS.find((n) => n === status.network);
    if (!network) return { deployed: null, next: null, paged: false };
    const deployed = page.events.flatMap((event) => {
      const deployment = deploymentOf(event, network);
      return deployment ? [{ ...deployment, name: codeName(deployment.codeHash), txId: event.txId, height: event.height }] : [];
    });
    return { deployed, next: page.next, paged: before !== undefined };
  } catch {
    return { deployed: null, next: null, paged: false };
  }
};
