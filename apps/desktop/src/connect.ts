// Opens a session with whatever dialogs are needed: repository trust (ADR-009), changes to
// trusted repository items (ADR-022) and the password. Passwords go straight to the
// backend; they are never kept in the state.

import { call, commands, type ConnectionTestResult, type ConnectResult } from "./api";
import { explorerConnectionOf, explorerSession } from "./windowContext";
import { moveMark, movedSince } from "./connectionMoveLog";
import { databaseOf, listedConnection, tabConnection, tabOnConnection, type ConnectionKey } from "./connectionKey";
import { runningOutsideTransactions, workLines } from "./closeQuestion";
import { endQuestions, keptInTime, type Ending, type NotKept } from "./endQuestions";
import { folderNames } from "./folderNames";
import { confirm } from "@tauri-apps/plugin-dialog";
import i18n from "./i18n";
import { refreshConnections } from "./components/Sidebar";
import { confirmUnsavedFiles } from "./sqlFiles";
import { type RunState, type Tab, useApp, useDialogs } from "./store";
import { folderOf, keepTabs, losesUnseenTabs, neverKept, notebookBehind, tabsToLose, writeNotebooks } from "./tabPersistence";
import { CONNECTING, DISCONNECTED, connectFailed, connectedWith, explorerSessionOpen, hasPendingEdits, hasUnsavedEdits, isConnecting, isRunning, savingEdits, type OpenedSession } from "./tabState";

/**
 * Fired on `window` with a connection's identity (ADR-075) when the explorer refreshes all its
 * schemas: editor tabs on that connection reload the names their autocompletion offers. Sent
 * with `schemasRefreshed`, never by hand, so its detail is always the pair.
 */
export const SCHEMAS_REFRESHED_EVENT = "spelaion-schemas-refreshed";
/**
 * Fired on `window` with `{ connection, idleSeconds }` when the explorer's own session of a
 * connection is lost or closed for being idle (ADR-029): its tree collapses, and expanding it
 * again reconnects. Sent with `explorerSessionClosed`.
 */
export const EXPLORER_SESSION_CLOSED_EVENT = "spelaion-explorer-session-closed";
/** A catalog change in a metadata tab asks the explorer to reread a connection's objects.
 *  Sent with `refreshExplorer`, with the connection's identity. */
export const EXPLORER_REFRESH_EVENT = "spelaion-explorer-refresh";

/** What `EXPLORER_SESSION_CLOSED_EVENT` carries. */
export interface ExplorerSessionClosed {
  connection: ConnectionKey;
  idleSeconds: number | null;
}

/** Tells the editor tabs that the explorer read `connection`'s schemas again. */
export function schemasRefreshed(connection: ConnectionKey) {
  window.dispatchEvent(new CustomEvent<ConnectionKey>(SCHEMAS_REFRESHED_EVENT, { detail: connection }));
}

/** Asks the explorer to read `connection`'s objects again. */
export function refreshExplorer(connection: ConnectionKey) {
  window.dispatchEvent(new CustomEvent<ConnectionKey>(EXPLORER_REFRESH_EVENT, { detail: connection }));
}

/** Tells the explorer that its own session on `connection` is gone. */
export function explorerSessionClosed(connection: ConnectionKey, idleSeconds: number | null) {
  window.dispatchEvent(new CustomEvent<ExplorerSessionClosed>(EXPLORER_SESSION_CLOSED_EVENT, { detail: { connection, idleSeconds } }));
}

/**
 * Fired on `window` with `{ tabId, schema }` by "Set as the editor's schema" in the explorer:
 * that editor tab switches its own session's schema (its database on MySQL and MariaDB).
 */
export const SET_ACTIVE_SCHEMA_EVENT = "spelaion-set-active-schema";

/** What must be answered before resolving (ADR-022): a repository connection or tunnel that
 *  is new or changed (shown, and recorded if accepted) and personal `${user.…}` variables
 *  that are not defined yet (asked for and saved). Tries again after each answer; returns
 *  null if the user refused. */
