import type { EditorActionId } from "./editorActions";
// UI state. Result data does NOT live here (AGENTS.md): only its metadata; rows are
// requested from the core in windows.

import { create } from "zustand";
import { sameTag } from "./connectionInfo";
import type { BookmarkItem, ColumnFilterItem, ColumnItem, ConnectionItem, FileFormatItem, OnErrorItem, RestoreNoteItem, ScriptSummaryItem, SkippedSetupItem, TransactionStatusItem, WorkspaceInfo } from "./api";
import type { ConnectionFolderItem, DiagramScopeItem_Deserialize, IdleTransactionRolledBack, OpenFolderItem, OpenFoldersItem, RestoredTabItem, ResultEndItem, RunStateItem } from "./bindings";
import { DISCONNECTED, withReadOnly, withTransaction, type TabConnection } from "./tabState";
import { SINGLE, show, survivingPane, withoutTabs, type SplitLayout } from "./splitView";
import { sessionPrefix } from "./windowContext";
import { listedConnection, tabConnection, tabOnConnection, withConnection, type ConnectionKey, type TabConnection as ConnectionOfTab } from "./connectionIdentity.ts";
import { afterMoves, type ConnectionMove } from "./connectionMoveLog.ts";

export interface ResultMeta {
  id: number;
  statement: number;
  /** The run of this tab that produced it: a tab keeps results of several runs (SDB-378). */
  run?: number;
  /** Its tab's name, as the core keeps it: the user's, else its statement's first comment. */
  name?: string;
  /** `name` is the one the user gave it, which Reset name takes off (SDB-407). */
  renamed?: boolean;
  /** Pinned in the core: no run replaces it until it is unpinned or closed. */
  pinned?: boolean;
  columns: ColumnItem[];
  rows: number;
  /** Whether rows may still arrive and, once none will, whether these are all of them or the
   *  statement stopped before its last row (SDB-367), as the core said it. */
  end: ResultEndItem;
  /** The result came from a completed run of exactly one statement. */
  refreshable?: boolean;
  /** Original single statement, before variables and parameters were substituted. */
  refreshSql?: string;
  /** Row to restore after an explicit refresh of a paged query. */
  refreshScrollRow?: number;
  /** Columns the core sorted the loaded rows by, the most significant first (none: the
   *  order they arrived in). */
  sort?: SortState[];
  /** Text the core filtered the rows by; `rows` then counts what is left of `total`. */
  filter?: string;
  /** Column conditions the core filtered the rows by. */
  columnFilters?: ColumnFilterItem[];
  /** How the core reads them together: all of them unless `any`, ignoring case unless
   *  `matchCase` (`undefined`: all, ignoring case). */
  filterMode?: FilterMode;
  total?: number;
  /** The statement that produced it, as it ran: what an export runs again (ADR-034). */
  sql?: string;
  /** Pages fetched from one safe SELECT, appended to this result. */
  /** `sort`: the grid sort its pages were read from the server with (the header clicks of a
   *  paged query), by result column. */
  /** `progress`: the rows held while a load of many pages runs ("Load every row", or a page or
   *  a row past the ones loaded; SDB-386). */
  paging?: { sql: string; pageSize: number; hasMore: boolean; loading: boolean; total?: number; sort?: SortState[]; progress?: number };
  /** "Go to row" (SDB-386): the row of the current view to select and show; `seq` changes for
   *  every request, so asking for the same row again shows it again. */
  goToRow?: { row: number; seq: number };
}

/** How a result's column conditions are read together (the core's `FilterMode`). */
export interface FilterMode {
  any: boolean;
  matchCase: boolean;
}

export interface SortState {
  column: number;
  descending: boolean;
}

export interface Translation {
  key: string;
  values?: Record<string, string | number>;
}

/** A failed statement the editor marks (SDB-570): JS indices in its text, and the error. */
export interface FailureMark {
  from: number;
  to: number;
  message: string;
}

export interface Message {
  kind: "info" | "notice" | "error";
  text: string;
  translation?: Translation;
  /** A failed statement's line in the run's list (SDB-570): where it is in the editor's text
   *  (a JS index), shown there when the line is clicked. */
  goTo?: number;
  /** What the line offers (SDB-570): the stop at a failed statement offers to run the rest,
   *  going on past errors, and links to the tab's "When a statement fails". */
  offers?: "runRest";
}

export interface RunState {
  running: boolean;
  results: ResultMeta[];
  activeResult: number | null;
  messages: Message[];
  /** Error with its position in the editor text (not in the script that was sent). */
  error: {
    message: string;
    offset: number | null;
    translation?: Translation;
    diagnostic?: {
      message: string;
      detail?: string | null;
      hint?: string | null;
      code?: string | null;
      cancelled: boolean;
    };
  } | null;
  startedAt: number;
  elapsedMs: number | null;
  /** What the core counted when the run ended (ADR-035). */
  summary?: ScriptSummaryItem;
  /** The statements the run's failures mark in the editor (SDB-570), JS indices in its text:
   *  until the text changes or the next run. None when the text that ran is not the editor's
   *  as it is (values written in, an included file, a result's query). */
  marks?: FailureMark[];
}

export type TableDetailKind = "columns" | "constraints" | "foreignKeys" | "references" | "indexes" | "triggers" | "properties" | "partitions" | "dependencies";

/**
 * A tab, in the order the tab bar shows it (pinned tabs first). The fields kept when a tab is
 * closed and reopened are those of {@link TabSnapshot}; everything else (session, results,
 * transaction) belongs to this run of the app only.
 */
