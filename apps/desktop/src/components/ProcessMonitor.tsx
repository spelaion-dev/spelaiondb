import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { explorerSession } from "../windowContext";
import { confirm } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { call, commands, type ConnectionItem } from "../api";
import type { LockSnapshotItem_Serialize as LockSnapshotItem, ProcessItem_Serialize as ProcessItem, ProcessSnapshotItem_Serialize as ProcessSnapshotItem, ServerSettingItem_Serialize as ServerSettingItem } from "../bindings";
import { openSession } from "../connect";
import { useApp } from "../store";
import { connectionTag, keyOf, sameConnection, tabOnConnection, type ConnectionKey } from "../connectionKey";
import { CONNECTING, DISCONNECTED, connectedWith, isConnected, isConnecting } from "../tabState";
import { EngineIcon } from "./EngineIcon";
import { Icon } from "./Icons";
import { ObjectSource } from "./ObjectBar";
import { LockView, SettingsView, SQL_PREVIEW, type ProcessActions } from "./ServerObservation";
import { ServerDashboard } from "./ServerDashboard";
import { HideSidePanelButton } from "./SidePanelButtons";
import { Segmented } from "./Segmented";

/** The monitor's views: its processes, their locks, the server's activity over time and its settings. */
type MonitorView = "processes" | "locks" | "dashboard" | "settings";
const VIEWS: MonitorView[] = ["processes", "locks", "dashboard", "settings"];

function supported(engine: string) { return ["mysql", "mariadb", "postgres", "sqlserver"].includes(engine); }
function message(error: unknown) { return error instanceof Error ? error.message : String(error); }

export function ProcessSidebar({ selected, onSelect }: { selected: ConnectionKey | null; onSelect(connection: ConnectionKey): void }) {
  const { t } = useTranslation("shell");
  const connections = useApp((s) => s.connections);
  const isSelected = (connection: ConnectionItem) => selected !== null && sameConnection(keyOf(connection), selected);
  return <aside id="processes-sidebar" className="sidebar process-sidebar">
    <div className="sidebar-header"><div className="workspace-name">{t("processMonitor.title")}</div><HideSidePanelButton /></div>
    <div className="tree">
      <div className="group-title">{t("connections")}</div>
      {connections.length === 0 && <div className="empty small">{t("processMonitor.noConnections")}</div>}
      {connections.map((connection) => <button key={connectionTag(keyOf(connection))} type="button" className={`process-connection ${isSelected(connection) ? "active" : ""}`}
        disabled={!supported(connection.engine)} title={supported(connection.engine) ? connection.name : t("processMonitor.unsupported")}
        aria-pressed={isSelected(connection)} onClick={() => onSelect(keyOf(connection))}>
        <EngineIcon engine={connection.engineMark} fallback={connection.engine} /><span className="process-connection-name">{connection.name}</span>
        {!supported(connection.engine) && <span className="muted small">{t("processMonitor.soon")}</span>}
      </button>)}
    </div>
  </aside>;
}

