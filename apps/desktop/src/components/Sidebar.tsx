// Side panel: open repository, connections (by folder) and schema explorer.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { explorerSession, windowConnection } from "../windowContext";
import { connectionTag, databaseOf, holdsConnection, keyOf, listedConnection, onDatabase, sameConnection, tabConnectionOf, tabOnConnection, type ConnectionKey } from "../connectionKey";
import { createPortal } from "react-dom";
import { useShallow } from "zustand/react/shallow";
import { chooseFolder, workspaceParent } from "../dialogs";
import { compareSchemas } from "../schemaCompare";
import { Trans, useTranslation } from "react-i18next";
import {
  call,
  commands,
  events,
  type BookmarkItem,
  type ConnectionItem,
  type CreateKindItem,
  type ExplorerFilter,
  type FilterActionItem,
  type FilterKindItem,
  type IndexDetails,
  type NameFilter,
  type NewIndexKindItem,
  type ObjectActionsItem,
  type ObjectItem,
  type ObjectPathItem,
  type ObjectTargetItem,
  type SchemaItem,
  type SchemaObjectItem,
  type SchemaObjectKindItem,
  type ServerObjectItem,
  type ServerObjectKindItem,
  type TableDetails,
  type PartitioningItem,
  type TableKeyItem,
} from "../api";
import {
  connectTabFromExplorer,
  explorerDatabase,
  EXPLORER_REFRESH_EVENT,
  EXPLORER_SESSION_CLOSED_EVENT,
  openSession,
  newQueryOnConnection,
  schemasRefreshed,
  type ExplorerSessionClosed,
} from "../connect";
import { connectionTooltip, hasTags, sameTag, tagsInUse } from "../connectionInfo";
import { recentDetail, shownRecentConnections, usedWhen, type ShownRecentConnection } from "../recentConnections";
import type { RecentConnectionItem_Serialize as RecentConnectionItem } from "../bindings";
import { connectionMatch } from "../connectionSearch";
import { applyMoves, deleteFolder, folderOf, moveConnection, moveFolder, takeResumed } from "../connectionMoves";
import { moveMark, movedSince, type ConnectionMove } from "../connectionMoveLog";
import { connectionRowId, folderName as lastPart, folderRowId, insideFolder, parentFolder, type DragItem } from "../explorerFolders";
import { sortByName } from "../explorerSort";
import { useCatalog } from "../catalog";
import { usePreferences } from "../preferences";
import { useApp, useDialogs, type ExplorerReveal, type TableDetailKind } from "../store";
import { connectedConnections, explorerSessionOpen, isConnected, isRunning, statusName } from "../tabState";
import { backupFamily, familyRestores, useBackup } from "./BackupDialog";
import { useRunFile } from "./RunFileDialog";
import { ConnectionMenu } from "./ConnectionMenu";
import { ExplorerFolderMenu, type FolderMenuTarget } from "./ExplorerFolderMenu";
import { useExplorerDrag } from "./explorerDrag";
import { DialogFooter, DialogFrame } from "./DialogFrame";
import { copyConnection, duplicateConnection, pasteConnection, pasteFromClipboard } from "../connectionCopies";
import { isTextField, useFocusedPaste } from "../focusedPaste";
import { topDialog } from "../modalFocus";
import { ExplorerFilterDialog, isFilterEmpty, type FilterKind } from "./ExplorerFilterDialog";
import { EngineIcon } from "./EngineIcon";
import { useFittingMarks } from "../connectionMarks";
import { tlsWarningText } from "../tlsWarning";
import { Icon, type IconName } from "./Icons";
import { ObjectChangeDialog } from "./ObjectChangeDialog";
import { DuplicateTableDialog } from "./DuplicateTableDialog";
import { StructureDialog } from "./StructureDialog";
import { CreateTableDialog } from "./CreateTableDialog";
import { NewSchemaDialog, type NewSchemaKind } from "./NewSchemaDialog";
import { AccountDialog, usePrincipalActions, type AccountAction } from "./AccountDialog";
import { PrivilegesDialog } from "./PrivilegesDialog";
import type { ConnectionDatabasesItem_Serialize as ConnectionDatabasesItem, ExplorerDatabaseItem_Serialize as ExplorerDatabaseItem, MaintenanceKindItem, OpenFolderItem, PrincipalActionsItem, PrincipalKindItem, PrincipalTargetItem } from "../bindings";
import { MaintenanceDialog } from "./MaintenanceDialog";
import { TypeBadge } from "./TypeBadge";
import { openFound } from "./OpenObjectDialog";
import { MENU_MARGIN, placeMenu } from "../menuPlacement";
import { ObjectMenu } from "./ObjectMenu";
import { MissingPlugin } from "./MissingPlugin";
import { FolderMenuButton } from "./FolderMenu";
import { HideSidePanelButton } from "./SidePanelButtons";
import { addFolder, closeFolder, folderNames, folderSwitchBlocked } from "../folders";
import { ariaKeyShortcuts, commandShortcut, keyText, shortcutText } from "../shortcuts";
import { commandKeys, commandSpec, matchesShortcut } from "../commandRegistry";
import {
  canEditRoutineSource,
  canGenerateCall,
  canRenameRelation,
  canRunRoutine,
  changedSchema,
  createInSchema,
  dropRelation,
  dropSchema,
  dropSchemaObject,
  duplicateTable,
  editRoutineSource,
  editViewSource,
  exportRelations,
  forgetExplorerSession,
  importIntoNewTable,
  copyToConnection,
  importIntoTable,
  isPlainTable,
  knownObjectActions,
  loadObjectActions,
  openGeneratedSql,
  openObjectDefinition,
  openServerObjectDefinition,
  openRelationDdl,
  openRelationDiagram,
  openRelationRows,
  openRelationSql,
  openRoutineCall,
  openSchemaDiagram,
  openSqlTab,
  relationBookmark,
  relationTemplates,
  reloadBookmarks,
  renameRelation,
  sameBookmark,
  schemaBookmark,
  schemaCreateKinds,
  schemaEditorTab,
  schemaObjectBookmark,
  setEditorSchema,
  templatesOf,
  toggleBookmark,
  useExplorerDialog,
} from "../explorerActions";
import { shownPath } from "../folderLabels";

function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

const compactCounts = new Map<string, Intl.NumberFormat>();

/** Keep large row counts readable in the narrow explorer, respecting the chosen language. */
function compactCount(value: number, language: string): string {
  let formatter = compactCounts.get(language);
  if (!formatter) {
    formatter = new Intl.NumberFormat(language, { notation: "compact", maximumFractionDigits: 1 });
    compactCounts.set(language, formatter);
  }
  return formatter.format(value);
}

/**
 * Runs `action` when `value` changes after the first render. Refreshing passes a new
 * generation down the tree: what a node already loaded is read again, and what is open stays
 * open.
 */
function useOnChange(value: unknown, action: () => void) {
  const previous = useRef(value);
  const latest = useRef(action);
  latest.current = action;
  useEffect(() => {
    if (previous.current === value) return;
    previous.current = value;
    latest.current();
  }, [value]);
}

/**
 * An explorer row's own keys (docs/ui-guidelines.md, "Explorer row"): the handlers below match
 * them, and the row's menus show them beside their items (SDB-85).
 */
const EXPLORER_SHORTCUTS = {
  refresh: "F5",
  rename: "F2",
  drop: "Delete",
  copyNames: "Ctrl+C",
  copyQualifiedNames: "Ctrl+Shift+C",
} as const;

/**
 * A menu item with its shortcut right-aligned, as in the tab menu. Its accessible name stays its
 * label, and assistive technology gets the keys as `aria-keyshortcuts`.
 */
function ShortcutMenuItem({ label, shortcut, className, action, onClick }: { label: string; shortcut: string; className?: string; action?: string; onClick(): void }) {
  return (
    <button role="menuitem" className={className} data-action={action} aria-label={label} aria-keyshortcuts={ariaKeyShortcuts(shortcut)} onClick={onClick}>
      <span>{label}</span>
      <span className="menu-shortcut">{shortcutText(shortcut)}</span>
    </button>
  );
}

/** F5 on a row refreshes what that row shows (and not the rows around it). */
function isRefreshKey(e: React.KeyboardEvent): boolean {
  if (!matchesShortcut(e, EXPLORER_SHORTCUTS.refresh)) return false;
  e.preventDefault();
  e.stopPropagation();
  return true;
}

/** A context menu at the pointer that closes on Escape or a click elsewhere. */
function useContextMenu() {
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  useEffect(() => {
    if (!menu) return;
    const close = (e: Event) => {
      if (e instanceof KeyboardEvent && e.key !== "Escape") return;
      if (
        e instanceof MouseEvent &&
        (e.target as Element | null)?.closest(".object-menu")
      )
        return;
      setMenu(null);
    };
    window.addEventListener("mousedown", close);
    window.addEventListener("keydown", close);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("keydown", close);
    };
  }, [menu]);
  return [menu, setMenu] as const;
}

/** Fired on `window` to put the keyboard in the explorer's quick filter (Ctrl+Shift+F). */
export const FOCUS_EXPLORER_FILTER_EVENT = "spelaion-focus-explorer-filter";

/**
 * The explorer header's Add connection, a split button (docs/ui-guidelines.md): the main part
 * adds a connection, the arrow beside it opens the other ways in, "Import connections from
 * another client…" (SDB-446), which opens the list of clients with what each one has here.
 */
function AddConnectionButton() {
  const { t } = useTranslation(["shell", "connections"]);
  const [menu, setMenu] = useContextMenu();
  const arrow = useRef<HTMLButtonElement>(null);
  const item = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (menu) item.current?.focus();
  }, [menu]);
  const open = () => {
    const rect = arrow.current?.getBoundingClientRect();
    if (rect) setMenu({ x: rect.left, y: rect.bottom });
  };
  return (
    <span className="split-button">
      <button
        className="primary add-connection"
        onClick={() => useApp.getState().setConnectionDialog({ kind: "add" })}
        aria-label={t("connections:add")}
        title={t("connections:add")}
      >
        <Icon name="plus" />
      </button>
      <button
        ref={arrow}
        className="primary split-button-arrow"
        aria-label={t("connections:moreWaysToAdd")}
        title={t("connections:moreWaysToAdd")}
        aria-haspopup="menu"
        aria-expanded={menu !== null}
        onClick={() => (menu ? setMenu(null) : open())}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" && !menu) {
            e.preventDefault();
            open();
          }
        }}
      >
        <Icon name="chevronDown" />
      </button>
      {menu && (
        <ObjectMenu at={menu} label={t("connections:moreWaysToAdd")}>
          <button
            ref={item}
            role="menuitem"
            onKeyDown={(e) => {
              if (e.key === "Escape") arrow.current?.focus();
            }}
            onClick={() => {
              setMenu(null);
              useApp.getState().setConnectionDialog({ kind: "add", imports: true });
            }}
          >
            {t("connections:importer.open")}
          </button>
        </ObjectMenu>
      )}
    </span>
  );
}

/** Tags shown next to a connection's name; the others are only in its tooltip. */
const VISIBLE_TAGS = 2;

/** Whether the quick filter finds a connection: by name, tags, type, host or description,
 * forgiving a typo (`connectionSearch.ts`). An empty filter keeps all. */
function connectionFound(connection: ConnectionItem, filter: string): boolean {
  return connectionMatch(filter, { ...connection, typeName: connection.kind?.name }) !== null;
}

interface ConnectionFolder {
  name: string;
  path: string;
  personal: boolean;
  /** Whose folders these are: the open folder's root, or `""` for the personal ones. */
  scope: string;
  items: ConnectionItem[];
  children: Map<string, ConnectionFolder>;
}

/** Whose connection folders a connection is in (ADR-075): its open folder's root, or `""`
 *  for a personal connection. A connection moves only among its own scope's folders. */
function scopeOf(connection: ConnectionItem): string {
  return connection.folder ?? "";
}

/** The personal folders, two open folders' and their folders of the same name are different
 *  folders: keyed by their scope and their path. */
function connectionFolderKey(scope: string, path: string): string {
  return JSON.stringify([scope, path]);
}

/** Whether a name contains the quick filter's text, ignoring case. An empty filter keeps all. */
function matchesFilter(name: string, filter: string): boolean {
  return filter === "" || name.toLocaleLowerCase().includes(filter.toLocaleLowerCase());
}

/** A separate submenu, positioned outside the scrollable explorer menu. */
function GenerateMenu({ children, label, action }: { children: ReactNode; label?: string; action?: string }) {
  const { t } = useTranslation("shell");
  const title = label ?? t("generateSql");
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const submenu = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!open) return;
    const position = () => {
      if (!trigger.current || !submenu.current) return;
      const anchor = trigger.current.getBoundingClientRect();
      const width = submenu.current.getBoundingClientRect().width;
      const x = anchor.right + width <= window.innerWidth - MENU_MARGIN ? anchor.right : anchor.left - width;
      placeMenu(submenu.current, x, anchor.top);
    };
    position();
    window.addEventListener("resize", position);
    window.addEventListener("scroll", position, true);
    return () => {
      window.removeEventListener("resize", position);
      window.removeEventListener("scroll", position, true);
    };
  }, [open, children]);
  return (
    <div className="explorer-generate-group" onMouseEnter={() => setOpen(true)} onMouseLeave={(e) => {
      if (!submenu.current?.contains(e.relatedTarget as Node | null) && !e.currentTarget.contains(document.activeElement)) setOpen(false);
    }} onBlur={(e) => {
      if (!e.currentTarget.contains(e.relatedTarget) && !submenu.current?.contains(e.relatedTarget)) setOpen(false);
    }}>
      <button ref={trigger} role="menuitem" data-action={action} aria-haspopup="menu" aria-expanded={open} onFocus={() => setOpen(true)} onClick={() => setOpen(true)}>
        {title} ▸
      </button>
      {open && createPortal(
        <div ref={submenu} className="grid-menu object-menu explorer-generate-items" role="menu" aria-label={title}>{children}</div>,
        document.body,
      )}
    </div>
  );
}

/** The Maintenance submenu of a table, a materialized view or a SQLite / DuckDB schema
 *  (SDB-392): the actions the core offers there on this engine, each opening its dialog. */