export interface Tab {
  id: string;
  number: number;
  /** Name given by the user (rename); without it the tab shows its default name. */
  title?: string;
  /** Pinned tabs sort first and are left open by "close others / to the right / all". */
  pinned?: boolean;
  /** A new script that started with the user's template (SDB-384): its editor opens with the
   *  cursor after that text (UI only, never kept). */
  fromTemplate?: boolean;
  /** The results panel fills the tab, hiding the SQL editor (UI only, never kept). */
  resultsMaximized?: boolean;
  connectionId: string | null;
  /** The other database of its connection it is on (ADR-074, SDB-505): a PostgreSQL connection
   *  that opens several. Absent or null for the connection's own. Kept with the tab, so a
   *  restored tab connects to it when run. Changed only once the core opened it. */
  database?: string | null;
  /** The folder of its connection (ADR-075): null for a personal connection, or none. A tab's
   *  connection is the pair (`tabConnection`), never its id alone. */
  connectionFolder: string | null;
  /** Its connection, one state (SDB-371): disconnected (and why it failed), connecting,
   *  connected (version, transaction, read-only for this session), lost, idle-closed. Read only
   *  through the selectors of `tabState.ts`; changed with `setConnection` and its transitions. */
  connectionState: TabConnection;
  sql: string;
  run: RunState | null;
  /** What its session runs, as the core last said it (SDB-370): running, paused at a
   *  statement, cancelling. The core decides; this only shows it. */
  runState?: RunStateItem;
  /** This tab's `${name}` variables (SDB-383): in memory only, never saved with the tab. */
  variables?: Record<string, string>;
  /** The last value given to each `:name` parameter in this tab, offered again; memory only. */
  params?: Record<string, string>;
  /** Name it was saved under (or opened from), offered again by Ctrl+S. */
  snippetName?: string;
  /** A table data tab (pages of one table) instead of an SQL editor. */
  table?: TableView;
  tableDetails?: { schema: string; name: string; kind: TableDetailKind };
  /** An ER diagram (ADR-046) of a schema, chosen tables or one table and its neighbours, read
   *  from the catalog on this tab's own session. */
  diagram?: DiagramScopeItem_Deserialize;
  /** The saved diagram (ADR-084) this diagram tab shows, once it has been saved or opened. */
  savedDiagram?: { id: number; name: string };
  /** The diagram tab's arrangement changed since it was saved or opened: closing asks first. */
  diagramModified?: boolean;
  /** A local saved plan, opened without executing SQL. */
  plan?: { path: string };
  /** A SQL notebook (ADR-087): `sql` is its text as its file holds it (what a save writes and a
   *  kept tab keeps), written by the core from these cells. */
  notebook?: NotebookTab;
  /** The label of the window its results are shown in (SDB-30), until the core says that
   *  window closed (`ResultsWindowClosed`, also after Re-attach results). UI only, never kept. */
  resultsWindow?: string;
  /** Pending row changes are kept in the mounted editor until saved or discarded. */
  pendingEdits?: boolean;
  savingEdits?: boolean;
  /** This tab's own run options (ADR-035); `null` fields take the defaults. */
  runOptions?: { onError: OnErrorItem | null; timeoutSeconds: number | null };
  /** Run the whole script once, as soon as the tab is connected ("Run…" on a routine, ADR-047):
   *  cleared before it runs, never saved, so a restored or reconnected tab runs nothing. */
  runOnOpen?: boolean;
  /** Bumped when `sql` is replaced from outside the editor (a file reloaded from disk). */
  textRevision?: number;
  /** The `.sql` file this tab shows (ADR-036); a console has none. */
  file?: TabFile;
  /** What changed while the app was closed (a connection or file gone), shown until dismissed. */
  restoreNotes?: RestoreNoteItem[];
  /** The core rolled back this tab's idle transaction, as its connection type asks (ADR-081):
   *  said once, shown until dismissed. */
  idleRolledBack?: IdleTransactionRolledBack;
  /** Session setup statements that failed and were skipped when the session opened (ADR-037),
   *  shown until dismissed or the next connection. */
  setupSkipped?: SkippedSetupItem[];
}

/** A notebook cell as the page edits it; `id` is the page's own, never written to the file. */
export interface NotebookCell {
  id: string;
  kind: "sql" | "markdown";
  /** A SQL cell's name, which references use (`{{name}}`); empty for Markdown. */
  name: string;
  text: string;
}

/** A notebook tab's cells (ADR-087). */
export interface NotebookTab {
  /** Null until the core has read the tab's text (an opened or restored notebook), and while it
   *  cannot (`problem` says why: the text stays, nothing is lost). */
  cells: NotebookCell[] | null;
  /** Why its text could not be read as a notebook, or its cells written as one. */
  problem?: string;
  /** Bumped on every change to the cells, so the core writes the text again. */
  revision: number;
}

/** The `.sql` file behind a file tab. The core reads and writes it (ADR-036). */
export interface TabFile {
  path: string;
  /** Its name, the tab's default title. */
  name: string;
  /** Encoding and line ending, kept when it is saved. */
  format: FileFormatItem;
  /** What the core last read or saved, sent back with the next save to notice a change on disk. */
  hash: string | null;
  /** The text as last read or saved; the tab is unsaved while its text differs. `null`: not
   *  known (restored or reopened with unsaved changes). */
  savedText: string | null;
}

/** What a table data tab shows: the core writes and checks the page's SELECT. */
export interface TableView {
  schema: string;
  name: string;
  /** Typed after WHERE / ORDER BY. */
  filter: string;
  orderBy: string;
  /** Set by header clicks (shown in the grid), the most significant first; typing an ORDER BY
   *  clears it. */
  sort?: SortState[];
  pageSize: number;
  /** From 0. */
  page: number;
  /** Rows the filter keeps, once counted ("Count"). */
  total?: number;
  /** "Load every row" (SDB-386): the tab shows every row the filter keeps, in its pages'
   *  order, instead of one page. */
  all?: boolean;
}

/** Rows per page a table data tab starts with. */
export const DEFAULT_PAGE_SIZE = 500;

