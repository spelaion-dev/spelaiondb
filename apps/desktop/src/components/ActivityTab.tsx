// The MCP page's Activity tab (ADR-033): what `spelaiondb mcp` recorded, as the core reads,
// masks, groups and exports it. Only the rows shown are in React state.

import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { call, commands, type AuditEventItem, type AuditFolderItem, type AuditSessionItem, type AuditStatusItem, type PendingApprovalItem, type RefusedFunctionItem } from "../api";
import { answerApproval, useNow, usePendingApprovals } from "../approvals";
import { secondsLeft, timeLeftText, visibleName } from "../approvalText";
import { ApprovalConnection, StatementSummary, StatementText } from "./ApprovalDialog";
import { chooseSavePath } from "../dialogs";
import { folderLabels, shownPath } from "../folderLabels";
import { keyOf, listedConnection } from "../connectionIdentity";
import { useApp } from "../store";
import { DialogFooter, DialogFrame } from "./DialogFrame";
import { PagePanel } from "./FullPage";
import { Segmented } from "./Segmented";

/** The folder filter's value: every folder, one folder's root, or the entries with none. */
type FolderChoice = { kind: "all" } | { kind: "folder"; root: string } | { kind: "noFolder" };

function folderFilter(choice: FolderChoice): AuditFolderItem | null {
  switch (choice.kind) {
    case "all":
      return null;
    case "folder":
      return { kind: "folder", root: choice.root };
    case "noFolder":
      return { kind: "noFolder" };
    default: {
      const never: never = choice;
      return never;
    }
  }
}

/** The status filter's value: every call, one status, or the calls refused because they call a
 *  function that is not on the list (ADR-072, point 7). */
type StatusChoice = AuditStatusItem | "" | "functionNotListed";

const PAGE = 500;

/** Puts a logged statement in a new editor tab on its own folder's connection (SDB-32), never
 *  run: the text the core already masked. A connection that is no longer listed leaves the tab
 *  without one. The editor comes forward. */
function openInEditor(event: AuditEventItem) {
  const app = useApp.getState();
  const listed = listedConnection(app.connections, { folder: event.folder, id: event.connection });
  app.addTab(listed ? keyOf(listed) : null, event.statement);
  app.setSidebarSection("connections");
}
type Sub = "events" | "sessions";
const SUBS: Sub[] = ["events", "sessions"];

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export function ActivityTab() {
  const { t } = useTranslation("mcp");
  const [sub, setSub] = useState<Sub>("events");
  const [session, setSession] = useState<AuditSessionItem | null>(null);
  return (
    <>
    <PendingApprovals />
    <PagePanel
      title={t("activity.title")}
      titleId="mcp-activity-title"
      className="mcp-activity"
      action={
        <Segmented<Sub>
          label={t("activity.views")}
          value={sub}
          options={SUBS.map((name) => ({ value: name, label: t(`activity.${name}`) }))}
          onChange={(name) => {
            setSub(name);
            if (name === "sessions") setSession(null);
          }}
        />
      }
    >
      <div className="page-panel-body">
        {sub === "events" && <Events session={session} onLeaveSession={() => setSession(null)} />}
        {sub === "sessions" && (
          <Sessions
            onOpen={(s) => {
              setSession(s);
              setSub("events");
            }}
          />
        )}
      </div>
    </PagePanel>
    </>
  );
}

/** Agents' writes waiting for the person's approval (ADR-071, point 12), at the top, from the
 *  core's own list: not audit entries, which cannot change. The same Approve and Deny as the
 *  dialog; the core says what an answer did. Nothing is drawn while none waits. */
