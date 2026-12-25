// The web view's own reload keys (SDB-791). On Windows, WebView2 reloads the page on F5, Ctrl+R
// and their variants wherever no handler takes the key: in the SQL editor, among others. A
// reload loses the window's connections, results and open transactions, so an installed app
// never lets one happen by a key (`main.tsx`).

import type { KeyPress } from "./commandRegistry.ts";

/** Whether the web view would reload the page on this key press if nothing takes it. */
export function isReloadKey(press: KeyPress): boolean {
  // Some synthetic key events (autofill) have no key.
  if (typeof press.key !== "string") return false;
  if (press.key === "F5" || press.key === "BrowserRefresh") return true;
  // Ctrl+Alt is AltGr on Windows: it types a character.
  return press.key.toLowerCase() === "r" && (press.ctrlKey || press.metaKey) && !press.altKey;
}
