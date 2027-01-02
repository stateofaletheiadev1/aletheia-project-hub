// Public configuration, fixed at build time: shared by the website (vite.config.ts) and the Chrome
// extension (scripts/build-extension.mjs). Nothing here is secret (wallet prompt 12.2).
import { execSync } from "node:child_process";

function buildHash() {
  const fromVercel = process.env.VERCEL_GIT_COMMIT_SHA;
  if (fromVercel) return fromVercel.slice(0, 12);
  try {
    return execSync("git rev-parse --short=12 HEAD", { stdio: ["ignore", "pipe", "ignore"] })
      .toString()
      .trim();
  } catch {
    return "unversioned";
  }
}

/** The extension's number in the Chrome Web Store. */
const STORE_EXTENSION = "mpdfcdcenlondlchjkjmmhjaafadfiof";
/** The extension's number while it is loaded from a folder; it follows from `key` in extension/manifest.mjs. */
const UNPACKED_EXTENSION = "pdbkkohieimjlpnagbknajklcaoaphic";

export const walletConfig = {
  rpcUrl: process.env.PUBLIC_STABLECHAIN_RPC_URL ?? "https://rpc.stateofaletheia.org/rpc/v1",
  restUrl: process.env.PUBLIC_STABLECHAIN_REST_URL ?? "https://rpc.stateofaletheia.org/api/v1",
  wsUrl: process.env.PUBLIC_STABLECHAIN_WS_URL ?? "wss://rpc.stateofaletheia.org/ws/v1",
  chainId: Number(process.env.PUBLIC_STABLECHAIN_CHAIN_ID ?? "7770"),
  network: process.env.PUBLIC_STABLECHAIN_NETWORK ?? "mainnet",
  genesisBlock:
    process.env.PUBLIC_STABLECHAIN_GENESIS_BLOCK ??
    "alt:B6632Dab9d99b5cf35de9d3A04aa5BdC290376eF927D20CA73DA7fd3c85897897",
  explorerUrl: process.env.PUBLIC_EXPLORER_URL ?? "https://aletheiascan.mainnet.stateofaletheia.org",
  siteUrl: process.env.PUBLIC_SITE_URL ?? "https://wallet.mainnet.stateofaletheia.org",
  mainnetSigning: process.env.PUBLIC_MAINNET_SIGNING === "enabled",
  /** Websites the wallet may sign somebody in to (ADR-0007): `origin=name`, separated by commas. */
  signInSites: process.env.PUBLIC_SIGN_IN_SITES ?? "https://e-residency.stateofaletheia.org=e-Residency",
  /** True in the Chrome extension (ADR-0008). */
  extension: process.env.WALLET_TARGET === "extension",
  /** The numbers of our extension that this website may talk to, separated by commas. */
  extensionIds: process.env.PUBLIC_EXTENSION_IDS ?? `${STORE_EXTENSION},${UNPACKED_EXTENSION}`,
  buildHash: buildHash(),
};
