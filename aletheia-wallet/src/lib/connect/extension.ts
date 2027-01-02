// The website's side of the Chrome extension (ADR-0008). Chrome gives `runtime.sendMessage` to this
// page only when our extension is installed and names this site.

import type { FromExtension, ToExtension } from "./messages";

export interface Extension extends FromExtension {
  readonly id: string;
}

function say(id: string, message: ToExtension): Promise<FromExtension | null> {
  return new Promise((resolve) => {
    const runtime = (globalThis as { chrome?: { runtime?: typeof chrome.runtime } }).chrome?.runtime;
    if (!runtime?.sendMessage) return resolve(null);
    const late = setTimeout(() => resolve(null), 3000);
    try {
      runtime.sendMessage(id, message, (answer?: FromExtension) => {
        clearTimeout(late);
        // Reading it tells Chrome that the absence of an extension was expected.
        void runtime.lastError;
        resolve(answer?.ok ? answer : null);
      });
    } catch {
      clearTimeout(late);
      resolve(null);
    }
  });
}

/** Our extension in this browser, or null. */
export async function findExtension(): Promise<Extension | null> {
  for (const id of __WALLET_CONFIG__.extensionIds.split(",").filter(Boolean)) {
    const answer = await say(id, { type: "hello" });
    if (answer) return { ...answer, id };
  }
  return null;
}
export const askExtension = async (extension: Extension, message: ToExtension): Promise<boolean> =>
  (await say(extension.id, message)) !== null;
