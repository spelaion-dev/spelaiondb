// One SQL-filtered page at a time. Opening a saved query never connects or executes.
import { useEffect, useId, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { call, commands, type SnippetItem } from "../api";
import type { SnippetFolderItem } from "../bindings";
import { keyOf, listedConnection } from "../connectionKey";
import { folderNames } from "../folders";
import { useApp } from "../store";
import { commandShortcut } from "../shortcuts";
import { ConfirmDelete } from "./ConfirmDelete";
import { DialogFooter, DialogFrame } from "./DialogFrame";
import { Icon } from "./Icons";
import { SaveInChoices, defaultRepository, repositoryFolders } from "./SaveInChoices";

const PAGE_SIZE = 50;
const errorText = (reason: unknown) => reason instanceof Error ? reason.message : String(reason);

export function SnippetsPanel() {
  const { t } = useTranslation("editor");
  const revision = useApp((s) => s.snippetsRevision);
  const { t: tConnections } = useTranslation("connections");
  const openFolders = useApp((s) => s.openFolders);
  // Every open folder's queries are listed: they are read again when one opens or closes.
  const workspace = JSON.stringify(openFolders.map((item) => item.root));
  const repositories = repositoryFolders(openFolders);
  const names = folderNames(openFolders);
  /** Whose queries a folder holds, where its name alone does not say it. */
  const owner = (choice: SnippetFolderItem) =>
    !choice.repository ? t("snippets.personal") : repositories.length > 1 ? (names.get(choice.repository) ?? choice.repository) : null;
  const connections = useApp((s) => s.connections);
  const close = () => useApp.getState().setSnippetsOpen(false);
  const [search, setSearch] = useState(""); const [query, setQuery] = useState("");
  const [folder, setFolder] = useState("all"); const [folders, setFolders] = useState<SnippetFolderItem[]>([]);
  const [items, setItems] = useState<SnippetItem[]>([]); const [offset, setOffset] = useState(0); const [more, setMore] = useState(false);
  const [loading, setLoading] = useState(true); const [error, setError] = useState<string | null>(null); const [refresh, setRefresh] = useState(0);
  const [moving, setMoving] = useState<number | null>(null); const [dialog, setDialog] = useState(false); const [deleting, setDeleting] = useState<SnippetItem | null>(null);
  const [name, setName] = useState(""); const [repository, setRepository] = useState<string | null>(null); const [saving, setSaving] = useState(false); const [dialogError, setDialogError] = useState<string | null>(null);
  const folderName = useRef<HTMLInputElement>(null); const formId = useId();
  const generation = useRef(0); const busy = loading || search.trim() !== query;
  useEffect(() => {
    // Disabling the focused control while saving sends focus to the document body.
    // Restore it after a failed action so keyboard retry and Escape stay in the dialog.
    if (dialogError && !saving) folderName.current?.focus();
  }, [dialogError, saving]);
  useEffect(() => { const timer = window.setTimeout(() => setQuery(search.trim()), 200); return () => window.clearTimeout(timer); }, [search]);
  useEffect(() => { setFolder("all"); setDialog(false); setDeleting(null); }, [workspace]);
  useEffect(() => { setOffset(0); }, [query, folder, revision, workspace, refresh]);
  useEffect(() => {
    const current = ++generation.current; setLoading(true); setError(null); setItems([]); setMore(false);
    void Promise.all([call(commands.snippetPage(query, folder === "all" || folder === "unfiled" ? null : Number(folder), folder === "unfiled", PAGE_SIZE + 1, offset)), call(commands.snippetFolders())])
      .then(([page, choices]) => { if (current !== generation.current) return; setItems(page.slice(0, PAGE_SIZE)); setMore(page.length > PAGE_SIZE); setFolders(choices); if (!page.length && offset > 0) setOffset(Math.max(0, offset - PAGE_SIZE)); })
      .catch((reason: unknown) => { if (current === generation.current) setError(t("snippets.loadFailed", { reason: errorText(reason) })); })
      .finally(() => { if (current === generation.current) setLoading(false); });
    return () => { generation.current += 1; };
  }, [query, folder, offset, revision, workspace, refresh]);
  function open(item: SnippetItem) { const app = useApp.getState(); const listed = item.identity ? listedConnection(connections, item.identity) : undefined; const id = app.addTab(listed ? keyOf(listed) : null, item.statement); app.updateTab(id, { snippetName: item.name }); close(); }
  async function move(item: SnippetItem, folderId: string) {
    setMoving(item.id); setError(null);
    try { await call(commands.moveSnippet(item.id, folderId ? Number(folderId) : null)); setRefresh((value) => value + 1); }
    catch (reason) { setError(t("snippets.moveFailed", { reason: errorText(reason) })); } finally { setMoving(null); }
  }
  async function submit() {
    if (!dialog || saving) return; setSaving(true); setDialogError(null);
    try { await call(commands.createSnippetFolder(name, repository)); setDialog(false); setRefresh((value) => value + 1); }
    catch (reason) { setDialogError(errorText(reason)); } finally { setSaving(false); }
  }
  async function remove(item: SnippetItem) {
    await call(commands.deleteSnippet(item.id)); setDeleting(null); setRefresh((value) => value + 1);
  }
  return <>
    <aside className="history-panel snippets-panel library-panel" id="saved-queries" aria-label={t("snippets.title")} onKeyDown={(event) => { if (event.key === "Escape" && !dialog && !deleting) close(); }}>
      <div className="history-header"><h2>{t("snippets.title")}</h2><button className="ghost" onClick={() => { setName(""); setRepository(defaultRepository(openFolders)); setDialogError(null); setDialog(true); }}>{t("snippets.newFolder")}</button><button className="ghost icon-button" onClick={close} aria-label={t("snippets.close")} title={t("snippets.close")}><Icon name="x" /></button></div>
      <div className="history-search library-filters"><input type="text" autoFocus value={search} onChange={(event) => setSearch(event.target.value)} placeholder={t("snippets.searchPlaceholder")} aria-label={t("snippets.searchLabel")} /><label>{t("snippets.folder")}<select aria-label={t("snippets.folder")} value={folder} onChange={(event) => setFolder(event.target.value)}><option value="all">{t("snippets.allFolders")}</option><option value="unfiled">{t("snippets.unfiled")}</option>{folders.map((choice) => <option key={choice.id} value={choice.id}>{[choice.name, owner(choice)].filter(Boolean).join(" · ")}</option>)}</select></label><p className="muted small">{t("snippets.help")}</p></div>
      {error && <div className="history-fetch-error banner library-alert" role="alert"><p>{error}</p><button onClick={() => setRefresh((value) => value + 1)} disabled={busy}>{t("history.retry")}</button></div>}
      <div className="history-entries" aria-busy={busy}>
        {!busy && !error && items.length === 0 && <div className="empty">{t(query || folder !== "all" ? "snippets.noMatches" : "snippets.empty", { shortcut: commandShortcut("file.save") })}</div>}
        {items.map((item) => <article className="history-entry snippet-entry" key={item.id}>
          <div className="history-entry-heading"><strong className="snippet-name">{item.name}</strong>{item.personal && <span className="tag">{t("snippets.personal")}</span>}</div>
          <div className="history-meta muted small"><span>{(item.identity ? listedConnection(connections, item.identity)?.name : undefined) ?? (item.connection || t("snippets.noConnection"))}</span><span>{folders.find((choice) => choice.id === item.folderId)?.name ?? t("snippets.unfiled")}</span></div>
          <pre className="history-sql">{item.statement}</pre><div className="library-row-actions"><button onClick={() => open(item)}>{t("snippets.open")}</button><details className="library-organize"><summary>{t("snippets.organize")}</summary><label>{t("snippets.moveTo")}<select aria-label={t("snippets.moveQuery", { name: item.name })} value={item.folderId ?? ""} disabled={moving !== null || busy} onChange={(event) => void move(item, event.target.value)}><option value="">{t("snippets.unfiled")}</option>{folders.filter((choice) => (choice.repository ?? null) === (item.repository ?? null)).map((choice) => <option key={choice.id} value={choice.id}>{choice.name}</option>)}</select></label><button className="ghost" onClick={() => setDeleting(item)}>{t("snippets.delete")}</button></details></div>
        </article>)}
        {busy && <div className="empty small" role="status">{t("snippets.loading")}</div>}
      </div>
      <div className="library-paging"><button disabled={busy || offset === 0} onClick={() => setOffset(Math.max(0, offset - PAGE_SIZE))}>{t("history.previous")}</button><span className="muted small">{t("history.page", { page: Math.floor(offset / PAGE_SIZE) + 1 })}</span><button disabled={busy || !more} onClick={() => setOffset(offset + PAGE_SIZE)}>{t("history.next")}</button></div>
    </aside>
    {dialog && <DialogFrame
      title={t("snippets.newFolderTitle")}
      className="library-dialog"
      backdropClassName="library-backdrop"
      onClose={() => setDialog(false)}
      closeDisabled={saving}
      onKeyDown={(event) => { if (event.key === "Escape" && !saving) { event.stopPropagation(); setDialog(false); } }}
      footer={<DialogFooter><button type="button" onClick={() => setDialog(false)} disabled={saving}>{t("files.cancel")}</button><button className="primary" type="submit" form={formId} disabled={saving || !name.trim()}>{t(saving ? "snippets.saving" : "snippets.createFolder")}</button></DialogFooter>}
    ><form id={formId} className="dialog-form" onSubmit={(event) => { event.preventDefault(); void submit(); }}>
      <label>{t("snippets.folderName")}<input ref={folderName} autoFocus value={name} maxLength={200} onChange={(event) => { setName(event.target.value); setDialogError(null); }} disabled={saving} /></label>
      {repositories.length > 0 && <fieldset className="conn-import-options">
        <legend>{tConnections("fields.saveIn")}</legend>
        <SaveInChoices name="snippet-folder-save-in" personal={repository === null} repository={repository} disabled={saving} onChoose={(choice) => { setRepository(choice.repository); setDialogError(null); }} />
      </fieldset>}
      {dialogError && <p role="alert" className="error">{dialogError}</p>}
    </form></DialogFrame>}
    {deleting && <ConfirmDelete title={t("snippets.deleteTitle")} action={t("snippets.deleteAction")} onConfirm={() => remove(deleting)} onCancel={() => setDeleting(null)}>
      <p><Trans t={t} i18nKey="snippets.deleteMessage" values={{ name: deleting.name }} components={{ strong: <strong /> }} /></p>
    </ConfirmDelete>}
  </>;
}