function MaintenanceMenu({ session, target, onPick }: { session: string; target: ObjectTargetItem; onPick(kind: MaintenanceKindItem): void }) {
  const { t } = useTranslation("shell");
  const [kinds, setKinds] = useState<MaintenanceKindItem[]>([]);
  const key = JSON.stringify(target);
  useEffect(() => {
    let current = true;
    call(commands.maintenanceKinds(session, target))
      .then((answer) => { if (current) setKinds(answer); })
      .catch(() => { if (current) setKinds([]); });
    return () => { current = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session, key]);
  if (kinds.length === 0) return null;
  return (
    <GenerateMenu label={t("maintenance.menu")} action="maintenance">
      {kinds.map((kind) => (
        <button key={kind} role="menuitem" onClick={() => onPick(kind)}>
          {t("maintenance.menuItem", { action: t(`maintenance.kinds.${kind}`) })}
        </button>
      ))}
    </GenerateMenu>
  );
}

/** An editable preview; generating SQL never opens a new connection. */
function GeneratedSqlDialog({ initialSql, onClose }: { initialSql: string; onClose(): void }) {
  const { t } = useTranslation("shell");
  const [sql, setSql] = useState(initialSql);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function copy() {
    try {
      await navigator.clipboard.writeText(sql);
      setCopied(true);
      setError(null);
    } catch (e) {
      setError(errorText(e));
    }
  }
  return (
    <DialogFrame
      title={t("generatedSql.title")}
      className="generated-sql-dialog"
      onClose={onClose}
      onKeyDown={(e) => { if (e.key === "Escape") { e.stopPropagation(); onClose(); } }}
      footer={
        <DialogFooter>
          <button type="button" onClick={() => void copy()}>{t(copied ? "generatedSql.copied" : "generatedSql.copy")}</button>
          <button type="button" onClick={onClose}>{t("generatedSql.close")}</button>
        </DialogFooter>
      }
    >
      <textarea autoFocus spellCheck={false} aria-label={t("generatedSql.editor")} value={sql}
        onChange={(e) => { setSql(e.target.value); setCopied(false); }} />
      {error && <p className="error small" role="alert">{error}</p>}
    </DialogFrame>
  );
}

/** Whether the explorer's filters go into the catalog queries (Settings → Explorer). */
const serverSide = () => usePreferences.getState().explorer.serverSideFilters;

/** Sorts names as Settings → Explorer says (columns are never sorted). */
function useSortByName() {
  const { i18n } = useTranslation();
  const sortAlphabetically = usePreferences((s) => s.explorer.sortAlphabetically);
  const sortIgnoreCase = usePreferences((s) => s.explorer.sortIgnoreCase);
  return <T,>(items: readonly T[], name: (item: T) => string) =>
    sortByName(items, name, { sortAlphabetically, sortIgnoreCase }, i18n.language);
}

/** What the core lets the explorer do on a session's engine (ADR-026), asked once per session
 *  (`enabled` once it is open); the answer is kept in `explorerActions.ts`. */
function useObjectActions(session: string, enabled = true): ObjectActionsItem | undefined {
  const [actions, setActions] = useState(() => knownObjectActions(session));
  useEffect(() => {
    if (actions || !enabled) return;
    let current = true;
    loadObjectActions(session)
      .then((answer) => {
        if (current) setActions(answer);
      })
      .catch(() => undefined);
    return () => {
      current = false;
    };
  }, [session, actions, enabled]);
  return actions;
}

/** Opens the backup or restore dialog of a connection the explorer has open (ADR-049). */
/** Backup or restore of the connection's database, or of `database`, another one it opens
 *  (ADR-074, SDB-506): `session` is that database's, and the dialog names it. */
function openBackup(connection: ConnectionItem, session: string, mode: "backup" | "restore", database: string | null = null) {
  const family = backupFamily(connection.engine);
  if (!family) return;
  const connectionName = database === null ? connection.name : `${connection.name} · ${database}`;
  useBackup.getState().open({ session, connection: keyOf(connection), connectionName, family, mode });
}

/** "New table", "New view"…: the core's statement, to finish in a new tab (ADR-026). */
async function openCreate(identity: ConnectionKey, session: string, kind: CreateKindItem, schema: string) {
  const sql = await call(commands.createSql(session, kind, schema));
  openSqlTab(identity, session, kind === "schema" ? undefined : schema, sql);
}

/** The folder whose right-click offers "New …" of a kind. */
const CREATE_FOLDERS: Partial<Record<SchemaFolder, CreateKindItem>> = {
  tables: "table",
  views: "view",
  materializedViews: "materializedView",
  sequences: "sequence",
};

/** Delete drops the focused object (after its dialog), as in DBeaver. */
function isDropKey(e: React.KeyboardEvent): boolean {
  if (!matchesShortcut(e, EXPLORER_SHORTCUTS.drop)) return false;
  e.preventDefault();
  e.stopPropagation();
  return true;
}

/** "Drop…" in an object's menu. */
function DropMenuItem({ onClick }: { onClick(): void }) {
  const { t } = useTranslation("shell");
  return (
    <ShortcutMenuItem className="danger-text" action="drop" label={t("objectChange.dropMenu")} shortcut={EXPLORER_SHORTCUTS.drop} onClick={onClick} />
  );
}

/** Drops an object after showing the core's SQL, with "Cascade" where the engine has it. */
function DropDialog({
  session,
  identity,
  schema,
  name,
  target,
  onClose,
  onDone,
}: {
  session: string;
  identity: ConnectionKey;
  schema: string;
  name: string;
  target: ObjectTargetItem;
  onClose(): void;
  onDone(): void;
}) {
  const { t } = useTranslation("shell");
  return (
    <ObjectChangeDialog
      session={session}
      identity={identity}
      schema={schema}
      title={t("objectChange.dropTitle", { name })}
      confirmLabel={t("objectChange.drop")}
      dropped={target}
      change={({ cascade }) => ({ action: "drop", target, cascade })}
      onClose={onClose}
      onDone={onDone}
    />
  );
}

/**
 * The dialogs a table's or a view's actions open, from its menu in the explorer or from the
 * command palette (`explorerActions.ts`, SDB-92): the same dialog either way, with the core's
 * SQL shown before anything runs (ADR-026).
 */
export function ExplorerDialogHost() {
  const { t } = useTranslation("shell");
  const dialog = useExplorerDialog((s) => s.dialog);
  const close = useExplorerDialog((s) => s.close);
  if (!dialog) return null;
  switch (dialog.kind) {
    case "sql":
      return <GeneratedSqlDialog key={dialog.sql} initialSql={dialog.sql} onClose={close} />;
    case "rename": {
      const { session, connection: identity, object, onDone } = dialog;
      return (
        <ObjectChangeDialog
          session={session}
          identity={identity}
          schema={object.schema}
          title={t("objectChange.renameTitle", { name: object.name })}
          confirmLabel={t("objectChange.rename")}
          rename={{ current: object.name }}
          change={({ newName }) => ({
            action: "rename",
            target: { kind: "relation", schema: object.schema, name: object.name, relation: object.kind },
            newName,
          })}
          onClose={close}
          onDone={() => {
            close();
            changedSchema(identity, onDone);
          }}
        />
      );
    }
    case "drop": {
      const { session, connection: identity, schema, name, target, onDone } = dialog;
      return (
        <DropDialog
          session={session}
          identity={identity}
          schema={schema}
          name={name}
          target={target}
          onClose={close}
          onDone={() => {
            close();
            changedSchema(identity, onDone);
          }}
        />
      );
    }
    case "duplicate":
      return <DuplicateTableDialog session={dialog.session} identity={dialog.connection} schema={dialog.object.schema} name={dialog.object.name} onClose={close} />;
    case "createTable": {
      const { session, connection: identity, schema, onDone } = dialog;
      return (
        <CreateTableDialog
          session={session}
          identity={identity}
          schema={schema}
          onClose={close}
          onDone={() => {
            close();
            changedSchema(identity, onDone);
          }}
        />
      );
    }
    default: {
      const unknown: never = dialog;
      return unknown;
    }
  }
}

/**
 * A collection of an engine whose language is not SQL (ADR-056): opening it runs the core's
 * statement for it (a bounded page) in an editor tab, where it can be changed and run again.
 * Nothing the core writes SQL for is offered on it.
 */
function CollectionNode({ session, identity, object }: { session: string; identity: ConnectionKey; object: ObjectItem }) {
  const { t } = useTranslation("shell");
  const [menu, setMenu] = useContextMenu();
  const [error, setError] = useState<string | null>(null);
  /** A Redis key opens with a bounded command of its type, not a page of documents. */
  const key = useApp((s) => listedConnection(s.connections, identity)?.engine === "redis");
  const { row, revealed } = useRevealedRow(
    (r) => connectionTag(r.connection) === connectionTag(identity) && r.schema === object.schema && r.name === object.name,
  );
  const open = async () => {
    setMenu(null);
    setError(null);
    try {
      const statement = await call(commands.browseStatement(session, object.schema, object.name, object.kind, object.comment ?? null));
      if (statement !== null) openSqlTab(identity, session, object.schema, statement, true);
    } catch (e) {
      setError(errorText(e));
    }
  };
  return (
    <div className="node">
      <div
        ref={row}
        className={`row leaf-row${revealed}`}
        title={object.comment ?? undefined}
        tabIndex={0}
        onDoubleClick={() => void open()}
        onKeyDown={(e) => {
          if (e.key === "Enter") void open();
          handleCopyKey(e, session, () => [{ schema: object.schema, names: [object.name] }], setError);
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
      >
        <TreeIcon kind="table" />
        <span className="label">{object.name}</span>
        {object.comment && <span className="muted small">{object.comment}</span>}
      </div>
      {error && <div className="error small">{error}</div>}
      {menu && (
        <ObjectMenu at={menu}>
          <button role="menuitem" onClick={() => void open()}>
            {t(key ? "openKey" : object.kind === "collection" ? "openCollection" : "openRows")}
          </button>
          <CopyMenuItems
            session={session}
            paths={[{ schema: object.schema, names: [object.name] }]}
            close={() => setMenu(null)}
            onError={setError}
          />
        </ObjectMenu>
      )}
    </div>
  );
}

/** A constraint or foreign key of a table: its menu can drop it, where the engine can. */
/** A table's metadata that is a view of its own, not a list in the tree (SDB-393). */
function DetailRow({ label, icon, onOpen }: { label: string; icon: TreeIconKind; onOpen(): void }) {
  const { t } = useTranslation("shell");
  return (
    <div className="node">
      <div
        className="row leaf-row"
        role="button"
        tabIndex={0}
        title={t("tableDetails.openHint", { shortcut: keyText("openOverview") })}
        onClick={onOpen}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onOpen();
          }
        }}
      >
        <span className="twisty" />
        <TreeIcon kind={icon} />
        <span className="label">{label}</span>
      </div>
    </div>
  );
}

function LeafRow({
  session,
  identity,
  schema,
  label,
  detail,
  icon,
  target,
  onChanged,
}: {
  session: string;
  identity: ConnectionKey;
  schema: string;
  label: string;
  detail: string;
  icon: TreeIconKind;
  /** What "Drop…" drops; none when it cannot be dropped from here. */
  target: ObjectTargetItem | null;
  onChanged(): void;
}) {
  const [menu, setMenu] = useContextMenu();
  const [dropping, setDropping] = useState(false);
  return (
    <div className="node">
      <div
        className="row leaf-row"
        title={detail}
        tabIndex={target ? 0 : undefined}
        onKeyDown={(e) => {
          if (target && isDropKey(e)) setDropping(true);
        }}
        onContextMenu={(e) => {
          if (!target) return;
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
      >
        <TreeIcon kind={icon} />
        <span className="label">{label}</span>
        <span className="muted small">{detail}</span>
      </div>
      {menu && target && (
        <ObjectMenu at={menu}>
          <DropMenuItem
            onClick={() => {
              setMenu(null);
              setDropping(true);
            }}
          />
        </ObjectMenu>
      )}
      {dropping && target && (
        <DropDialog
          session={session}
          identity={identity}
          schema={schema}
          name={label}
          target={target}
          onClose={() => setDropping(false)}
          onDone={() => {
            setDropping(false);
            onChanged();
          }}
        />
      )}
    </div>
  );
}

/**
 * Shows a row the explorer was asked to reveal (`matches`): scrolls it into view and outlines
 * it for a moment, without taking the keyboard from where it is.
 */
/** How long a revealed row keeps its outline. */
const REVEAL_OUTLINE_MS = 1500;

function useRevealedRow(matches: (reveal: ExplorerReveal) => boolean) {
  const reveal = useApp((s) => s.explorerReveal);
  const row = useRef<HTMLDivElement>(null);
  const [revealed, setRevealed] = useState(false);
  // The outline's timer outlives the request: `revealDone` clears the request, which runs the
  // effect's cleanup, and a timer cleared there left the outline on for good (SDB-204). It is
  // cleared only by a new reveal of this row, or when the row goes away.
  const timer = useRef<number | null>(null);
  const hit = reveal !== null && matches(reveal);
  useEffect(() => {
    if (!reveal || !hit) return;
    row.current?.scrollIntoView({ block: "center" });
    setRevealed(true);
    useApp.getState().revealDone(reveal.nonce);
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      timer.current = null;
      setRevealed(false);
    }, REVEAL_OUTLINE_MS);
    // Once per request.
  }, [reveal?.nonce, hit]);
  useEffect(() => () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
  }, []);
  return { row, revealed: revealed ? " revealed" : "" };
}

/** Whether an object is bookmarked (ADR-026). */
function useBookmarked(bookmark: BookmarkItem): boolean {
  return useApp((s) => s.bookmarks.some((b) => sameBookmark(b, bookmark)));
}

/** "Add bookmark" or "Remove bookmark" in an object's menu. */
function BookmarkMenuItem({ bookmark, close, onError }: { bookmark: BookmarkItem; close(): void; onError(message: string): void }) {
  const { t } = useTranslation("shell");
  const bookmarked = useBookmarked(bookmark);
  return (
    <button
      role="menuitem"
      data-action="bookmark"
      onClick={() => {
        close();
        toggleBookmark(bookmark).catch((e: unknown) => onError(errorText(e)));
      }}
    >
      {t(bookmarked ? "removeBookmark" : "addBookmark")}
    </button>
  );
}

/** A star after a bookmarked object's name. */
function BookmarkStar({ bookmark }: { bookmark: BookmarkItem }) {
  const { t } = useTranslation("shell");
  return useBookmarked(bookmark) ? (
    <span className="bookmark-star" title={t("bookmarked")} aria-label={t("bookmarked")}>
      ★
    </span>
  ) : null;
}

const RELATION_KINDS = ["table", "partitioned_table", "view", "materialized_view", "foreign_table"];

/** A bookmark's connection, as the identity the page holds. */
/** A bookmark's explorer key: its connection, on the database it is in (ADR-074, SDB-505). */
function bookmarkConnection(bookmark: BookmarkItem): ConnectionKey {
  return onDatabase({ folder: bookmark.connection.folder ?? null, id: bookmark.connection.id }, bookmark.database ?? null);
}

/** Shows a bookmark's object in the tree, connecting first if needed: the user asked. */
function showBookmark(bookmark: BookmarkItem) {
  useApp.getState().revealInExplorer({
    connection: bookmarkConnection(bookmark),
    schema: bookmark.schema,
    name: bookmark.kind === "schema" ? undefined : bookmark.name,
    connect: true,
  });
}

/** Opens a bookmark's object (a table's rows, another object's DDL); a schema, or an object of
 *  a connection not connected in the explorer yet, is shown in the tree instead. */
async function openBookmark(bookmark: BookmarkItem) {
  // Another database's object is shown in the tree first: its row opens its session (SDB-505).
  if (bookmark.kind === "schema" || bookmark.database || !explorerSessionOpen(useApp.getState().explorerConnected, bookmarkConnection(bookmark))) {
    showBookmark(bookmark);
    return;
  }
  const { schema, name, kind } = bookmark;
  await openFound(
    bookmarkConnection(bookmark),
    RELATION_KINDS.includes(kind)
      ? { kind: "relation", object: { schema, name, kind, estimatedRows: null, comment: null } }
      : {
          kind: "schemaObject",
          object: { schema, name, kind: kind as SchemaObjectKindItem, detail: bookmark.detail || null, comment: null },
        },
  );
}

/** The bookmarks, above the connections: a click shows the object, a double-click opens it. */
function BookmarksSection() {
  const { t } = useTranslation("shell");
  const bookmarks = useApp((s) => s.bookmarks);
  if (bookmarks.length === 0) return null;
  return (
    <div className="bookmarks">
      <Folder label={t("bookmarks")} count={bookmarks.length} initiallyOpen>
        {bookmarks.map((b) => (
          <BookmarkRow key={JSON.stringify([connectionTag(bookmarkConnection(b)), b.schema, b.name, b.kind, b.detail])} bookmark={b} />
        ))}
      </Folder>
    </div>
  );
}