export async function reviewChanges<T extends ConnectResult | ConnectionTestResult>(
  outcome: T,
  retry: () => Promise<T>,
): Promise<T | null> {
  // A connection and its tunnel may both have changed: one dialog each.
  for (let i = 0; i < 10; i++) {
    const current: ConnectResult | ConnectionTestResult = outcome;
    if (current.kind === "changed") {
      const accepted = await useDialogs.getState().askChange({ item: current.item, isNew: current.new, fields: current.fields });
      if (!accepted) return null;
      await call(commands.acceptChange(current.root, current.item, current.new, current.fields));
    } else if (current.kind === "missingVariables") {
      const values = await useDialogs.getState().askVariables(current.names);
      if (!values) return null;
      await call(commands.setUserVars(values));
    } else {
      break;
    }
    outcome = await retry();
  }
  return outcome;
}

/** An SQL editor tab: its session follows its transaction (ADR-031). The explorer's, the table
 *  data tabs' and the process monitor's sessions stay in auto-commit. */
function isEditorSession(session: string): boolean {
  const tab = useApp.getState().tabs.find((t) => t.id === session);
  return Boolean(tab && !tab.table && !tab.tableDetails && !tab.plan && !tab.diagram);
}

/** What a freshly opened session has: its version and, for an editor tab, the transaction the
 *  core keeps for it (ADR-031). */
async function opened(session: string, version: string): Promise<OpenedSession> {
  if (!isEditorSession(session)) return { version };
  try {
    return { version, transaction: await call(commands.transactionStatus(session)) };
  } catch {
    // The tab was closed meanwhile.
    return { version };
  }
}

/** What a tab shows when its session could not open and no run was asked for: the error, with
 *  the results it had (a run that failed before it started replaces nothing). */
export function connectionFailedRun(detail: string, results: RunState["results"]): RunState {
  return { running: false, results, activeResult: null, messages: [], error: { message: detail, offset: null, translation: { key: "messages.connectionFailed", values: { detail } } }, startedAt: 0, elapsedMs: null };
}

/** A tab's name as its tab shows it: the user's name for it, or its default one. */
export function tabLabel(tab: Tab): string {
  if (tab.title) return tab.title;
  return defaultTabLabel(tab);
}

/** What a tab is called before the user renames it. */
export function defaultTabLabel(tab: Tab): string {
  if (tab.file) return tab.file.name;
  if (tab.notebook) return i18n.t("editor:notebook.tabName", { number: tab.number });
  if (tab.tableDetails) return `${tab.tableDetails.name} · ${i18n.t(`shell:folders.${tab.tableDetails.kind}`)}`;
  if (tab.table) return tab.table.name;
  if (tab.savedDiagram) return tab.savedDiagram.name;
  if (tab.diagram) {
    const scope = tab.diagram;
    if (scope.kind === "schema") return i18n.t("shell:diagram.titleSchema", { schema: scope.schema });
    if (scope.kind === "focus") return i18n.t("shell:diagram.titleFocus", { table: scope.table });
    return i18n.t("shell:diagram.titleTables", { count: scope.tables.length });
  }
  return i18n.t("shell:queryTab", { number: tab.number });
}

/** A tab's name as its tab shows it, by id. */
export function tabName(id: string): string {
  const tab = useApp.getState().tabs.find((t) => t.id === id);
  return tab ? tabLabel(tab) : id;
}

/**
 * Asks before closing, disconnecting or quitting sessions with an open transaction (ADR-031):
 * the core says which ones need the question. True when there is nothing to ask or the user
 * accepted; also when the core cannot be asked (the sessions are gone).
 */
export async function confirmOpenTransactions(sessions: string[], action: "close" | "disconnect" | "quit"): Promise<boolean> {
  if (sessions.length === 0) return true;
  let open: string[];
  try {
    open = await call(commands.sessionsToConfirm(sessions));
  } catch {
    return true;
  }
  if (open.length === 0) return true;
  return useDialogs.getState().askOpenTransactions(open.map(tabName), action);
}

