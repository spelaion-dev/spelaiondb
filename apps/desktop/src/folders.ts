// The folders the window holds open (ADR-075, SDB-502): opening one from the folder menu, a
// recent folder, the command palette or a launch adds it beside the others and closes nothing,
// so it asks nothing; its kept tabs come back. Closing one asks first about what closing its
// sessions would lose (ADR-031), as changing folder used to, and closes only that folder's
// sessions and tabs (the core keeps the tabs for when it opens again). Nothing connects or runs,
// and each folder goes through its own repository trust (ADR-022). At most ten are open: the
// core refuses an eleventh with a message. Recent folders are the core's list.

import { call, commands } from "./api";
import { explorerSession, windowContext } from "./windowContext";
import { keyOf } from "./connectionKey";
import type { RecentFolderItem } from "./bindings";
import type { ConnectionItem } from "./api";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { connectionName, folderNames } from "./folderNames";
import { confirmLeaving, mayCloseFolderTabs } from "./connect";
import { useApp, type Tab } from "./store";
import { DISCONNECTED, hasSession, isConnecting, isRunning, savingEdits } from "./tabState";
import { restoreFolderTabs, tabsAreKept, whileFoldersChange, writeNotebooks } from "./tabPersistence";
import { refreshConnections } from "./components/Sidebar";

/** Fired on `window` when the recent folders change. */
export const RECENT_FOLDERS_EVENT = "spelaion-recent-folders";

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Whether the open folders cannot change now: they are changing, or history is being saved.
 *  Only the main window changes them (SDB-30). */
export function folderSwitchBlocked(state = useApp.getState()): boolean {
  if (windowContext().kind !== "main") return true;
  return state.workspaceChanging || state.historySaving.length > 0;
}

const fold = (path: string) => path.replace(/[\\/]+$/, "").replaceAll("\\", "/").toLowerCase();

/** Whether `path` is one of the open folders, as it was chosen or as its root. */
export function isOpenFolder(path: string): boolean {
  return useApp.getState().openFolders.some((folder) => fold(folder.path) === fold(path) || fold(folder.root) === fold(path));
}

export { connectionName, folderNames } from "./folderNames";

/** A listed connection's name as pickers and dialogs show it (ADR-075 point 8): with its
 *  folder's when another listed connection has the same name. The same function until the
 *  connections or the open folders change, so it can be a dependency of a memo or an effect. */
export function useConnectionName(): (connection: ConnectionItem) => string {
  const { t } = useTranslation("shell");
  const connections = useApp((s) => s.connections);
  const openFolders = useApp((s) => s.openFolders);
  const personal = t("personal");
  return useMemo(() => {
    const names = folderNames(openFolders);
    return (connection: ConnectionItem) => connectionName(connection, connections, names, personal);
  }, [connections, openFolders, personal]);
}

/** The open folders whose kept tabs could not be read and the person left for later: read again
 *  when the folder is opened again (SDB-827). */
const leftForLater = new Set<string>();

/** Reads the kept tabs of the open folders that the window does not have: of `opened` (its root),
 *  or of every one not left for later. */
async function readFolderTabs(opened: string | null): Promise<void> {
  const unread = await call(commands.foldersWithUnreadTabs());
  for (const root of unread) {
    if (opened === null ? leftForLater.has(root) : root !== opened) continue;
    leftForLater.add(root);
    if (await restoreFolderTabs(root)) leftForLater.delete(root);
  }
}

/** An open folder may become a repository, with kept tabs, at any time: its branch with
 *  `.spelaion` comes back (SDB-829). Looked at whenever the folders were read again. */
async function readTabsOfNewRepositories(): Promise<void> {
  const app = useApp.getState();
  // At the start every folder's are read together (`restoreTabs`).
  if (!tabsAreKept() || app.workspaceChanging) return;
  const unread = await call(commands.foldersWithUnreadTabs());
  if (unread.every((root) => leftForLater.has(root)) || useApp.getState().workspaceChanging) return;
  app.setWorkspaceChanging(true);
  try {
    await readFolderTabs(null);
  } finally {
    app.setWorkspaceChanging(false);
  }
}

/** When no folder is being opened or closed. */
const foldersSettled = () => new Promise<void>((resolve) => {
  if (!useApp.getState().workspaceChanging) return resolve();
  const stop = useApp.subscribe((state) => {
    if (state.workspaceChanging) return;
    stop();
    resolve();
  });
});

/** The open folders whose disk does not answer and is waited for already, by root. */
const waitedFor = new Set<string>();

/** An open folder whose disk does not answer is listed without its connections, and the core keeps
 *  its tabs: once the disk answers, everything is listed again and they come back (SDB-836). */
function waitForDisks(): void {
  for (const { root, answers } of useApp.getState().openFolders) {
    if (answers || waitedFor.has(root)) continue;
    waitedFor.add(root);
    void call(commands.waitForFolder(root))
      .then(foldersSettled)
      .finally(() => waitedFor.delete(root))
      .then(() => refreshConnections())
      .catch(() => undefined);
  }
}

/** Opens `path` beside the open folders; nothing closes and nothing is asked. Its root, as
 *  listed, or null when it could not open (the reason is shown above the explorer,
 *  `folderError`). A folder open already is shown as it is, and its kept tabs are read if they
 *  could not be before. */
