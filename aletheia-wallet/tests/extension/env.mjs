/** One network, one website and one pretend service, for the extension and the website alike. */
export const SITE = "http://127.0.0.1:5182";
export const SERVICE = "http://localhost:5399";
export const OUT = "build-extension-test";
/** The website as built for our own server, for these tests only. */
export const SITE_OUT = "build-extension-site";
export const TEST_ENV = {
  PUBLIC_SITE_URL: SITE,
  PUBLIC_SIGN_IN_SITES: `${SERVICE}=e-Residency`,
  PUBLIC_STABLECHAIN_RPC_URL: "http://127.0.0.1:7791/rpc/v1",
  PUBLIC_STABLECHAIN_REST_URL: "http://127.0.0.1:7791/api/v1",
  PUBLIC_STABLECHAIN_WS_URL: "",
  PUBLIC_STABLECHAIN_CHAIN_ID: "7771",
  PUBLIC_STABLECHAIN_NETWORK: "devnet",
  PUBLIC_STABLECHAIN_GENESIS_BLOCK: "alt:B76EBE551bcC828dCA59257D11431114D213CB302c90044870A94BD269F261910",
  EXTENSION_OUT: OUT,
};