/**
 * Asks before quitting, installing an update or opening another folder (SDB-140, SDB-809), over every tab, as `closeTabs`
 * asks before closing tabs: row edits not applied (or being applied), queries running and
 * open transactions (`open`, tab ids) are all lost, and so are diagram arrangements not saved
 * (SDB-521). True when there is nothing to ask or the user accepted; nothing is applied,
 * committed or saved either way. Unsaved `.sql` text is not asked about: tabs come back with it
 * (ADR-036).
 */
export async function confirmLeaving(action: "quit" | "install" | "folder" | "close", open: string[], unkept: string[] = [], among?: string[]): Promise<boolean> {
  // `among`: only these tabs lose their sessions (a folder closing, ADR-075); else every tab.
  const tabs = useApp.getState().tabs.filter((t) => among === undefined || among.includes(t.id));
  const unsaved = tabs.filter(hasUnsavedEdits).map((t) => t.id);
  // A tab with an open transaction is asked about once, under it (SDB-253).
  const running = runningOutsideTransactions(tabs.filter(isRunning).map((t) => t.id), open);
  // Diagram tabs are not restored (SDB-521): an arrangement not saved is lost, as closing the
  // tab asks (ADR-083).
  const diagrams = tabs.filter((t) => t.diagramModified === true).map((t) => t.id);
  if (open.length === 0 && running.length === 0 && unsaved.length === 0 && unkept.length === 0 && diagrams.length === 0) return true;
  if (action !== "folder") await showWindow();
  return useDialogs.getState().askOpenTransactions(open.map(tabName), action, running.map(tabName), unsaved.map(tabName), unkept.map(tabName), diagrams.map(tabName));
}

/** Before a question that a close request asks: the window may be minimized (SDB-824). */
async function showWindow(): Promise<void> {
  await call(commands.showClosingQuestion()).catch(() => undefined);
}

/** A connection window's editor tabs whose SQL would be lost with the window (SDB-30): no
 *  file, or a file with changes not saved. The main window's tabs come back after a restart
 *  (ADR-036); a connection window's are kept nowhere. */
async function unkeptTabs(): Promise<string[]> {
  await writeNotebooks();
  return (await tabsToLose()).map((tab) => tab.id);
}

let answeringClose = false;

/**
 * This connection window was asked to close (its title bar, or the main window quitting,
 * SDB-30): it closes at once when nothing would be lost, else asks about its own tabs only:
 * their open transactions, running queries, row edits and SQL kept nowhere else. Closing goes
 * through the core, which closes this window's sessions and none of another window's. `action`
 * says whether it is for an update that is about to be installed (SDB-816).
 */
export async function answerWindowCloseRequest(action: "close" | "install") {
  if (answeringClose) return;
  answeringClose = true;
  try {
    const mine = new Set(useApp.getState().tabs.map((tab) => tab.id));
    const open = (await call(commands.quitOpenTransactions()).catch(() => [] as string[])).filter((id) => mine.has(id));
    if (await confirmLeaving(action, open, await unkeptTabs())) await call(commands.closeWindow());
    else await call(commands.windowStaysOpen());
  } catch {
    await call(commands.windowStaysOpen()).catch(() => undefined);
  } finally {
    answeringClose = false;
  }
}

/** Whether the app may end with an import, an export, a backup… running, which would be cut
 *  (ADR-121). The core says which run. */
async function mayCutWork(action: Ending): Promise<boolean> {
  const running = await call(commands.workCutByEnding()).catch(() => []);
  if (running.length === 0) return true;
  await showWindow();
  const choice = await useDialogs.getState().askChoice({
    title: i18n.t(`shell:workCut.title.${action}`),
    message: [
      i18n.t("shell:workCut.running", { count: running.length }),
      workLines(running).map(({ kind, count }) => i18n.t(`shell:workCut.kinds.${kind}`, { count })).join("\n"),
      i18n.t("shell:workCut.lost"),
      i18n.t("shell:workCut.hint"),
    ].join("\n\n"),
    choices: [
      { id: "cancel", label: i18n.t("shell:openTransactions.cancel") },
      { id: "end", label: i18n.t(`shell:workCut.proceed.${action}`), danger: true },
    ],
  });
  return choice === "end";
}

