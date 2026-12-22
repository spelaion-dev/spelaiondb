// The context menu of a connection row in the explorer: every action on that connection, in one
// place (right click, the Menu key or Shift+F10 on the focused row). Its options live in its
// form (Edit…), not here.

import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { ConnectionItem } from "../api";
import type { NewSchemaFormItem } from "../bindings";
import { useApp } from "../store";
import { keyOf } from "../connectionKey";
import { folderOf } from "../connectionMoves";
import { disconnectAll, hasSessions } from "../connectionControl";
import { ariaKeyShortcuts, shortcutText } from "../shortcuts";
import { openConnectionWindow } from "../resultsWindow";
import { windowConnection } from "../windowContext";

/** "New database…" or "New schema…" when a form asks for more (SDB-698), "New schema" when the
 *  template opens in the editor. */
function createSchemaLabel(form: NewSchemaFormItem): "create.databaseForm" | "create.schemaForm" | "create.schema" {
  switch (form) {
    case "database":
      return "create.databaseForm";
    case "schema":
      return "create.schemaForm";
    case "template":
      return "create.schema";
    default: {
      const unexpected: never = form;
      return unexpected;
    }
  }
}

/** The actions that need the explorer node's own state; the rest only need the store. */
export interface ConnectionMenuActions {
  newQuery(): void;
  /** Reloads everything the explorer shows of this connection. */
  refresh(): void;
  configureFilters(): void;
  /** Absent when the engine cannot create a schema from here; `form` says whether it opens the
   *  new database or schema form (SDB-698) or the template in the editor. */
  createSchema?: { form: NewSchemaFormItem; open(): void };
  /** Absent when the engine's backups have no client tool (ADR-049). */
  backup?: () => void;
  restore?: () => void;
  /** Runs an .sql file through a session of its own (ADR-049). */
  runFile?: () => void;
  duplicate(): void;
  copy(): void;
  paste(): void;
}

/** The keys a menu item names: shown right-aligned and given to assistive technology. */
const SHORTCUTS = {
  openByName: "Ctrl+Shift+D",
  refresh: "F5",
  copy: "Ctrl+C",
  paste: "Ctrl+V",
} as const;

/** The arrow keys, Home and End in a menu: the focus goes from item to item. */
export function moveInMenu(e: React.KeyboardEvent, menu: HTMLElement | null) {
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Home" && e.key !== "End") return;
  e.preventDefault();
  const items = [...(menu?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [])];
  const at = items.indexOf(document.activeElement as HTMLButtonElement);
  const next =
    e.key === "Home"
      ? 0
      : e.key === "End"
        ? items.length - 1
        : e.key === "ArrowDown"
          ? (at + 1) % items.length
          : (at + items.length - 1) % items.length;
  items[next]?.focus();
}

export function ConnectionMenu({
  connection,
  x,
  y,
  connected,
  actions,
  onClose,
}: {
  connection: ConnectionItem;
  x: number;
  y: number;
  /** Whether the explorer has opened it: finding, refreshing and creating need that. */
  connected: boolean;
  actions: ConnectionMenuActions;
  /** Closes the menu; `restoreFocus` when it was dismissed (Escape, Tab) rather than used. */
  onClose(restoreFocus: boolean): void;
}) {
  const { t } = useTranslation(["shell", "connections"]);
  const root = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState({ left: x, top: y });

  useLayoutEffect(() => {
    const rect = root.current?.getBoundingClientRect();
    if (!rect) return;
    setPosition({
      left: Math.max(8, Math.min(x, window.innerWidth - rect.width - 8)),
      top: Math.max(8, Math.min(y, window.innerHeight - rect.height - 8)),
    });
    root.current?.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  }, [x, y]);

  /** A menu item: closes the menu first, then acts. */
  const item = (label: string, act: () => void, options: { shortcut?: keyof typeof SHORTCUTS; danger?: boolean } = {}) => {
    const shortcut = options.shortcut ? SHORTCUTS[options.shortcut] : undefined;
    return (
      <button
        type="button"
        role="menuitem"
        className={options.danger ? "danger-text" : undefined}
        aria-label={label}
        aria-keyshortcuts={shortcut ? ariaKeyShortcuts(shortcut) : undefined}
        onClick={() => {
          onClose(false);
          act();
        }}
      >
        <span>{label}</span>
        <span className="menu-shortcut">{shortcut ? shortcutText(shortcut) : ""}</span>
      </button>
    );
  };

  const app = useApp.getState;
  return (
    <div
      ref={root}
      className="grid-menu tab-menu object-menu connection-menu"
      role="menu"
      aria-label={t("connectionMenu", { name: connection.name })}
      style={{ position: "fixed", left: position.left, top: position.top }}
      onKeyDown={(e) => {
        if (e.key === "Escape" || e.key === "Tab") {
          e.preventDefault();
          e.stopPropagation();
          onClose(true);
          return;
        }
        moveInMenu(e, root.current);
      }}
    >
      {/* Open: what double-clicking the row does, then what needs the connection opened. */}
      {item(t("newQuery"), actions.newQuery)}
      {/* Its own window, with its own tabs and sessions (SDB-30); not from that window. */}
      {windowConnection() === null && item(t("openWindow"), () => void openConnectionWindow(connection))}
      {connected && item(t("openByName.menu"), () => app().setOpenObject({ connection: keyOf(connection) }), { shortcut: "openByName" })}
      {connected && item(t("refreshAllSchemas"), actions.refresh, { shortcut: "refresh" })}
      <hr />
      {/* The connection's own settings and what the explorer shows of it. */}
      {item(t("connections:edit"), () => app().setConnectionDialog({ kind: "edit", connection: keyOf(connection) }))}
      {item(t("connections:configureFilters"), actions.configureFilters)}
      {connected && actions.createSchema && item(t(createSchemaLabel(actions.createSchema.form)), actions.createSchema.open)}
      {connected && actions.backup && (
        <>
          <hr />
          {/* Backup and restore with the engine's own tools, through the tunnel (ADR-049). */}
          {item(t("editor:backup.menu"), actions.backup)}
          {actions.restore && item(t("editor:restoreDb.menu"), actions.restore)}
          {actions.runFile && item(t("editor:runFile.menu"), actions.runFile)}
        </>
      )}
      {connected && !actions.backup && actions.runFile && (
        <>
          <hr />
          {item(t("editor:runFile.menu"), actions.runFile)}
        </>
      )}
      {hasSessions(null) && (
        <>
          <hr />
          {/* Every connection's sessions at once (SDB-395), asking first what would be lost. */}
          {item(t("connections:control.disconnectAll"), () => void disconnectAll(null))}
          {hasSessions(keyOf(connection)) && item(t("connections:control.disconnectOthersHere"), () => void disconnectAll(keyOf(connection)))}
        </>
      )}
      <hr />
      {/* Copies and where it is kept; deleting comes last. */}
      {item(t("connections:copies.duplicate"), actions.duplicate)}
      {item(t("connections:copies.copy"), actions.copy, { shortcut: "copy" })}
      {item(t("connections:copies.paste"), actions.paste, { shortcut: "paste" })}
      {item(t("connections:move.menu"), () => app().setMovingConnection(connection))}
      {windowConnection() === null && item(t("connections:folders.new"), () => app().setFolderDialog({ kind: "new", repository: connection.folder, parent: folderOf(connection), choose: false }))}
      <hr />
      {item(t("connections:delete"), () => app().setDeletingConnection(connection), { danger: true })}
    </div>
  );
}
