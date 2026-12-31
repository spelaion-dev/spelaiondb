// Open tabs that survive a restart (ADR-036). The core keeps each tab under its connection's
// folder, and one on a personal connection or none under the window's key (ADR-075), and
// decides how often they are written; this module sends the window's tabs as they are now (at
// most every 250 ms while they change), each with its connection's folder, and puts back what
// the core restores. Restored tabs are disconnected: the optional "reconnect at startup" only
// connects them, it never runs anything.

import { call, commands, type OpenTabItem, type RestoredTabsItem } from "./api";
import { connectionFailedRun, openTabSession } from "./connect";
import { keptInTime } from "./endQuestions";
import { folderNames } from "./folderNames";
import i18n from "./i18n";
import { syncNotebookText } from "./notebook";
import { isModified } from "./sqlFiles";
import { useApp, useDialogs, type Tab } from "./store";
import { tabSender } from "./tabSender";
import { stillOnConnection, tabConnectionOf } from "./connectionKey";
import { CONNECTING, DISCONNECTED, connectFailed, connectedWith, hasSession } from "./tabState";

/** Longest wait before the tabs as they are now go to the core. */
const SEND_DELAY_MS = 250;

/** The tabs on screen were restored: nothing is sent before, so an empty start (or a folder
 *  switch in progress) can never overwrite the kept tabs. */
let restored = false;
let timer: ReturnType<typeof setTimeout> | null = null;
/** The SQL of each tab as it was last sent. */
let sent = new Map<string, string>();
/** `keepTabs` waits for the tabs to be sent again: what was sent before is written already. */
let onlyNotSent = false;
const sender = tabSender<ReturnType<typeof snapshot>>({
  save: (now) => call(commands.saveTabs(now.tabs, now.active)),
  write: () => call(commands.flushTabs()),
});

/** Only editor tabs are kept: table data and metadata tabs are views opened again from the
 *  explorer. Never results, transaction or session state. */
function kept(tab: Tab): boolean {
  return !tab.table && !tab.tableDetails && !tab.plan && !tab.diagram;
}

/** The folder that `tab` is kept under, or null for the window (ADR-075). */
export function folderOf(tab: Tab): string | null {
  return tab.connectionId ? tab.connectionFolder : null;
}

/** What the core keeps of `tab`, to tell whether it changed since it was sent. A notebook's text
 *  may still be waiting for its cells. */
export function keptOf(tab: Tab): string {
  return `${tab.notebook?.revision ?? ""}\n${JSON.stringify(openTabItem(tab))}`;
}

function openTabItem(tab: Tab): OpenTabItem {
  return {
    title: tab.title ?? null,
    text: tab.sql,
    connection: tab.connectionId,
    database: tab.connectionId ? (tab.database ?? null) : null,
    // The core keeps the tab under this folder, or under the window's key (ADR-075).
    folder: folderOf(tab),
    pinned: tab.pinned ?? false,
    onError: tab.runOptions?.onError ?? null,
    timeoutSeconds: tab.runOptions?.timeoutSeconds ?? null,
    snippetName: tab.snippetName ?? null,
    file: tab.file
      ? { path: tab.file.path, hash: tab.file.hash, format: tab.file.format, modified: isModified(tab) }
      : null,
    // A notebook keeps its text, as its file holds it, and comes back as a notebook (ADR-087).
    notebook: Boolean(tab.notebook),
  };
}

function snapshot(tabs: Tab[], activeTab: string | null): { tabs: OpenTabItem[]; active: number | null } {
  const items = tabs.filter(kept);
  const active = items.findIndex((t) => t.id === activeTab);
  return {
    tabs: items.map(openTabItem),
    active: active < 0 ? null : active,
  };
}

/** Sends the tabs now if they changed since the last time. */
function sendNow() {
  if (timer) {
    clearTimeout(timer);
    timer = null;
  }
  if (!restored) return;
  const { tabs, activeTab } = useApp.getState();
  sender.send(snapshot(tabs, activeTab));
  sent = textsOf(tabs);
}

function textsOf(tabs: Tab[]): Map<string, string> {
  return new Map(tabs.filter(kept).map((tab) => [tab.id, tab.sql]));
}

const notSent = (tab: Tab) => sent.get(tab.id) !== tab.sql;

function schedule() {
  if (!restored || timer) return;
  timer = setTimeout(sendNow, SEND_DELAY_MS);
}

/** Sends what is waiting and has the core write it, before the app ends: fails when it could not
 *  (SDB-816). The folders whose new tabs are not kept, since their kept ones were not read. While
 *  none are sent, SQL written since then waits until they are again (SDB-838). */