/** Whether the app may end, to quit or to install an update (SDB-809): the same questions. */
async function mayEnd(action: Ending): Promise<boolean> {
  // Before any window closes, which could already cut it (ADR-121).
  if (!(await mayCutWork(action))) return false;
  // Each connection window first, one at a time, asking its own questions (SDB-30); one that
  // stays open stops it.
  if (!(await call(commands.closeOtherWindows(action === "install")).catch(() => false))) return false;
  const open = await call(commands.quitOpenTransactions()).catch(() => [] as string[]);
  return (await confirmLeaving(action, open)) && (await mayLoseNotebooks(action));
}

/** Notebooks whose last changes cannot be written as text are not kept either, whatever the disk
 *  does (SDB-824): whether the app may end, or a folder close, without them. `among`: only these
 *  tabs. */
async function mayLoseNotebooks(action: Ending | "folder", among?: string[]): Promise<boolean> {
  await writeNotebooks();
  const behind = useApp.getState().tabs.filter((tab) => notebookBehind(tab) && (among === undefined || among.includes(tab.id)));
  if (behind.length === 0) return true;
  if (action !== "folder") await showWindow();
  const choice = await useDialogs.getState().askChoice({
    title: i18n.t(`shell:notebooksNotKept.title.${action}`),
    message: [
      i18n.t("shell:notebooksNotKept.lost"),
      ...behind.map((tab) => i18n.t("shell:notebooksNotKept.problem", { name: tabLabel(tab), detail: tab.notebook?.problem })),
      i18n.t("shell:notebooksNotKept.hint"),
    ].join("\n\n"),
    choices: [
      { id: "cancel", label: i18n.t("shell:openTransactions.cancel") },
      { id: "end", label: i18n.t(`shell:tabsNotKept.proceed.${action}`), danger: true },
    ],
  });
  return choice === "end";
}

/** Open tabs were not kept (SDB-816): whether the app may end, or a folder close, without the SQL
 *  that would be lost. `among`: only these tabs. */
async function mayLoseTabs(action: Ending | "folder", notKept: NotKept, among?: string[]): Promise<boolean> {
  const unread = "unread" in notKept ? notKept.unread : null;
  const lost = (await tabsToLose()).filter((tab) =>
    (among === undefined || among.includes(tab.id)) && (unread === null || unread.includes(folderOf(tab) ?? "")));
  // Tabs of the page before, which this one cannot name (SDB-824).
  const unseen = action !== "folder" && losesUnseenTabs();
  if (lost.length === 0 && !unseen) return true;
  if (action !== "folder") await showWindow();
  const names = (tabs: Tab[]) => tabs.map(tabLabel).join(", ");
  const whole = lost.filter(neverKept);
  const changes = lost.filter((tab) => !whole.includes(tab));
  return useDialogs.getState().askChoice({
    title: i18n.t(`shell:tabsNotKept.title.${action}`),
    message: [
      whyNotKept(notKept),
      ...(whole.length > 0 ? [i18n.t("shell:tabsNotKept.lostWhole", { names: names(whole) })] : []),
      ...(changes.length > 0 ? [i18n.t(`shell:tabsNotKept.${action === "folder" ? "lostFolder" : "lost"}`, { names: names(changes) })] : []),
      ...(unseen ? [i18n.t("shell:tabsNotKept.unseen")] : []),
      ...(lost.length > 0 ? [i18n.t("shell:tabsNotKept.hint")] : []),
    ].join("\n\n"),
    choices: [
      { id: "cancel", label: i18n.t("shell:openTransactions.cancel") },
      { id: "end", label: i18n.t(`shell:tabsNotKept.proceed.${action}`), danger: true },
    ],
  }).then((choice) => choice === "end");
}

function whyNotKept(notKept: NotKept): string {
  if ("unread" in notKept) {
    const names = folderNames(useApp.getState().openFolders);
    return i18n.t("shell:tabsNotKept.unread", { folders: notKept.unread.map((folder) => names.get(folder) ?? (folder || i18n.t("shell:personal"))).join(", ") });
  }
  return notKept.reason === null ? i18n.t("shell:tabsNotKept.late") : i18n.t("shell:tabsNotKept.failed", { detail: notKept.reason });
}