export async function addFolder(path: string): Promise<string | null> {
  const app = useApp.getState();
  if (folderSwitchBlocked(app)) return null;
  app.setWorkspaceChanging(true);
  app.setFolderError(null);
  try {
    const added = await whileFoldersChange(async () => {
      const opened = await call(commands.addFolder(path));
      // The open folders and their connections come together (`refreshConnections`).
      await refreshConnections();
      return opened;
    });
    // Its kept tabs come back among the ones on screen (ADR-075 point 7). Until they do, the core
    // writes nothing over them (SDB-827).
    leftForLater.delete(added.root);
    await readFolderTabs(added.root);
    return added.root;
  } catch (e) {
    app.setFolderError(errorText(e));
    await refreshConnections().catch(() => undefined);
    return null;
  } finally {
    app.setWorkspaceChanging(false);
    window.dispatchEvent(new Event(RECENT_FOLDERS_EVENT));
  }
}

/** Closes the open folder `root` (as listed), after asking about what closing its sessions
 *  would lose. Its tabs are kept by the core and leave the tab bar, with what is written in them
 *  until they do (SDB-840); personal connections' sessions, tabs with none and other folders'
 *  stay. Whether it closed. */
export async function closeFolder(root: string): Promise<boolean> {
  const app = useApp.getState();
  if (folderSwitchBlocked(app)) return false;
  const inFolder = (tab: Tab) => tab.connectionId !== null && tab.connectionFolder === root;
  // A tab opening a session on it could come back connected after the folder closed.
  if (app.tabs.some((t) => inFolder(t) && isConnecting(t))) return false;
  const ids = app.tabs.filter(inFolder).map((t) => t.id);
  let open: string[] = [];
  try {
    open = await call(commands.sessionsToConfirm(ids));
  } catch {
    // The sessions are gone: nothing is left to roll back.
  }
  if (!(await confirmLeaving("folder", open, [], ids))) return false;
  // What its tabs said when they were last kept, or given up by the person.
  let settled = new Map<string, string>();
  const texts = () => new Map(useApp.getState().tabs.filter(inFolder).map((t) => [t.id, `${t.notebook?.revision ?? ""}\n${t.sql}`]));
  const writtenSince = () => [...texts()].filter(([id, text]) => settled.get(id) !== text).map(([id]) => id);
  const mayGo = async () => {
    await writeNotebooks();
    const written = writtenSince();
    settled = texts();
    return mayCloseFolderTabs(written);
  };
  if (!(await mayGo())) return false;
  // Saving started while the question was open, or a tab began connecting: nothing changes.
  const now = useApp.getState();
  if (now.tabs.some((t) => inFolder(t) && (savingEdits(t) || isConnecting(t))) || folderSwitchBlocked(now)) return false;
  app.setWorkspaceChanging(true);
  app.setFolderError(null);
  try {
    const ending = now.tabs.filter(inFolder);
    const connections = now.connections.filter((c) => c.folder === root).map(keyOf);
    // The core stops the runs the user agreed to cancel, then the sessions close.
    await Promise.all(ending.filter(isRunning).map((t) => call(commands.cancel(t.id)).catch(() => undefined)));
    await Promise.all(
      [...ending.map((t) => t.id), ...connections.map(explorerSession)].map((session) => call(commands.disconnect(session)).catch(() => undefined)),
    );
    // Shown before it closes: if it cannot, its sessions ended all the same (SDB-830).
    for (const tab of ending.filter(hasSession)) useApp.getState().setConnection(tab.id, DISCONNECTED);
    for (const key of connections) {
      useApp.getState().setExplorerConnected(key, false);
      useApp.getState().setConnectionOpen(key, false);
    }
    const close = async () => {
      // Written in meanwhile: kept, or asked about, once more.
      if (writtenSince().length > 0) return false;
      const closing = useApp.getState().tabs.filter(inFolder).map((t) => t.id);
      const putBack = useApp.getState().takeTabs(closing);
      try {
        await call(commands.closeFolder(root));
      } catch (e) {
        // It stays open, with its tabs (SDB-827).
        putBack();
        throw e;
      }
      await Promise.all(closing.map((id) => call(commands.releaseResults(id)).catch(() => undefined)));
      // The open folders and their connections come together (`refreshConnections`).
      await refreshConnections();
      return true;
    };
    do {
      if (!(await mayGo())) return false;
    } while (!(await whileFoldersChange(close)));
    return true;
  } catch (e) {
    app.setFolderError(errorText(e));
    await refreshConnections().catch(() => undefined);
    return false;
  } finally {
    app.setWorkspaceChanging(false);
  }
}

/** The recent folders, newest first; none when they cannot be read. */
export async function recentFolders(): Promise<RecentFolderItem[]> {
  try {
    return await call(commands.recentFolders());
  } catch {
    return [];
  }
}

/** Takes a folder out of the list (the folder itself is not touched). */
export async function forgetRecentFolder(path: string): Promise<void> {
  try {
    await call(commands.forgetRecentFolder(path));
  } finally {
    window.dispatchEvent(new Event(RECENT_FOLDERS_EVENT));
  }
}

// After the folders were read again, or changed. When it fails, the core still writes nothing over
// the tabs that were not read.
useApp.subscribe((state, previous) => {
  if (state.openFolders !== previous.openFolders || state.workspaceChanging !== previous.workspaceChanging) {
    void readTabsOfNewRepositories().catch(() => undefined);
  }
  if (state.openFolders !== previous.openFolders) waitForDisks();
});