export async function keepTabs(): Promise<string[]> {
  for (;;) {
    const sends = restored;
    onlyNotSent = false;
    sendNow();
    const unread = await sender.write();
    if (sends || !tabsOnlyHere().some(notSent)) return unread;
    onlyNotSent = true;
    await (starting ?? changing);
  }
}

/** The same before folders change, which goes on either way, also when the disk does not answer. */
async function flushTabs(): Promise<void> {
  await keptInTime(keepTabs);
}

/** A notebook whose cells cannot be written as text (`problem`): its tab, its file and what is
 *  kept of it have the text from before (SDB-824). */
export function notebookBehind(tab: Tab): boolean {
  return Boolean(tab.notebook?.cells && tab.notebook.problem);
}

/** Has the text of the notebooks written from their cells now: the last change may be waiting. */
export async function writeNotebooks(): Promise<void> {
  const changed = useApp.getState().tabs.filter((tab) => kept(tab) && tab.notebook?.cells && tab.notebook.revision > 0);
  await Promise.all(changed.map((tab) => syncNotebookText(tab.id)));
}

/** The editor tabs whose text is nowhere else: with no file, or with changes not saved to it. */
function tabsOnlyHere(): Tab[] {
  return useApp.getState().tabs.filter((tab) => kept(tab) && ((tab.file ? isModified(tab) : tab.sql.trim() !== "") || notebookBehind(tab)));
}

/** The tabs that are lost if they are not kept: those of `tabsOnlyHere`, and those whose file is
 *  not on the disk any more (SDB-824). Only the ones written since the last were sent, when the
 *  others are kept (SDB-838). */
export async function tabsToLose(): Promise<Tab[]> {
  const atRisk = onlyNotSent ? (tab: Tab) => notSent(tab) || neverKept(tab) : () => true;
  const files = useApp.getState().tabs.flatMap((tab) => (kept(tab) && tab.file ? [tab.file.path] : []));
  const missing = files.length === 0 ? [] : await call(commands.filesMissing(files)).catch(() => files);
  const here = new Set(tabsOnlyHere().map((tab) => tab.id));
  return useApp.getState().tabs.filter((tab) => atRisk(tab) && (here.has(tab.id) || (kept(tab) && tab.file && missing.includes(tab.file.path))));
}

/** Whether the tabs on screen are kept at all: not when the kept ones could not be read. */
export function tabsAreKept(): boolean {
  return restored;
}

/** Whether nothing of `tab` is kept, not only its last changes: it was never sent, or its folder's
 *  kept tabs were not read, so the core writes none over them. */
export function neverKept(tab: Tab): boolean {
  return !sent.has(tab.id) || sender.unread().includes(folderOf(tab) ?? "");
}

/** Whether ending now may lose tabs that this page never had (`tabSender.losesUnseen`). */
export const losesUnseenTabs = sender.losesUnseen;

/** Stops sending: the folders are about to change, and the tabs on screen with them. */
export function detachTabs() {
  if (timer) clearTimeout(timer);
  timer = null;
  restored = false;
  sender.forget();
}

/** Settled once the tabs of last time were read, or left, and null from then on. There from the
 *  beginning, since the page reads its connections first (SDB-835). */
let started: () => void = () => undefined;
let starting: Promise<void> | null = new Promise((done) => { started = done; });

/** The last change of folders, settled once it ended. */
let changing: Promise<unknown> = Promise.resolve();

/** Reads the kept tabs at the start and puts them back. */
export async function restoreTabs(): Promise<void> {
  try {
    await readKeptTabs();
  } finally {
    starting = null;
    started();
  }
}

/** Puts back the window's kept tabs and every open folder's, replacing the ones on screen, and
 *  starts keeping them. A tab on a personal connection, or none, comes back whatever folder is
 *  open (ADR-075). With "reconnect at startup", connects them one at a time afterwards (never
 *  runs). When they cannot be read, the person says what to do (SDB-824): nothing is written over
 *  them before. Text written on screen while they were read stays, beside them (SDB-827). */
async function readKeptTabs(): Promise<void> {
  let kept: RestoredTabsItem | null = null;
  let discards = false;
  while (kept === null) {
    try {
      if (discards) {
        await call(commands.discardKeptTabs(null));
        sender.replace();
        restored = true;
        schedule();
        return;
      }
      kept = await call(commands.restoreTabsForWorkspace(null));
    } catch (e) {
      sender.stop(e);
      const answer = await askUnreadTabs(e instanceof Error ? e.message : String(e), null);
      if (answer !== "retry" && answer !== "discard") return;
      // Until the core gives them up it keeps no new tab, so an error is told too (SDB-835).
      discards = answer === "discard";
    }
  }
  const written = tabsOnlyHere().length > 0;
  if (written) useApp.getState().addRestoredTabs(kept.tabs);
  else useApp.getState().restoreTabs(kept.tabs, kept.active);
  restored = true;
  sender.has(snapshot(useApp.getState().tabs, useApp.getState().activeTab));
  if (written) {
    // The core has the kept ones only.
    sender.forget();
    schedule();
  } else sent = textsOf(useApp.getState().tabs);
  if (kept.reconnect) void reconnectRestored();
}

