// Public configuration, fixed at build time by vite.config.ts (wallet prompt 12.2).

import { parseNetworkKind, type NetworkKind } from "$lib/stablechain/network/kind";
import type { ExpectedNetwork } from "$lib/stablechain/network/gate";

const raw = __WALLET_CONFIG__;
const kind: NetworkKind = parseNetworkKind(raw.network) ?? "mainnet";

export const config = {
  rpcUrl: raw.rpcUrl,
  restUrl: raw.restUrl,
  wsUrl: raw.wsUrl,
  explorerUrl: raw.explorerUrl.replace(/\/$/, ""),
  siteUrl: raw.siteUrl.replace(/\/$/, ""),
  buildHash: raw.buildHash,
  mainnetSigning: raw.mainnetSigning,
  network: kind,
  chainId: raw.chainId,
  /** True in the Chrome extension (ADR-0008). */
  extension: raw.extension,
  /** Where somebody without a wallet begins. The extension has no public pages to land on. */
  start: raw.extension ? "/extension" : "/",
} as const;

export const expectedNetwork: ExpectedNetwork = {
  chainId: raw.chainId,
  kind,
  genesisBlock: raw.genesisBlock || null,
  // Every version whose transfer encoding and fee rules this wallet implements. Versions 2
  // (validator licensing and rewards, ADR-069) and 3 (key rotation and evidence, ADR-074/075)
  // add transaction types the wallet does not send and leave transfers unchanged. Version 4
  // (contract calls, results and event topics, ADR-079..083) changes contract rules only;
  // receipts gain returnData and event topics, which the wallet does not read. Add a version
  // here before the chain schedules it, or signing stops when it activates.
  protocolVersions: [1, 2, 3, 4],
};

export const explorer = {
  tx: (id: string) => `${config.explorerUrl}/tx/${encodeURIComponent(id)}`,
  address: (address: string) => `${config.explorerUrl}/address/${encodeURIComponent(address)}`,
  block: (height: number) => `${config.explorerUrl}/blocks/${height}`,
  home: () => config.explorerUrl,
};