export function ProcessMonitor({ connection, onOpenEditor }: { connection: ConnectionItem; onOpenEditor(): void }) {
  const { t, i18n } = useTranslation("shell");
  const [snapshot, setSnapshot] = useState<ProcessSnapshotItem | null>(null);
  const [locks, setLocks] = useState<LockSnapshotItem | null>(null);
  const [settings, setSettings] = useState<ServerSettingItem[] | null>(null);
  const [view, setView] = useState<MonitorView>("processes");
  const viewRef = useRef<MonitorView>("processes");
  viewRef.current = view;
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(true);
  const [attempt, setAttempt] = useState(0);
  const [intervalSeconds, setIntervalSeconds] = useState(0);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState("all");
  const [database, setDatabase] = useState("");
  const [updated, setUpdated] = useState<Date | null>(null);
  const session = useRef<string | null>(null);
  /** The monitor session once it is open, for the dashboard, whose sampler reads on it. */
  const [sessionId, setSessionId] = useState<string | null>(null);
  const inFlight = useRef(false);
  const sequence = useRef(0);
  const translate = useRef(t);
  translate.current = t;

  /** A view switched while a read was running: read again for it once that one ends. */
  const stale = useRef(false);
  const refresh = useCallback(async () => {
    const id = session.current;
    if (!id) return;
    if (inFlight.current) { stale.current = true; return; }
    inFlight.current = true;
    stale.current = false;
    setBusy(true);
    // Each view reads only what it shows; the lock view also needs the processes, for the
    // sessions' details and for the same checked actions as the process table.
    const current = viewRef.current;
    // The dashboard's sampler is the core's: nothing to read from here.
    if (current === "dashboard") {
      inFlight.current = false;
      setBusy(false);
      return;
    }
    try {
      if (current === "settings") {
        const next = await call(commands.serverSettings(id));
        if (session.current !== id) return;
        setSettings(next);
      } else {
        const next = await call(commands.listProcesses(id));
        const nextLocks = current === "locks" ? await call(commands.listLocks(id)) : null;
        if (session.current !== id) return;
        setSnapshot(next);
        if (nextLocks) setLocks(nextLocks);
      }
      setError(null);
      setUpdated(new Date());
    } catch (e) {
      if (session.current === id) setError(message(e));
    } finally {
      inFlight.current = false;
      if (session.current === id) setBusy(false);
      if (session.current === id && (stale.current || viewRef.current !== current)) window.setTimeout(() => void refreshRef.current(), 0);
    }
  }, []);
  const refreshRef = useRef(refresh);
  refreshRef.current = refresh;

  useEffect(() => {
    const token = ++sequence.current;
    const id = `process:${connection.id}:${crypto.randomUUID()}`;
    let opened = false;
    let disposed = false;
    async function connect() {
      try {
        // Reuse credentials from an open explorer or query without returning them to the UI.
        const key = keyOf(connection);
        const sources = [explorerSession(key), ...useApp.getState().tabs.filter((tab) => tabOnConnection(tab, key) && isConnected(tab)).map((tab) => tab.id)];
        let version: string | null = null;
        for (const source of sources) {
          try {
            const outcome = await call(commands.connectFromSession(source, id, null, false));
            // "connectAgain": edited since that session opened (SDB-426); connect below.
            if (outcome.kind === "connected") { version = outcome.serverVersion; break; }
          } catch { /* Try another open session. */ }
        }
        if (version === null && !disposed) version = (await openSession(id, key))?.version ?? null;
        if (version === null) {
          if (!disposed) { setBusy(false); setError(translate.current("processMonitor.cancelled")); }
          return;
        }
        opened = true;
        if (disposed || sequence.current !== token) {
          await call(commands.disconnect(id)).catch(() => undefined);
          return;
        }
        session.current = id;
        setSessionId(id);
        await refresh();
      } catch (e) {
        if (!disposed) { setBusy(false); setError(message(e)); }
      }
    }
    void connect();
    return () => {
      disposed = true;
      if (session.current === id) session.current = null;
      setSessionId((current) => current === id ? null : current);
      if (opened) void call(commands.disconnect(id)).catch(() => undefined);
    };
  }, [attempt, connection.id, refresh]);

  useEffect(() => {
    setError(null);
    void refresh();
  }, [view, refresh]);

  useEffect(() => {
    if (!intervalSeconds) return;
    const timer = window.setInterval(() => { if (document.visibilityState === "visible") void refresh(); }, intervalSeconds * 1000);
    return () => window.clearInterval(timer);
  }, [intervalSeconds, refresh]);

  const rows = snapshot?.processes ?? [];
  const databases = useMemo(() => [...new Set(rows.flatMap((row) => row.database ? [row.database] : []))].sort(), [rows]);
  const filtered = useMemo(() => {
    const query = search.trim().toLowerCase();
    return rows.filter((row) => {
      if (filter === "active" && row.activity !== "active" && row.activity !== "waiting" || filter === "idle" && row.activity !== "idle" || filter === "waiting" && row.activity !== "waiting") return false;
      if (database === "none" ? row.database !== null : database.startsWith("db:") && row.database !== database.slice(3)) return false;
      return !query || [row.id, row.user, row.host, row.database, row.command, row.state, row.sql].some((part) => part?.toLowerCase().includes(query));
    }).sort((a, b) => Number(b.seconds ?? 0) - Number(a.seconds ?? 0));
  }, [rows, search, filter, database]);
  const selected = filtered.find((row) => row.id === selectedId) ?? null;
  const own = selected?.id === snapshot?.ownId;
  const ownDatabase = rows.find((row) => row.id === snapshot?.ownId)?.database;
  const otherPostgresDatabase = connection.engine === "postgres" && !!selected?.database && selected.database !== ownDatabase;
  const cannotVerify = (connection.engine === "postgres" || connection.engine === "sqlserver") && !selected?.identity;
  const actions: ProcessActions = {
    disabled(row, terminate) {
      const verifiable = !((connection.engine === "postgres" || connection.engine === "sqlserver") && !row.identity);
      if (busy || row.id === snapshot?.ownId || connection.readOnly || !verifiable) return true;
      return !terminate && (connection.engine === "sqlserver" || row.activity === "idle" || row.activity === "unknown");
    },
    hints(row) {
      const hints: string[] = [];
      if (row.id === snapshot?.ownId) hints.push(t("processMonitor.ownHint"));
      if (connection.readOnly) hints.push(t("processMonitor.readOnly"));
      if ((connection.engine === "postgres" || connection.engine === "sqlserver") && !row.identity) hints.push(t("processMonitor.cannotVerify"));
      if (connection.engine === "sqlserver") hints.push(t("processMonitor.cancelUnavailable"));
      return hints;
    },
    act(row, terminate) { void act(row, terminate); },
  };

  async function act(row: ProcessItem, terminate: boolean) {
    const id = session.current;
    if (!id || inFlight.current) return;
    const ok = await confirm(t(terminate ? "processMonitor.confirmEnd" : "processMonitor.confirmCancel", { id: row.id, user: row.user, host: row.host, connection: connection.name }), { kind: "warning" });
    if (!ok || session.current !== id || inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    try {
      await call(commands.controlProcess(id, { id: row.id, user: row.user, host: row.host, command: row.command, sql: row.sql, identity: row.identity }, terminate, true));
      if (session.current === id) setError(null);
    } catch (e) {
      if (session.current === id) setError(message(e));
    } finally {
      inFlight.current = false;
      if (session.current === id) { setBusy(false); void refresh(); }
    }
  }

  async function openSql(row: ProcessItem) {
    if (!row.sql) return;
    const id = session.current;
    const tab = useApp.getState().addTab(keyOf(connection), row.sql);
    if (id) {
      useApp.getState().setConnection(tab, CONNECTING);
      try {
        // PostgreSQL sessions cannot switch databases after connecting. SQL Server and
        // MySQL can select the process's database when opening the query.
        const database = connection.engine === "postgres" ? null : row.database;
        const outcome = await call(commands.connectFromSession(id, tab, database, false));
        // Edited since the monitor's session opened (SDB-426): connect as a new tab does.
        const session = outcome.kind === "connected" ? { version: outcome.serverVersion } : await openSession(tab, keyOf(connection));
        const current = useApp.getState().tabs.find((item) => item.id === tab);
        if (!current || !tabOnConnection(current, keyOf(connection)) || !isConnecting(current)) { if (session !== null) await call(commands.disconnect(tab)); return; }
        if (session === null) { useApp.getState().setConnection(tab, DISCONNECTED); return; }
        if (outcome.kind === "connectAgain" && database) await call(commands.selectDatabase(tab, database)).catch(() => undefined);
        useApp.getState().setConnection(tab, connectedWith(session));
      } catch {
        const current = useApp.getState().tabs.find((item) => item.id === tab);
        if (current && tabOnConnection(current, keyOf(connection)) && isConnecting(current)) useApp.getState().setConnection(tab, DISCONNECTED);
      }
    }
    if (session.current === id) onOpenEditor();
  }

  // One plain object panel (ADR-100, point 2): the object bar (the connection, the view and its
  // tools at the right), then the view's rows divided by a line: its filters, the problems, the
  // list with its details, and its status line.
  return <section className="process-monitor object-panels" aria-label={t("processMonitor.title")}>
    <div className="object-panel object-panel-plain">
      <div className="object-bar">
        <ObjectSource connection={keyOf(connection)} />
        <Segmented<MonitorView>
          label={t("processMonitor.view")}
          value={view}
          options={VIEWS.map((name) => ({ value: name, label: t(`processMonitor.views.${name}`) }))}
          onChange={setView}
        />
        {view !== "dashboard" && <div className="object-tools process-tools" role="toolbar" aria-label={t("processMonitor.tools")}>
          <span className="process-status" role="status">{busy ? t("processMonitor.loading") : updated ? t("processMonitor.updated", { time: updated.toLocaleTimeString(i18n.language) }) : ""}</span>
          <label className="process-refresh-label">{t("processMonitor.autoRefresh")}
            <select aria-label={t("processMonitor.autoRefresh")} value={intervalSeconds} onChange={(e) => setIntervalSeconds(Number(e.target.value))}>
              <option value={0}>{t("processMonitor.off")}</option><option value={5}>5 s</option><option value={10}>10 s</option><option value={30}>30 s</option>
            </select>
          </label>
          <button onClick={() => void refresh()} disabled={busy || !session.current} title={t("processMonitor.refresh")}><Icon name="refresh" /> {t("processMonitor.refresh")}</button>
        </div>}
      </div>
      {view === "processes" && <div className="process-toolbar">
        <input type="search" aria-label={t("processMonitor.search")} placeholder={t("processMonitor.search")} value={search} onChange={(e) => setSearch(e.target.value)} />
        <select aria-label={t("processMonitor.state")} value={filter} onChange={(e) => setFilter(e.target.value)}>
          <option value="all">{t("processMonitor.allStates")}</option><option value="active">{t("processMonitor.active")}</option><option value="idle">{t("processMonitor.idle")}</option><option value="waiting">{t("processMonitor.waiting")}</option>
        </select>
        <select aria-label={t("processMonitor.database")} value={database} onChange={(e) => setDatabase(e.target.value)}>
          <option value="">{t("processMonitor.allDatabases")}</option><option value="none">{t("processMonitor.noDatabase")}</option>
          {databases.map((name) => <option key={name} value={`db:${name}`}>{name}</option>)}
        </select>
      </div>}
      {error && <div className="object-row"><span className="error" role="alert">{error}</span>{!session.current && <button onClick={() => { setError(null); setBusy(true); setAttempt((n) => n + 1); }}>{t("processMonitor.retry")}</button>}</div>}
      {snapshot?.limited && (view === "processes" || view === "locks") && <div className="object-row"><span className="process-warning" role="status">{t("processMonitor.limitedVisibility")}</span></div>}
      {view === "locks" && locks?.truncated && <div className="object-row"><span className="process-warning" role="status">{t("locks.truncated")}</span></div>}
      {view === "locks" && <LockView snapshot={locks} processes={rows} busy={busy} actions={actions} />}
      {view === "settings" && <SettingsView settings={settings} busy={busy} />}
      {view === "dashboard" && <ServerDashboard session={sessionId} engine={connection.engine} />}
      {view === "processes" && <><div className="process-content">
        <div className="process-table-wrap">
          <table className="process-table">
            <thead><tr>{["id", "user", "host", "database", "command", "seconds", "state", "sql"].map((name) => <th key={name}>{t(`processMonitor.${name}`)}</th>)}</tr></thead>
            <tbody>{filtered.map((row) => <tr key={row.id} tabIndex={0} aria-selected={selectedId === row.id} onClick={() => setSelectedId(row.id)} onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); setSelectedId(row.id); } }}>
              <td className="process-id">{row.id}{row.id === snapshot?.ownId && <span className="process-own" title={t("processMonitor.ownHint")}> {t("processMonitor.ownLabel")}</span>}</td><td>{row.user}</td><td>{row.host}</td><td>{row.database ?? "—"}</td><td><span className={`process-state ${row.activity === "idle" ? "idle" : "active"}`}>{row.command}</span></td><td className="process-seconds">{row.seconds ?? "—"}</td><td>{row.state ?? "—"}</td><td className="process-sql">{row.sql?.slice(0, SQL_PREVIEW) ?? "—"}</td>
            </tr>)}</tbody>
          </table>
          {!busy && snapshot && filtered.length === 0 && <div className="empty">{t("processMonitor.noResults")}</div>}
        </div>
        <aside className="process-details" aria-label={t("processMonitor.details")}>
          <div className="process-details-header">{t("processMonitor.details")}{selected && <span className="muted">#{selected.id}</span>}</div>
          {selected ? <>
            <dl><dt>{t("processMonitor.user")}</dt><dd>{selected.user || "—"}</dd><dt>{t("processMonitor.host")}</dt><dd>{selected.host || "—"}</dd><dt>{t("processMonitor.database")}</dt><dd>{selected.database ?? "—"}</dd><dt>{t("processMonitor.state")}</dt><dd>{selected.state ?? selected.command}</dd></dl>
            <div className="process-sql-label">SQL</div><pre className="process-sql-detail">{selected.sql ?? t("processMonitor.noSql")}</pre>
            <div className="process-details-actions">
              <button disabled={!selected.sql} onClick={() => { if (selected.sql) void navigator.clipboard.writeText(selected.sql).catch((e) => setError(message(e))); }}>{t("processMonitor.copySql")}</button>
              <button disabled={!selected.sql || selected.sqlTruncated || otherPostgresDatabase} title={selected.sqlTruncated ? t("processMonitor.sqlCut") : otherPostgresDatabase ? t("processMonitor.otherDatabase") : undefined} onClick={() => void openSql(selected)}>{t("processMonitor.openSql")}</button>
              <button title={connection.engine === "sqlserver" ? t("processMonitor.cancelUnavailable") : undefined} disabled={busy || own || connection.readOnly || cannotVerify || connection.engine === "sqlserver" || selected.activity === "idle" || selected.activity === "unknown"} onClick={() => void act(selected, false)}>{t("processMonitor.cancelQuery")}</button>
              <button className="danger-text" disabled={busy || own || connection.readOnly || cannotVerify} onClick={() => void act(selected, true)}>{t("processMonitor.endConnection")}</button>
              {own && <span className="muted small">{t("processMonitor.ownHint")}</span>}
              {connection.readOnly && <span className="muted small">{t("processMonitor.readOnly")}</span>}
              {cannotVerify && <span className="muted small">{t("processMonitor.cannotVerify")}</span>}
              {otherPostgresDatabase && <span className="muted small">{t("processMonitor.otherDatabase")}</span>}
              {selected.sqlTruncated && <span className="muted small">{t("processMonitor.sqlCut")}</span>}
              {connection.engine === "postgres" && selected.sql && <span className="muted small">{t("processMonitor.postgresSqlLimit")}</span>}
            </div>
          </> : <div className="empty small">{t("processMonitor.selectRow")}</div>}
        </aside>
      </div>
      <footer className="process-footer"><span>{t("processMonitor.count", { shown: filtered.length, total: rows.length })}</span><span>{t("processMonitor.visibility")}</span></footer></>}
    </div>
  </section>;
}