/** The kept tabs, or those of `folder` (its name), could not be read: "retry", "discard", or
 *  anything else to go on without. */
function askUnreadTabs(detail: string, folder: string | null): Promise<string | null> {
  const texts = folder === null
    ? { title: i18n.t("shell:tabsNotRead.title"), failed: i18n.t("shell:tabsNotRead.failed", { detail }), explanation: i18n.t("shell:tabsNotRead.explanation") }
    : { title: i18n.t("shell:tabsNotRead.folderTitle"), failed: i18n.t("shell:tabsNotRead.folderFailed", { folder, detail }), explanation: i18n.t("shell:tabsNotRead.folderExplanation") };
  return useDialogs.getState().askChoice({
    title: texts.title,
    message: [texts.failed, texts.explanation].join("\n\n"),
    choices: [
      { id: "later", label: i18n.t("shell:tabsNotRead.later") },
      { id: "discard", label: i18n.t("shell:tabsNotRead.discard"), danger: true },
      { id: "retry", label: i18n.t("shell:tabsNotRead.retry"), primary: true },
    ],
  });
}

/** Puts back the kept tabs of the open folder `root` (as listed), which the window does not have,
 *  among the tabs on screen (ADR-075). They come back disconnected; nothing connects. When they
 *  cannot be read, the person says what to do: the core writes nothing over them until they are
 *  read or given up (SDB-827). False when the person left them for later. */
export async function restoreFolderTabs(root: string): Promise<boolean> {
  for (;;) {
    try {
      await whileFoldersChange(async () => {
        const kept = await call(commands.restoreTabsForWorkspace(root));
        useApp.getState().addRestoredTabs(kept.tabs);
      });
      return true;
    } catch (e) {
      const name = folderNames(useApp.getState().openFolders).get(root) ?? root;
      const answer = await askUnreadTabs(e instanceof Error ? e.message : String(e), name);
      if (answer === "retry") continue;
      if (answer === "discard") {
        await call(commands.discardKeptTabs(root));
        sender.forget();
        schedule();
        return true;
      }
      return false;
    }
  }
}

/** Runs `change` (a folder opened or closed beside the others) with the tabs written first and
 *  none sent meanwhile: the core keeps a set per open folder, so the tabs on screen must match
 *  the open folders again (a closed folder's taken out, an opened one's put back) before they
 *  are sent, or a folder's kept tabs would be written as none. At the start it waits until the
 *  tabs of last time are on screen: read meanwhile, a folder's would come twice, or go when the
 *  others came (SDB-830). */
export function whileFoldersChange<T>(change: () => Promise<T>): Promise<T> {
  const changed = changeFolders(change);
  changing = changed.catch(() => undefined);
  return changed;
}

async function changeFolders<T>(change: () => Promise<T>): Promise<T> {
  await starting;
  const keeping = restored;
  await flushTabs();
  detachTabs();
  try {
    return await change();
  } finally {
    if (keeping) {
      restored = true;
      schedule();
    }
  }
}

/** Connects the restored tabs that have a connection, one at a time, as a click would: a
 *  password or trust question may come up. It runs nothing (ADR-036, ADR-028). */
async function reconnectRestored() {
  const ids = useApp.getState().tabs.filter((t) => kept(t) && t.connectionId).map((t) => t.id);
  for (const id of ids) {
    const tab = useApp.getState().tabs.find((t) => t.id === id);
    if (!tab?.connectionId || hasSession(tab)) continue;
    const connection = tabConnectionOf(tab.connectionId, tab.connectionFolder);
    useApp.getState().setConnection(id, CONNECTING);
    try {
      const session = await openTabSession(id, connection);
      const now = useApp.getState().tabs.find((t) => t.id === id);
      if (!now || !stillOnConnection(now, connection)) {
        await call(commands.disconnect(id)).catch(() => undefined);
        continue;
      }
      useApp.getState().setConnection(id, session === null ? DISCONNECTED : connectedWith(session));
      // Cancelled (a password not given): the others are not asked either.
      if (session === null) break;
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      useApp.getState().updateTab(id, { connectionState: connectFailed(detail), run: connectionFailedRun(detail, []) });
    }
  }
}

// Every change to the tabs schedules a send; the snapshot decides whether anything changed.
useApp.subscribe((state, previous) => {
  if (state.tabs !== previous.tabs || state.activeTab !== previous.activeTab) schedule();
});