function BookmarkRow({ bookmark }: { bookmark: BookmarkItem }) {
  const { t } = useTranslation("shell");
  const connectionName = useApp((s) => listedConnection(s.connections, bookmarkConnection(bookmark))?.name ?? bookmark.connection.id);
  const [menu, setMenu] = useContextMenu();
  const [error, setError] = useState<string | null>(null);
  const label = bookmark.kind === "schema" ? bookmark.schema : bookmark.name;
  const where = bookmark.kind === "schema" ? connectionName : `${connectionName} · ${bookmark.schema}`;
  const open = () => {
    setMenu(null);
    setError(null);
    openBookmark(bookmark).catch((e: unknown) => setError(errorText(e)));
  };
  const remove = () => {
    setMenu(null);
    call(commands.removeBookmark(bookmark))
      .then(reloadBookmarks)
      .catch((e: unknown) => setError(errorText(e)));
  };
  return (
    <div className="node">
      <div
        className="row leaf-row"
        role="button"
        tabIndex={0}
        aria-label={t("bookmarkOpen", { name: label })}
        title={t("bookmarkHint")}
        onClick={(e) => {
          if (e.detail === 1) showBookmark(bookmark);
        }}
        onDoubleClick={open}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            open();
          } else if (isDropKey(e)) remove();
        }}
      >
        <span className="bookmark-star" aria-hidden="true">
          ★
        </span>
        <span className="label">{label}</span>
        <span className="muted small">{where}</span>
      </div>
      {menu && (
        <ObjectMenu at={menu}>
          <button role="menuitem" onClick={open}>
            {t("bookmarkOpenMenu")}
          </button>
          <button
            role="menuitem"
            onClick={() => {
              setMenu(null);
              showBookmark(bookmark);
            }}
          >
            {t("showInExplorer")}
          </button>
          <hr />
          <ShortcutMenuItem label={t("removeBookmark")} shortcut={EXPLORER_SHORTCUTS.drop} onClick={remove} />
        </ObjectMenu>
      )}
      {error && (
        <p className="error small" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/** The recently used connections (SDB-708), under the bookmarks: plain rows, not connection
 *  nodes, so a connection is never expanded or connected twice in the tree. `connections` are
 *  those the explorer shows with its filters, which therefore apply here too. */
function RecentSection({ connections, filtering }: { connections: ConnectionItem[]; filtering: boolean }) {
  const { t } = useTranslation("shell");
  const max = usePreferences((s) => s.explorer.recentConnections);
  const [used, setUsed] = useState<RecentConnectionItem[]>([]);
  useEffect(() => {
    let alive = true;
    // Answers can arrive out of order: only the last read counts.
    let last = 0;
    const load = () => {
      const read = ++last;
      void call(commands.recentConnections())
        .then((items) => alive && read === last && setUsed(items))
        .catch(() => undefined);
    };
    // Listening first, so a change during the first read is not missed.
    const unlisten = events.recentConnectionsChanged.listen(load);
    void unlisten.then(load);
    return () => {
      alive = false;
      void unlisten.then((stop) => stop());
    };
  }, []);
  const rows = shownRecentConnections(used, connections, max);
  if (rows.length === 0) return null;
  return (
    <div className="recent-connections">
      <Folder label={t("recentConnections")} count={rows.length} initiallyOpen forceOpen={filtering}>
        {rows.map((row) => (
          <RecentRow key={connectionTag(keyOf(row.connection))} row={row} />
        ))}
      </Folder>
    </div>
  );
}

function RecentRow({ row }: { row: ShownRecentConnection }) {
  const { t, i18n } = useTranslation("shell");
  const { connection, usedMs } = row;
  const [menu, setMenu] = useContextMenu();
  const [error, setError] = useState<string | null>(null);
  const key = keyOf(connection);
  const when = usedWhen(usedMs, Date.now());
  const whenText = new Intl.RelativeTimeFormat(i18n.language, { numeric: "auto", style: "narrow" }).format(when.value, when.unit);
  const at = new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium", timeStyle: "short" }).format(usedMs);
  const show = () => {
    setMenu(null);
    useApp.getState().revealInExplorer({ connection: key });
  };
  const open = () => {
    setMenu(null);
    newQueryOnConnection(key);
  };
  const remove = () => {
    setMenu(null);
    setError(null);
    call(commands.forgetRecentConnection(key)).catch((e: unknown) => setError(errorText(e)));
  };
  return (
    <div className="node">
      <div
        className="row leaf-row"
        role="button"
        tabIndex={0}
        data-recent-connection={connection.id}
        aria-label={t("recentOpen", { name: connection.name })}
        title={`${t("recentHint")}\n${t("recentUsedAt", { when: at })}`}
        onClick={(e) => {
          if (e.detail === 1) show();
        }}
        onDoubleClick={open}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            open();
          } else if (isDropKey(e)) remove();
        }}
      >
        <EngineIcon engine={connection.engineMark} fallback={connection.engine} />
        <span className="label">{connection.name}</span>
        <span className="muted small recent-detail">{recentDetail(connection)}</span>
        <span className="muted small recent-when">{whenText}</span>
      </div>
      {menu && (
        <ObjectMenu at={menu}>
          <button role="menuitem" onClick={open}>
            {t("recentOpen", { name: connection.name })}
          </button>
          <button role="menuitem" onClick={show}>
            {t("showInExplorer")}
          </button>
          <hr />
          <ShortcutMenuItem label={t("removeFromRecent")} shortcut={EXPLORER_SHORTCUTS.drop} onClick={remove} />
        </ObjectMenu>
      )}
      {error && (
        <p className="error small" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/** F2 renames the focused object, as in DBeaver. */
function isRenameKey(e: React.KeyboardEvent): boolean {
  if (!matchesShortcut(e, EXPLORER_SHORTCUTS.rename)) return false;
  e.preventDefault();
  e.stopPropagation();
  return true;
}

/**
 * Writes names to the clipboard, one per line: as the tree shows them, or as the engine writes
 * them in SQL (`schema.table`, quoted where needed), which the core decides.
 */
async function copyNames(session: string, paths: ObjectPathItem[], qualified: boolean) {
  const names = qualified
    ? await call(commands.qualifiedNames(session, paths))
    : paths.map((path) => path.names[path.names.length - 1] ?? path.schema);
  await navigator.clipboard.writeText(names.join("\n"));
}

/** Ctrl+C copies the focused row's names and Ctrl+Shift+C their qualified names, as in DBeaver. */
function handleCopyKey(
  e: React.KeyboardEvent,
  session: string,
  paths: () => ObjectPathItem[],
  onError: (message: string) => void,
): boolean {
  const qualified = matchesShortcut(e, EXPLORER_SHORTCUTS.copyQualifiedNames);
  if (!qualified && !matchesShortcut(e, EXPLORER_SHORTCUTS.copyNames)) return false;
  e.preventDefault();
  e.stopPropagation();
  copyNames(session, paths(), qualified).catch((err: unknown) => onError(errorText(err)));
  return true;
}

/** "Copy" and DBeaver's "Advanced Copy" (the qualified name), for one name or several. */
function CopyMenuItems({
  session,
  paths,
  close,
  onError,
}: {
  session: string;
  paths: ObjectPathItem[];
  close(): void;
  onError(message: string): void;
}) {
  const { t, i18n } = useTranslation("shell");
  const several = paths.length > 1;
  const count = paths.length.toLocaleString(i18n.language);
  const copy = (qualified: boolean) => {
    close();
    copyNames(session, paths, qualified).catch((e: unknown) => onError(errorText(e)));
  };
  return (
    <>
      <ShortcutMenuItem
        action="copyName"
        label={several ? t("copyNames", { count }) : t("copyName")}
        shortcut={EXPLORER_SHORTCUTS.copyNames}
        onClick={() => copy(false)}
      />
      <ShortcutMenuItem
        action="copyQualifiedName"
        label={several ? t("copyQualifiedNames", { count }) : t("copyQualifiedName")}
        shortcut={EXPLORER_SHORTCUTS.copyQualifiedNames}
        onClick={() => copy(true)}
      />
    </>
  );
}

/** "Hide" or "Show only" names: they go into the connection's filter (ADR-025). */
type FilterName = (kind: FilterKindItem, names: string[], action: FilterActionItem) => void;

/** The two menu items DBeaver calls "Hide selected" and "Show only selected". */
function FilterMenuItems({
  kind,
  names,
  onFilterName,
  close,
}: {
  kind: FilterKindItem;
  /** The object right-clicked, or every one chosen with Ctrl+click. */
  names: string[];
  onFilterName: FilterName;
  close(): void;
}) {
  const { t, i18n } = useTranslation("shell");
  const one = names.length === 1 ? names[0] : null;
  const count = names.length.toLocaleString(i18n.language);
  return (
    <>
      <hr />
      <button
        role="menuitem"
        data-action="hide"
        onClick={() => {
          close();
          onFilterName(kind, names, "hide");
        }}
      >
        {one !== null ? t("hideName", { name: one }) : t("hideNames", { count })}
      </button>
      <button
        role="menuitem"
        data-action="showOnly"
        onClick={() => {
          close();
          onFilterName(kind, names, "showOnly");
        }}
      >
        {one !== null ? t("showOnlyName", { name: one }) : t("showOnlyNames", { count })}
      </button>
    </>
  );
}

/** The explorer's folders under a schema, in order (ADR-024). Collections are an engine's
 *  whose language is not SQL (ADR-056). */
const SCHEMA_FOLDERS = [
  "collections",
  "tables",
  "foreignTables",
  "views",
  "materializedViews",
  "functions",
  "procedures",
  "aggregates",
  "sequences",
  "triggers",
  "types",
  "events",
  "synonyms",
  "sinks",
  "connections",
  "secrets",
] as const;
type SchemaFolder = (typeof SCHEMA_FOLDERS)[number];

function relationFolder(kind: string): SchemaFolder {
  switch (kind) {
    case "collection":
      return "collections";
    case "foreign_table":
      return "foreignTables";
    case "view":
      return "views";
    case "materialized_view":
      return "materializedViews";
    default:
      return "tables";
  }
}

function schemaObjectFolder(kind: SchemaObjectKindItem): SchemaFolder {
  switch (kind) {
    case "function":
      return "functions";
    case "procedure":
      return "procedures";
    case "aggregate":
      return "aggregates";
    case "sequence":
      return "sequences";
    case "trigger":
      return "triggers";
    case "enum":
    case "domain":
    case "type":
      return "types";
    case "event":
      return "events";
    case "synonym":
      return "synonyms";
    // A streaming engine's (Materialize, ADR-082).
    case "sink":
      return "sinks";
    case "connection":
      return "connections";
    case "secret":
      return "secrets";
  }
}

const SERVER_FOLDERS = ["roles", "users", "logins", "tablespaces", "extensions", "clusters", "clusterReplicas"] as const;

type TreeIconKind = "folder" | "table" | "view" | "columns" | "constraints" | "foreignKeys" | "indexes" | "triggers" | "column" | "properties" | "partitions" | "dependencies";

/** Each explorer node's icon: a table and a view share one, as they did. */
const TREE_ICONS: Record<TreeIconKind, IconName> = {
  folder: "folder",
  table: "table",
  view: "table",
  columns: "columns",
  constraints: "key",
  foreignKeys: "foreignKey",
  indexes: "indexes",
  triggers: "trigger",
  column: "column",
  properties: "details",
  partitions: "partitions",
  dependencies: "dependencies",
};

/** Small, neutral line icons distinguish explorer nodes without competing with their labels. */
function TreeIcon({ kind }: { kind: TreeIconKind }) {
  return <Icon name={TREE_ICONS[kind]} className={`tree-icon tree-icon-${kind}`} />;
}

function serverFolder(kind: ServerObjectKindItem): (typeof SERVER_FOLDERS)[number] {
  switch (kind) {
    case "role":
      return "roles";
    case "user":
      return "users";
    case "login":
      return "logins";
    case "tablespace":
      return "tablespaces";
    case "extension":
      return "extensions";
    case "cluster":
      return "clusters";
    case "cluster_replica":
      return "clusterReplicas";
  }
}

/** Whether an object outside every schema belongs to one database, and so hangs under it when
 *  the connection opens several (ADR-074 point 11, ADR-094 point 9): PostgreSQL's extensions,
 *  and SQL Server's users and database roles. Logins, PostgreSQL's roles and tablespaces are the
 *  server's: they stay under the connection, read from its own database's session. */
function belongsToDatabase(engine: string, kind: ServerObjectKindItem): boolean {
  switch (kind) {
    case "extension":
      return true;
    case "user":
    case "role":
      return engine === "sqlserver";
    case "login":
    case "tablespace":
    case "cluster":
    case "cluster_replica":
      return false;
  }
}

/** The kind of object a server folder holds. */
function folderKind(folder: (typeof SERVER_FOLDERS)[number]): ServerObjectKindItem {
  switch (folder) {
    case "roles":
      return "role";
    case "users":
      return "user";
    case "logins":
      return "login";
    case "tablespaces":
      return "tablespace";
    case "extensions":
      return "extension";
    case "clusters":
      return "cluster";
    case "clusterReplicas":
      return "cluster_replica";
  }
}

/** A database's objects outside its schemas, read from its own session, as plain rows in their
 *  folders: an account's actions run on the connection's own session, so they stay there. */
function DatabaseObjectFolders({ objects, filter }: { objects: ServerObjectItem[]; filter: string }) {
  const { t } = useTranslation("shell");
  return (
    <>
      {SERVER_FOLDERS.map((folder) => {
        const items = objects.filter((o) => serverFolder(o.kind) === folder);
        return items.length > 0 && (
          <Folder key={folder} label={t(`folders.${folder}`)} count={items.length} forceOpen={filter !== ""}>
            {items.map((o) => (
              <div key={`${o.kind}:${o.name}`} className="row leaf-row" title={o.detail ?? ""}>
                <span className="label">{o.name}</span>
                {o.detail && <span className="muted small">{o.detail}</span>}
              </div>
            ))}
          </Folder>
        );
      })}
    </>
  );
}

/** The kind of account a server folder holds (ADR-048), or none. */
function folderAccountKind(folder: (typeof SERVER_FOLDERS)[number]): PrincipalKindItem | null {
  switch (folder) {
    case "roles":
      return "role";
    case "users":
      return "user";
    case "logins":
      return "login";
    case "tablespaces":
    case "extensions":
    case "clusters":
    case "clusterReplicas":
      return null;
  }
}

/** What an account's menu opens: the account dialog, or its privileges. */
type AccountRequest = AccountAction | { action: "privileges"; target: PrincipalTargetItem };

/** An account of the server (ADR-048): its menu changes its password, locks it, shows and
 * changes its privileges, or drops it. */
function AccountRow({ object, kind, actions, onAct }: {
  object: ServerObjectItem;
  kind: PrincipalKindItem;
  actions: PrincipalActionsItem | undefined;
  onAct(request: AccountRequest): void;
}) {
  const { t } = useTranslation("shell");
  const [menu, setMenu] = useContextMenu();
  // Built-in accounts (fixed roles, internal users) are only listed.
  const can = (kinds: PrincipalKindItem[] | undefined) => !object.system && (kinds ?? []).includes(kind);
  const canPassword = can(actions?.password);
  const canLock = can(actions?.lock);
  const canDrop = can(actions?.drop);
  const canPrivileges = can(actions?.privileges);
  const any = canPassword || canLock || canPrivileges || canDrop;
  const act = (action: "password" | "lock" | "privileges" | "drop") => {
    setMenu(null);
    onAct({ action, target: { kind, name: object.name } });
  };
  return (
    <div className="node">
      <div
        className="row leaf-row"
        title={object.detail ?? ""}
        tabIndex={any ? 0 : undefined}
        onKeyDown={(e) => {
          if (canDrop && isDropKey(e)) act("drop");
          else if (any && (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey))) {
            e.preventDefault();
            const box = e.currentTarget.getBoundingClientRect();
            setMenu({ x: box.left + 24, y: box.bottom });
          }
        }}
        onContextMenu={(e) => {
          if (!any) return;
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
      >
        <span className="label">{object.name}</span>
        {object.detail && <span className="muted small">{object.detail}</span>}
      </div>
      {menu && any && (
        <ObjectMenu at={menu}>
          {canPassword && <button role="menuitem" onClick={() => act("password")}>{t("accounts.passwordMenu")}</button>}
          {canLock && <button role="menuitem" onClick={() => act("lock")}>{t("accounts.lockMenu")}</button>}
          {canPrivileges && <button role="menuitem" onClick={() => act("privileges")}>{t("privileges.menu")}</button>}
          {canDrop && (canPassword || canLock || canPrivileges) && <hr />}
          {canDrop && <DropMenuItem onClick={() => act("drop")} />}
        </ObjectMenu>
      )}
    </div>
  );
}

/** A folder of the explorer, closed until clicked, with how many items it holds. */
function Folder({
  label,
  count,
  icon = "folder",
  initiallyOpen = false,
  forceOpen = false,
  filtered = false,
  onConfigureFilter,
  onOpenView,
  create,
  reveal,
  children,
}: {
  label: string;
  /** What it holds; none shown when it is not known (a partitioned table whose engine does not
   * list its partitions). */
  count?: number;
  icon?: TreeIconKind;
  initiallyOpen?: boolean;
  /** Shown open whatever its state (the quick filter shows what matches inside). */
  forceOpen?: boolean;
  /** The connection's filter hides some of what it holds (ADR-025). */
  filtered?: boolean;
  /** Its right-click menu offers "Configure filter…", as DBeaver's folders do. */
  onConfigureFilter?: () => void;
  /** Double-click opens an overview of this table's metadata. */
  onOpenView?: () => void;
  /** Its right-click menu offers "New …" of what it holds. */
  create?: { label: string; run(): void };
  /** It holds an object the explorer was asked to show: it opens. */
  reveal?: number;
  children: ReactNode;
}) {
  const { t, i18n } = useTranslation("shell");
  const [chosen, setOpen] = useState(initiallyOpen);
  const [menu, setMenu] = useContextMenu();
  const open = chosen || forceOpen;
  useEffect(() => {
    if (reveal !== undefined) setOpen(true);
  }, [reveal]);
  return (
    <div className="node">
      <div
        className="row folder-row"
        onContextMenu={(e) => {
          if (!onConfigureFilter && !create) return;
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        onClick={() => { if (!onOpenView) setOpen(!open); }}
        onDoubleClick={onOpenView}
        title={onOpenView ? t("tableDetails.openHint", { shortcut: keyText("openOverview") }) : undefined}
        role="button"
        tabIndex={0}
        aria-expanded={open}
        aria-label={t("toggleFolder", { name: label })}
        onKeyDown={(e) => {
          if (onOpenView && e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            e.stopPropagation();
            onOpenView();
            return;
          }
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            setOpen(!open);
          }
        }}
      >
        <span
          className="twisty"
          onClick={onOpenView ? (e) => { e.stopPropagation(); setOpen(!open); } : undefined}
          onDoubleClick={onOpenView ? (e) => e.stopPropagation() : undefined}
        >
          <Icon name={open ? "chevronDown" : "chevronRight"} />
        </span>
        <TreeIcon kind={icon} />
        <span className="label">{label}</span>
        {filtered && (
          <span className="tag" title={t("filteredHint")}>
            {t("filtered")}
          </span>
        )}
        {count !== undefined && <span className="muted small">{count.toLocaleString(i18n.language)}</span>}
      </div>
      {menu && (onConfigureFilter || create) && (
        <ObjectMenu at={menu}>
          {create && (
            <button
              role="menuitem"
              onClick={() => {
                setMenu(null);
                create.run();
              }}
            >
              {create.label}
            </button>
          )}
          {onConfigureFilter && (
            <button
              role="menuitem"
              onClick={() => {
                setMenu(null);
                onConfigureFilter();
              }}
            >
              {t("configureFilter")}
            </button>
          )}
        </ObjectMenu>
      )}
      {open && <div className="children">{children}</div>}
    </div>
  );
}

/** Reads the connections and folders again. `moves`: what just moved, which everything here
 *  follows in the same step as the new list, so nothing is ever drawn half moved (SDB-717). */
export async function refreshConnections(moves: ConnectionMove[] = []) {
  // Everything is read first and set together: the explorer never shows the open folders of one
  // moment with the connections of another (a closed folder's connections under the one left,
  // or an added folder's group empty, ADR-075).
  const read = await Promise.all([
    call(commands.listConnections()),
    call(commands.workspaceInfo()),
    call(commands.listFolders()),
  ]).then((answers) => ({ answers }), (error: unknown) => ({ error }));
  // What moved has moved, whatever became of the list.
  applyMoves(moves);
  if ("error" in read) throw read.error;
  const [list, workspace, folders] = read.answers;
  const app = useApp.getState();
  // A connection's own window (SDB-30) offers that connection only, in its explorer, its
  // pickers and its palette.
  const only = windowConnection();
  app.setConnections(only === null ? list : list.filter((connection) => sameConnection(keyOf(connection), only)));
  app.setWorkspace(workspace);
  app.setOpenFolders(folders);
}

export function Sidebar({ hidden = false }: { hidden?: boolean }) {
  const { t, i18n } = useTranslation("shell");
  const workspace = useApp((s) => s.workspace);
  const openFolders = useApp((s) => s.openFolders);
  // Several folders open (ADR-075): a group per folder, each with its own trust and problems;
  // the personal layer's problems once, above them (SDB-530).
  const grouped = openFolders.length > 1;
  const personalProblems = useApp((s) => s.personalProblems);
  const connections = useApp((s) => s.connections);
  const connectionFolders = useApp((s) => s.connectionFolders);
  const cannotSwitch = useApp((s) => folderSwitchBlocked(s));
  const [showProblems, setShowProblems] = useState(false);
  /** The groups whose configuration problems are listed, by root. */
  const [shownProblems, setShownProblems] = useState<Set<string>>(() => new Set());
  const folderError = useApp((s) => s.folderError);
  /** What the last paste of a connection (Ctrl+V) went wrong with. */
  const [pasteError, setPasteError] = useState<string | null>(null);
  const tree = useRef<HTMLDivElement>(null);
  // Ctrl+V with the focus on the explorer (a row, not a text field such as the filter): a
  // connection from the clipboard, checked by the core as untrusted text. Taken before the event
  // reaches its target, which on WebKitGTK can be the SQL editor that last held the selection.
  useFocusedPaste((e, focused) => {
    if (!focused || !tree.current?.contains(focused) || isTextField(focused) || topDialog()) return false;
    setPasteError(null);
    pasteConnection(e.clipboardData?.getData("text/plain") ?? "").catch((err: unknown) => setPasteError(errorText(err)));
    return true;
  });
  const filter = useApp((s) => s.explorerFilter);
  const openConnections = useApp((s) => s.openConnections);
  const filterBox = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const focus = () => requestAnimationFrame(() => filterBox.current?.focus());
    window.addEventListener(FOCUS_EXPLORER_FILTER_EVENT, focus);
    return () => window.removeEventListener(FOCUS_EXPLORER_FILTER_EVENT, focus);
  }, []);
  const filterText = filter ?? "";
  /** The quick filter's keys from the registry (the user's or the default), if it has any. */
  const filterKeys = commandKeys(commandSpec("view.explorerFilter"));
  const explorerTags = useApp((s) => s.explorerTags);
  /** Tags a connection must have to be shown: only while the quick filter is open. */
  const activeTags = filter === null ? [] : explorerTags;
  /** The tags offered in the quick filter: those in use, and any still selected. */
  const filterTags = tagsInUse(connections);
  for (const tag of activeTags) if (!filterTags.some((other) => sameTag(other, tag))) filterTags.push(tag);
  const filtering = filterText !== "" || activeTags.length > 0;
  const [closedFolders, setClosedFolders] = useState<Set<string>>(() => new Set());
  const [closedFilteredFolders, setClosedFilteredFolders] = useState<Set<string>>(() => new Set());
  /** Show a moved or revealed connection even when one of its parents was folded (its scope's
   *  group too: the personal one, or its folder's). */
  function showConnectionFolder(scope: string, path: string) {
    const parts = path ? path.split("/") : [];
    const openParents = (previous: Set<string>) => {
      const next = new Set(previous);
      next.delete(connectionFolderKey(scope, ""));
      for (let i = 1; i <= parts.length; i++) next.delete(connectionFolderKey(scope, parts.slice(0, i).join("/")));
      return next;
    };
    setClosedFolders(openParents);
    setClosedFilteredFolders(openParents);
  }
  const revealConnection = useApp((s) => s.explorerReveal);
  useEffect(() => {
    if (!revealConnection) return;
    const connection = listedConnection(connections, revealConnection.connection);
    if (connection) showConnectionFolder(scopeOf(connection), folderOf(connection));
  }, [revealConnection?.nonce, connections]);
  const explorer = usePreferences((s) => s.explorer);
  useEffect(() => setClosedFilteredFolders(new Set()), [filterText, activeTags.join("\u0000"), explorer.connectedOnly]);
  const explorerConnected = useApp((s) => s.explorerConnected);
  // What the tree needs from the tabs, as plain values: a tab's run never re-renders the
  // explorer (SDB-110).
  const tabConnections = useApp(useShallow((s) => connectedConnections(s.tabs)));
  /** Opened in the explorer or used by a connected tab. */
  const connected = (c: ConnectionItem) => explorerSessionOpen(explorerConnected, keyOf(c)) || tabConnections.includes(connectionTag(keyOf(c)));
  // "Link with editor": the active tab's connection, schema and table, shown in the tree.
  const linked = useApp((s) => {
    const activeTab = s.tabs.find((tab) => tab.id === s.activeTab);
    return activeTab
      ? [activeTab.id, activeTab.connectionId, statusName(activeTab), isRunning(activeTab), activeTab.table?.schema, activeTab.table?.name].join("|")
      : "";
  });
  useEffect(() => {
    const tab = useApp.getState().tabs.find((t) => t.id === useApp.getState().activeTab);
    if (!explorer.linkWithEditor || !tab?.connectionId) return;
    const connection = tabConnectionOf(tab.connectionId, tab.connectionFolder);
    const reveal = useApp.getState().revealInExplorer;
    if (tab.table) return reveal({ connection, schema: tab.table.schema, name: tab.table.name });
    // A query tab: the schema its session is on, asked only while it is idle.
    if (!isConnected(tab) || isRunning(tab)) return reveal({ connection });
    let current = true;
    call(commands.activeSchema(tab.id))
      .then((schema) => {
        if (current) reveal(schema ? { connection, schema } : { connection });
      })
      .catch(() => {
        if (current) reveal({ connection });
      });
    return () => {
      current = false;
    };
  }, [explorer.linkWithEditor, linked]);
  const connectedCount = connections.filter(connected).length;
  /** With a filter, connections it finds (by name, tags, type, host or description) and those
   * already expanded; with tags, only connections that have them all (tags describe
   * connections, not what is inside). */
  const shown = (c: ConnectionItem) =>
    (!explorer.connectedOnly || connected(c)) &&
    hasTags(c, activeTags) &&
    (connectionFound(c, filterText) || holdsConnection(openConnections, keyOf(c)));

  /** What went wrong moving something here, or could not follow it. */
  const moveNotice = useApp((s) => s.moveNotice);
  const setMoveNotice = useApp.getState().setMoveNotice;
  const { state: drag, start: startDrag } = useExplorerDrag(tree, {
    async move(item, folder) {
      setMoveNotice(null);
      const at = item.kind === "connection" ? connections.find((c) => connectionTag(keyOf(c)) === item.tag) : null;
      try {
        switch (item.kind) {
          case "connection": {
            if (!at) return null;
            const answer = await moveConnection(at, folder);
            return connectionRowId(connectionTag(answer.moves[0]?.to ?? keyOf(at)));
          }
          case "folder":
            return folderRowId(item.scope, (await moveFolder(item.scope || null, item.path, folder)).folder);
          default: {
            const unknown: never = item;
            return unknown;
          }
        }
      } catch (err) {
        setMoveNotice(t("moveFailed", { name: at?.name ?? (item.kind === "folder" ? lastPart(item.path) : ""), detail: errorText(err) }));
        return null;
      }
    },
    folderClosed: (scope, folder) => (filtering || explorer.connectedOnly ? closedFilteredFolders : closedFolders).has(connectionFolderKey(scope, folder)),
    openFolder: showConnectionFolder,
  });
  const dragging = drag?.kind === "dragging" ? drag : null;
  /** The classes of a row by its `data-row`: lifted, or waiting for its copy to land. */
  const rowDragClass = (row: string) => {
    if (drag?.kind === "landing") return drag.row === row ? " landing" : "";
    if (!dragging) return "";
    const { item } = dragging;
    return row === (item.kind === "connection" ? connectionRowId(item.tag) : folderRowId(item.scope, item.path)) ? " dragged" : "";
  };
  const isTarget = (scope: string, folder: string) => dragging !== null && dragging.item.scope === scope && dragging.target === folder;
  const dropClass = (scope: string, folder: string) => (isTarget(scope, folder) ? " drop-target" : "");
  /** A folder's whole block: marked while something would drop into it, and quiet while what is
   *  dragged is another scope's (it can only move within its own, ADR-075). */
  const blockClass = (scope: string, folder: string) => `${isTarget(scope, folder) ? " drop-into" : ""}${dragging && dragging.item.scope !== scope ? " no-drop" : ""}`;
  /** A folder just made or moved from its dialog: shown, and outlined for a moment. */
  const revealedFolder = useApp((s) => s.revealedFolder);
  const [outlinedFolder, setOutlinedFolder] = useState<string | null>(null);
  useEffect(() => {
    if (!revealedFolder) return;
    const row = folderRowId(revealedFolder.scope, revealedFolder.path);
    showConnectionFolder(revealedFolder.scope, parentFolder(revealedFolder.path));
    setOutlinedFolder(row);
    const frame = requestAnimationFrame(() => tree.current?.querySelector(`[data-row="${CSS.escape(row)}"]`)?.scrollIntoView({ block: "nearest" }));
    const timer = window.setTimeout(() => setOutlinedFolder(null), REVEAL_OUTLINE_MS);
    return () => {
      cancelAnimationFrame(frame);
      window.clearTimeout(timer);
    };
  }, [revealedFolder?.nonce]);
  /** The menu of a folder's row, or of the panel's empty space. */
  const [folderMenu, setFolderMenu] = useState<FolderMenuTarget | null>(null);

  async function openFolder() {
    const path = await chooseFolder(t("openFolderTitle"), workspaceParent());
    if (path) await addFolder(path);
  }

  /** Trusts the open folder `root` after the trust dialog: that folder only (ADR-075). */
  async function trust(root: string | null | undefined) {
    if (!root) return;
    if (await useDialogs.getState().askTrust(root)) {
      useApp.getState().setWorkspace(await call(commands.trustWorkspace(root)));
      await refreshConnections();
    }
  }

  // Keep the folder hierarchy instead of flattening it into headings: folding a parent also
  // hides its descendants. Rows stay mounted while folded, keeping explorer sessions alive.
  // Each open folder's connections apart (ADR-075), keyed by its root; the personal ones once.
  const repositories = new Map<string, ConnectionFolder>();
  const repositoryOf = (root: string) => {
    let found = repositories.get(root);
    if (!found) {
      found = { name: "", path: "", personal: false, scope: root, items: [], children: new Map() };
      repositories.set(root, found);
    }
    return found;
  };
  for (const folder of openFolders) repositoryOf(folder.root);
  const personal: ConnectionFolder = { name: t("personal"), path: "", personal: true, scope: "", items: [], children: new Map() };
  const folderAt = (root: ConnectionFolder, parts: string[]) => {
    let folder = root;
    for (const name of parts) {
      let child = folder.children.get(name);
      if (!child) {
        child = { name, path: folder.path ? `${folder.path}/${name}` : name, personal: root.personal, scope: folder.scope, items: [], children: new Map() };
        folder.children.set(name, child);
      }
      folder = child;
    }
    return folder;
  };
  for (const c of connections.filter(shown)) folderAt(c.personal ? personal : repositoryOf(scopeOf(c)), c.folders).items.push(c);
  // The empty folders too, where nothing is filtered out: a filter shows what it finds, and a
  // connection's own window shows that connection only.
  if (!filtering && !explorer.connectedOnly && windowConnection() === null) {
    for (const folder of connectionFolders) {
      const root = folder.repository == null ? personal : repositories.get(folder.repository);
      if (root) folderAt(root, folder.path.split("/"));
    }
  }
  const sortFolders = (folder: ConnectionFolder) => {
    folder.children = new Map([...folder.children].sort(([a], [b]) => a.localeCompare(b)));
    folder.children.forEach(sortFolders);
  };
  [personal, ...repositories.values()].forEach(sortFolders);

  /** The connections a folder holds, its subfolders' included, as a schema's folder counts. */
  const folderCount = (folder: ConnectionFolder): number =>
    folder.items.length + [...folder.children.values()].reduce((sum, child) => sum + folderCount(child), 0);
  const allFolderKeys = (folder: ConnectionFolder): string[] => [
    connectionFolderKey(folder.scope, folder.path),
    ...[...folder.children.values()].flatMap(allFolderKeys),
  ];
  const folderKeys = [
    // With several folders, each folder's group folds too.
    ...[...repositories.values()].flatMap((repository) => (grouped ? allFolderKeys(repository) : [...repository.children.values()].flatMap(allFolderKeys))),
    ...(personal.items.length > 0 || personal.children.size > 0 ? allFolderKeys(personal) : []),
  ];
  const collapseFolders = () => {
    const set = filtering || explorer.connectedOnly ? setClosedFilteredFolders : setClosedFolders;
    set(new Set(folderKeys));
  };

  /** Whether any connection is in a folder, those a filter hides included. */
  const folderHolds = (scope: string, path: string) => connections.some((c) => scopeOf(c) === scope && insideFolder(folderOf(c), path));
  /** Right click, the Menu key and Shift+F10 on a folder's row or title. */
  const folderMenuHandlers = (scope: string, path: string): Pick<React.HTMLAttributes<HTMLElement>, "onContextMenu" | "onKeyDown"> => {
    const open = (x: number, y: number, row: HTMLElement) => setFolderMenu({
      kind: "folder", x, y, repository: scope || null, path, empty: !folderHolds(scope, path), restore: row.querySelector("button"),
    });
    return {
      onContextMenu: (e) => {
        e.preventDefault();
        open(e.clientX, e.clientY, e.currentTarget);
      },
      onKeyDown: (e) => {
        if (e.key !== "ContextMenu" && !(e.key === "F10" && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey)) return;
        e.preventDefault();
        const rect = e.currentTarget.getBoundingClientRect();
        open(rect.left + 24, rect.bottom, e.currentTarget);
      },
    };
  };

  const connectionRows = (items: ConnectionItem[]) => items.map((c) => (
    <ConnectionNode
      key={`${connectionTag(keyOf(c))}:${c.engine}`}
      connection={c}
      connected={connected(c)}
      filter={filterText}
      onPasteError={setPasteError}
      dragClass={rowDragClass(connectionRowId(connectionTag(keyOf(c))))}
      onDragStart={startDrag}
    />
  ));
  const renderFolder = (folder: ConnectionFolder): ReactNode => {
    const key = connectionFolderKey(folder.scope, folder.path);
    // Filtering reveals matches temporarily without changing the user's folded state.
    const filtered = filtering || explorer.connectedOnly;
    const expanded = !(filtered ? closedFilteredFolders : closedFolders).has(key);
    const row = folderRowId(folder.scope, folder.path);
    // A folder of the same tree as a schema's (ADR-099): its row, chevron and indentation. The
    // whole block, what is in it included, is where a dragged row drops. The personal folder is
    // a title: it stays where it is.
    return (
      <div key={key} className={`connection-folder${blockClass(folder.scope, folder.path)}`} data-drop-folder={folder.path} data-drop-scope={folder.scope}>
        <div
          className={`row folder-row connection-folder-row${dropClass(folder.scope, folder.path)}${rowDragClass(row)}${outlinedFolder === row ? " revealed" : ""}`}
          data-row={row}
          onPointerDown={folder.path === "" ? undefined : (e) => startDrag(e, { kind: "folder", scope: folder.scope, path: folder.path, from: parentFolder(folder.path) })}
          {...folderMenuHandlers(folder.scope, folder.path)}
          data-drop-folder={folder.path}
          data-drop-personal={String(folder.personal)}
          data-drop-scope={folder.scope}
        >
          <button
            type="button"
            className="connection-folder-toggle"
            aria-label={t("toggleFolder", { name: folder.name })}
            aria-expanded={expanded}
            onClick={() => (filtered ? setClosedFilteredFolders : setClosedFolders)((previous) => {
              const next = new Set(previous);
              if (next.has(key)) next.delete(key); else next.add(key);
              return next;
            })}
          >
            <span className="twisty">
              <Icon name={expanded ? "chevronDown" : "chevronRight"} />
            </span>
            <TreeIcon kind="folder" />
            <span className="label">{folder.name}</span>
            <span className="muted small">{folderCount(folder).toLocaleString(i18n.language)}</span>
          </button>
        </div>
        <div className="connection-folder-children" hidden={!expanded}>
          {connectionRows(folder.items)}
          {[...folder.children.values()].map(renderFolder)}
        </div>
      </div>
    );
  };

  useEffect(() => {
    void reloadBookmarks().catch(() => undefined);
  }, [workspace?.workspace, connections]);

  const folderName = workspace?.workspace?.split(/[\\/]/).filter(Boolean).pop();
  const names = folderNames(openFolders);
  /** Out of every folder: over the bottom of the tree while something in a folder is dragged, so
   *  it is always in reach and moves no row. */
  const noFolderZone = dragging !== null && dragging.item.from !== "" && (
    <div
      className={`group-title drop-zone${dropClass(dragging.item.scope, "")}`}
      data-drop-folder=""
      data-drop-personal={String(dragging.item.scope === "")}
      data-drop-scope={dragging.item.scope}
    >
      {t("moveToNoFolder")}
    </div>
  );
  /** A folder's "not trusted" and configuration problems (ADR-075: each folder its own). */
  const folderBanners = (folder: OpenFolderItem) => (
    <>
      {folder.repository && !folder.trusted && connections.some((c) => c.folder === folder.root) && (
        <div className="banner">
          {t("repositoryUntrusted")}
          <button onClick={() => void trust(folder.root)}>{t("reviewAndTrust")}</button>
        </div>
      )}
      {folder.problems.length > 0 && (
        <div className="banner banner-warn">
          <button
            className="link"
            onClick={() => setShownProblems((previous) => {
              const next = new Set(previous);
              if (next.has(folder.root)) next.delete(folder.root); else next.add(folder.root);
              return next;
            })}
          >
            {t("configurationErrors", { count: folder.problems.length, displayCount: folder.problems.length.toLocaleString(i18n.language) })}
          </button>
          {shownProblems.has(folder.root) && (
            <ul>
              {folder.problems.map((p) => <li key={p}>{p}</li>)}
            </ul>
          )}
        </div>
      )}
    </>
  );
  /** An open folder's group (several open): its name, Close, its banners and its tree. */
  const renderFolderGroup = (folder: OpenFolderItem): ReactNode => {
    const repository = repositoryOf(folder.root);
    const name = names.get(folder.root) ?? folder.path;
    const key = connectionFolderKey(folder.root, "");
    const filtered = filtering || explorer.connectedOnly;
    const expanded = !(filtered ? closedFilteredFolders : closedFolders).has(key);
    const empty = !connections.some((c) => c.folder === folder.root);
    return (
      <div key={key} className={`connection-folder folder-group${blockClass(folder.root, "")}`} data-drop-folder="" data-drop-scope={folder.root} role="group" aria-label={t("folderGroup", { name })}>
        <div className="group-title folder-group-title" {...folderMenuHandlers(folder.root, "")}>
          <button
            type="button"
            className="connection-folder-toggle"
            aria-label={t("toggleFolder", { name })}
            aria-expanded={expanded}
            title={folder.path}
            onClick={() => (filtered ? setClosedFilteredFolders : setClosedFolders)((previous) => {
              const next = new Set(previous);
              if (next.has(key)) next.delete(key); else next.add(key);
              return next;
            })}
          >
            <Icon name={expanded ? "chevronDown" : "chevronRight"} />
            <span className="folder-group-name">{name}</span>
          </button>
          <button
            type="button"
            className="ghost icon-button folder-group-close"
            aria-label={t("closeFolder", { name })}
            title={t("closeFolder", { name })}
            disabled={cannotSwitch}
            onClick={() => void closeFolder(folder.root)}
          >
            <Icon name="x" />
          </button>
        </div>
        <div className="connection-folder-children" hidden={!expanded}>
          {folderBanners(folder)}
          {empty && <div className="empty small">{t("folderEmpty")}</div>}
          {connectionRows(repository.items)}
          {[...repository.children.values()].map(renderFolder)}
        </div>
      </div>
    );
  };
  const single = openFolders.length === 1 ? openFolders[0] : undefined;
  return (
    <aside id="connections-sidebar" className="sidebar" hidden={hidden}>
      <div className="sidebar-header connections-header">
        <div className="sidebar-workspace">
          <div className="workspace-name" title={grouped ? openFolders.map((folder) => shownPath(folder.path)).join("\n") : shownPath(workspace?.workspace ?? "")}>
            {grouped ? t("foldersOpen", { count: openFolders.length }) : folderName ?? t("noFolder")}
          </div>
          {/* Open folder… and the recent folders (SDB-397). */}
          <FolderMenuButton disabled={cannotSwitch} onOpenFolder={() => void openFolder()} />
          <HideSidePanelButton />
        </div>
        <div className="sidebar-tools">
          <span className="sidebar-section-title">{t("connections")}</span>
          <button className="ghost icon-button" type="button" aria-label={t("collapseAllFolders")} title={t("collapseAllFolders")} onClick={collapseFolders} disabled={folderKeys.length === 0}>
            <Icon name="collapseAll" />
          </button>
          <button
            className={`ghost icon-button${explorer.linkWithEditor ? " active" : ""}`}
            onClick={() => {
              // From the store's own state: a second click before the next render toggles back.
              const { explorer: now, setExplorer } = usePreferences.getState();
              void setExplorer({ ...now, linkWithEditor: !now.linkWithEditor });
            }}
            aria-label={t("linkWithEditor")}
            aria-pressed={explorer.linkWithEditor}
            title={t("linkWithEditorHint")}
          >
            <Icon name="link" />
          </button>
          <button
            className={`ghost icon-button${explorer.connectedOnly ? " active" : ""}`}
            onClick={() => {
              const { explorer: now, setExplorer } = usePreferences.getState();
              void setExplorer({ ...now, connectedOnly: !now.connectedOnly });
            }}
            aria-label={t("connectedOnly")}
            aria-pressed={explorer.connectedOnly}
            title={t("connectedOnly")}
          >
            <Icon name="plug" />
          </button>
          <AddConnectionButton />
        </div>
        {/* The quick filter, always there under the tools (ADR-099), with its shortcut inside it
            while it is empty. Focusing it opens it (its tags show); Escape clears it, then closes
            it, and leaving it empty with no tag closes it too. */}
        <div
          className={`explorer-filter${filter !== null ? " open" : ""}`}
          onBlur={(e) => {
            if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
            const app = useApp.getState();
            if (app.explorerFilter === "" && app.explorerTags.length === 0) app.setExplorerFilter(null);
          }}
        >
          <div className="explorer-filter-field">
            <Icon name="search" className="explorer-filter-icon" />
            <input
              ref={filterBox}
              type="search"
              value={filterText}
              placeholder={t("quickFilterPlaceholder")}
              aria-label={t("quickFilter")}
              aria-keyshortcuts={filterKeys ? ariaKeyShortcuts(filterKeys) : undefined}
              title={t("quickFilterHint", { shortcut: commandShortcut("view.explorerFilter") })}
              onFocus={() => {
                if (useApp.getState().explorerFilter === null) useApp.getState().setExplorerFilter("");
              }}
              onChange={(e) => useApp.getState().setExplorerFilter(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.preventDefault();
                  useApp.getState().setExplorerFilter(filter === "" || filter === null ? null : "");
                }
              }}
            />
            {filterText === "" && filterKeys && (
              <kbd className="explorer-filter-key" aria-hidden="true">{shortcutText(filterKeys)}</kbd>
            )}
          </div>
          {filter !== null && filterTags.length > 0 && (
            <div className="tag-filter" role="group" aria-label={t("tagFilter")}>
              {filterTags.map((tag) => {
                const active = activeTags.some((other) => sameTag(other, tag));
                return (
                  <button
                    key={tag}
                    type="button"
                    className={`tag-filter-chip${active ? " active" : ""}`}
                    aria-pressed={active}
                    title={t("tagFilterHint", { tag })}
                    onClick={() => useApp.getState().toggleExplorerTag(tag)}
                  >
                    #{tag}
                  </button>
                );
              })}
            </div>
          )}
        </div>
      </div>
      {folderError && (
        <div className="banner" role="alert">
          {folderError}
        </div>
      )}
      {!grouped && workspace?.hasWorkspaceConnections && !workspace.trusted && (
        <div className="banner">
          {t("repositoryUntrusted")}
          <button onClick={() => void trust(single?.root ?? workspace.workspace)}>{t("reviewAndTrust")}</button>
        </div>
      )}
      {!grouped && workspace && workspace.problems.length > 0 && (
        <div className="banner banner-warn">
          <button
            className="link"
            onClick={() => setShowProblems(!showProblems)}
          >
            {t("configurationErrors", {
              count: workspace.problems.length,
              displayCount: workspace.problems.length.toLocaleString(
                i18n.language,
              ),
            })}
          </button>
          {showProblems && (
            <ul>
              {workspace.problems.map((p) => (
                <li key={p}>{p}</li>
              ))}
            </ul>
          )}
        </div>
      )}
      {grouped && personalProblems.length > 0 && (
        <div className="banner banner-warn personal-problems">
          <button className="link" onClick={() => setShowProblems(!showProblems)}>
            {t("personalConfigurationErrors", {
              count: personalProblems.length,
              displayCount: personalProblems.length.toLocaleString(i18n.language),
            })}
          </button>
          {showProblems && (
            <ul>
              {personalProblems.map((p) => <li key={p}>{p}</li>)}
            </ul>
          )}
        </div>
      )}
      {moveNotice && (
        <div className="banner" role="alert">
          {moveNotice}
          <button className="ghost small" aria-label={t("connections:close")} title={t("connections:close")} onClick={() => setMoveNotice(null)}>
            <Icon name="x" />
          </button>
        </div>
      )}
      {pasteError && (
        <div className="banner" role="alert">
          {pasteError}
          <button className="ghost small" aria-label={t("connections:close")} title={t("connections:close")} onClick={() => setPasteError(null)}>
            <Icon name="x" />
          </button>
        </div>
      )}
      <div
        ref={tree}
        className={`tree${dragging ? ` drag-active${dragging.target === null ? " drag-nowhere" : ""}` : ""}`}
        onContextMenu={(e) => {
          // The empty space only: every row has its own menu.
          if (e.target !== e.currentTarget && !(e.target as Element).matches(".connection-root, .empty")) return;
          e.preventDefault();
          setFolderMenu({ kind: "space", x: e.clientX, y: e.clientY });
        }}
      >
        <BookmarksSection />
        <RecentSection connections={connections.filter(shown)} filtering={filtering || explorer.connectedOnly} />
        {connections.length > 0 && filtering && !connections.some(shown) && (
          <div className="empty small">{t("quickFilterNothing")}</div>
        )}
        {connections.length > 0 && !filtering && explorer.connectedOnly && !connections.some(shown) && (
          <div className="empty small">
            {t("noneConnected")}{" "}
            <button className="link" onClick={() => void usePreferences.getState().setExplorer({ ...usePreferences.getState().explorer, connectedOnly: false })}>
              {t("showAllConnections")}
            </button>
          </div>
        )}
        {connections.length === 0 && (
          <div className="empty small">
            <Trans
              t={t}
              i18nKey="noConnections"
              components={{ code: <code />, strong: <strong /> }}
            />
          </div>
        )}
        {grouped ? openFolders.map(renderFolderGroup) : [...repositories.values()].map((repository) => (
          <div key={repository.scope} className={`connection-root${blockClass(repository.scope, "")}`} data-drop-folder="" data-drop-scope={repository.scope}>
            {connectionRows(repository.items)}
            {[...repository.children.values()].map(renderFolder)}
          </div>
        ))}
        {(personal.items.length > 0 || personal.children.size > 0) && renderFolder(personal)}
        {noFolderZone}
      </div>
      {folderMenu && (
        <ExplorerFolderMenu
          target={folderMenu}
          onClose={() => setFolderMenu(null)}
          onDelete={(repository, path) => {
            setMoveNotice(null);
            deleteFolder(repository, path).catch((err: unknown) => setMoveNotice(t("connections:folders.deleteFailed", { name: lastPart(path), detail: errorText(err) })));
          }}
        />
      )}
      {connections.length > 0 && (
        // How many are connected of all the window lists (ADR-099), whatever the filter shows.
        <div className="explorer-count">
          {t("explorerCount.line", {
            connected: t("explorerCount.connected", { count: connectedCount, displayCount: connectedCount.toLocaleString(i18n.language) }),
            total: t("explorerCount.total", { count: connections.length, displayCount: connections.length.toLocaleString(i18n.language) }),
          })}
        </div>
      )}
    </aside>
  );
}

function ConnectionNode({
  connection,
  connected,
  filter,
  onPasteError,
  dragClass,
  onDragStart,
}: {
  connection: ConnectionItem;
  /** Open in the explorer or used by a connected tab: its logo's status dot (ADR-099). */
  connected: boolean;
  filter: string;
  onPasteError(message: string | null): void;
  /** " dragged" while this row is lifted, " landing" while its copy is on its way back to it. */
  dragClass: string;
  onDragStart(e: React.PointerEvent<HTMLElement>, item: DragItem): void;
}) {
  const { t } = useTranslation("shell");
  /** The connection's identity (ADR-075), the same object while its folder and id stay: what
   *  its nodes, its session and the catalog are keyed by. Effects depend on its `tag`. */
  const key = useMemo(() => keyOf(connection), [connection.folder, connection.id]);
  const tag = connectionTag(key);
  const marksRef = useFittingMarks();
  /** The outcome of copying this connection, or of an action of its menus, under its row. */
  const [rowNote, setRowNote] = useState<{ error: boolean; text: string } | null>(null);
  useEffect(() => {
    if (!rowNote || rowNote.error) return;
    const timer = window.setTimeout(() => setRowNote(null), 4000);
    return () => window.clearTimeout(timer);
  }, [rowNote]);
  const rowError = (e: unknown) => setRowNote({ error: true, text: errorText(e) });
  function copy() {
    setRowNote(null);
    copyConnection(connection)
      .then((text) => text && setRowNote({ error: false, text }))
      .catch(rowError);
  }
  function duplicate() {
    setRowNote(null);
    duplicateConnection(connection).catch(rowError);
  }
  /** It moved to another folder while it was connected (SDB-717): this row goes on with the
   *  session that is still open, expanded if it was. */
  const [resumed] = useState(() => takeResumed(key));
  const [open, setOpen] = useState(resumed?.open ?? false);
  const [schemas, setSchemas] = useState<SchemaItem[] | null>(null);
  const [serverObjects, setServerObjects] = useState<ServerObjectItem[]>([]);
  /** The databases it shows (ADR-074, SDB-504), as the core answers once it is connected: a
   *  connection that opens only its own keeps today's tree, with no database level. */
  const [databases, setDatabases] = useState<ConnectionDatabasesItem | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** Bumped by "Refresh all schemas": every schema and table node reads its data again. */
  const [generation, setGeneration] = useState(0);
  /** This connection's include and exclude patterns (ADR-025), read when it is opened. */
  const [filters, setFilters] = useState<ExplorerFilter | null>(null);
  const [editingFilters, setEditingFilters] = useState<{ filter: ExplorerFilter; kind?: FilterKind } | null>(null);
  const [rowMenu, setRowMenu] = useContextMenu();
  /** "Hide" / "Show only": the filter changes and the tree is read again. */
  const filterName: FilterName = (kind, names, action) => {
    useApp.getState().clearExplorerSelection();
    void call(commands.filterExplorerName(key, kind, names, action))
      .then((next) => {
        setFilters(next);
        void refreshAll();
      })
      .catch((e: unknown) => setError(errorText(e)));
  };
  /** Opens the filter dialog with the saved patterns: one kind from a folder, or all. */
  function configureFilter(kind?: FilterKind) {
    setRowMenu(null);
    void call(commands.getExplorerFilter(key))
      .then((filter) => setEditingFilters({ filter, kind }))
      .catch((e: unknown) => setError(errorText(e)));
  }
  const session = explorerSession(key);
  const actions = useObjectActions(session, schemas !== null);
  const principalActions = usePrincipalActions(session, schemas !== null);
  /** The account dialog that is open (ADR-048). */
  const [account, setAccount] = useState<AccountRequest | null>(null);
  /** The new database or schema form, while it is open (SDB-698). */
  const [newSchema, setNewSchema] = useState<NewSchemaKind | null>(null);
  useEffect(() => {
    const refresh = (event: Event) => {
      if (sameConnection((event as CustomEvent<ConnectionKey>).detail, key) && schemas) void refreshAll();
    };
    window.addEventListener(EXPLORER_REFRESH_EVENT, refresh);
    return () => window.removeEventListener(EXPLORER_REFRESH_EVENT, refresh);
  }, [tag, schemas]);
  // The explorer's session was lost or closed for being idle (ADR-029): the tree collapses and
  // says why; expanding it again reconnects, nothing else does.
  useEffect(() => {
    const closed = (event: Event) => {
      const detail = (event as CustomEvent<ExplorerSessionClosed>).detail;
      // Another database's session is that database's row's (SDB-504).
      if (!sameConnection(detail.connection, key) || databaseOf(detail.connection) !== null) return;
      setSchemas(null);
      setServerObjects([]);
      setDatabases(null);
      setOpen(false);
      useApp.getState().setExplorerConnected(key, false);
      setError(detail.idleSeconds != null ? t("idleClosed", { minutes: Math.max(1, Math.round(detail.idleSeconds / 60)) }) : null);
    };
    window.addEventListener(EXPLORER_SESSION_CLOSED_EVENT, closed);
    return () => window.removeEventListener(EXPLORER_SESSION_CLOSED_EVENT, closed);
  }, [tag, t]);

  function newQuery() {
    newQueryOnConnection(key);
  }

  useEffect(() => {
    useApp.getState().setConnectionOpen(key, open);
  }, [tag, open]);
  // Asked to show something here: expand if connected in the explorer (connecting could ask
  // for a password), else only show the connection.
  const { row: connectionRow, revealed: connectionRevealed } = useRevealedRow(
    (r) => sameConnection(r.connection, key) && (schemas === null ? !r.connect : r.schema === undefined),
  );
  const reveal = useApp((s) => s.explorerReveal);
  useEffect(() => {
    if (!reveal || !sameConnection(reveal.connection, key)) return;
    if (schemas !== null) setOpen(true);
    // A bookmark was opened: connecting is what the user asked for.
    else if (reveal.connect) void expand();
  }, [reveal, tag, schemas]);
  useEffect(
    () => () => {
      useApp.getState().setConnectionOpen(key, false);
      useApp.getState().setExplorerConnected(key, false);
    },
    [tag],
  );

  useEffect(() => {
    if (!resumed) return;
    setBusy(true);
    load()
      .catch((e: unknown) => {
        useApp.getState().setExplorerConnected(key, false);
        setError(errorText(e));
      })
      .finally(() => setBusy(false));
    // Once, when it is drawn in its new place.
  }, []);

  async function toggle() {
    if (open) return setOpen(false);
    await expand();
  }

  /** Opens the connection in the tree, connecting first if it is not yet. */
  async function expand() {
    setOpen(true);
    if (schemas || busy) return;
    setBusy(true);
    setError(null);
    try {
      if ((await openSession(session, key)) === null) {
        setOpen(false);
        return;
      }
      await load();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function load() {
    // The connection may have been edited to point to another engine; asked again now, so
    // tables' menus have the list before they open.
    const mark = moveMark();
    forgetExplorerSession(session);
    const filter = await call(commands.getExplorerFilter(key));
    setFilters(filter);
    // Without its roles or logins the connection still shows its schemas.
    const [all, server] = await Promise.all([
      call(commands.listSchemas(session, filter.schemas, usePreferences.getState().explorer.serverSideFilters)),
      call(commands.listServerObjects(session)).catch((e: unknown) => {
        setError(errorText(e));
        return [];
      }),
    ]);
    // Which databases it shows is the core's answer (ADR-074): its own only, several, or its
    // own because the others could not be listed, and why.
    const listed = await call(commands.connectionDatabases(session)).catch((): ConnectionDatabasesItem => ({ kind: "own" }));
    setSchemas(all);
    setServerObjects(server);
    setDatabases(listed);
    // One that moved while it was being read is connected under its new identity.
    useApp.getState().setExplorerConnected(movedSince(mark, key), true);
    void templatesOf(session).catch(() => undefined);
  }

  /** Schemas, server objects and everything already loaded under them, read again. */
  async function refreshAll() {
    if (!schemas || busy) return;
    setBusy(true);
    setError(null);
    try {
      await load();
      setGeneration((g) => g + 1);
      schemasRefreshed(key);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  const showSystem = usePreferences((s) => s.explorer.showSystem);
  const foldersFirst = usePreferences((s) => s.explorer.foldersFirst);
  const sort = useSortByName();
  const shownSchemas = schemas && sort(schemas.filter((s) => showSystem || !s.system), (s) => s.name);
  // A connection the quick filter finds shows everything in it.
  const inner = connectionFound(connection, filter) ? "" : filter;
  const shownServerObjects = sort(
    serverObjects.filter((o) => (showSystem || !o.system) && matchesFilter(o.name, inner)),
    (o) => o.name,
  );
  const schemaNodes = shownSchemas?.map((s) => (
    <SchemaNode
      key={s.name}
      session={session}
      identity={key}
      schema={s.name}
      generation={generation}
      onRefreshAll={() => void refreshAll()}
      filter={inner}
      objectFilter={filters?.objects ?? null}
      columnFilter={filters?.columns ?? null}
      onConfigureFilter={configureFilter}
      onFilterName={filterName}
    />
  ));
  // A connection that opens several databases (ADR-074, SDB-504, ADR-094): under it, its
  // databases, each with its schemas and what belongs to it (`belongsToDatabase`); what is the
  // server's stays under the connection, read from its own database's session.
  const byDatabase = databases !== null && databases.kind !== "own";
  const inDatabase = (folder: (typeof SERVER_FOLDERS)[number]) => belongsToDatabase(connection.engine, folderKind(folder));
  /** The folders of `objects` outside every schema that `shown` keeps, with an account's actions
   *  on this session. */
  const serverFolderNodes = (shown: (folder: (typeof SERVER_FOLDERS)[number]) => boolean) => SERVER_FOLDERS.filter(shown).map((folder) => {
    const items = shownServerObjects.filter((o) => serverFolder(o.kind) === folder);
    const kind = folderAccountKind(folder);
    // A folder of accounts the engine can create shows even empty (the session may
    // read none), unless the quick filter is looking for something else.
    const creatable = kind !== null && (principalActions?.create ?? []).includes(kind);
    return (
      (items.length > 0 || (creatable && inner === "")) && (
        <Folder
          key={folder}
          label={t(`folders.${folder}`)}
          count={items.length}
          forceOpen={inner !== ""}
          create={creatable && kind ? { label: t(`accounts.newMenu.${kind}`), run: () => setAccount({ action: "create", kind }) } : undefined}
        >
          {items.map((o) =>
            kind ? (
              <AccountRow key={`${o.kind}:${o.name}`} object={o} kind={kind} actions={principalActions} onAct={setAccount} />
            ) : o.hasDefinition ? (
              <ServerObjectRow key={`${o.kind}:${o.name}`} identity={key} session={session} object={o} />
            ) : (
              <div key={`${o.kind}:${o.name}`} className="row leaf-row" title={o.detail ?? ""}>
                <span className="label">{o.name}</span>
                {o.detail && <span className="muted small">{o.detail}</span>}
              </div>
            ),
          )}
        </Folder>
      )
    );
  });
  const databaseNodes = databases !== null && databases.kind !== "own" && databases.databases.map((database) => (
    <DatabaseNode
      key={database.name}
      connection={connection}
      identity={key}
      ownSession={session}
      database={database}
      ownSchemaNodes={database.own ? schemaNodes : null}
      ownObjectNodes={database.own ? serverFolderNodes(inDatabase) : null}
      generation={generation}
      onRefreshAll={() => void refreshAll()}
      filter={inner}
      filters={filters}
      onConfigureFilter={configureFilter}
      onFilterName={filterName}
    />
  ));
  // The type comes from the core (ADR-029).
  const kind = connection.kind;
  const stateText = t(connected ? "connectionState.connected" : "connectionState.notConnected");
  return (
    <div
      className="node"
      data-row={connectionRowId(tag)}
      onKeyDown={(e) => {
        if (isRefreshKey(e)) void refreshAll();
      }}
    >
      <div
        ref={connectionRow}
        className={`row connection-row${connectionRevealed}${dragClass}`}
        tabIndex={-1}
        onPointerDown={(e) => onDragStart(e, { kind: "connection", tag, scope: scopeOf(connection), from: folderOf(connection) })}
        onContextMenu={(e) => {
          e.preventDefault();
          setRowMenu({ x: e.clientX, y: e.clientY });
        }}
        onDoubleClick={(e) => {
          // Buttons (the expander and filter tags) keep their own actions.
          if (!(e.target as Element).closest("button")) newQuery();
        }}
        onKeyDown={(e) => {
          // Ctrl+C copies the connection (objects keep copying their names, ADR-026).
          if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "c") {
            e.preventDefault();
            copy();
          } else if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey)) {
            // The menu from the keyboard opens under the row, as a right click would at the pointer.
            e.preventDefault();
            const rect = e.currentTarget.getBoundingClientRect();
            setRowMenu({ x: rect.left + 24, y: rect.bottom });
          }
        }}
      >
        <button
          className="twisty"
          onClick={() => void toggle()}
          aria-expanded={open}
          aria-label={t("toggleConnection", { connection: connection.name })}
          title={t("toggleConnection", { connection: connection.name })}
        >
          <Icon name={open ? "chevronDown" : "chevronRight"} />
        </button>
        {/* Its logo, with a dot on the corner while it is connected (ADR-106); the state is also
            said by the logo's name and the name's tooltip. */}
        <span className="connection-logo" role="img" aria-label={stateText} title={stateText}>
          <EngineIcon engine={connection.engineMark} fallback={connection.engine} />
          {connected && <span className="status-dot" />}
        </span>
        <span
          className="label"
          // The description, then the state and the marks after the name, which may not fit.
          title={connectionTooltip(connection, [
            stateText,
            kind ? t("typeTooltip", { name: kind.name }) : null,
            connection.externalEngine ? t("notOursMarkHint", { engine: connection.externalEngine }) : null,
            connection.tlsWarning ? tlsWarningText(t, connection.tlsWarning) : null,
            connection.tunnel ? t("tunnel", { name: connection.tunnel }) : null,
            connection.tags.length > 0 ? t("tagsTooltip", { tags: connection.tags.join(", ") }) : null,
          ])}
        >
          {connection.name}
        </span>
        {(kind || connection.externalEngine || connection.tlsWarning || connection.tunnel || connection.tags.length > 0) && (
          // In order of importance: the type (its dot always stays), SSH, then a few quiet tags (a
          // click filters the explorer by one), each shown whole or not at all where it fits
          // (connectionMarks.ts). The name's tooltip has them all.
          <span ref={marksRef} className="connection-marks">
            {kind && <TypeBadge type={kind} small />}
            {connection.externalEngine && (
              // Its engine comes from a plugin the user added, which is not part of SpelaionDB
              // (ADR-055): said wherever the connection is.
              <span className="tag" title={t("notOursMarkHint", { engine: connection.externalEngine })}>
                {t("notOursMark")}
              </span>
            )}
            {connection.tlsWarning && (
              // Its TLS does not check the server (SDB-395): the core decided it.
              <span className="tls-mark" role="img" aria-label={tlsWarningText(t, connection.tlsWarning)} title={tlsWarningText(t, connection.tlsWarning)}>
                <Icon name="shieldAlert" />
              </span>
            )}
            {connection.tunnel && (
              <span
                className="tag"
                title={t("tunnel", { name: connection.tunnel })}
              >
                SSH
              </span>
            )}
            {connection.tags.slice(0, VISIBLE_TAGS).map((tag) => (
              <button
                key={tag}
                type="button"
                className="connection-tag"
                aria-label={t("tagFilterHint", { tag })}
                title={t("tagFilterHint", { tag })}
                onClick={() => useApp.getState().toggleExplorerTag(tag)}
              >
                #{tag}
              </button>
            ))}
            {connection.tags.length > VISIBLE_TAGS && (
              <span className="connection-tag-more">+{connection.tags.length - VISIBLE_TAGS}</span>
            )}
          </span>
        )}
        {!isFilterEmpty(filters, "schemas") && (
          <span className="tag" title={t("filteredHint")}>
            {t("filtered")}
          </span>
        )}
      </div>
      {rowNote && (
        <div className={`${rowNote.error ? "error" : "muted"} small row-note`} role={rowNote.error ? "alert" : "status"}>
          {rowNote.text}
        </div>
      )}
      {rowMenu && (
        <ConnectionMenu
          connection={connection}
          x={rowMenu.x}
          y={rowMenu.y}
          connected={schemas !== null}
          actions={{
            newQuery,
            refresh: () => void refreshAll(),
            configureFilters: () => configureFilter(),
            createSchema: actions?.create.includes("schema")
              ? {
                  form: actions.newSchema,
                  open: () => {
                    // A form where the core has one (SDB-698), otherwise the template in a tab.
                    const form = actions.newSchema;
                    if (form === "template") {
                      openCreate(key, session, "schema", "").catch((e: unknown) => setError(errorText(e)));
                    } else {
                      setNewSchema(form);
                    }
                  },
                }
              : undefined,
            backup: backupFamily(connection.engine)
              ? () => openBackup(connection, session, "backup")
              : undefined,
            restore: (() => {
              const family = backupFamily(connection.engine);
              return family && familyRestores(family) ? () => openBackup(connection, session, "restore") : undefined;
            })(),
            // An .sql file is split and run as SQL: not on an engine whose language is not.
            runFile: connection.sql
              ? () => useRunFile.getState().open({ session, connectionName: connection.name })
              : undefined,
            duplicate,
            copy,
            paste: () => {
              onPasteError(null);
              pasteFromClipboard().catch((e: unknown) => onPasteError(errorText(e)));
            },
          }}
          onClose={(restoreFocus) => {
            setRowMenu(null);
            if (restoreFocus) connectionRow.current?.querySelector<HTMLButtonElement>(".twisty")?.focus();
          }}
        />
      )}
      {open && (
        <div className="children">
          {busy && <div className="muted small">{t(schemas ? "refreshing" : "connecting")}</div>}
          {error && <div className="error small">{error}</div>}
          {error && schemas === null && <MissingPlugin engine={connection.engine} />}
          {databases?.kind === "ownOnly" && <div className="muted small row-note">{t("databases.ownOnly", { reason: databases.reason })}</div>}
          {byDatabase && !foldersFirst && databaseNodes}
          {!byDatabase && !foldersFirst && schemaNodes}
          {schemas && serverFolderNodes((folder) => !byDatabase || !inDatabase(folder))}
          {byDatabase && foldersFirst && databaseNodes}
          {!byDatabase && foldersFirst && schemaNodes}
        </div>
      )}
      {account?.action === "privileges" && (
        <PrivilegesDialog session={session} identity={key} target={account.target} databases={databases !== null && databases.kind !== "own" ? databases.databases : null} onClose={() => setAccount(null)} />
      )}
      {account && account.action !== "privileges" && (
        <AccountDialog
          session={session}
          identity={key}
          request={account}
          logins={serverObjects.filter((o) => o.kind === "login" && !o.system).map((o) => o.name)}
          onClose={() => setAccount(null)}
          onDone={() => {
            setAccount(null);
            void refreshAll();
          }}
        />
      )}
      {newSchema && (
        <NewSchemaDialog
          session={session}
          identity={key}
          kind={newSchema}
          onClose={() => setNewSchema(null)}
          onDone={() => {
            setNewSchema(null);
            void refreshAll();
          }}
        />
      )}
      {editingFilters && (
        <ExplorerFilterDialog
          connection={connection}
          filter={editingFilters.filter}
          kind={editingFilters.kind}
          onClose={() => setEditingFilters(null)}
          onSaved={(next) => {
            setEditingFilters(null);
            setFilters(next);
            void refreshAll();
          }}
        />
      )}
    </div>
  );
}

/**
 * One database of a PostgreSQL or SQL Server connection that opens several (ADR-074, SDB-504,
 * ADR-094): its schemas, with their folders (ADR-024), and what belongs to a database
 * (`belongsToDatabase`: PostgreSQL's extensions, SQL Server's users and roles).
 * - Its own database shows what the connection's session read.
 * - Another opens a session of its own when its row is first expanded, never before, through
 *   the core's `open_other_database` (`connectDatabase`), which refuses what ADR-074 refuses. It
 *   closes from its row ("Disconnect") or with the connection's explorer session (the desktop
 *   closes it with that one).
 * - One that has a connection of its own leads to that connection instead of opening.
 * Its nodes take `onDatabase(identity, name)` as their identity: their session and catalog
 * entries are that database's, and a tab opened from them connects to that database.
 */
function DatabaseNode({
  connection,
  identity,
  ownSession,
  database,
  ownSchemaNodes,
  ownObjectNodes,
  generation,
  onRefreshAll,
  filter,
  filters,
  onConfigureFilter,
  onFilterName,
}: {
  connection: ConnectionItem;
  /** The connection's own identity. */
  identity: ConnectionKey;
  /** The connection's explorer session, on its own database. */
  ownSession: string;
  database: ExplorerDatabaseItem;
  /** Its own database's schemas, as the connection's node read them; null for another. */
  ownSchemaNodes: ReactNode;
  /** Its own database's objects outside every schema, as the connection's node shows them (with
   *  their accounts' actions); null for another. */
  ownObjectNodes: ReactNode;
  generation: number;
  onRefreshAll(): void;
  /** The quick filter's text ("" when nothing is filtered here). */
  filter: string;
  /** The connection's patterns (ADR-025): they apply to every database the same. */
  filters: ExplorerFilter | null;
  onConfigureFilter(kind: FilterKind): void;
  onFilterName: FilterName;
}) {
  const { t } = useTranslation("shell");
  const own = database.own;
  const key = useMemo(() => onDatabase(identity, own ? null : database.name), [connectionTag(identity), own, database.name]);
  const session = own ? ownSession : explorerSession(key);
  // Its own database opens with the connection, as its schemas always did.
  const [open, setOpen] = useState(own);
  const [schemas, setSchemas] = useState<SchemaItem[] | null>(null);
  const [objects, setObjects] = useState<ServerObjectItem[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [menu, setMenu] = useContextMenu();
  const showSystem = usePreferences((s) => s.explorer.showSystem);
  const sort = useSortByName();

  async function load() {
    const [all, server] = await Promise.all([
      call(commands.listSchemas(session, filters?.schemas ?? null, usePreferences.getState().explorer.serverSideFilters)),
      call(commands.listServerObjects(session)).catch((): ServerObjectItem[] => []),
    ]);
    setSchemas(all);
    setObjects(server.filter((o) => belongsToDatabase(connection.engine, o.kind)));
  }

  /** Expands the row, opening the database's session the first time. */
  async function expand(): Promise<boolean> {
    setOpen(true);
    if (own) return true;
    if (database.ownedBy || busy) return false;
    if (schemas) return true;
    setBusy(true);
    setError(null);
    try {
      await call(commands.connectDatabase(ownSession, session, database.name));
      await load();
      return true;
    } catch (e) {
      setError(errorText(e));
      return false;
    } finally {
      setBusy(false);
    }
  }

  function disconnect() {
    void call(commands.disconnect(session)).catch(() => undefined);
    setSchemas(null);
    setObjects([]);
    setOpen(false);
  }

  /** A new query connected to this database. */
  async function newQuery() {
    if (own) {
      newQueryOnConnection(identity);
      return;
    }
    if (!(await expand())) return;
    const tab = useApp.getState().addTab(identity);
    connectTabFromExplorer(tab, session);
  }

  // Asked to show something of this database (a bookmark, SDB-505): its row opens, connecting
  // first when the reveal says the user asked for it; its schema rows then show the object.
  const reveal = useApp((s) => s.explorerReveal);
  useEffect(() => {
    if (own || database.ownedBy || !reveal || !sameConnection(reveal.connection, identity) || databaseOf(reveal.connection) !== database.name) return;
    if (schemas !== null) setOpen(true);
    else if (reveal.connect) void expand();
  }, [reveal, own, connectionTag(identity), database.name, schemas]);
  // "Refresh all schemas" on the connection reads an opened database again too.
  useOnChange(generation, () => {
    if (!own && schemas) void load().catch((e: unknown) => setError(errorText(e)));
  });
  // Its session was lost or closed for being idle (ADR-029): the row collapses and says why;
  // expanding it again opens a new one, nothing else does.
  useEffect(() => {
    if (own) return;
    const closed = (event: Event) => {
      const detail = (event as CustomEvent<ExplorerSessionClosed>).detail;
      if (!sameConnection(detail.connection, identity) || databaseOf(detail.connection) !== database.name) return;
      setSchemas(null);
      setObjects([]);
      setOpen(false);
      setError(detail.idleSeconds != null ? t("idleClosed", { minutes: Math.max(1, Math.round(detail.idleSeconds / 60)) }) : null);
    };
    window.addEventListener(EXPLORER_SESSION_CLOSED_EVENT, closed);
    return () => window.removeEventListener(EXPLORER_SESSION_CLOSED_EVENT, closed);
  }, [own, connectionTag(identity), database.name, t]);

  const owner = database.ownedBy;
  const shownObjects = sort(objects.filter((o) => (showSystem || !o.system) && matchesFilter(o.name, filter)), (o) => o.name);
  const schemaNodes = own
    ? ownSchemaNodes
    : schemas && sort(schemas.filter((s) => showSystem || !s.system), (s) => s.name).map((s) => (
      <SchemaNode
        key={s.name}
        session={session}
        identity={key}
        schema={s.name}
        generation={generation}
        onRefreshAll={onRefreshAll}
        filter={filter}
        objectFilter={filters?.objects ?? null}
        columnFilter={filters?.columns ?? null}
        onConfigureFilter={onConfigureFilter}
        onFilterName={onFilterName}
      />
    ));
  const label = own ? t("databases.own", { name: database.name }) : database.name;
  return (
    <div className="node database-node">
      <div
        // A database with a connection of its own has no children here: it lines up as a leaf.
        className={`row database-row${owner ? " leaf-row" : ""}`}
        tabIndex={-1}
        onContextMenu={(e) => {
          e.preventDefault();
          if (!owner) setMenu({ x: e.clientX, y: e.clientY });
        }}
        onDoubleClick={(e) => {
          if (!owner && !(e.target as Element).closest("button")) void newQuery();
        }}
        onKeyDown={(e) => {
          if (owner) return;
          if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey)) {
            e.preventDefault();
            const rect = e.currentTarget.getBoundingClientRect();
            setMenu({ x: rect.left + 24, y: rect.bottom });
          }
        }}
      >
        {!owner && (
          <button
            className="twisty"
            onClick={() => void (open ? setOpen(false) : expand())}
            aria-expanded={open}
            aria-label={t("databases.toggle", { name: database.name })}
            title={t("databases.toggle", { name: database.name })}
          >
            <Icon name={open ? "chevronDown" : "chevronRight"} />
          </button>
        )}
        <Icon name="database" />
        <span className="label" title={owner ? t("databases.ownedHint", { name: database.name, connection: owner.name }) : label}>{label}</span>
        {owner && (
          <button
            type="button"
            className="link small"
            title={t("databases.ownedHint", { name: database.name, connection: owner.name })}
            onClick={() => {
              useApp.getState().setSidebarSection("connections");
              useApp.getState().revealInExplorer({ connection: owner.connection });
            }}
          >
            {t("databases.openOwner", { connection: owner.name })}
          </button>
        )}
      </div>
      {menu && (
        <ObjectMenu at={menu} label={t("databases.menu", { name: database.name })}>
          <button type="button" role="menuitem" autoFocus onClick={() => { setMenu(null); void newQuery(); }}>{t("newQuery")}</button>
          {/* Backup and restore of this database, through the connection's route (SDB-506). */}
          {backupFamily(connection.engine) && (
            <button type="button" role="menuitem" onClick={() => { setMenu(null); void (async () => { if (await expand()) openBackup(connection, session, "backup", own ? null : database.name); })(); }}>{t("editor:backup.menu")}</button>
          )}
          {(() => {
            const family = backupFamily(connection.engine);
            return family && familyRestores(family) ? (
              <button type="button" role="menuitem" onClick={() => { setMenu(null); void (async () => { if (await expand()) openBackup(connection, session, "restore", own ? null : database.name); })(); }}>{t("editor:restoreDb.menu")}</button>
            ) : null;
          })()}
          {!own && schemas && (
            <button type="button" role="menuitem" onClick={() => { setMenu(null); disconnect(); }}>{t("databases.disconnect")}</button>
          )}
        </ObjectMenu>
      )}
      {open && !owner && (
        <div className="children">
          {busy && <div className="muted small">{t("connecting")}</div>}
          {error && <div className="error small" role="alert">{error}</div>}
          {own ? ownObjectNodes : <DatabaseObjectFolders objects={shownObjects} filter={filter} />}
          {schemaNodes}
        </div>
      )}
      {!open && error && <div className="error small row-note" role="alert">{error}</div>}
    </div>
  );
}

/** An object outside every schema whose kind the core says may have a definition (a
 *  Materialize cluster, ADR-082): double-click, Enter or its menu opens it in a new tab. */
function ServerObjectRow({ identity, session, object }: {
  identity: ConnectionKey;
  session: string;
  object: ServerObjectItem;
}) {
  const { t } = useTranslation("shell");
  const [menu, setMenu] = useContextMenu();
  const [error, setError] = useState<string | null>(null);
  const openDefinition = () => {
    setMenu(null);
    setError(null);
    void openServerObjectDefinition(identity, session, object).catch((e: unknown) => setError(errorText(e)));
  };
  return (
    <div className="node">
      <div
        className="row leaf-row"
        onDoubleClick={openDefinition}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        title={object.detail ?? t("definitionHint")}
        role="button"
        tabIndex={0}
        aria-label={t("openObject", { name: object.name })}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            openDefinition();
          }
        }}
      >
        <TreeIcon kind="folder" />
        <span className="label">{object.name}</span>
        {object.detail && <span className="muted small">{object.detail}</span>}
      </div>
      {menu && (
        <ObjectMenu at={menu}>
          <button role="menuitem" data-action="openDefinition" onClick={openDefinition}>
            {t("openDefinition")}
          </button>
        </ObjectMenu>
      )}
      {error && <div className="row-note error small" role="alert">{error}</div>}
    </div>
  );
}