/** Before the folder of the tabs `ids` closes and takes them away: whether it may, when they
 *  cannot be kept to come back with it (SDB-824). */
export async function mayCloseFolderTabs(ids: string[]): Promise<boolean> {
  if (!useApp.getState().tabs.some((tab) => ids.includes(tab.id))) return true;
  if (!(await mayLoseNotebooks("folder", ids))) return false;
  const notKept = await keptInTime(keepTabs);
  return notKept === null || mayLoseTabs("folder", notKept, ids);
}

/** What is asked before the app ends, one question at a time (`endQuestions.ts`). */
const ending = endQuestions({
  mayEnd,
  keepTabs,
  mayLoseTabs,
  quitAsking: () => call(commands.quitAsking()),
  quitApp: () => call(commands.quitApp()),
  quitCancelled: () => call(commands.quitCancelled()),
  updateAnswer: (install) => call(commands.updateAnswer(install)),
});

/**
 * The window was asked to close while sessions are open (`QuitRequested`): the core waits for
 * the UI. It quits at once when nothing would be lost, else asks. The open transactions come
 * from what each session last read, so a server that does not answer cannot hold the question.
 * A second request while the question is open only tells the core the UI is alive.
 */
export const answerQuitRequest = ending.quit;

/**
 * An update is downloaded and installing it ends the app (`InstallRequested`, SDB-809): it asks
 * what quitting asks, after the question of quitting when that one is open.
 */
export const answerInstallRequest = ending.install;

/** Returns the server version (and an editor tab's transaction), or null if the user
 *  cancelled. Throws if it fails. */
export async function openSession(session: string, connection: ConnectionKey): Promise<OpenedSession | null> {
  const version = await openSessionInner(session, connection);
  return version === null ? null : opened(session, version);
}

async function openSessionInner(session: string, key: ConnectionKey): Promise<string | null> {
  const app = useApp.getState();
  const dialogs = useDialogs.getState();
  const name = listedConnection(app.connections, key)?.name ?? key.id;
  const editor = isEditorSession(session);

  const connect = () => call(commands.connect(session, key, null, false, editor));
  let outcome = await connect();
  if (outcome.kind === "untrusted") {
    // The folder the connection reads (ADR-075), which may not be the one shown.
    if (!(await dialogs.askTrust(outcome.root))) return null;
    useApp.getState().setWorkspace(await call(commands.trustWorkspace(outcome.root)));
    // The explorer's groups say which folders are trusted (SDB-884). The folder is trusted
    // whatever becomes of reading them again, so the connection goes on.
    await refreshConnections().catch(() => undefined);
    outcome = await connect();
  }
  const reviewed = await reviewChanges(outcome, connect);
  if (!reviewed) return null;
  outcome = reviewed;
  // Only ask again if the server rejected the password; any other failure (server down,
  // tunnel, TLS…) arrives as an exception and is shown as is.
  let error: string | null = null;
  while (outcome.kind === "passwordRequired" || outcome.kind === "authFailed") {
    if (outcome.kind === "authFailed") error = outcome.message;
    const answer = await dialogs.askPassword(name, outcome.canRemember, error);
    if (!answer) return null;
    outcome = await call(commands.connect(session, key, answer.password, answer.remember, editor));
  }
  if (outcome.kind === "untrusted" || outcome.kind === "changed" || outcome.kind === "missingVariables" || outcome.kind === "cancelled") return null;
  // Setup statements the connection skipped (ADR-037) are said in the tab until dismissed.
  useApp.getState().updateTab(session, { setupSkipped: outcome.setupSkipped.length > 0 ? outcome.setupSkipped : undefined });
  const mark = outcome.engineMark;
  // As listed now: trusting its folder read the list again.
  const current = useApp.getState();
  const connection = listedConnection(current.connections, key);
  if (connection && connection.engineMark === connection.engine && mark) {
    current.setConnections(current.connections.map((c) => c === connection ? { ...c, engineMark: mark } : c));
  }
  return outcome.serverVersion;
}

