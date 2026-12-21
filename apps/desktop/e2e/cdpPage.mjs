// The app's page over CDP. WebView2 opens its debugging port before it has created its browser
// context and its page, so `connectOverCDP` can answer while `browser.contexts()` is still empty
// (seen as "Cannot read properties of undefined (reading 'context')" in CI): both are waited for
// instead of read at once.

import { once } from "node:events";
import { createServer } from "node:net";

/** A local port nothing listens on right now: each run's debugging port, so runs from several
 *  checkouts at once never attach to each other's app (SDB-80, SDB-664). */
export async function freePort() {
  const server = createServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const { port } = server.address();
  server.close();
  await once(server, "close");
  return port;
}

/** The first page of the first browser context, once WebView2 has created them. */
export async function webviewPage(browser, timeout = 30_000) {
  const until = Date.now() + timeout;
  let context = browser.contexts()[0];
  while (!context) {
    if (Date.now() > until) throw new Error(`the app's webview had no browser context ${timeout / 1000} s after its debugging port opened`);
    await new Promise((done) => setTimeout(done, 100));
    context = browser.contexts()[0];
  }
  return context.pages()[0] ?? (await context.waitForEvent("page", { timeout: Math.max(1, until - Date.now()) }));
}

// Where a run that has ended says its rows and its time (SDB-591), for a locator or
// `querySelector` inside a tab's panel. A SQL tab says the active result's rows in its result tab
// and the run's time in the results' header, which draws that time only once the run has ended,
// so a count matched there is the new run's. An object tab (a table's data, a result window) has
// no such header: its status line says both, also only once the run has ended.
export const ROWS = ":is(.result-tabs:has(> .result-run-meta) .result-tab.active .result-tab-count, .object-status .statusline)";
export const RUN_TIME = ":is(.result-tabs > .result-run-meta, .object-status .statusline)";