function SchemaNode({
  session,
  identity,
  schema,
  generation,
  onRefreshAll,
  filter,
  objectFilter,
  columnFilter,
  onConfigureFilter,
  onFilterName,
}: {
  session: string;
  identity: ConnectionKey;
  schema: string;
  /** Changes when the connection refreshes all its schemas. */
  generation: number;
  onRefreshAll(): void;
  /** The quick filter's text ("" when nothing is filtered here). */
  filter: string;
  /** The connection's object and column patterns (ADR-025), null before they are read. */
  objectFilter: NameFilter | null;
  columnFilter: NameFilter | null;
  onConfigureFilter(kind: FilterKind): void;
  onFilterName: FilterName;
}) {
  const { t, i18n } = useTranslation("shell");
  const [open, setOpen] = useState(false);
  const [objects, setObjects] = useState<ObjectItem[] | null>(null);
  const [others, setOthers] = useState<SchemaObjectItem[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [menu, setMenu] = useContextMenu();
  /** The maintenance action whose dialog is open (SDB-392). */
  const [maintaining, setMaintaining] = useState<MaintenanceKindItem | null>(null);
  /** Why "Compare schemas…" is unavailable here, from the core, read as the menu opens
   *  (ADR-070): shown disabled with the reason, never hidden. */
  const [compareUnavailable, setCompareUnavailable] = useState<string | null>(null);
  useEffect(() => {
    if (!menu) return;
    let current = true;
    call(commands.schemaCompareSupport(session))
      .then((reason) => {
        if (current) setCompareUnavailable(reason);
      })
      .catch((e: unknown) => {
        if (current) setCompareUnavailable(errorText(e));
      });
    return () => { current = false; };
  }, [menu, session]);
  const engine = useApp((s) => listedConnection(s.connections, identity)?.engine ?? "");
  /** Bumped by "Refresh schema": the tables already described read their details again. */
  const [refreshed, setRefreshed] = useState(0);
  const sort = useSortByName();
  const actions = useObjectActions(session);
  /** Whether its engine is queried with SQL: importing and the ER diagram write and read SQL
   *  (ADR-056). */
  const sql = useApp((s) => listedConnection(s.connections, identity)?.sql ?? true);
  /** Redis's "collections" are its keys (ADR-056). */
  const keys = useApp((s) => listedConnection(s.connections, identity)?.engine === "redis");
  /** The editor tab "Set as the editor's schema" applies to (`explorerActions.ts`). */
  const editorTab = useApp(() => schemaEditorTab(identity));
  /** A menu item's action, shared with the palette (`explorerActions.ts`): a failure is shown
   *  under the row. */
  const act = (action: () => unknown) => {
    setMenu(null);
    setError(null);
    void Promise.resolve()
      .then(action)
      .catch((e: unknown) => setError(errorText(e)));
  };

  async function load() {
    setError(null);
    try {
      // Without its functions or triggers the schema still shows its tables.
      const [relations, rest] = await Promise.all([
        call(commands.listObjects(session, schema, objectFilter, serverSide())),
        call(commands.listSchemaObjects(session, schema, objectFilter, serverSide())).catch((e: unknown) => {
          setError(errorText(e));
          return [];
        }),
      ]);
      setOthers(rest);
      setObjects(relations);
      // The command palette lists what the tree has read (SDB-18).
      useCatalog.getState().publish({ connection: identity, schema, relations, others: rest, filter: objectFilter });
    } catch (e) {
      setError(errorText(e));
    }
  }
  // Keyed by the tag: a new object with the same folder and id is the same connection.
  const tag = connectionTag(identity);
  useEffect(() => () => useCatalog.getState().forget(identity, schema), [tag, schema]);

  async function toggle() {
    setOpen(!open);
    if (open || objects) return;
    await load();
  }

  /** Read again what was loaded: now if the schema is open, when it is opened otherwise. */
  function reload() {
    if (!objects) return;
    if (open) void load();
    else {
      setObjects(null);
      useCatalog.getState().forget(identity, schema);
    }
  }

  function refresh() {
    setMenu(null);
    reload();
    setRefreshed((n) => n + 1);
    schemasRefreshed(identity);
  }

  useOnChange(generation, reload);
  const childGeneration = `${generation}.${refreshed}`;

  const reveal = useApp((s) => s.explorerReveal);
  const revealHere = reveal !== null && connectionTag(reveal.connection) === connectionTag(identity) && reveal.schema === schema;
  const { row: schemaRow, revealed: schemaRevealed } = useRevealedRow(
    (r) => connectionTag(r.connection) === connectionTag(identity) && r.schema === schema && r.name === undefined,
  );
  useEffect(() => {
    if (!revealHere || !reveal) return;
    if (!open) setOpen(true);
    if (objects === null) {
      void load();
      return;
    }
    // Not here (filtered out, or gone): nothing more to show.
    if (reveal.name !== undefined && !objects.some((o) => o.name === reveal.name) && !others.some((o) => o.name === reveal.name)) {
      useApp.getState().revealDone(reveal.nonce);
    }
    // Only when asked, and once the objects are read.
  }, [reveal?.nonce, revealHere, objects]);
  /** The folder holding the object to show, which opens. */
  const revealFolder =
    revealHere && reveal?.name !== undefined && objects
      ? (() => {
          const relation = objects.find((o) => o.name === reveal.name);
          if (relation) return relationFolder(relation.kind);
          const other = others.find((o) => o.name === reveal.name);
          return other ? schemaObjectFolder(other.kind) : undefined;
        })()
      : undefined;

  // A schema whose name matches the quick filter shows everything in it; otherwise only what
  // matches, and it is hidden if it is closed and nothing loaded in it matches.
  const inner = matchesFilter(schema, filter) ? "" : filter;
  const triggersByTable = new Map<string, SchemaObjectItem[]>();
  for (const item of others) {
    if (item.kind !== "trigger" || item.detail === null) continue;
    const group = triggersByTable.get(item.detail) ?? [];
    group.push(item);
    triggersByTable.set(item.detail, group);
  }
  const anyMatch =
    objects !== null &&
    (objects.some((o) => matchesFilter(o.name, inner)) || others.some((o) => matchesFilter(o.name, inner)));
  if (inner !== "" && !open && !anyMatch) return null;

  return (
    <div
      className="node"
      onKeyDown={(e) => {
        if (isRefreshKey(e)) refresh();
      }}
    >
      <div
        ref={schemaRow}
        className={`row${schemaRevealed}`}
        onClick={(e) => { if (e.detail === 1) void toggle(); }}
        onDoubleClick={() => {
          const database = explorerDatabase(identity, schema);
          if (!database) return;
          const tab = useApp.getState().addTab(identity);
          connectTabFromExplorer(tab, session, database);
        }}
        role="button"
        tabIndex={0}
        aria-expanded={open}
        aria-label={t("toggleSchema", { name: schema })}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        onKeyDown={(e) => {
          if (handleCopyKey(e, session, () => [{ schema: "", names: [schema] }], setError)) return;
          if (isDropKey(e)) {
            if (actions?.dropSchemas) act(() => dropSchema(identity, session, schema, onRefreshAll));
            return;
          }
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            void toggle();
          }
        }}
      >
        <span className="twisty"><Icon name={open ? "chevronDown" : "chevronRight"} /></span>
        <TreeIcon kind="folder" />
        <span className="label">{schema}</span>
        <BookmarkStar bookmark={{ connection: identity, schema, name: "", kind: "schema", detail: "" }} />
        {objects && (
          <span className="muted small">
            {(objects.length + others.length).toLocaleString(i18n.language)}
          </span>
        )}
      </div>
      {menu && (
        <ObjectMenu at={menu}>
          <CopyMenuItems
            session={session}
            paths={[{ schema: "", names: [schema] }]}
            close={() => setMenu(null)}
            onError={setError}
          />
          <BookmarkMenuItem bookmark={schemaBookmark(identity, schema)} close={() => setMenu(null)} onError={setError} />
          {actions?.activeSchema && (
            <button
              role="menuitem"
              data-action="setActiveSchema"
              disabled={editorTab === null}
              title={editorTab === null ? t("activeSchemaHint") : undefined}
              onClick={() => act(() => editorTab && setEditorSchema(editorTab, schema))}
            >
              {t("setActiveSchema")}
            </button>
          )}
          <hr />
          <ShortcutMenuItem action="refresh" label={t("refreshSchema")} shortcut={EXPLORER_SHORTCUTS.refresh} onClick={refresh} />
          <button role="menuitem" data-action="refreshAll" onClick={() => act(onRefreshAll)}>
            {t("refreshAllSchemas")}
          </button>
          <FilterMenuItems kind="schemas" names={[schema]} onFilterName={onFilterName} close={() => setMenu(null)} />
          {sql && (
            <>
              <hr />
              {actions?.importRows !== false && (
                <button role="menuitem" data-action="importNewTable" onClick={() => act(() => importIntoNewTable(identity, session, schema))}>
                  {t("importNewTable")}
                </button>
              )}
              <button role="menuitem" data-action="erDiagram" onClick={() => act(() => openSchemaDiagram(identity, session, schema, objectFilter))}>
                {t("diagram.menuSchema")}
              </button>
              <button
                role="menuitem"
                data-action="compareSchemas"
                disabled={compareUnavailable !== null}
                title={compareUnavailable ?? undefined}
                onClick={() => act(() => compareSchemas(identity, schema))}
              >
                {t("compare.menu")}
              </button>
            </>
          )}
          {schemaCreateKinds(actions).length > 0 && <hr />}
          {schemaCreateKinds(actions).map((kind) => (
            <button key={kind} role="menuitem" data-action={`create:${kind}`} onClick={() => act(() => createInSchema(identity, session, schema, kind, refresh))}>
              {t(`create.${kind}`)}
            </button>
          ))}
          <MaintenanceMenu
            session={session}
            target={{ kind: "schema", name: schema }}
            onPick={(kind) => {
              setMenu(null);
              setMaintaining(kind);
            }}
          />
          {actions?.dropSchemas && (
            <>
              <hr />
              <DropMenuItem onClick={() => act(() => dropSchema(identity, session, schema, onRefreshAll))} />
            </>
          )}
        </ObjectMenu>
      )}
      {maintaining && (
        <MaintenanceDialog
          session={session}
          identity={identity}
          engine={engine}
          schema={schema}
          name={schema}
          target={{ kind: "schema", name: schema }}
          kind={maintaining}
          onClose={() => setMaintaining(null)}
        />
      )}
      {open && (
        <div className="children">
          {error && <div className="error small">{error}</div>}
          {objects &&
            SCHEMA_FOLDERS.map((folder) => {
              const relations = sort(
                objects.filter((o) => relationFolder(o.kind) === folder && matchesFilter(o.name, inner)),
                (o) => o.name,
              );
              const rest = sort(
                others.filter((o) => schemaObjectFolder(o.kind) === folder && matchesFilter(o.name, inner)),
                (o) => o.name,
              );
              const count = relations.length + rest.length;
              return (
                count > 0 && (
                  <Folder
                    key={folder}
                    label={folder === "collections" && keys ? t("folders.keys") : t(`folders.${folder}`)}
                    count={count}
                    forceOpen={inner !== ""}
                    filtered={!!objectFilter && (objectFilter.include.length > 0 || objectFilter.exclude.length > 0)}
                    onConfigureFilter={() => onConfigureFilter("objects")}
                    reveal={revealFolder === folder ? reveal?.nonce : undefined}
                    create={(() => {
                      const kind = CREATE_FOLDERS[folder];
                      return kind && actions?.create.includes(kind)
                        ? {
                            label: t(`create.${kind}`),
                            run: () => act(() => createInSchema(identity, session, schema, kind, refresh)),
                          }
                        : undefined;
                    })()}
                  >
                    {/* An engine whose language is not SQL opens its tables too with its own
                        statement (ADR-056): the table data tab and the object actions write SQL. */}
                    {relations.filter((o) => o.kind === "collection" || !sql).map((o) => (
                      <CollectionNode key={o.name} session={session} identity={identity} object={o} />
                    ))}
                    {relations.filter((o) => o.kind !== "collection" && sql).map((o) => (
                      <ObjectNode
                        key={o.name}
                        session={session}
                        identity={identity}
                        object={o}
                        triggers={triggersByTable.get(o.name) ?? []}
                        onSchemaChanged={refresh}
                        generation={childGeneration}
                        columnFilter={columnFilter}
                        onConfigureFilter={onConfigureFilter}
                        onFilterName={onFilterName}
                      />
                    ))}
                    {rest.map((o) => (
                      <SchemaObjectNode
                        key={`${o.kind}:${o.name}:${o.detail ?? ""}`}
                        session={session}
                        identity={identity}
                        object={o}
                        onSchemaChanged={refresh}
                        onFilterName={onFilterName}
                      />
                    ))}
                  </Folder>
                )
              );
            })}
        </div>
      )}
    </div>
  );
}