/** Open an independent editor session from a connected explorer without exposing its password. */
/**
 * Opens an editor tab's session on its database (ADR-074, SDB-505): its connection's own, or
 * the other one the tab is on, through the core (`changeTabDatabase`). Never quietly another:
 * a tab whose database cannot be opened is left disconnected, with the core's reason.
 */
export async function openTabSession(tabId: string, connection: ConnectionKey): Promise<OpenedSession | null> {
  const session = await openSession(tabId, connection);
  if (session === null) return null;
  const database = useApp.getState().tabs.find((tab) => tab.id === tabId)?.database ?? null;
  if (database === null) return session;
  try {
    const moved = await moveTabToDatabase(tabId, connection, database);
    if (moved === null) await call(commands.disconnect(tabId)).catch(() => undefined);
    return moved;
  } catch (e) {
    await call(commands.disconnect(tabId)).catch(() => undefined);
    throw e;
  }
}

/**
 * Moves a connected tab to `database` of its connection, through the core (`changeTabDatabase`).
 * When the connection's file changed and asks for a password that was not typed for it (SDB-853),
 * or its change is not reviewed yet (SDB-865), the tab connects as a new one does, from the file
 * and asking. Null if the user cancelled: the tab keeps the session it had.
 */
export async function moveTabToDatabase(tabId: string, connection: ConnectionKey, database: string): Promise<OpenedSession | null> {
  const outcome = await call(commands.changeTabDatabase(tabId, database));
  return outcome.kind === "connected" ? opened(tabId, outcome.serverVersion) : openSession(tabId, connection);
}

/** The database a tab connected from `source` is on: the explorer session's database, or the
 *  database of the tab `source` is (ADR-074, SDB-505); null for the connection's own. */
export function sourceDatabase(source: string): string | null {
  const explorer = explorerConnectionOf(source);
  if (explorer !== null) return databaseOf(explorer);
  return useApp.getState().tabs.find((tab) => tab.id === source)?.database ?? null;
}

/** `lastDatabase`: a new query on its connection then moves to the last database chosen on it
 *  (SDB-636, `moveToLastDatabase`); the source is the connection's own explorer session. */
export function connectTabFromExplorer(tabId: string, source: string, database?: string, lastDatabase?: string) {
  const initial = useApp.getState().tabs.find((tab) => tab.id === tabId);
  const connection = initial ? tabConnection(initial) : null;
  if (!connection) return;
  // It may move to another folder meanwhile: the tab goes on being on it (SDB-717).
  const mark = moveMark();
  // A tab connected from another database's session is on that database (SDB-505).
  useApp.getState().updateTab(tabId, { database: sourceDatabase(source) });
  useApp.getState().setConnection(tabId, CONNECTING);
  void (async () => {
    try {
      const outcome = await call(commands.connectFromSession(source, tabId, database ?? null, isEditorSession(tabId)));
      // The connection was edited since the source opened and needs the user (SDB-426): the
      // tab connects as a new one does, from the saved file, then to the database it wanted.
      const session = outcome.kind === "connected"
        ? await opened(tabId, outcome.serverVersion)
        : await openTabSession(tabId, movedSince(mark, connection));
      const tab = useApp.getState().tabs.find((item) => item.id === tabId);
      if (!tab || !tabOnConnection(tab, movedSince(mark, connection)) || !isConnecting(tab)) {
        if (session !== null) await call(commands.disconnect(tabId)).catch(() => undefined);
        return;
      }
      if (session === null) {
        useApp.getState().setConnection(tabId, DISCONNECTED);
        return;
      }
      if (outcome.kind === "connectAgain" && database) {
        await call(commands.selectDatabase(tabId, database)).catch(() => undefined);
      }
      const moved = lastDatabase ? await moveToLastDatabase(tabId, movedSince(mark, connection), lastDatabase, session) : session;
      useApp.getState().setConnection(tabId, connectedWith(moved));
    } catch (e) {
      failConnecting(tabId, movedSince(mark, connection), e);
    }
  })();
}

/**
 * Moves a new query tab, connected to its connection's own database, to the last database
 * chosen on the connection (SDB-636): a disconnect and a connect through the core, as the
 * picker does (`changeTabDatabase`, ADR-074 point 4), before anything is run in it. One that
 * does not open leaves the tab on its own database, connected, with a note saying why.
 */
