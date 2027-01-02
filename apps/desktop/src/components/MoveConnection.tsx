// "Move to folder…" (a connection's or a folder's) and "New folder…" in the explorer. The core
// moves the files and makes the folders (for a repository, the team sees the move in git).

import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { ConnectionItem } from "../api";
import { keyOf } from "../connectionKey";
import { createFolder, folderOf, moveConnection, moveFolder } from "../connectionMoves";
import { errorText } from "../dialogState";
import { folderName, insideFolder, parentFolder } from "../explorerFolders";
import { useApp, type FolderDialog } from "../store";
import { DialogFooter, DialogFrame } from "./DialogFrame";
import { defaultRepository, firstFileHint, SaveInChoices } from "./SaveInChoices";

/** A folder as the core reads one: without slashes around it. */
const trimmed = (folder: string) => folder.trim().replace(/^\/+|\/+$/g, "");

/** A dialog that asks for a folder and does one thing with it. */
function FolderQuestion({ title, description, initial, folders, placeholder, hint, confirm, working, ready, act, close, children }: {
  title: string;
  description?: string;
  initial: string;
  /** The folders offered while typing. */
  folders: string[];
  placeholder?: string;
  hint: string;
  confirm: string;
  working: string;
  /** Whether what is typed can be confirmed. */
  ready(folder: string): boolean;
  act(folder: string): Promise<unknown>;
  close(): void;
  children?: React.ReactNode;
}) {
  const { t } = useTranslation("connections");
  const [folder, setFolder] = useState(initial);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, []);
  const can = !busy && ready(trimmed(folder));

  async function submit() {
    if (!can) return;
    setBusy(true);
    setError(null);
    try {
      await act(folder);
      close();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  }

  return (
    <DialogFrame
      title={title}
      description={description}
      className="dialog-short"
      onClose={close}
      closeDisabled={busy}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          if (!busy) close();
        }
      }}
      footer={
        <DialogFooter>
          <button onClick={close} disabled={busy}>
            {t("cancel")}
          </button>
          <button className="primary" onClick={() => void submit()} disabled={!can}>
            {busy ? working : confirm}
          </button>
        </DialogFooter>
      }
    >
      <label className="modal-field">
        <span>{t("fields.folder")}</span>
        <input
          ref={input}
          value={folder}
          list="explorer-folder-choices"
          placeholder={placeholder}
          spellCheck={false}
          autoComplete="off"
          disabled={busy}
          onChange={(e) => setFolder(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void submit();
          }}
        />
      </label>
      <datalist id="explorer-folder-choices">
        {folders.map((f) => (
          <option key={f} value={f} />
        ))}
      </datalist>
      <p className="muted small">{hint}</p>
      {children}
      {error && (
        <p className="error small" role="alert">
          {error}
        </p>
      )}
    </DialogFrame>
  );
}

/** The folders of one scope: an open folder's (its root) or the personal ones (null). */
function useFolders(repository: string | null): string[] {
  const all = useApp((s) => s.connectionFolders);
  return all.filter((folder) => (folder.repository ?? null) === repository).map((folder) => folder.path);
}

export function MoveConnection({ connection }: { connection: ConnectionItem }) {
  const { t } = useTranslation("connections");
  const current = folderOf(connection);
  const folders = useFolders(connection.folder).filter((f) => f !== current);
  return (
    <FolderQuestion
      title={t("move.title", { name: connection.name })}
      description={connection.personal ? t("move.personalHint") : t("move.projectHint")}
      initial={current}
      folders={folders}
      placeholder={t("move.noFolder")}
      hint={t("move.folderHint")}
      confirm={t("move.confirm")}
      working={t("move.moving")}
      ready={(folder) => folder !== current}
      act={async (folder) => {
        const answer = await moveConnection(connection, folder);
        useApp.getState().revealInExplorer({ connection: answer.moves[0]?.to ?? keyOf(connection) });
      }}
      close={() => useApp.getState().setMovingConnection(null)}
    />
  );
}

export function ExplorerFolderDialog({ dialog }: { dialog: FolderDialog }) {
  switch (dialog.kind) {
    case "new":
      return <NewFolder dialog={dialog} />;
    case "move":
      return <MoveFolder dialog={dialog} />;
    default: {
      const unknown: never = dialog;
      return unknown;
    }
  }
}

const closeFolderDialog = () => useApp.getState().setFolderDialog(null);

function MoveFolder({ dialog }: { dialog: Extract<FolderDialog, { kind: "move" }> }) {
  const { t } = useTranslation("connections");
  const { repository, path } = dialog;
  const parent = parentFolder(path);
  const folders = useFolders(repository).filter((f) => f !== parent && !insideFolder(f, path));
  return (
    <FolderQuestion
      title={t("move.title", { name: folderName(path) })}
      description={t(repository === null ? "folders.movePersonalHint" : "folders.moveProjectHint")}
      initial={parent}
      folders={folders}
      placeholder={t("move.noFolder")}
      hint={t("folders.moveInto")}
      confirm={t("move.confirm")}
      working={t("move.moving")}
      ready={(folder) => folder !== parent && !insideFolder(folder, path)}
      act={async (folder) => {
        const answer = await moveFolder(repository, path, folder);
        useApp.getState().revealFolder(repository ?? "", answer.folder);
      }}
      close={closeFolderDialog}
    />
  );
}

function NewFolder({ dialog }: { dialog: Extract<FolderDialog, { kind: "new" }> }) {
  const { t } = useTranslation("connections");
  const openFolders = useApp((s) => s.openFolders);
  const [repository, setRepository] = useState(() => (dialog.choose ? defaultRepository(openFolders) : dialog.repository));
  return (
    <FolderQuestion
      title={dialog.parent ? t("folders.newIn", { name: dialog.parent }) : t("folders.newTitle")}
      initial=""
      folders={[]}
      hint={firstFileHint(t, openFolders, repository) ?? t(repository === null ? "folders.nameHint" : "folders.nameProjectHint")}
      confirm={t("folders.create")}
      working={t("folders.creating")}
      ready={(folder) => folder !== ""}
      act={(folder) => createFolder(repository, dialog.parent ? `${dialog.parent}/${trimmed(folder)}` : folder)}
      close={closeFolderDialog}
    >
      {dialog.choose && openFolders.length > 0 && (
        <fieldset className="conn-import-options">
          <legend>{t("fields.saveIn")}</legend>
          <SaveInChoices name="new-folder-save-in" personal={repository === null} repository={repository} disabled={false} onChoose={(choice) => setRepository(choice.personal ? null : choice.repository)} />
        </fieldset>
      )}
    </FolderQuestion>
  );
}