/**
 * What a closed SQL editor tab keeps for Ctrl+Shift+T: plain data, ready to be serialised.
 * Never its session, results or transaction: a reopened tab starts disconnected and runs
 * nothing on its own (AGENTS.md).
 */
export interface TabSnapshot {
  connectionId: string | null;
  connectionFolder: string | null;
  sql: string;
  title?: string;
  pinned?: boolean;
  snippetName?: string;
  runOptions?: Tab["runOptions"];
  /** A file tab comes back as it was closed, unsaved changes included (ADR-036). */
  file?: TabFile;
  /** A notebook comes back as one, its cells read again from its text (ADR-087). */
  notebook?: boolean;
}

/** A closed tab and where it was, to reopen it in the same place. */
export interface ClosedTab {
  snapshot: TabSnapshot;
  index: number;
}

/** The durable part of a tab. Only SQL editor tabs have one: table data and metadata tabs
 *  are reopened from the explorer. */
export function snapshotOf(tab: Tab): TabSnapshot | null {
  if (tab.table || tab.tableDetails || tab.plan || tab.diagram) return null;
  return {
    connectionId: tab.connectionId,
    connectionFolder: tab.connectionFolder,
    sql: tab.sql,
    ...(tab.title ? { title: tab.title } : {}),
    ...(tab.pinned ? { pinned: true } : {}),
    ...(tab.snippetName ? { snippetName: tab.snippetName } : {}),
    ...(tab.runOptions ? { runOptions: tab.runOptions } : {}),
    ...(tab.file ? { file: tab.file } : {}),
    ...(tab.notebook ? { notebook: true } : {}),
  };
}

/** The tabs with `id`'s connection changed by `change`; the same state when nothing changed, so
 *  an event for a tab that no longer has a session renders nothing (SDB-110). */
function changeConnection(s: AppStore, id: string, change: (connection: TabConnection) => TabConnection): Partial<AppStore> {
  const tab = s.tabs.find((t) => t.id === id);
  if (!tab) return s;
  const next = change(tab.connectionState);
  if (next === tab.connectionState) return s;
  return { tabs: s.tabs.map((t) => (t === tab ? { ...t, connectionState: next } : t)) };
}

/** Pinned tabs first, each group keeping its order. */
function pinnedFirst(tabs: Tab[]): Tab[] {
  return [...tabs.filter((t) => t.pinned), ...tabs.filter((t) => !t.pinned)];
}

/** After closing, the tab used most recently among those left (or the last one). */
function nextActive(tabs: Tab[], recent: string[], current: string | null): string | null {
  if (current && tabs.some((t) => t.id === current)) return current;
  return recent.find((id) => tabs.some((t) => t.id === id)) ?? tabs[tabs.length - 1]?.id ?? null;
}

let tabCounter = 0;

/** A tab the core restored (ADR-036): disconnected, with its text and nothing to run. */
function restoredTab({ tab: kept, notes }: RestoredTabItem): Tab {
  tabCounter += 1;
  const file = kept.file ?? null;
  return {
    id: `${sessionPrefix()}tab-${tabCounter}`,
    number: tabCounter,
    title: kept.title ?? undefined,
    pinned: kept.pinned || undefined,
    connectionId: kept.connection ?? null,
    database: kept.connection ? (kept.database ?? null) : null,
    connectionFolder: kept.connection ? kept.folder ?? null : null,
    connectionState: DISCONNECTED,
    sql: kept.text,
    run: null,
    snippetName: kept.snippetName ?? undefined,
    runOptions: kept.onError || kept.timeoutSeconds ? { onError: kept.onError ?? null, timeoutSeconds: kept.timeoutSeconds ?? null } : undefined,
    file: file
      ? {
          path: file.path,
          name: file.path.split(/[\\/]/).pop() ?? file.path,
          format: file.format,
          hash: file.hash ?? null,
          savedText: file.modified ? null : kept.text,
        }
      : undefined,
    restoreNotes: notes.length > 0 ? notes : undefined,
    // A kept notebook comes back as its text: the tab reads its cells from it, runs nothing.
    ...(kept.notebook ? { notebook: { cells: null, revision: 0 } } : {}),
  };
}

/** The text a new script starts with (SDB-384); empty for none. The core keeps and checks it;
 *  `snippetStore.ts` puts here what the core answered. */
let newScriptTemplate = "";
export function setNewScriptTemplate(template: string) {
  newScriptTemplate = template;
}

export type ConnectionDialog =
  /** `imports`: open on the list of clients to import connections from (SDB-446). */
  | { kind: "add"; imports?: boolean }
  /** `notice`: shown above the form, such as "this is the copy just made". */
  | { kind: "edit"; connection: ConnectionKey; notice?: string };

/** A dialog of the explorer's connection folders (SDB-717). `repository`: the open folder whose
 *  they are, null for the personal ones. */
export type FolderDialog =
  /** `choose`: from the panel's empty space, where it also asks whose folder it is. */
  | { kind: "new"; repository: string | null; parent: string; choose: boolean }
  | { kind: "move"; repository: string | null; path: string };

/** An object to show in the explorer: its connection expands (if it is connected there), then
 *  its schema and the folder holding the object, which is scrolled into view. */
export interface ExplorerReveal {
  connection: ConnectionKey;
  schema?: string;
  name?: string;
  /** Asked by the user (a bookmark): the connection connects if it is not yet. */
  connect?: boolean;
  /** Tells one request from the next for the same object. */
  nonce: number;
}

/** Window event asking the editor tab whose id is in `detail` to save its query (Ctrl+S). */
export const SAVE_QUERY_EVENT = "spelaion:save-query";