async function moveToLastDatabase(tabId: string, connection: ConnectionKey, database: string, session: OpenedSession): Promise<OpenedSession> {
  try {
    const moved = await moveTabToDatabase(tabId, connection, database);
    if (moved === null) return session;
    useApp.getState().updateTab(tabId, { database });
    return moved;
  } catch (e) {
    const detail = e instanceof Error ? e.message : String(e);
    const text = i18n.t("editor:messages.lastDatabaseFailed", { database, detail });
    useApp.getState().updateTab(tabId, { database: null, run: { running: false, results: [], activeResult: null, messages: [{ kind: "notice", text, translation: { key: "messages.lastDatabaseFailed", values: { database, detail } } }], error: null, startedAt: 0, elapsedMs: null } });
    return session;
  }
}

/** The database a new query on `connection` opens on (SDB-636): the last one chosen in a tab's
 *  picker, or its own (null). One its file no longer opens was forgotten by the core: the tab
 *  says so, as a restored tab does. */
async function lastTabDatabase(tabId: string, connection: ConnectionKey): Promise<string | null> {
  const last = await call(commands.lastTabDatabase(connection)).catch(() => null);
  if (last === null) return null;
  switch (last.kind) {
    case "own":
      return null;
    case "database":
      return last.database;
    case "missing":
      useApp.getState().updateTab(tabId, { restoreNotes: [{ kind: "databaseMissing", database: last.database }] });
      return null;
    default: {
      const unknown: never = last;
      return unknown;
    }
  }
}

/** Open a query on a connection, independently of the explorer's expanded state. */
/** It opens on the last database chosen on the connection, if any (SDB-636). */
export function newQueryOnConnection(connection: ConnectionKey): string {
  const app = useApp.getState();
  const tabId = app.addTab(connection);
  const mark = moveMark();
  useApp.getState().setConnection(tabId, CONNECTING);
  void (async () => {
    const lastDatabase = await lastTabDatabase(tabId, connection);
    const waiting = useApp.getState().tabs.find((item) => item.id === tabId);
    const now = movedSince(mark, connection);
    if (!waiting || !tabOnConnection(waiting, now) || !isConnecting(waiting)) return;
    if (explorerSessionOpen(useApp.getState().explorerConnected, now)) {
      connectTabFromExplorer(tabId, explorerSession(now), undefined, lastDatabase ?? undefined);
      return;
    }
    try {
      const own = await openSession(tabId, now);
      const session = own !== null && lastDatabase !== null ? await moveToLastDatabase(tabId, now, lastDatabase, own) : own;
      const tab = useApp.getState().tabs.find((item) => item.id === tabId);
      if (!tab || !tabOnConnection(tab, movedSince(mark, connection)) || !isConnecting(tab)) {
        if (session !== null) await call(commands.disconnect(tabId)).catch(() => undefined);
        return;
      }
      useApp.getState().setConnection(tabId, session === null ? DISCONNECTED : connectedWith(session));
    } catch (e) {
      failConnecting(tabId, movedSince(mark, connection), e);
    }
  })();
  return tabId;
}

/** The session a tab was opening on `connectionId` failed with `error`: the tab says why, if
 *  it is still waiting for that session. */
function failConnecting(tabId: string, connection: ConnectionKey, error: unknown) {
  const tab = useApp.getState().tabs.find((item) => item.id === tabId);
  if (!tab || !tabOnConnection(tab, connection) || !isConnecting(tab)) return;
  const detail = error instanceof Error ? error.message : String(error);
  useApp.getState().updateTab(tabId, { connectionState: connectFailed(detail), run: connectionFailedRun(detail, tab.run?.results ?? []) });
}

/** Opens a table data tab on `schema.table` filtered by `filter` (a followed foreign key's,
 *  written by the core), on a session of its own opened like `source`'s. */
export function openTableData(connection: ConnectionKey, source: string, schema: string, table: string, filter = ""): string {
  const id = useApp.getState().addTableTab(connection, schema, table, filter);
  connectTabFromExplorer(id, source, explorerDatabase(connection, schema));
  return id;
}