function PendingApprovals() {
  const { t } = useTranslation("mcp");
  const pending = usePendingApprovals();
  const now = useNow((pending?.length ?? 0) > 0);
  const [busy, setBusy] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (!pending || pending.length === 0) return null;

  async function answer(request: PendingApprovalItem, approve: boolean) {
    setBusy(request.id);
    setError(null);
    try {
      const done = await answerApproval(request.id, approve ? { kind: "approve" } : { kind: "deny", note: null });
      switch (done.kind) {
        case "answered":
          break;
        case "expired":
        case "notPending":
          setError(t("approval.noLongerWaits", { connection: visibleName(request.connectionName) }));
          break;
        case "readOnlyFailed":
          setError(t("approval.readOnlyFailed", { error: done.message }));
          break;
        default: {
          const never: never = done;
          return never;
        }
      }
    } catch (e) {
      setError(t("approval.couldNotAnswer", { error: message(e) }));
    } finally {
      setBusy(null);
    }
  }

  return (
    <PagePanel title={t("approval.pendingTitle", { count: pending.length })} titleId="mcp-pending-title" className="mcp-pending">
      {error && <p className="error page-panel-note" role="alert">{error}</p>}
      <ul className="page-list mcp-pending-list" aria-labelledby="mcp-pending-title">
        {pending.map((request) => (
          <li key={request.id} className="mcp-pending-row" data-approval={request.id}>
            <div className="mcp-pending-text">
              <div className="mcp-pending-head">
                <ApprovalConnection request={request} />
                <StatementSummary request={request} />
                <span className="muted">
                  {t("approval.from", { client: visibleName(request.clientName) })} · {t("approval.left", { time: timeLeftText(secondsLeft(request.deadlineMs, now)) })}
                </span>
              </div>
              <StatementText statement={request.statement} label={t("approval.statement")} className="mcp-pending-statement" />
            </div>
            <div className="mcp-pending-actions">
              <button type="button" disabled={busy !== null} onClick={() => void answer(request, false)}>
                {t("approval.deny")}
              </button>
              <button type="button" disabled={busy !== null} onClick={() => void answer(request, true)}>
                {t("approval.approve")}
              </button>
            </div>
          </li>
        ))}
      </ul>
    </PagePanel>
  );
}