/** What the command palette asks of an editor tab: the same as its action column's buttons. */
export type EditorCommand = "runCurrent" | "runScript" | "explain" | "format" | "cancel" | "variables" | "reconnect" | "sessionReadOnly" | ClipboardCommand | ResultTabCommand | EditorActionId;

/** The editor menu's clipboard commands (SDB-438). */
export type ClipboardCommand = "cut" | "copy" | "paste" | "selectAll";
/** What a result tab's menu asks about the tab's active result (SDB-378). */
export type ResultTabCommand = "resultRerun" | "resultPin" | "resultRename" | "resultResetName" | "resultClose";

/** Window event asking the editor tab `detail.tab` to do `detail.command` (SDB-18). */
export const EDITOR_COMMAND_EVENT = "spelaion:editor-command";
/** Undo or redo of a tab's pending table edits, from the command palette (`{ tab, command }`). */
export const EDITS_COMMAND_EVENT = "spelaion:edits-command";
/** A command for the grid of one result, from the palette (SDB-386: "Go to row"); its
 *  detail is `{ result, command }`. */
export const GRID_COMMAND_EVENT = "spelaion:grid-command";

/** What the palette asks of a result's grid: "Go to row", or an action on its selection
 *  (SDB-441), done as the grid's own menu does it. */
export type GridCommand =
  | { kind: "goToRow" }
  | { kind: "copy"; format: "tsv" | "csv" | "json" | "markdown" | "inList" | "html" | "sqlInsert"; header: boolean }
  | { kind: "copySpecial" }
  | { kind: "copyUpdates" }
  | { kind: "exportSelection" };

/** The panel next to the activity bar: the explorer, the process monitor, the MCP page, the
 *  Tasks view (ADR-089) or none. */
export type SidebarSection = "connections" | "processes" | "search" | "mcp" | "tasks" | null;
/** A page that fills the window: it has no side column. */
export const isPage = (section: SidebarSection): section is "mcp" | "tasks" => section === "mcp" || section === "tasks";
/** A panel that shares the side column (the MCP page and the Tasks view fill the window instead). */
export type SidePanel = "connections" | "processes" | "search";

export const isSidePanel = (section: SidebarSection): section is SidePanel =>
  section === "connections" || section === "processes" || section === "search";

/** How many closed tabs Ctrl+Shift+T can bring back. */
const MAX_CLOSED_TABS = 20;

/** `activeTab` value of the settings tab, which lives beside the query tabs. */