function ObjectNode({
  session,
  identity,
  object,
  triggers,
  onSchemaChanged,
  generation,
  columnFilter,
  onConfigureFilter,
  onFilterName,
}: {
  session: string;
  identity: ConnectionKey;
  object: ObjectItem;
  triggers: SchemaObjectItem[];
  /** After it was renamed or dropped: its schema reads its objects again. */
  onSchemaChanged(): void;
  /** Changes when its schema (or the whole connection) is refreshed. */
  generation: string;
  /** The connection's column patterns (ADR-025). */
  columnFilter: NameFilter | null;
  onConfigureFilter(kind: FilterKind): void;
  onFilterName: FilterName;
}) {
  const { t, i18n } = useTranslation("shell");
  const [open, setOpen] = useState(false);
  const [details, setDetails] = useState<TableDetails | null>(null);
  /** Foreign keys of other tables that point to this one; none when they cannot be read. */
  const [references, setReferences] = useState<TableKeyItem[]>([]);
  /** How the table is partitioned, when it is and the engine tells (SDB-393). */
  const [partitions, setPartitions] = useState<PartitioningItem | null>(null);
  const [loadingDetails, setLoadingDetails] = useState(false);
  const [menu, setMenu] = useContextMenu();
  const sort = useSortByName();
  /** Exact count asked from the menu ("counting" while it runs). */
  const [count, setCount] = useState<number | "counting" | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** The maintenance action whose dialog is open (SDB-392). */
  const [maintaining, setMaintaining] = useState<MaintenanceKindItem | null>(null);
  const engine = useApp((s) => listedConnection(s.connections, identity)?.engine ?? "");
  /** Runs one of the shared actions (`explorerActions.ts`) from this row's menu: closes it, and
   *  says what went wrong under the row. */
  const act = (action: () => unknown) => {
    setMenu(null);
    setError(null);
    void Promise.resolve()
      .then(action)
      .catch((e: unknown) => setError(errorText(e)));
  };
  const rename = () => renameRelation(identity, session, object, onSchemaChanged);
  const drop = () => dropRelation(identity, session, object, onSchemaChanged);
  const openDetails = (kind: TableDetailKind) => {
    const app = useApp.getState();
    const existing = app.tabs.some((tab) => tabOnConnection(tab, identity) && tab.tableDetails?.schema === object.schema && tab.tableDetails.name === object.name && tab.tableDetails.kind === kind);
    const tab = app.addTableDetailsTab(identity, object.schema, object.name, kind);
    if (!existing) {
      connectTabFromExplorer(tab, session, explorerDatabase(identity, object.schema));
    }
  };
  const actions = useObjectActions(session);
  const { row: objectRow, revealed: objectRevealed } = useRevealedRow(
    (r) => connectionTag(r.connection) === connectionTag(identity) && r.schema === object.schema && r.name === object.name,
  );
  /** Columns chosen with Ctrl+click, in the order chosen: a new index takes them so. */
  const [chosenColumns, setChosenColumns] = useState<string[]>([]);
  const chooseColumn = (name: string, add: boolean) =>
    setChosenColumns((list) => (!add ? [] : list.includes(name) ? list.filter((n) => n !== name) : [...list, name]));

  async function loadDetails() {
    setLoadingDetails(true);
    setError(null);
    try {
      const tableLike = object.kind === "table" || object.kind === "partitioned_table";
      const [described, referencing, partitioning] = await Promise.all([
        call(commands.describeTable(session, object.schema, object.name, columnFilter)),
        call(commands.referencingKeys(session, object.schema, object.name)).catch((): TableKeyItem[] => []),
        // Extra: a table whose partitions cannot be read still shows the rest.
        tableLike ? call(commands.tablePartitions(session, object.schema, object.name)).catch(() => null) : Promise.resolve(null),
      ]);
      setDetails(described);
      setReferences(referencing);
      setPartitions(partitioning);
    } catch (e) {
      setDetails(null);
      setError(errorText(e));
    } finally {
      setLoadingDetails(false);
    }
  }

  async function toggle() {
    setOpen(!open);
    if (open || details) return;
    await loadDetails();
  }

  /** Columns, keys and indexes read again (now if open), and the exact count forgotten. */
  function reloadDetails() {
    setMenu(null);
    setCount(null);
    if (open) void loadDetails();
    else setDetails(null);
  }
  function refresh() {
    reloadDetails();
    schemasRefreshed(identity);
  }
  useOnChange(generation, reloadDetails);

  /** Tables and views chosen with Ctrl+click in this session, this one among them or not. */
  const selection = useApp((s) => s.explorerSelection).filter((o) => o.session === session);
  const chosen = selection.some((o) => o.schema === object.schema && o.name === object.name);
  /** A SELECT joining the chosen tables on their foreign keys. */
  const openJoin = (inner: boolean) =>
    act(async () => openGeneratedSql(await call(commands.joinSql(session, selection.map((o) => ({ schema: o.schema, name: o.name })), inner))));
  /** Pages of the table in a table data tab (double-click or "View rows"). */
  const preview = () => act(() => openRelationRows(identity, session, object));
  async function countRows() {
    setMenu(null);
    setError(null);
    setCount("counting");
    try {
      setCount(
        await call(commands.countRows(session, object.schema, object.name)),
      );
    } catch (e) {
      setCount(null);
      setError(e instanceof Error ? e.message : String(e));
    }
  }
  const view = object.kind.includes("view");
  const canRename = canRenameRelation(object, actions);
  // The engine's list of statements, asked once the menu opens; until it answers, what every
  // engine has (`relationTemplates`).
  const [, setTemplatesKnown] = useState(false);
  useEffect(() => {
    if (!menu || view) return;
    let current = true;
    void templatesOf(session)
      .then(() => {
        if (current) setTemplatesKnown(true);
      })
      .catch(() => undefined);
    return () => {
      current = false;
    };
  }, [menu, view, session]);
  const templates = relationTemplates(session, object);
  const bookmark = relationBookmark(identity, object);
  /** What "Copy" takes: every table chosen with Ctrl+click, or this one. */
  const copyPaths: ObjectPathItem[] = (chosen ? selection : [object]).map((o) => ({ schema: o.schema, names: [o.name] }));
  const rowCount = typeof count === "number" ? count : count === null ? object.estimatedRows : null;
  const countDescription = rowCount == null ? undefined : `${t(typeof count === "number" ? "sql.exactCount" : "sql.estimate")}: ${rowCount.toLocaleString(i18n.language)}`;
  return (
    <div
      className="node"
      onKeyDown={(e) => {
        if (isRefreshKey(e)) refresh();
      }}
    >
      <div
        ref={objectRow}
        className={`row${chosen ? " selected" : ""}${objectRevealed}`}
        aria-selected={chosen}
        onClick={(e) => {
          if (e.ctrlKey || e.metaKey) {
            useApp.getState().toggleExplorerSelection({ session, schema: object.schema, name: object.name });
            return;
          }
          useApp.getState().clearExplorerSelection();
        }}
        onDoubleClick={preview}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        title={object.comment ?? t("viewRowsHint")}
        role="button"
        tabIndex={0}
        aria-expanded={open}
        aria-label={t("toggleObject", { name: object.name })}
        aria-description={countDescription}
        onKeyDown={(e) => {
          if (handleCopyKey(e, session, () => copyPaths, setError)) return;
          if (isRenameKey(e)) {
            if (canRename) rename();
            return;
          }
          if (isDropKey(e)) {
            drop();
            return;
          }
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            void toggle();
          }
        }}
      >
        <span
          className="twisty"
          aria-hidden="true"
          onClick={(e) => {
            e.stopPropagation();
            void toggle();
          }}
          onDoubleClick={(e) => e.stopPropagation()}
        >
          <Icon name={open ? "chevronDown" : "chevronRight"} />
        </span>
        <span title={t(`kinds.${object.kind}`)}><TreeIcon kind={view ? "view" : "table"} /></span>
        <span className="label">{object.name}</span>
        <BookmarkStar bookmark={bookmark} />
        {count === "counting" ? (
          <span className="muted small">{t("sql.counting")}</span>
        ) : count != null ? (
          <span className="small" title={countDescription}>
            {compactCount(count, i18n.language)}
          </span>
        ) : (
          object.estimatedRows != null && (
            <span className="muted small" title={countDescription}>
              ~{compactCount(object.estimatedRows, i18n.language)}
            </span>
          )
        )}
      </div>
      {menu && (
        <ObjectMenu at={menu} className="explorer-relation-menu">
          {/* Each item's `data-action` is the id of the same action in the command palette
              (`relationActions` in commands.ts); scripts/commands.test.mjs compares them. */}
          <button role="menuitem" data-action="openData" onClick={preview}>
            {t("sql.preview")}
          </button>
          <button role="menuitem" data-action="openAsSql" onClick={() => act(() => openRelationSql(identity, session, object, "preview", true))}>
            {t("sql.openAsSql")}
          </button>
          <button role="menuitem" data-action="countRows" onClick={() => void countRows()}>
            {t("sql.count")}
          </button>
          <button
            role="menuitem"
            data-action="export"
            onClick={() => act(() => exportRelations(identity, session, (chosen ? selection : [object]).map((o) => ({ schema: o.schema, name: o.name }))))}
          >
            {chosen && selection.length > 1
              ? t("exportTables", { count: selection.length, formattedCount: selection.length.toLocaleString(i18n.language) })
              : t("exportTable")}
          </button>
          {/* The core says whether this connection loads rows: never on an engine read as standard SQL (ADR-079). */}
          {!view && actions?.importRows !== false && (
            <button role="menuitem" data-action="import" onClick={() => act(() => importIntoTable(identity, session, object))}>
              {t("importData")}
            </button>
          )}
          <button role="menuitem" data-action="copyToConnection" onClick={() => act(() => copyToConnection(identity, session, object))}>
            {t("copyToConnection")}
          </button>
          {!view && (
            <button
              role="menuitem"
              data-action="erDiagram"
              onClick={() =>
                act(() =>
                  openRelationDiagram(identity, session, object, chosen && selection.length > 1 ? selection.map((o) => ({ schema: o.schema, name: o.name })) : null),
                )
              }
            >
              {chosen && selection.length > 1
                ? t("diagram.menuTables", { count: selection.length, formattedCount: selection.length.toLocaleString(i18n.language) })
                : t("diagram.menuFocus")}
            </button>
          )}
          {object.kind === "view" && (
            <button role="menuitem" data-action="editSource" onClick={() => act(() => editViewSource(identity, session, object))}>
              {t("editSource")}
            </button>
          )}
          <ShortcutMenuItem action="refresh" label={t("refresh")} shortcut={EXPLORER_SHORTCUTS.refresh} onClick={refresh} />
          <hr />
          <CopyMenuItems session={session} paths={copyPaths} close={() => setMenu(null)} onError={setError} />
          <BookmarkMenuItem bookmark={bookmark} close={() => setMenu(null)} onError={setError} />
          {isPlainTable(object) && (
            <button role="menuitem" data-action="duplicate" onClick={() => act(() => duplicateTable(identity, session, object))}>
              {t("duplicate.menu")}
            </button>
          )}
          {canRename && <ShortcutMenuItem action="rename" label={t("objectChange.renameMenu")} shortcut={EXPLORER_SHORTCUTS.rename} onClick={() => act(rename)} />}
          <FilterMenuItems
            kind="objects"
            names={chosen ? selection.map((o) => o.name) : [object.name]}
            onFilterName={onFilterName}
            close={() => setMenu(null)}
          />
          <hr />
          <GenerateMenu>
            {chosen && selection.length > 1 && (
              <>
                <button role="menuitem" data-action="join" onClick={() => openJoin(false)}>
                  {t("sql.join", { count: selection.length.toLocaleString(i18n.language) })}
                </button>
                <button role="menuitem" data-action="innerJoin" onClick={() => openJoin(true)}>
                  {t("sql.innerJoin", { count: selection.length.toLocaleString(i18n.language) })}
                </button>
              </>
            )}
            <button role="menuitem" data-action="generateDdl" onClick={() => act(() => openRelationDdl(session, object))}>
              {t("generateDdl")}
            </button>
            {templates.map((template) => (
              <button
                key={template}
                role="menuitem"
                data-action={`generate:${template}`}
                onClick={() => act(() => openRelationSql(identity, session, object, template))}
              >
                {t(`sql.${template}`)}
              </button>
            ))}
          </GenerateMenu>
          <MaintenanceMenu
            session={session}
            target={{ kind: "relation", schema: object.schema, name: object.name, relation: object.kind }}
            onPick={(kind) => {
              setMenu(null);
              setMaintaining(kind);
            }}
          />
          <hr />
          <DropMenuItem onClick={() => act(drop)} />
        </ObjectMenu>
      )}
      {error && (
        <p className="error small" role="alert">
          {error}
        </p>
      )}
      {open && loadingDetails && <div className="children muted small" role="status">{t("loadingDetails")}</div>}
      {maintaining && (
        <MaintenanceDialog
          session={session}
          identity={identity}
          engine={engine}
          schema={object.schema}
          name={object.name}
          target={{ kind: "relation", schema: object.schema, name: object.name, relation: object.kind }}
          kind={maintaining}
          onClose={() => setMaintaining(null)}
        />
      )}
      {open && details && (
        <div className="children">
          <Folder
            label={t("folders.columns")}
            count={details.columns.length}
            icon="columns"
            onOpenView={() => openDetails("columns")}
            initiallyOpen
            filtered={!!columnFilter && (columnFilter.include.length > 0 || columnFilter.exclude.length > 0)}
            onConfigureFilter={() => onConfigureFilter("columns")}
          >
            {details.columns.map((c) => (
              <ColumnRow
                key={c.name}
                session={session}
                identity={identity}
                schema={object.schema}
                table={object.name}
                onTableChanged={refresh}
                column={c}
                chosenColumns={chosenColumns}
                onChoose={(add) => chooseColumn(c.name, add)}
                hasPrimaryKey={details.primaryKey.length > 0}
                primary={details.primaryKey.includes(c.name)}
                onFilterName={onFilterName}
              />
            ))}
          </Folder>
          <Folder label={t("folders.constraints")} count={details.constraints.length} icon="constraints" onOpenView={() => openDetails("constraints")}>
            {sort(details.constraints, (c) => c.name ?? "").map((c, i) => (
              <LeafRow
                key={c.name ?? `${c.kind}:${i}`}
                session={session}
                identity={identity}
                schema={object.schema}
                label={c.name ?? t(`constraintKinds.${c.kind}`)}
                detail={c.definition}
                icon="constraints"
                target={
                  c.name != null && actions?.dropConstraints
                    ? { kind: "constraint", schema: object.schema, table: object.name, name: c.name, constraint: c.kind }
                    : null
                }
                onChanged={refresh}
              />
            ))}
          </Folder>
          <Folder label={t("folders.foreignKeys")} count={details.foreignKeys.length} icon="foreignKeys" onOpenView={() => openDetails("foreignKeys")}>
            {sort(details.foreignKeys, (fk) => fk.name).map((fk) => {
              const target = `(${fk.columns.join(", ")}) → ${fk.referencedSchema === object.schema ? "" : `${fk.referencedSchema}.`}${fk.referencedTable} (${fk.referencedColumns.join(", ")})`;
              return (
                <LeafRow
                  key={fk.name}
                  session={session}
                  identity={identity}
                  schema={object.schema}
                  label={fk.name}
                  detail={target}
                  icon="foreignKeys"
                  target={
                    actions?.dropConstraints
                      ? { kind: "foreignKey", schema: object.schema, table: object.name, name: fk.name }
                      : null
                  }
                  onChanged={refresh}
                />
              );
            })}
          </Folder>
          <Folder label={t("folders.references")} count={references.length} icon="foreignKeys" onOpenView={() => openDetails("references")}>
            {sort(references, (key) => `${key.table}.${key.name}`).map((key) => (
              <LeafRow
                key={`${key.schema}.${key.table}:${key.name}`}
                session={session}
                identity={identity}
                schema={object.schema}
                label={key.schema === object.schema ? key.table : `${key.schema}.${key.table}`}
                detail={`${key.name}: (${key.otherColumns.join(", ")}) → (${key.columns.join(", ")})`}
                icon="foreignKeys"
                target={null}
                onChanged={refresh}
              />
            ))}
          </Folder>
          <Folder label={t("folders.indexes")} count={details.indexes.length} icon="indexes" onOpenView={() => openDetails("indexes")}>
            {sort(details.indexes, (index) => index.name).map((index) => (
              <IndexNode
                key={index.name}
                session={session}
                identity={identity}
                schema={object.schema}
                table={object.name}
                index={index}
                onTableChanged={refresh}
              />
            ))}
          </Folder>
          <Folder label={t("folders.triggers")} count={triggers.length} icon="triggers" onOpenView={() => openDetails("triggers")}>
            {sort(triggers, (trigger) => trigger.name).map((trigger) => (
              <SchemaObjectNode
                key={`${trigger.name}:${trigger.detail ?? ""}`}
                session={session}
                identity={identity}
                object={trigger}
                onSchemaChanged={onSchemaChanged}
                onFilterName={onFilterName}
              />
            ))}
          </Folder>
          {(partitions || object.kind === "partitioned_table") && (
            <Folder label={t("folders.partitions")} count={partitions?.partitions.length} icon="partitions" onOpenView={() => openDetails("partitions")}>
              {(partitions?.partitions ?? []).map((partition) => (
                <LeafRow
                  key={`${partition.schema}.${partition.name}`}
                  session={session}
                  identity={identity}
                  schema={object.schema}
                  label={partition.schema === object.schema ? partition.name : `${partition.schema}.${partition.name}`}
                  detail={partition.bound ?? t("tableDetails.defaultPartition")}
                  icon="table"
                  target={null}
                  onChanged={refresh}
                />
              ))}
            </Folder>
          )}
          <DetailRow label={t("folders.properties")} icon="properties" onOpen={() => openDetails("properties")} />
          <DetailRow label={t("folders.dependencies")} icon="dependencies" onOpen={() => openDetails("dependencies")} />
        </div>
      )}
    </div>
  );
}

