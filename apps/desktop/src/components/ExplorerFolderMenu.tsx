// The menu of a connection folder in the explorer, and of the panel's empty space (SDB-717): new
// folders, moving one without dragging it, and deleting one that holds nothing.

import { useEffect, useLayoutEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { moveInMenu } from "../menuKeys";
import { useMenuInWindow } from "../menuPlacement";
import { useApp } from "../store";
import { windowConnection } from "../windowContext";

export type FolderMenuTarget =
  | {
      kind: "folder";
      x: number;
      y: number;
      /** The open folder whose it is, null for the personal connections'. */
      repository: string | null;
      /** Its path; `""` is its scope's title, which can only hold new folders. */
      path: string;
      /** Whether no connection is in it. */
      empty: boolean;
      /** What takes the focus back when the menu is dismissed. */
      restore: HTMLElement | null;
    }
  | { kind: "space"; x: number; y: number };

export function ExplorerFolderMenu({ target, onClose, onDelete }: {
  target: FolderMenuTarget;
  onClose(): void;
  onDelete(repository: string | null, path: string): void;
}) {
  const { t } = useTranslation("connections");
  const root = useRef<HTMLDivElement>(null);
  useMenuInWindow(root, target.x, target.y);
  useLayoutEffect(() => root.current?.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus(), [target]);
  useEffect(() => {
    const outside = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) onClose();
    };
    window.addEventListener("mousedown", outside);
    return () => window.removeEventListener("mousedown", outside);
  }, [onClose]);

  const item = (label: string, act: () => void, options: { danger?: boolean; disabled?: boolean; title?: string } = {}) => (
    <button
      type="button"
      role="menuitem"
      className={options.danger ? "danger-text" : undefined}
      disabled={options.disabled}
      title={options.title}
      onClick={() => {
        onClose();
        act();
      }}
    >
      {label}
    </button>
  );
  const { setFolderDialog } = useApp.getState();
  // A connection's own window shows that connection only: folders are made in the main one.
  if (windowConnection() !== null) return null;
  return (
    <div
      ref={root}
      className="grid-menu object-menu explorer-folder-menu"
      role="menu"
      aria-label={target.kind === "folder" && target.path !== "" ? t("folders.menu", { name: target.path }) : t("folders.menuSpace")}
      style={{ position: "fixed", left: target.x, top: target.y }}
      onKeyDown={(e) => {
        if (e.key === "Escape" || e.key === "Tab") {
          e.preventDefault();
          e.stopPropagation();
          onClose();
          if (target.kind === "folder") target.restore?.focus();
          return;
        }
        if (root.current && moveInMenu(root.current, e.key)) e.preventDefault();
      }}
    >
      {item(t("folders.new"), () => setFolderDialog(target.kind === "space"
        ? { kind: "new", repository: null, parent: "", choose: true }
        : { kind: "new", repository: target.repository, parent: target.path, choose: false }))}
      {target.kind === "folder" && target.path !== "" && (
        <>
          {item(t("move.menu"), () => setFolderDialog({ kind: "move", repository: target.repository, path: target.path }))}
          <hr />
          {item(t("folders.delete"), () => onDelete(target.repository, target.path), { danger: true, disabled: !target.empty, title: target.empty ? undefined : t("folders.deleteHeld") })}
        </>
      )}
    </div>
  );
}
