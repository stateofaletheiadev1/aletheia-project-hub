// The node's REST interface (Section 37.1, /api/v1). The Explorer reads finalized data only
// and never submits anything. ALETHEIA_RPC points at a full node, never at a validator.

import { env } from "$env/dynamic/private";
import type {
  AccountView,
  Balance,
  BlockSummary,
  NetworkStatus,
  ReceiptView,
  Supply,
  ValidatorSet,
  TransactionView,
  StateProofAnswer,
  ReceiptEvent,
} from "$lib/types";
import type { ContractView } from "$lib/contracts";

const TIMEOUT_MS = 4_000;

export class RpcError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

function base(): string {
  return (env.ALETHEIA_RPC ?? "http://127.0.0.1:7781").replace(/\/+$/, "");
}

async function get<T>(path: string): Promise<T> {
  // A rate-limited answer is retried after a short pause, not reported as an outage.
  for (let attempt = 0; ; attempt++) {
    try {
      return await once<T>(path);
    } catch (error) {
      if (!(error instanceof RpcError) || error.status !== 429 || attempt >= 4) throw error;
      await new Promise((resolve) => setTimeout(resolve, 250 * 2 ** attempt));
    }
  }
}

async function once<T>(path: string): Promise<T> {
  let response: Response;
  try {
    response = await fetch(`${base()}/api/v1${path}`, {
      headers: { accept: "application/json" },
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
  } catch (error) {
    throw new RpcError(503, `the node is unreachable (${(error as Error).message})`);
  }
  const body: unknown = await response.json().catch(() => null);
  if (!response.ok) {
    // Errors arrive as { error: { message, details: { detail } } }.
    const error = (body as { error?: { message?: string; details?: { detail?: string } } } | null)?.error;
    const message = error?.details?.detail ?? error?.message ?? response.statusText;
    throw new RpcError(response.status, message);
  }
  return body as T;
}

const segment = encodeURIComponent;

export const rpc = {
  status: () => get<NetworkStatus>("/network/status"),
  blockAt: (height: number) => get<BlockSummary>(`/blocks/height/${height}`),
  block: (id: string) => get<BlockSummary>(`/blocks/${segment(id)}`),
  finality: (id: string) => get<{ block: string; height: number; proof: string }>(`/blocks/${segment(id)}/finality`),
  transaction: (id: string) => get<TransactionView>(`/transactions/${segment(id)}`),
  receipt: (id: string) => get<ReceiptView>(`/receipts/${segment(id)}`),
  account: (address: string) => get<AccountView>(`/accounts/${segment(address)}`),
  balances: (address: string) => get<Balance[]>(`/accounts/${segment(address)}/balances`),
  /** Finalized events of one emitter, newest first, strictly before `before` ("h:i:e"; node ADR-067). */
  events: (emitter: string, limit: number, before?: string) =>
    get<{ events: { txId: string; height: number; index: number; eventIndex: number }[]; next: string | null }>(
      `/events?emitter=${segment(emitter)}&limit=${limit}${before ? `&before=${segment(before)}` : ""}`,
    ),
  /** Events of one emitter carrying `topic`, newest first, with their data and topics. */
  eventsWithTopic: (emitter: string, topic: string, limit: number) =>
    get<{ events: (ReceiptEvent & { txId: string; height: number })[]; next: string | null }>(
      `/events?emitter=${segment(emitter)}&topic=${segment(topic)}&limit=${limit}`,
    ),
  /** Every finalized event of one emitter, newest first, with data and topics. */
  eventPage: (emitter: string, limit: number, before?: string) =>
    get<{ events: (ReceiptEvent & { txId: string; height: number })[]; next: string | null }>(
      `/events?emitter=${segment(emitter)}&limit=${limit}${before ? `&before=${segment(before)}` : ""}`,
    ),
  /** The deployed package at `address`, or null when no contract is deployed there. */
  contract: (address: string) =>
    get<ContractView>(`/contracts/${segment(address)}`).catch((e: unknown) => {
      if (e instanceof RpcError && e.status === 404) return null;
      throw e;
    }),
  validators: (epoch?: number) => get<ValidatorSet>(epoch === undefined ? "/validators" : `/validators?epoch=${epoch}`),
  supply: (asset: string) => get<Supply>(`/monetary/${segment(asset)}/supply`),
  /** Finalized transactions touching an address, newest first (node ADR-064). */
  accountHistory: (address: string, limit: number, before?: string) =>
    get<{ transactions: TransactionView[]; next: string | null }>(
      `/accounts/${segment(address)}/transactions?limit=${limit}${before ? `&before=${segment(before)}` : ""}`,
    ),
  /** A balance with its state proof (node ADR-065). */
  balanceProof: (address: string, asset: string) =>
    get<StateProofAnswer>(`/accounts/${segment(address)}/proof?asset=${segment(asset)}`),
};