interface AppStore {
  workspace: WorkspaceInfo | null;
  /** The folders the window holds open (ADR-075), in the order they were opened, each with
   *  its own trust and configuration problems (`list_folders`). */
  openFolders: OpenFolderItem[];
  /** The personal layer's configuration problems: listed once with several folders open, never
   *  in each folder's group (SDB-530). */
  personalProblems: string[];
  /** The connections and folders were read since the window opened, or could not be. */
  connectionsRead: boolean;
  connections: ConnectionItem[];
  tabs: Tab[];
  activeTab: string | null;
  /** How many times kept tabs were put back, which nobody opened (SDB-835). */
  tabsPutBack: number;
  /** One tab, or two side by side or one above the other (SDB-30); the focused pane is
   *  `activeTab`. Changed only with `splitView.ts`'s transitions. */
  layout: SplitLayout;
  historyOpen: boolean;
  snippetsOpen: boolean;
  snippetsRevision: number;
  settingsOpen: boolean;
  /** The Settings page shown (`plugins` from the connection picker); null for the first. */
  settingsCategory: string | null;
  /** The add/edit connection wizard, if open. */
  connectionDialog: ConnectionDialog | null;
  /** Connection waiting for the user to confirm its deletion. */
  deletingConnection: ConnectionItem | null;
  /** The connection whose "Move to folder…" dialog is open. */
  movingConnection: ConnectionItem | null;
  /** The dialog of the explorer's folders that is open (SDB-717). */
  folderDialog: FolderDialog | null;
  /** The explorer's connection folders, empty ones included, as they are on disk. */
  connectionFolders: ConnectionFolderItem[];
  /** What went wrong moving something in the explorer, or could not follow it. */
  moveNotice: string | null;
  /** A folder to show in the explorer: its parents open and it is scrolled into view. */
  revealedFolder: { scope: string; path: string; nonce: number } | null;
  historyRevision: number;
  /** Grows with every move of connections: what lists them from the core reads it again. */
  movesRevision: number;
  /** Connections whose history setting is being saved, by `connectionTag`. */
  historySaving: string[];
  workspaceChanging: boolean;
  /** Why the last change of folder failed, shown above the explorer (SDB-397: wherever it
   *  was asked, the folder menu, a recent folder, the palette or a second launch). */
  folderError: string | null;
  /** What a launch from outside asked for and could not be opened (SDB-397). */
  launchNotice: string | null;
  /** Text of the explorer's quick filter; null while its box is closed. */
  explorerFilter: string | null;
  /** Tags the quick filter asks of connections (all of them); empty while its box is closed. */
  explorerTags: string[];
  /** Connections expanded in the explorer: the quick filter keeps them shown. */
  openConnections: ConnectionKey[];
  /** Connections the explorer has a session on (they were opened at least once). */
  explorerConnected: ConnectionKey[];
  /** Tables and views chosen with Ctrl+click, in the order they were chosen (one session). */
  explorerSelection: { session: string; schema: string; name: string }[];
  /** What the explorer is asked to show; the node that shows it clears it. */
  explorerReveal: ExplorerReveal | null;
  /** The explorer's bookmarks (ADR-026), as the core lists them. */
  bookmarks: BookmarkItem[];
  /** "Open object by name" is open, on this connection first (or the active tab's). */
  openObject: { connection: ConnectionKey | null } | null;
  /** The command palette (Ctrl+Shift+P) is open. */
  paletteOpen: boolean;
  /** `null` hides the side column (SDB-451): the one value that says what it shows (ADR-060). */
  sidebarSection: SidebarSection;
  /** The panel "Show side panel" brings back: the last one shown in the column. Not a state of
   *  the column, which `sidebarSection` alone says. */
  sidePanelToRestore: SidePanel;
  setWorkspace(info: WorkspaceInfo): void;
  setOpenFolders(folders: OpenFoldersItem): void;
  setConnections(list: ConnectionItem[]): void;
  setConnectionsRead(): void;
  /** Opens an editor tab. Without `sql` it is a new script: it starts with the user's
   *  template, if there is one. A tab opened for some text (a file, a history entry, generated
   *  SQL) or for a table passes that text, or an empty one, and never gets the template. */
  addTab(connection: ConnectionKey | null, sql?: string): string;
  /** Opens a table data tab on a table (its first page loads when it appears), filtered by
   *  `filter` when given (a followed foreign key's, written by the core). */
  addTableTab(connection: ConnectionKey, schema: string, name: string, filter?: string): string;
  addTableDetailsTab(connection: ConnectionKey, schema: string, name: string, kind: TableDetailKind): string;
  /** Opens an ER diagram tab, or shows the one already open on the same scope and database (or
   *  on the same saved diagram, ADR-084). An unsaved diagram is read from `database` of a
   *  PostgreSQL connection that opens several (ADR-074, SDB-506; null: its own); a saved one
   *  from the connection's own. The second value says whether the tab is new (and needs
   *  connecting). */
  addDiagramTab(connection: ConnectionKey, scope: DiagramScopeItem_Deserialize, saved?: { id: number; name: string }, database?: string | null): [string, boolean];
  /** Takes the tabs out of the bar (their sessions are closed by `connect.ts`). `remember`
   *  (the default) lets Ctrl+Shift+T reopen them; a closed folder's tabs are kept by the core
   *  instead, and come back with the folder (ADR-075). */
  closeTabs(ids: string[], remember?: boolean): void;
  /** Takes the tabs of a folder that is about to close out of the bar, so that nothing is written in
   *  them any more. Returns what puts them back as they were, for when it cannot close (SDB-840). */
  takeTabs(ids: string[]): () => void;
  /** Opens again the last closed query tab (its connection, SQL and name, not its results). */
  reopenTab(): void;
  /** Closed query tabs, the last one at the end. */
  closedTabs: ClosedTab[];
  /** Tab ids, the one used most recently first (Ctrl+Tab). */
  recentTabs: string[];
  /** The tab whose name is being edited in the tab bar. */
  renamingTab: string | null;
  setRenamingTab(id: string | null): void;
  /** An empty or blank title gives the tab back its default name. */
  renameTab(id: string, title: string): void;
  /** A copy next to it: same connection, SQL and options, without session or results. */
  duplicateTab(id: string): string | null;
  setPinned(id: string, pinned: boolean): void;
  /** Moves a tab to `index`, kept inside its group (pinned or not). */
  moveTab(id: string, index: number): void;
  setActiveTab(id: string): void;
  /** Replaces the layout (built with `splitView.ts`'s transitions), focusing `focus` if given. */
  setLayout(layout: SplitLayout, focus?: string): void;
  /** Replaces every tab with the ones the core restored for the open folder (ADR-036): all
   *  disconnected, with their text and nothing to run. Closed tabs are forgotten. */
  restoreTabs(restored: RestoredTabItem[], active: number | null): void;
  /** Puts a folder's restored tabs (it was just opened beside the others) among the tabs on
   *  screen, each at the place it was kept at, or at the end. The active tab stays. */
  addRestoredTabs(restored: RestoredTabItem[]): void;
  updateTab(id: string, patch: Partial<Tab>): void;
  /** Moves the tab's connection to `next` (built with `tabState.ts`'s transitions). */
  setConnection(id: string, next: TabConnection): void;
  /** The core's new word on the tab's transaction (ADR-031); kept only while connected. */
  setTransaction(id: string, transaction: TransactionStatusItem): void;
  /** "Read-only for this session" on or off (SDB-395); kept only while connected. */
  setSessionReadOnly(id: string, readOnly: boolean): void;
  updateRun(id: string, update: (run: RunState) => RunState): void;
  setHistoryOpen(open: boolean): void;
  /** The saved queries panel takes the place of the history panel, and vice versa. */
  setSnippetsOpen(open: boolean): void;
  refreshSnippets(): void;
  /** Opens Settings, on `category` when given (else its first page). */
  openSettings(category?: string): void;
  closeSettings(): void;
  setConnectionDialog(dialog: ConnectionDialog | null): void;
  setDeletingConnection(connection: ConnectionItem | null): void;
  setMovingConnection(connection: ConnectionItem | null): void;
  setFolderDialog(dialog: FolderDialog | null): void;
  setMoveNotice(notice: string | null): void;
  revealFolder(scope: string, path: string): void;
  /** Connections moved to another folder: everything here that names one follows. */
  connectionsMoved(moves: readonly ConnectionMove[]): void;
  refreshHistory(): void;
  setHistorySaving(connection: string, saving: boolean): void;
  setWorkspaceChanging(changing: boolean): void;
  setFolderError(error: string | null): void;
  setLaunchNotice(notice: string | null): void;
  clearTabConnections(): void;
  setResultsMaximized(id: string, maximized: boolean): void;
  setExplorerFilter(filter: string | null): void;
  /** Adds the tag to the quick filter (opening it) or takes it out. */
  toggleExplorerTag(tag: string): void;
  setConnectionOpen(connection: ConnectionKey, open: boolean): void;
  setExplorerConnected(connection: ConnectionKey, connected: boolean): void;
  /** Ctrl+click: adds or removes one; choosing in another session starts again. */
  toggleExplorerSelection(item: { session: string; schema: string; name: string }): void;
  clearExplorerSelection(): void;
  revealInExplorer(target: Omit<ExplorerReveal, "nonce">): void;
  /** The explorer showed it (or cannot): later renders do not scroll to it again. */
  revealDone(nonce: number): void;
  setOpenObject(open: { connection: ConnectionKey | null } | null): void;
  setPaletteOpen(open: boolean): void;
  setSidebarSection(section: SidebarSection | ((current: SidebarSection) => SidebarSection)): void;
  /** Hides the side column, or brings back the panel it showed ("Toggle side panel", Ctrl+B). */
  toggleSidePanel(): void;
  setBookmarks(bookmarks: BookmarkItem[]): void;
}