/** A column of a table: its menu can hide it, or show only it (ADR-025). */
function ColumnRow({
  session,
  identity,
  schema,
  table,
  onTableChanged,
  column,
  chosenColumns,
  onChoose,
  hasPrimaryKey,
  primary,
  onFilterName,
}: {
  session: string;
  identity: ConnectionKey;
  schema: string;
  table: string;
  /** After a column was renamed or dropped: the table reads its columns again. */
  onTableChanged(): void;
  column: TableDetails["columns"][number];
  /** The table's columns chosen with Ctrl+click, in order. */
  chosenColumns: string[];
  /** Ctrl+click adds or removes this column; a plain click forgets the choice. */
  onChoose(add: boolean): void;
  hasPrimaryKey: boolean;
  primary: boolean;
  onFilterName: FilterName;
}) {
  const { t } = useTranslation("shell");
  const [menu, setMenu] = useContextMenu();
  const [error, setError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState(false);
  const [dropping, setDropping] = useState(false);
  /** The structure form on this column, or on the chosen ones (ADR-047). */
  const [editing, setEditing] = useState<string[] | null>(null);
  const actions = useObjectActions(session);
  const paths = [{ schema, names: [table, column.name] }];
  const chosen = chosenColumns.includes(column.name);
  /** What a new index takes: the chosen columns if this is one of them, else this one. */
  const indexColumns = chosen ? chosenColumns : [column.name];
  async function openNewIndex(kind: NewIndexKindItem) {
    setMenu(null);
    setError(null);
    try {
      openSqlTab(identity, session, schema, await call(commands.newIndexSql(session, schema, table, indexColumns, kind)));
    } catch (e) {
      setError(errorText(e));
    }
  }
  return (
    <div className="node">
      <div
        className={`row leaf-row${chosen ? " selected" : ""}`}
        aria-selected={chosen}
        onClick={(e) => onChoose(e.ctrlKey || e.metaKey)}
        title={column.comment ?? ""}
        tabIndex={0}
        onKeyDown={(e) => {
          if (handleCopyKey(e, session, () => paths, setError)) return;
          if (isRenameKey(e)) setRenaming(true);
          if (isDropKey(e)) setDropping(true);
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
      >
        <TreeIcon kind={primary ? "constraints" : "column"} />
        <span className="label">
          {column.name}
        </span>
        <span className="muted small">
          {column.nativeType}
          {column.nullable ? "" : " not null"}
        </span>
      </div>
      {menu && (
        <ObjectMenu at={menu}>
          <CopyMenuItems session={session} paths={paths} close={() => setMenu(null)} onError={setError} />
          <ShortcutMenuItem
            action="rename"
            label={t("objectChange.renameMenu")}
            shortcut={EXPLORER_SHORTCUTS.rename}
            onClick={() => {
              setMenu(null);
              setRenaming(true);
            }}
          />
          <button
            role="menuitem"
            data-action="editColumn"
            onClick={() => {
              setMenu(null);
              setEditing(indexColumns);
            }}
          >
            {t(indexColumns.length > 1 ? "structure.editSelected" : "structure.editColumn", { count: indexColumns.length })}
          </button>
          <FilterMenuItems kind="columns" names={[column.name]} onFilterName={onFilterName} close={() => setMenu(null)} />
          {actions && actions.newIndex.length > 0 && <hr />}
          {actions?.newIndex
            .filter((kind) => kind !== "primaryKey" || !hasPrimaryKey)
            .map((kind) => (
              <button key={kind} role="menuitem" data-action={`newIndex:${kind}`} onClick={() => void openNewIndex(kind)}>
                {t(`newIndex.${kind}`, { columns: indexColumns.join(", ") })}
              </button>
            ))}
          <hr />
          <DropMenuItem
            onClick={() => {
              setMenu(null);
              setDropping(true);
            }}
          />
        </ObjectMenu>
      )}
      {editing && (
        <StructureDialog
          session={session}
          identity={identity}
          schema={schema}
          table={table}
          columns={editing}
          onClose={() => setEditing(null)}
          onDone={() => {
            setEditing(null);
            onTableChanged();
          }}
        />
      )}
      {renaming && (
        <ObjectChangeDialog
          session={session}
          identity={identity}
          schema={schema}
          title={t("objectChange.renameColumnTitle", { name: column.name, table })}
          confirmLabel={t("objectChange.rename")}
          rename={{ current: column.name }}
          change={({ newName }) => ({
            action: "rename",
            target: { kind: "column", schema, table, name: column.name },
            newName,
          })}
          onClose={() => setRenaming(false)}
          onDone={() => {
            setRenaming(false);
            onTableChanged();
          }}
        />
      )}
      {dropping && (
        <DropDialog
          session={session}
          identity={identity}
          schema={schema}
          name={`${table}.${column.name}`}
          target={{ kind: "column", schema, table, name: column.name }}
          onClose={() => setDropping(false)}
          onDone={() => {
            setDropping(false);
            onTableChanged();
          }}
        />
      )}
      {error && (
        <p className="error small" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/** An index: double-click or its menu opens its definition in a new tab (nothing runs). */
function IndexNode({
  session,
  identity,
  schema,
  table,
  index,
  onTableChanged,
}: {
  session: string;
  identity: ConnectionKey;
  schema: string;
  table: string;
  index: IndexDetails;
  /** After it was dropped: the table reads its indexes again. */
  onTableChanged(): void;
}) {
  const { t } = useTranslation("shell");
  const addTab = useApp((s) => s.addTab);
  const [menu, setMenu] = useContextMenu();
  const [error, setError] = useState<string | null>(null);
  const [dropping, setDropping] = useState(false);
  const paths = [{ schema, names: [index.name] }];
  const openDefinition = () => {
    setMenu(null);
    const sql = index.definition.startsWith("--") ? index.definition : `${index.definition.trimEnd().replace(/;$/, "")};`;
    const tab = addTab(identity, sql);
    connectTabFromExplorer(tab, session, explorerDatabase(identity, schema));
  };
  return (
    <div className="node">
      <div
        className="row leaf-row"
        onDoubleClick={openDefinition}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        title={index.definition}
        role="button"
        tabIndex={0}
        aria-label={t("openObject", { name: index.name })}
        onKeyDown={(e) => {
          if (handleCopyKey(e, session, () => paths, setError)) return;
          if (isDropKey(e)) {
            setDropping(true);
            return;
          }
          if (e.key === "Enter") {
            e.preventDefault();
            openDefinition();
          }
        }}
      >
        <TreeIcon kind="indexes" />
        <span className="label">{index.name}</span>
        {(index.primary || index.unique) && (
          <span className="muted small">{index.primary ? "PRIMARY KEY" : "UNIQUE"}</span>
        )}
      </div>
      {menu && (
        <ObjectMenu at={menu}>
          <button role="menuitem" data-action="openDefinition" onClick={openDefinition}>
            {t("openDefinition")}
          </button>
          <hr />
          <CopyMenuItems session={session} paths={paths} close={() => setMenu(null)} onError={setError} />
          <hr />
          <DropMenuItem
            onClick={() => {
              setMenu(null);
              setDropping(true);
            }}
          />
        </ObjectMenu>
      )}
      {dropping && (
        <DropDialog
          session={session}
          identity={identity}
          schema={schema}
          name={index.name}
          target={{ kind: "index", schema, table, name: index.name, primary: index.primary }}
          onClose={() => setDropping(false)}
          onDone={() => {
            setDropping(false);
            onTableChanged();
          }}
        />
      )}
      {error && (
        <p className="error small" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

/** A function, sequence, trigger, type…: double-click or the menu opens its definition. */
function SchemaObjectNode({
  session,
  identity,
  object,
  onSchemaChanged,
  onFilterName,
}: {
  session: string;
  identity: ConnectionKey;
  object: SchemaObjectItem;
  /** After it was dropped: its schema reads its objects again. */
  onSchemaChanged(): void;
  onFilterName: FilterName;
}) {
  const { t } = useTranslation("shell");
  const [menu, setMenu] = useContextMenu();
  const [error, setError] = useState<string | null>(null);
  const actions = useObjectActions(session);
  const { row, revealed } = useRevealedRow(
    (r) => connectionTag(r.connection) === connectionTag(identity) && r.schema === object.schema && r.name === object.name,
  );
  const bookmark = schemaObjectBookmark(identity, object);
  /** A menu item's action, shared with the palette (`explorerActions.ts`, SDB-441): a failure is
   *  shown under the row. */
  const act = (action: () => unknown) => {
    setMenu(null);
    setError(null);
    void Promise.resolve()
      .then(action)
      .catch((e: unknown) => setError(errorText(e)));
  };
  const openDefinition = () => act(() => openObjectDefinition(identity, session, object));
  const drop = () => act(() => dropSchemaObject(identity, session, object, onSchemaChanged));

  const routine =
    object.kind === "function" || object.kind === "procedure" || object.kind === "aggregate";
  const detail =
    object.kind === "trigger" && object.detail
      ? t("onTable", { table: object.detail })
      : object.kind === "enum"
        ? "ENUM"
        : object.kind === "domain"
          ? `DOMAIN ${object.detail ?? ""}`.trim()
          : routine
            ? null
            : object.detail;
  return (
    <div className="node">
      <div
        ref={row}
        className={`row leaf-row${revealed}`}
        onDoubleClick={openDefinition}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenu({ x: e.clientX, y: e.clientY });
        }}
        title={object.comment ?? t("definitionHint")}
        role="button"
        tabIndex={0}
        aria-label={t("openObject", { name: object.name })}
        onKeyDown={(e) => {
          if (handleCopyKey(e, session, () => [{ schema: object.schema, names: [object.name] }], setError)) return;
          if (isDropKey(e)) {
            drop();
            return;
          }
          if (e.key === "Enter") {
            e.preventDefault();
            openDefinition();
          }
        }}
      >
        <TreeIcon kind={object.kind === "trigger" ? "triggers" : "folder"} />
        <span className="label">
          {object.name}
          {routine && object.detail !== null && (
            <span className="muted">({object.detail})</span>
          )}
        </span>
        <BookmarkStar bookmark={bookmark} />
        {detail && <span className="muted small">{detail}</span>}
      </div>
      {menu && (
        <ObjectMenu at={menu}>
          <button role="menuitem" data-action="openDefinition" onClick={openDefinition}>
            {t("openDefinition")}
          </button>
          {canEditRoutineSource(object, actions) && (
            <button role="menuitem" data-action="editSource" onClick={() => act(() => editRoutineSource(identity, session, object))}>
              {t("editSource")}
            </button>
          )}
          {canRunRoutine(object, actions) && (
            <button role="menuitem" data-action="runRoutine" onClick={() => act(() => openRoutineCall(identity, session, object, true))}>
              {t("runRoutine")}
            </button>
          )}
          {canGenerateCall(object, actions) && (
            <button role="menuitem" data-action="generateCall" onClick={() => act(() => openRoutineCall(identity, session, object))}>
              {t("generateCall")}
            </button>
          )}
          <hr />
          <CopyMenuItems
            session={session}
            paths={[{ schema: object.schema, names: [object.name] }]}
            close={() => setMenu(null)}
            onError={setError}
          />
          <BookmarkMenuItem bookmark={bookmark} close={() => setMenu(null)} onError={setError} />
          <FilterMenuItems kind="objects" names={[object.name]} onFilterName={onFilterName} close={() => setMenu(null)} />
          <hr />
          <DropMenuItem onClick={drop} />
        </ObjectMenu>
      )}
      {error && (
        <p className="error small" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
