// The manifest of the Chrome extension (ADR-0008).

/**
 * Gives the extension the same number (pdbkkohieimjlpnagbknajklcaoaphic) on every computer while it is loaded from a
 * folder. It is a public key; its private half was never kept. The Chrome Web Store gives a number of its
 * own and wants no key.
 */
const KEY =
  "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAuwkA4uY8+N0ygTUDWnfi0mO/PxAK73bc3D1/IMvAhqPl0XK7U/U/vUAsNtsGIlFse36C3zeNanxk7WOKpM+q0BLdn8YNPcG6v6DCzJuC+sCKRFMef2pu6mtg/4VvrAfS/4PPZA0KrXkmwosT9sl0/4iZwwWkoQbBj+DRx0H1aWqwe/5p+yreoOUXSBx7g/DI/v8KH1WuitTRaCrNXFxHWP9jCpkHE0prkLz9nKLMFJJNKoOCOUksRHSt5wO15Rtp+VUOTdIXDyauflmh8f57wWyaoiNyI4K2HzWnwaEMNM3VXUSmcEIpmTWHI0MoiL3zzCGQ6D+7MFdZ4XpFcY5/nQIDAQAB";

/**
 * @param {{ version: string, config: typeof import("../wallet.config.js").walletConfig, store: boolean }} options
 */
export function manifest({ version, config, store }) {
  const nodes = [config.rpcUrl, config.restUrl, config.wsUrl].filter(Boolean).map((url) => new URL(url).origin);
  const site = new URL(config.siteUrl);
  return {
    manifest_version: 3,
    name: "Aletheia Wallet",
    version,
    description: "The official AletheiaChain wallet: hold AEY and ALnT, and sign in to Aletheia's services.",
    ...(store ? {} : { key: KEY }),
    minimum_chrome_version: "116",
    icons: { 32: "favicon-32.png", 48: "favicon-48.png", 128: "icon-128.png" },
    action: { default_title: "Aletheia Wallet", default_icon: { 32: "favicon-32.png", 48: "favicon-48.png" } },
    side_panel: { default_path: "index.html" },
    background: { service_worker: "background.js", type: "module" },
    // No access to any website: no host permissions and no content scripts.
    permissions: ["sidePanel", "storage"],
    // Only the wallet's own website may write to the extension. Chrome's patterns have no port.
    externally_connectable: { matches: [`${site.protocol}//${site.hostname}/*`] },
    content_security_policy: {
      extension_pages: [
        "default-src 'none'",
        "script-src 'self' 'wasm-unsafe-eval'",
        "worker-src 'self'",
        "style-src 'self'",
        "style-src-attr 'unsafe-inline'",
        "font-src 'self'",
        "img-src 'self' data:",
        `connect-src ${[...new Set(["'self'", ...nodes])].join(" ")}`,
        "object-src 'none'",
        "base-uri 'none'",
        "form-action 'none'",
        "frame-ancestors 'none'",
      ].join("; "),
    },
  };
}