export const useApp = create<AppStore>((set) => ({
  workspace: null,
  connections: [],
  tabs: [],
  activeTab: null,
  tabsPutBack: 0,
  layout: SINGLE,
  historyOpen: false,
  snippetsOpen: false,
  snippetsRevision: 0,
  settingsOpen: false,
  settingsCategory: null,
  connectionDialog: null,
  deletingConnection: null,
  movingConnection: null,
  folderDialog: null,
  connectionFolders: [],
  moveNotice: null,
  revealedFolder: null,
  historyRevision: 0,
  movesRevision: 0,
  historySaving: [],
  workspaceChanging: false,
  folderError: null,
  launchNotice: null,
  explorerFilter: null,
  explorerTags: [],
  openConnections: [],
  explorerConnected: [],
  explorerSelection: [],
  explorerReveal: null,
  openObject: null,
  paletteOpen: false,
  sidebarSection: "connections",
  sidePanelToRestore: "connections",
  bookmarks: [],
  setWorkspace: (workspace) => set({ workspace }),
  connectionsRead: false,
  setConnectionsRead: () => set({ connectionsRead: true }),
  openFolders: [],
  personalProblems: [],
  setOpenFolders: ({ folders, personalProblems, connectionFolders }) => set({ openFolders: folders, personalProblems, connectionFolders }),
  setConnections: (connections) => set({ connections }),
  addTab: (connection, sql) => {
    tabCounter += 1;
    const id = `${sessionPrefix()}tab-${tabCounter}`;
    const fromTemplate = sql === undefined && newScriptTemplate !== "";
    const tab: Tab = {
      id,
      number: tabCounter,
      connectionId: connection?.id ?? null,
      connectionFolder: connection?.folder ?? null,
      connectionState: DISCONNECTED,
      sql: sql ?? newScriptTemplate,
      run: null,
      ...(fromTemplate ? { fromTemplate: true } : {}),
    };
    // A new tab opens in the focused pane.
    set((s) => ({ tabs: [...s.tabs, tab], activeTab: id, layout: show(s.layout, s.activeTab, id), recentTabs: [id, ...s.recentTabs] }));
    return id;
  },
  addTableTab: (connection, schema, name, filter = ""): string => {
    const app: AppStore = useApp.getState();
    const id: string = app.addTab(connection, "");
    app.updateTab(id, { table: { schema, name, filter, orderBy: "", pageSize: DEFAULT_PAGE_SIZE, page: 0 } });
    return id;
  },
  addTableDetailsTab: (connection, schema, name, kind): string => {
    const app = useApp.getState();
    const existing = app.tabs.find((tab) => tabOnConnection(tab, connection) && tab.tableDetails?.schema === schema && tab.tableDetails.name === name && tab.tableDetails.kind === kind);
    if (existing) { app.setActiveTab(existing.id); return existing.id; }
    const id = app.addTab(connection, "");
    app.updateTab(id, { tableDetails: { schema, name, kind } });
    return id;
  },
  addDiagramTab: (connection, scope, saved, database = null): [string, boolean] => {
    const app = useApp.getState();
    const key = JSON.stringify(scope);
    // A saved diagram has a tab of its own; an unsaved one is found by its scope and database.
    const existing = app.tabs.find((tab) =>
      tabOnConnection(tab, connection) && tab.diagram &&
      (saved
        ? tab.savedDiagram?.id === saved.id
        : !tab.savedDiagram && (tab.database ?? null) === database && JSON.stringify(tab.diagram) === key));
    if (existing) { app.setActiveTab(existing.id); return [existing.id, false]; }
    const id = app.addTab(connection, "");
    app.updateTab(id, saved ? { diagram: scope, savedDiagram: saved } : { diagram: scope, database });
    return [id, true];
  },
  closedTabs: [],
  recentTabs: [],
  renamingTab: null,
  closeTabs: (ids, remember = true) =>
    set((s) => {
      const closing = new Set(ids);
      const closed: ClosedTab[] = [];
      s.tabs.forEach((tab, index) => {
        const snapshot = remember && closing.has(tab.id) ? snapshotOf(tab) : null;
        if (snapshot) closed.push({ snapshot, index });
      });
      const tabs = s.tabs.filter((t) => !closing.has(t.id));
      const recentTabs = s.recentTabs.filter((id) => !closing.has(id));
      // A pane whose tab closes ends the split; the other pane's tab keeps (or takes) the focus.
      const surviving = survivingPane(s.layout, closing);
      const current = s.activeTab && closing.has(s.activeTab) ? surviving : s.activeTab;
      return {
        tabs,
        recentTabs,
        layout: withoutTabs(s.layout, closing),
        // The leftmost of a batch comes back first, so each one lands at its old index.
        closedTabs: [...s.closedTabs, ...closed.reverse()].slice(-MAX_CLOSED_TABS),
        activeTab: nextActive(tabs, recentTabs, current),
        renamingTab: s.renamingTab && closing.has(s.renamingTab) ? null : s.renamingTab,
      };
    }),
  takeTabs: (ids) => {
    const before = useApp.getState();
    before.closeTabs(ids, false);
    const taken = useApp.getState();
    return () => set((s) => {
      const tabs = [...s.tabs];
      before.tabs.forEach((tab, index) => {
        if (ids.includes(tab.id)) tabs.splice(Math.min(index, tabs.length), 0, tab);
      });
      const ordered = pinnedFirst(tabs);
      const back = { tabs: ordered, tabsPutBack: s.tabsPutBack + 1 };
      // The panes and the tab in front too, unless they changed since.
      if (s.activeTab === taken.activeTab && s.layout === taken.layout) {
        return { ...back, activeTab: before.activeTab, layout: before.layout, recentTabs: before.recentTabs };
      }
      const recentTabs = [...s.recentTabs, ...before.recentTabs.filter((id) => ids.includes(id))];
      return { ...back, recentTabs, activeTab: nextActive(ordered, recentTabs, s.activeTab) };
    });
  },
  reopenTab: () => {
    const s: AppStore = useApp.getState();
    const last = s.closedTabs[s.closedTabs.length - 1];
    if (!last) return;
    set({ closedTabs: s.closedTabs.slice(0, -1) });
    const { snapshot } = last;
    // The connection may have been deleted since, or its folder closed.
    const kept = tabConnection(snapshot);
    const id: string = s.addTab(kept && listedConnection(s.connections, kept) ? kept : null, snapshot.sql);
    set((now) => {
      const tab = now.tabs.find((t) => t.id === id);
      if (!tab) return now;
      const restored: Tab = { ...tab, title: snapshot.title, pinned: snapshot.pinned, snippetName: snapshot.snippetName, runOptions: snapshot.runOptions, file: snapshot.file, ...(snapshot.notebook ? { notebook: { cells: null, revision: 0 } } : {}) };
      const others = now.tabs.filter((t) => t.id !== id);
      others.splice(Math.min(last.index, others.length), 0, restored);
      return { tabs: pinnedFirst(others) };
    });
  },
  setRenamingTab: (renamingTab) => set({ renamingTab }),
  renameTab: (id, title) => {
    const trimmed = title.trim();
    set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, title: trimmed === "" ? undefined : trimmed } : t)) }));
  },
  duplicateTab: (id): string | null => {
    const s: AppStore = useApp.getState();
    const source = s.tabs.find((t) => t.id === id);
    // A metadata tab is opened once per object (addTableDetailsTab finds the open one).
    if (!source || source.tableDetails || source.diagram) return null;
    const copy: string = s.addTab(tabConnection(source), source.sql);
    set((now) => {
      const tab = now.tabs.find((t) => t.id === copy);
      if (!tab) return now;
      const duplicate: Tab = {
        ...tab,
        title: source.title,
        runOptions: source.runOptions,
        table: source.table ? { ...source.table, page: 0, total: undefined } : undefined,
      };
      const others = now.tabs.filter((t) => t.id !== copy);
      others.splice(others.findIndex((t) => t.id === id) + 1, 0, duplicate);
      return { tabs: pinnedFirst(others) };
    });
    return copy;
  },
  setPinned: (id, pinned) =>
    set((s) => ({ tabs: pinnedFirst(s.tabs.map((t) => (t.id === id ? { ...t, pinned: pinned || undefined } : t))) })),
  moveTab: (id, index) =>
    set((s) => {
      const tab = s.tabs.find((t) => t.id === id);
      if (!tab) return s;
      const pinnedCount = s.tabs.filter((t) => t.pinned).length;
      // Pinned tabs move among the pinned ones, the others after them.
      const [min, max] = tab.pinned ? [0, pinnedCount - 1] : [pinnedCount, s.tabs.length - 1];
      const target = Math.max(min, Math.min(max, index));
      const others = s.tabs.filter((t) => t.id !== id);
      others.splice(target, 0, tab);
      return { tabs: others };
    }),
  setActiveTab: (activeTab) => set((s) => ({
    activeTab,
    layout: show(s.layout, s.activeTab, activeTab),
    recentTabs: [activeTab, ...s.recentTabs.filter((id) => id !== activeTab)],
  })),
  setLayout: (layout, focus) => set((s) => (focus === undefined
    ? { layout }
    : { layout, activeTab: focus, recentTabs: [focus, ...s.recentTabs.filter((id) => id !== focus)] })),
  restoreTabs: (restored, active) => {
    const tabs = restored.map(restoredTab);
    const ordered = pinnedFirst(tabs);
    const activeTab = (active !== null ? tabs[active]?.id : undefined) ?? ordered[ordered.length - 1]?.id ?? null;
    set((s) => ({ tabs: ordered, activeTab, layout: SINGLE, recentTabs: activeTab ? [activeTab] : [], closedTabs: [], renamingTab: null, tabsPutBack: s.tabsPutBack + 1 }));
  },
  addRestoredTabs: (restored) => set((s) => {
    const tabs = [...s.tabs];
    // By their kept places, so each lands where it was among the ones put back before it.
    const placed = restored
      .map((item, order) => ({ item, order }))
      .sort((a, b) => (a.item.position ?? Number.MAX_SAFE_INTEGER) - (b.item.position ?? Number.MAX_SAFE_INTEGER) || a.order - b.order);
    for (const { item } of placed) tabs.splice(Math.min(item.position ?? tabs.length, tabs.length), 0, restoredTab(item));
    const ordered = pinnedFirst(tabs);
    return { tabs: ordered, activeTab: s.activeTab ?? ordered[ordered.length - 1]?.id ?? null, tabsPutBack: s.tabsPutBack + 1 };
  }),
  updateTab: (id, patch) => set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...patch } : t)) })),
  setConnection: (id, next) => set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, connectionState: next } : t)) })),
  setTransaction: (id, transaction) => set((s) => changeConnection(s, id, (c) => withTransaction(c, transaction))),
  setSessionReadOnly: (id, readOnly) => set((s) => changeConnection(s, id, (c) => withReadOnly(c, readOnly))),
  updateRun: (id, update) =>
    set((s) => ({ tabs: s.tabs.map((t) => (t.id === id && t.run ? { ...t, run: update(t.run) } : t)) })),
  setHistoryOpen: (historyOpen) => set(historyOpen ? { historyOpen, snippetsOpen: false } : { historyOpen }),
  setSnippetsOpen: (snippetsOpen) => set(snippetsOpen ? { snippetsOpen, historyOpen: false } : { snippetsOpen }),
  refreshSnippets: () => set((s) => ({ snippetsRevision: s.snippetsRevision + 1 })),
  setConnectionDialog: (connectionDialog) => set({ connectionDialog }),
  setDeletingConnection: (deletingConnection) => set({ deletingConnection }),
  setMovingConnection: (movingConnection) => set({ movingConnection }),
  setFolderDialog: (folderDialog) => set({ folderDialog }),
  setMoveNotice: (moveNotice) => set({ moveNotice }),
  revealFolder: (scope, path) => set((s) => ({ revealedFolder: { scope, path, nonce: (s.revealedFolder?.nonce ?? 0) + 1 } })),
  connectionsMoved: (moves) => set((s) => {
    /** A connection moves within its folder's scope: only its id changes. */
    const follow = <T extends ConnectionOfTab>(tab: T): T => {
      const key = tabConnection(tab);
      const now = key && afterMoves(moves, key);
      return now === key || now === null ? tab : { ...tab, connectionId: now.id };
    };
    return {
      tabs: s.tabs.map(follow),
      closedTabs: s.closedTabs.map((closed) => ({ ...closed, snapshot: follow(closed.snapshot) })),
      movesRevision: s.movesRevision + 1,
      openConnections: s.openConnections.map((key) => afterMoves(moves, key)),
      explorerConnected: s.explorerConnected.map((key) => afterMoves(moves, key)),
    };
  }),
  openSettings: (category) => set({ settingsOpen: true, settingsCategory: category ?? null }),
  closeSettings: () => set({ settingsOpen: false }),
  refreshHistory: () => set((s) => ({ historyRevision: s.historyRevision + 1 })),
  setHistorySaving: (connection, saving) => set((s) => ({
    historySaving: saving ? [...new Set([...s.historySaving, connection])] : s.historySaving.filter((id) => id !== connection),
  })),
  setWorkspaceChanging: (workspaceChanging) => set({ workspaceChanging }),
  setFolderError: (folderError) => set({ folderError }),
  setLaunchNotice: (launchNotice) => set({ launchNotice }),
  setExplorerFilter: (explorerFilter) =>
    set((s) => ({ explorerFilter, explorerTags: explorerFilter === null ? [] : s.explorerTags })),
  toggleExplorerTag: (tag) =>
    set((s) => ({
      explorerFilter: s.explorerFilter ?? "",
      explorerTags: s.explorerTags.some((other) => sameTag(other, tag))
        ? s.explorerTags.filter((other) => !sameTag(other, tag))
        : [...s.explorerTags, tag],
    })),
  toggleExplorerSelection: (item) => set((s) => {
    const same = (o: typeof item) => o.session === item.session && o.schema === item.schema && o.name === item.name;
    const mine = s.explorerSelection.filter((o) => o.session === item.session);
    return { explorerSelection: mine.some(same) ? mine.filter((o) => !same(o)) : [...mine, item] };
  }),
  clearExplorerSelection: () => set((s) => (s.explorerSelection.length === 0 ? s : { explorerSelection: [] })),
  revealInExplorer: (target) => set((s) => ({ explorerReveal: { ...target, nonce: (s.explorerReveal?.nonce ?? 0) + 1 } })),
  revealDone: (nonce) => set((s) => (s.explorerReveal?.nonce === nonce ? { explorerReveal: null } : s)),
  setOpenObject: (openObject) => set({ openObject }),
  setPaletteOpen: (paletteOpen) => set({ paletteOpen }),
  setSidebarSection: (section) =>
    set((s) => {
      const next = typeof section === "function" ? section(s.sidebarSection) : section;
      return { sidebarSection: next, sidePanelToRestore: isSidePanel(next) ? next : s.sidePanelToRestore };
    }),
  // From the MCP page (no column) or a hidden column, the last panel comes back.
  toggleSidePanel: () => set((s) => ({ sidebarSection: isSidePanel(s.sidebarSection) ? null : s.sidePanelToRestore })),
  setBookmarks: (bookmarks) => set({ bookmarks }),
  setExplorerConnected: (connection, connected) => set((s) => ({
    explorerConnected: withConnection(s.explorerConnected, connection, connected),
  })),
  setConnectionOpen: (connection, open) => set((s) => ({
    openConnections: withConnection(s.openConnections, connection, open),
  })),
  clearTabConnections: () => set((s) => ({ tabs: s.tabs.map((tab) => ({ ...tab, connectionId: null, connectionFolder: null, connectionState: DISCONNECTED, run: null })) })),
  setResultsMaximized: (id, resultsMaximized) =>
    set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, resultsMaximized: resultsMaximized || undefined } : t)) })),
}));

// ------------------------------------------------------------------- dialogs

// The questions live in dialogStore.ts (a queue per kind, SDB-139); re-exported here for the
// rest of the app.
export { useDialogs } from "./dialogStore";
export type {
  ChangeRequest,
  ChoiceRequest,
  InteractionItem,
  OpenTransactionsRequest,
  ParamsRequest,
  PasswordRequest,
  QuestionKind,
  RiskRequest,
  RiskWaiver,
  ScriptErrorRequest,
  TextRequest,
  TrustRequest,
  VariablesRequest,
} from "./dialogStore";
