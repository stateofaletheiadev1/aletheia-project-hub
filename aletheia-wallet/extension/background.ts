// The extension's service worker (ADR-0008). It opens windows and holds no keys: everything that
// needs one happens in the extension's own pages, with the password.

import { db, PRIMARY } from "$lib/storage/db";
import { MAX_KEYSTORE, WAITING_KEYSTORE, type FromExtension, type ToExtension } from "$lib/connect/messages";
import { connectQuery, parseSites, readConnectRequest } from "$lib/connect/request";
import { parseKeystore } from "$lib/wallet/keystore/keystore";

const WEBSITE = new URL(__WALLET_CONFIG__.siteUrl).origin;
const SITES = parseSites(__WALLET_CONFIG__.signInSites);

void chrome.sidePanel.setPanelBehavior({ openPanelOnActionClick: true });

async function open(go: string): Promise<void> {
  const url = chrome.runtime.getURL(`index.html?${new URLSearchParams({ go }).toString()}`);
  await chrome.windows.create({ url, type: "popup", width: 460, height: 780, focused: true });
}

async function answer(message: ToExtension, tab: number | undefined): Promise<boolean> {
  if (message.type === "hello") return true;
  if (message.type === "sign-in") {
    // Read again here: the website is ours, and is still not taken at its word.
    const asked = readConnectRequest(new URLSearchParams(String(message.query).slice(0, 2000)), SITES);
    if (!asked || tab === undefined) return false;
    const query = connectQuery(asked);
    query.set("tab", String(tab));
    await open(`/connect?${query.toString()}`);
    return true;
  }
  if (message.type === "add") {
    const text = JSON.stringify(message.keystore);
    if (text.length > MAX_KEYSTORE) return false;
    parseKeystore(JSON.parse(text)); // Throws unless it is a sealed keystore.
    await chrome.storage.session.set({ [WAITING_KEYSTORE]: text });
    await open("/extension/add");
    return true;
  }
  return false;
}

chrome.runtime.onMessageExternal.addListener((message: ToExtension, sender, reply: (r: FromExtension) => void) => {
  // The manifest lets only the wallet's website write here. Frames inside it are not that website.
  if (sender.origin !== WEBSITE || sender.frameId !== 0) return false;
  const version = chrome.runtime.getManifest().version;
  void (async () => {
    const ok = await answer(message, sender.tab?.id).catch(() => false);
    const wallet = (await db.get("keystore", PRIMARY).catch(() => undefined)) !== undefined;
    reply({ ok, version, wallet });
  })();
  return true;
});