/** MySQL and MariaDB call databases schemas in their explorer. */
export function explorerDatabase(connection: ConnectionKey, schema: string): string | undefined {
  const engine = listedConnection(useApp.getState().connections, connection)?.engine;
  return engine === "mysql" || engine === "mariadb" ? schema : undefined;
}

/**
 * Closes tabs, asking once for all of them first: unsaved row edits, transactions the server
 * would roll back (the core says which, ADR-031) and queries still running. A running query is
 * cancelled (a run paused after an error stops, ADR-035), its session disconnected and its
 * results freed in the core. Ctrl+Shift+T reopens an SQL tab, without results or session.
 */
export async function closeTabs(ids: string[]) {
  const find = (id: string) => useApp.getState().tabs.find((t) => t.id === id);
  const targets = ids.map(find).filter((t): t is Tab => t !== undefined && !savingEdits(t));
  if (targets.length === 0) return;
  const unsaved = targets.filter(hasPendingEdits);
  if (unsaved.length > 0) {
    const text = unsaved.length === 1 && targets.length === 1
      ? i18n.t("editor:edit.closeUnsaved")
      : i18n.t("editor:edit.closeUnsavedMany", { count: unsaved.length, tabs: unsaved.map(tabLabel).join(", ") });
    if (!(await confirm(text, { kind: "warning" }))) return;
  }
  // Diagram tabs whose arrangement was not saved (ADR-084).
  const arranged = targets.filter((t) => t.diagramModified === true);
  if (arranged.length > 0) {
    const text = arranged.length === 1 && targets.length === 1
      ? i18n.t("shell:diagram.closeUnsaved")
      : i18n.t("shell:diagram.closeUnsavedMany", { count: arranged.length, tabs: arranged.map(tabLabel).join(", ") });
    if (!(await confirm(text, { kind: "warning" }))) return;
  }
  // File tabs with unsaved changes (ADR-036): save, don't save or cancel.
  if (!(await confirmUnsavedFiles(targets.map((t) => t.id)))) return;
  const sessions = targets.map((t) => t.id);
  if (!(await confirmClose(sessions))) return;
  // Saving started while the question was open: that tab stays.
  const closing = sessions.filter((id) => {
    const tab = find(id);
    return tab !== undefined && !savingEdits(tab);
  });
  if (closing.length === 0) return;
  const running = new Map(closing.map((id) => [id, isRunning(find(id))]));
  stopScriptQuestion(closing);
  useApp.getState().closeTabs(closing);
  for (const id of closing) {
    const wasRunning = running.get(id);
    void (async () => {
      // The core stops the run that sent the statement, then the session closes.
      if (wasRunning) await call(commands.cancel(id)).catch(() => undefined);
      await call(commands.disconnect(id)).catch(() => undefined);
    })();
    // The core frees every result of the tab, and any its run still starts (SDB-378).
    void call(commands.releaseResults(id)).catch(() => undefined);
  }
}

/** Closes one tab (the tab's ×, Ctrl+W). */
export function closeQueryTab(id: string) {
  return closeTabs([id]);
}

/**
 * Running queries and open transactions among the tabs to close: one question for all. A tab
 * with an open transaction is listed once, under it: its running statement is inside that
 * transaction, rolled back with it (SDB-253).
 */
async function confirmClose(sessions: string[]): Promise<boolean> {
  let open: string[] = [];
  try {
    open = await call(commands.sessionsToConfirm(sessions));
  } catch {
    // The sessions are gone: nothing is left to roll back.
  }
  const running = runningOutsideTransactions(
    sessions.filter((id) => isRunning(useApp.getState().tabs.find((t) => t.id === id))),
    open,
  );
  if (open.length === 0 && running.length === 0) return true;
  return useDialogs.getState().askOpenTransactions(open.map(tabName), "close", running.map(tabName));
}

/** A run of a closing tab that waits for an answer after an error stops: its dialog goes. */
function stopScriptQuestion(closing: string[]) {
  // Wherever it waits: a question behind another one's dialog too (SDB-139).
  useDialogs.getState().stopScriptQuestions(closing);
}