function Events({ session, onLeaveSession }: { session: AuditSessionItem | null; onLeaveSession(): void }) {
  const { t, i18n } = useTranslation("mcp");
  const dates = useMemo(() => new Intl.DateTimeFormat(i18n.language, { dateStyle: "short", timeStyle: "medium" }), [i18n.language]);
  const [search, setSearch] = useState("");
  const [query, setQuery] = useState("");
  const [tool, setTool] = useState("");
  const [status, setStatus] = useState<StatusChoice>("");
  const [folder, setFolder] = useState<FolderChoice>({ kind: "all" });
  /** The folders the log records (ADR-075), as the core lists them. */
  const [folders, setFolders] = useState<string[]>([]);
  const folderNames = useMemo(() => new Map(folders.map((root, i) => [root, folderLabels(folders)[i]])), [folders]);
  const [events, setEvents] = useState<AuditEventItem[]>([]);
  const [total, setTotal] = useState(0);
  const [tools, setTools] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [refresh, setRefresh] = useState(0);
  const [confirmClear, setConfirmClear] = useState(false);

  useEffect(() => {
    const timer = window.setTimeout(() => setQuery(search.trim()), 200);
    return () => window.clearTimeout(timer);
  }, [search]);

  const filter = useMemo(
    () => ({
      search: query,
      tool: tool || null,
      status: status === "functionNotListed" ? ("refused" as const) : status || null,
      session: session?.session ?? null,
      folder: folderFilter(folder),
      refusal: status === "functionNotListed" ? ("functionNotListed" as const) : null,
    }),
    [query, tool, status, session, folder],
  );
  /** Per connection and function, the calls refused for a function not on the list, as the
   *  core counts them among what the filter keeps; shown with that filter only. */
  const [refusedFunctions, setRefusedFunctions] = useState<RefusedFunctionItem[]>([]);

  useEffect(() => {
    let current = true;
    setLoading(true);
    setError(null);
    Promise.all([
      call(commands.auditEvents(filter, 0, PAGE)),
      call(commands.auditTools()),
      call(commands.auditFolders()),
      filter.refusal ? call(commands.auditRefusedFunctions(filter)) : Promise.resolve([]),
    ])
      .then(([page, toolNames, folderRoots, counts]) => {
        if (!current) return;
        setEvents(page.events);
        setTotal(page.total);
        setTools(toolNames);
        setFolders(folderRoots);
        setRefusedFunctions(counts);
      })
      .catch((e: unknown) => current && setError(message(e)))
      .finally(() => current && setLoading(false));
    return () => {
      current = false;
    };
  }, [filter, refresh]);

  const loadMore = useCallback(async () => {
    try {
      const page = await call(commands.auditEvents(filter, events.length, PAGE));
      setEvents((shown) => [...shown, ...page.events]);
      setTotal(page.total);
    } catch (e) {
      setError(message(e));
    }
  }, [filter, events.length]);

  async function exportAs(format: "csv" | "json") {
    setNotice(null);
    const path = await chooseSavePath({
      defaultPath: `spelaiondb-mcp-activity.${format}`,
      filters: [{ name: format.toUpperCase(), extensions: [format] }],
    });
    if (!path) return;
    try {
      const written = await call(commands.exportAudit(filter, format, path));
      setNotice(t("activity.exported", { count: written, path }));
    } catch (e) {
      setError(message(e));
    }
  }

  async function clear() {
    setConfirmClear(false);
    try {
      const removed = await call(commands.clearAudit());
      setNotice(t("activity.cleared", { count: removed }));
      onLeaveSession();
      setRefresh((n) => n + 1);
    } catch (e) {
      setError(message(e));
    }
  }

  return (
    <div className="mcp-events">
      <div className="mcp-activity-bar">
        <input
          type="search"
          aria-label={t("activity.search")}
          placeholder={t("activity.search")}
          value={search}
          onChange={(e) => setSearch(e.currentTarget.value)}
        />
        <select aria-label={t("activity.tool")} value={tool} onChange={(e) => setTool(e.currentTarget.value)}>
          <option value="">{t("activity.allTools")}</option>
          {tools.map((name) => (
            <option key={name} value={name}>{name}</option>
          ))}
        </select>
        <select aria-label={t("activity.status")} value={status} onChange={(e) => setStatus(e.currentTarget.value as StatusChoice)}>
          <option value="">{t("activity.allStatuses")}</option>
          {(["ok", "error", "refused", "cleared"] as AuditStatusItem[]).map((s) => (
            <option key={s} value={s}>{t(`activity.statusName.${s}`)}</option>
          ))}
          <option value="functionNotListed">{t("activity.functionNotListed")}</option>
        </select>
        <select
          aria-label={t("activity.folder")}
          value={folder.kind === "folder" ? `folder:${folder.root}` : folder.kind}
          onChange={(e) => {
            const value = e.currentTarget.value;
            setFolder(value.startsWith("folder:") ? { kind: "folder", root: value.slice("folder:".length) } : value === "noFolder" ? { kind: "noFolder" } : { kind: "all" });
          }}
        >
          <option value="all">{t("activity.allFolders")}</option>
          {folders.map((root) => (
            <option key={root} value={`folder:${root}`} title={root}>{folderNames.get(root)}</option>
          ))}
          <option value="noFolder">{t("activity.noFolder")}</option>
        </select>
        <button onClick={() => setRefresh((n) => n + 1)}>{t("activity.refresh")}</button>
        <span className="muted mcp-count" role="status" aria-live="polite">
          {loading ? t("activity.loading") : t("activity.count", { count: total })}
        </span>
        <span className="mcp-activity-actions">
          <button onClick={() => void exportAs("csv")} disabled={total === 0}>{t("activity.exportCsv")}</button>
          <button onClick={() => void exportAs("json")} disabled={total === 0}>{t("activity.exportJson")}</button>
          {/* It only opens the confirmation: that dialog's "Clear the log" is the danger button. */}
          <button onClick={() => setConfirmClear(true)}>{t("activity.clear")}</button>
        </span>
      </div>
      {session && (
        <p className="mcp-session-filter">
          {t("activity.inSession", { client: session.client, start: dates.format(new Date(session.startedMs)) })}{" "}
          <button className="link" onClick={onLeaveSession}>{t("activity.allSessions")}</button>
        </p>
      )}
      {error && <p className="error" role="alert">{error}</p>}
      {notice && <p className="mcp-notice">{notice}</p>}
      {status === "functionNotListed" && refusedFunctions.length > 0 && (
        <table className="mcp-refused-functions" aria-label={t("activity.refusedFunctions")}>
          <caption>{t("activity.refusedFunctions")}</caption>
          <thead>
            <tr>
              <th>{t("activity.folder")}</th>
              <th>{t("activity.connection")}</th>
              <th>{t("activity.function")}</th>
              <th className="count">{t("activity.calls")}</th>
            </tr>
          </thead>
          <tbody>
            {refusedFunctions.map((r) => (
              <tr key={`${r.folder ?? ""}\u0000${r.connection}\u0000${r.function}`} data-connection={r.connection}>
                <td title={r.folder === null ? t("activity.noFolderHint") : shownPath(r.folder)}>{r.folder === null ? <span className="muted">{t("activity.noFolder")}</span> : (folderNames.get(r.folder) ?? r.folder)}</td>
                <td>{r.connection}</td>
                <td><code>{r.function}</code></td>
                <td className="count">{r.count}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {!loading && events.length === 0 ? (
        <div className="mcp-empty">
          <p>{query || tool || status || session || folder.kind !== "all" ? t("activity.noMatch") : t("activity.empty")}</p>
        </div>
      ) : (
        <table className="mcp-events-table" aria-label={t("activity.events")}>
          <thead>
            <tr>
              <th>{t("activity.time")}</th>
              <th>{t("activity.folder")}</th>
              <th>{t("activity.connection")}</th>
              <th>{t("activity.database")}</th>
              <th>{t("activity.tool")}</th>
              <th>{t("activity.statement")}</th>
              <th>{t("activity.status")}</th>
              <th>{t("activity.duration")}</th>
            </tr>
          </thead>
          <tbody>
            {events.map((e) => (
              <tr key={e.id}>
                <td className="nowrap">{dates.format(new Date(e.atMs))}</td>
                <td title={e.folder === null ? t("activity.noFolderHint") : shownPath(e.folder)}>{e.folder === null ? <span className="muted">{t("activity.noFolder")}</span> : (folderNames.get(e.folder) ?? e.folder)}</td>
                <td>{e.connection}</td>
                <td title={e.database ? undefined : t("activity.noDatabaseHint")}>{e.database ?? <span className="muted">—</span>}</td>
                <td>{e.tool ?? "—"}</td>
                <td>
                  <code className="mcp-statement">{e.statement}</code>
                  {e.detail && <div className="muted mcp-detail">{e.detail}</div>}
                  {(e.action === "read" || e.action === "write") && e.statement.trim() !== "" && (
                    <button className="ghost small mcp-open" onClick={() => openInEditor(e)}>
                      {t("activity.openInEditor")}
                    </button>
                  )}
                </td>
                <td className="nowrap">
                  {e.action !== "unknown" && <span className={`mcp-action mcp-action-${e.action}`}>{t(`activity.action.${e.action}`)}</span>}{" "}
                  <span className={`badge mcp-status mcp-status-${e.status}`}>{t(`activity.statusName.${e.status}`)}</span>
                  {e.approval !== null && <div className="muted mcp-approval">{t(`activity.approval.${e.approval}`)}</div>}
                </td>
                <td className="nowrap">{e.durationMs === null ? "—" : t("activity.ms", { ms: e.durationMs })}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {events.length < total && (
        <button onClick={() => void loadMore()}>{t("activity.loadMore")}</button>
      )}
      {confirmClear && (
        <DialogFrame
          title={t("activity.clearTitle")}
          onClose={() => setConfirmClear(false)}
          onKeyDown={(e) => {
            if (e.key === "Escape") { e.stopPropagation(); setConfirmClear(false); }
          }}
          footer={
            <DialogFooter>
              <button onClick={() => setConfirmClear(false)}>{t("install.cancel")}</button>
              <button className="danger" onClick={() => void clear()}>{t("activity.clearConfirm")}</button>
            </DialogFooter>
          }
        >
          <p>{t("activity.clearBody")}</p>
        </DialogFrame>
      )}
    </div>
  );
}

function Sessions({ onOpen }: { onOpen(session: AuditSessionItem): void }) {
  const { t, i18n } = useTranslation("mcp");
  const dates = useMemo(() => new Intl.DateTimeFormat(i18n.language, { dateStyle: "short", timeStyle: "medium" }), [i18n.language]);
  const [sessions, setSessions] = useState<AuditSessionItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    call(commands.auditSessions()).then(setSessions, (e: unknown) => setError(message(e)));
  }, []);
  if (error) return <p className="error" role="alert">{error}</p>;
  if (!sessions) return <p className="muted">{t("activity.loading")}</p>;
  if (sessions.length === 0) return <div className="mcp-empty"><p>{t("activity.noSessions")}</p></div>;
  return (
    <table className="mcp-events-table" aria-label={t("activity.sessions")}>
      <thead>
        <tr>
          <th>{t("activity.client")}</th>
          <th>{t("activity.start")}</th>
          <th>{t("activity.end")}</th>
          <th>{t("activity.calls")}</th>
          <th />
        </tr>
      </thead>
      <tbody>
        {sessions.map((s) => (
          <tr key={s.session} data-session={s.session}>
            <td>{s.client}</td>
            <td className="nowrap">{dates.format(new Date(s.startedMs))}</td>
            <td className="nowrap">{dates.format(new Date(s.endedMs))}</td>
            <td>
              {t("activity.callCount", { count: s.calls })}
              {s.refused > 0 && <span className="muted"> · {t("activity.refusedCount", { count: s.refused })}</span>}
              {s.failed > 0 && <span className="muted"> · {t("activity.failedCount", { count: s.failed })}</span>}
            </td>
            <td>
              <button onClick={() => onOpen(s)}>{t("activity.openSession")}</button>
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
