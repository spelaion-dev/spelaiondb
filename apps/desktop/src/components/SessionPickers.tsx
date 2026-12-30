// A tab's database and schema pickers (ADR-037, ADR-074, ADR-094): an editor tab's and a
// notebook tab's (SDB-536), which run on a session of their own the same way.
//
// - The `USE` picker (MySQL, MariaDB, SurrealDB, and a SQL Server connection that opens only its
//   own database) moves the session to another database of its server.
// - The tab's database (PostgreSQL, and SQL Server where the connection opens several) is a
//   disconnect and a connect, never a switch; nothing is run again.
// - The schema picker, where the session has a schema of its own and no database picker does
//   it (PostgreSQL, DuckDB), shows and changes where unqualified names are found.
//
// What the session is on is the core's answer, read after connecting and after each run (a `USE`
// or `SET search_path` in it moves it); the page never keeps its own idea of it.

import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { call, commands } from "../api";
import type { ExplorerDatabaseItem_Serialize as ExplorerDatabaseItem } from "../bindings";
import { confirmOpenTransactions, moveTabToDatabase } from "../connect";
import { tabConnectionOf } from "../connectionKey";
import { useEngineInfo } from "../engines";
import { useApp, type Tab } from "../store";
import { CONNECTING, DISCONNECTED, connectedWith, serverVersion, statusName } from "../tabState";
import type { ConnectionItem } from "../api";

/** Engines whose sessions can change database with `USE` (a selector per tab). */
function databaseSwitching(engine: string | undefined): boolean {
  // SurrealDB's picker moves a session to another namespace's database (SDB-334).
  return engine === "mysql" || engine === "mariadb" || engine === "sqlserver" || engine === "surrealdb";
}

/** Engines whose connection may open other databases of its server, each in a session of its own
 *  (ADR-074, ADR-094): whether it does is the core's answer (`connectionDatabases`). */
function opensOtherDatabases(engine: string | undefined): boolean {
  return engine === "postgres" || engine === "sqlserver";
}

/** The databases a tab can open a session on, as the core lists them once it connects (its
 *  connection's own first): still being asked, none to choose from, or several. */
type TabDatabases =
  | { kind: "asking" }
  | { kind: "none" }
  | { kind: "several"; databases: ExplorerDatabaseItem[] };

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** What the tab using the pickers decides itself. Read when an action runs, so it may change
 *  between renders. */
export type SessionPickerHost = {
  /** A script or a load of the tab runs: the lists are read again once it ends. */
  running: boolean;
  /** Why the tab cannot move to another database now (unsaved edits, a page loading), or
   *  `null` when it can. */
  blocked(): string | null;
  /** The tab moved to another database: the rows on screen were read in the old one. */
  onMoved(): void;
  onNotice(notice: { text: string; error: boolean }): void;
};

export type SessionPickers = ReturnType<typeof useSessionPickers>;

/** The pickers' state for `tab` on `connection`. A table data tab has none. */
export function useSessionPickers(tab: Tab, connection: ConnectionItem | null, host: SessionPickerHost) {
  const { t } = useTranslation("editor");
  const updateTab = useApp((s) => s.updateTab);
  const setConnection = useApp((s) => s.setConnection);
  const latest = useRef(host);
  latest.current = host;
  const tabStatus = statusName(tab);
  const running = host.running;
  const supportsDatabase = !tab.table && databaseSwitching(connection?.engine);
  // A schema picker where the session has a schema of its own and no database picker does it
  // (PostgreSQL, DuckDB): it shows, and changes, where unqualified names are found (ADR-037).
  const engineInfo = useEngineInfo(connection?.engine);
  const supportsSchema = !tab.table && !supportsDatabase && Boolean(engineInfo?.sessionSchema);
  // Behind a pooler in transaction mode the session keeps no schema of its own (SDB-396): the
  // picker shows where names are found but cannot change it (the core refuses too).
  const schemaPooled = connection?.pooler === "transaction";
  const [schemas, setSchemas] = useState<string[]>([]);
  const [schema, setSchema] = useState<string | null>(null);
  const [schemaBusy, setSchemaBusy] = useState(false);
  const [schemaRefresh, setSchemaRefresh] = useState(0);
  const [databases, setDatabases] = useState<string[]>([]);
  const [database, setDatabase] = useState<string | null>(null);
  const [databaseBusy, setDatabaseBusy] = useState(false);
  const [databaseError, setDatabaseError] = useState(false);
  /** A PostgreSQL or SQL Server connection that opens several databases (ADR-074, SDB-505,
   *  ADR-094): the databases the tab can be on. While it is asked, a SQL Server tab offers no
   *  `USE` picker, which such a connection never uses. */
  const [tabDatabaseChoice, setTabDatabases] = useState<TabDatabases>({ kind: "asking" });
  const tabDatabases = tabDatabaseChoice.kind === "several" ? tabDatabaseChoice.databases : null;
  /** The `USE` picker: on MySQL and MariaDB, and on a SQL Server connection that opens only its own
   *  database (ADR-094 point 2). */
  const usePicker = supportsDatabase && tabDatabaseChoice.kind === "none";
  const [tabDatabaseBusy, setTabDatabaseBusy] = useState(false);
  const [databaseRefresh, setDatabaseRefresh] = useState(0);
  const databaseBusyRef = useRef(false);

  // Read the server state after connecting and after each script, including failed scripts:
  // a USE earlier in a script can succeed even when a later statement fails.
  useEffect(() => {
    if (!supportsDatabase || tabStatus !== "connected") {
      setDatabase(null);
      setDatabases([]);
      setDatabaseError(false);
      databaseBusyRef.current = false;
      setDatabaseBusy(false);
      return;
    }
    if (running) return;
    let cancelled = false;
    databaseBusyRef.current = true;
    setDatabaseBusy(true);
    Promise.all([call(commands.listDatabases(tab.id)), call(commands.currentDatabase(tab.id))])
      .then(([names, current]) => {
        if (cancelled) return;
        setDatabases(names);
        setDatabase(current);
        setDatabaseError(false);
      })
      .catch((e: unknown) => {
        if (!cancelled) {
          setDatabase(null);
          setDatabases([]);
          setDatabaseError(true);
          latest.current.onNotice({ text: message(e), error: true });
        }
      })
      .finally(() => {
        if (!cancelled) {
          databaseBusyRef.current = false;
          setDatabaseBusy(false);
        }
      });
    return () => { cancelled = true; };
  }, [supportsDatabase, tab.id, tabStatus, tab.connectionId, tab.connectionFolder, running, databaseRefresh]);

  // The session's schema, read after connecting and after each script (a SET search_path in
  // it changes it), as the database is.
  useEffect(() => {
    if (!supportsSchema || tabStatus !== "connected") {
      setSchema(null);
      setSchemas([]);
      return;
    }
    if (running) return;
    let cancelled = false;
    Promise.all([call(commands.listSchemas(tab.id, null, false)), call(commands.activeSchema(tab.id))])
      .then(([list, current]) => {
        if (cancelled) return;
        setSchemas(list.filter((item) => !item.system || item.name === current).map((item) => item.name));
        setSchema(current);
      })
      .catch(() => {
        if (!cancelled) {
          setSchemas([]);
          setSchema(null);
        }
      });
    return () => { cancelled = true; };
  }, [supportsSchema, tab.id, tabStatus, tab.connectionId, tab.connectionFolder, running, schemaRefresh]);

  async function changeSchema(next: string) {
    if (!next || schemaBusy) return;
    setSchemaBusy(true);
    try {
      await call(commands.setActiveSchema(tab.id, next));
      setSchema(next);
    } catch (e) {
      latest.current.onNotice({ text: message(e), error: true });
    } finally {
      setSchemaBusy(false);
      setSchemaRefresh((n) => n + 1);
    }
  }

  // Which databases a PostgreSQL or SQL Server tab can be on is the core's answer, read once it
  // connects.
  useEffect(() => {
    if (tab.table || tabStatus !== "connected" || !opensOtherDatabases(connection?.engine)) {
      setTabDatabases({ kind: "none" });
      return;
    }
    let cancelled = false;
    setTabDatabases((current) => current.kind === "several" ? current : { kind: "asking" });
    void call(commands.connectionDatabases(tab.id))
      .then((listed) => { if (!cancelled) setTabDatabases(listed.kind === "several" ? { kind: "several", databases: listed.databases } : { kind: "none" }); })
      .catch(() => { if (!cancelled) setTabDatabases({ kind: "none" }); });
    return () => { cancelled = true; };
  }, [tab.id, tab.table, tabStatus, connection?.engine, tab.database]);

  /** The database the tab's picker shows: on SQL Server the one its session is in (a `USE` typed in
   *  the editor moves it, ADR-094 point 4), on PostgreSQL the one it connected to. */
  const tabDatabaseShown = connection?.engine === "sqlserver" && database !== null
    ? database
    : tab.database ?? tabDatabases?.find((d) => d.own)?.name ?? "";

  /** Another database for a PostgreSQL or SQL Server tab (ADR-074 point 4, ADR-094 point 4): a
   *  disconnect and a connect, never a switch (on SQL Server never a `USE`). Refused while a
   *  script runs (the core refuses too), asked about like any disconnect while a transaction is
   *  open (ADR-031); nothing is run again, and the rows on screen, read by the old session, stop
   *  being editable (ADR-061). The old session stays if the new one fails, or if the user cancels
   *  the password its own database needs since the connection was edited (SDB-853). */
  async function changeTabDatabase(next: string) {
    const own = tabDatabases?.find((d) => d.own)?.name ?? null;
    if (!next || !tab.connectionId || next === tabDatabaseShown || latest.current.running || tabDatabaseBusy) return;
    const identity = tabConnectionOf(tab.connectionId, tab.connectionFolder);
    const blocked = latest.current.blocked();
    if (blocked) { latest.current.onNotice({ text: blocked, error: true }); return; }
    if (!(await confirmOpenTransactions([tab.id], "disconnect"))) return;
    // The old session stays if the new one fails: the tab is still connected to it.
    const current = useApp.getState().tabs.find((item) => item.id === tab.id);
    const before = current ? serverVersion(current) : null;
    const stay = () => setConnection(tab.id, before !== null ? connectedWith({ version: before }) : DISCONNECTED);
    setTabDatabaseBusy(true);
    setConnection(tab.id, CONNECTING);
    try {
      const session = await moveTabToDatabase(tab.id, identity, next);
      if (session === null) { stay(); return; }
      updateTab(tab.id, { database: next === own ? null : next });
      // The connection's new query tabs open on it from now on (SDB-636); local data only.
      void call(commands.rememberTabDatabase(identity, next === own ? null : next)).catch(() => undefined);
      setConnection(tab.id, connectedWith(session));
      latest.current.onMoved();
    } catch (e) {
      stay();
      latest.current.onNotice({ text: t("databaseChangeFailed", { database: next, detail: message(e) }), error: true });
    } finally {
      setTabDatabaseBusy(false);
    }
  }

  /** Moves the session to another database of its server with the engine's `USE`. */
  async function changeDatabase(next: string) {
    const blocked = latest.current.blocked();
    if (blocked) { latest.current.onNotice({ text: blocked, error: true }); return; }
    if (!next || databaseBusyRef.current) return;
    databaseBusyRef.current = true;
    setDatabaseBusy(true);
    try {
      await call(commands.selectDatabase(tab.id, next));
      setDatabase(next);
      // The rows on screen were read in the other database: read-only until run again
      // (SDB-137; the core refuses their edits too).
      latest.current.onMoved();
    } catch (e) {
      latest.current.onNotice({ text: message(e), error: true });
    } finally {
      databaseBusyRef.current = false;
      setDatabaseBusy(false);
    }
  }

  return {
    supportsDatabase, supportsSchema, schemaPooled, usePicker,
    database, databases, databaseBusy, databaseError, databaseBusyRef,
    tabDatabases, tabDatabaseShown, tabDatabaseBusy,
    schema, schemas, schemaBusy,
    changeDatabase, changeTabDatabase, changeSchema,
    /** Reads the database list again (its Retry button). */
    retryDatabases: () => setDatabaseRefresh((n) => n + 1),
    /** Reads the session's schema again (after the explorer set it). */
    refreshSchema: () => setSchemaRefresh((n) => n + 1),
  };
}

/** The pickers as the tab's toolbar or object bar draws them. `disabled`: what else keeps the tab
 *  from moving now (a run, a folder changing, a page loading); `onConnect`: the `USE` picker's
 *  "Connect to choose database" on a disconnected tab. */
export function SessionPickersView({ tab, pickers, disabled, onConnect }: { tab: Tab; pickers: SessionPickers; disabled: boolean; onConnect(): void }) {
  const { t } = useTranslation("editor");
  const workspaceChanging = useApp((s) => s.workspaceChanging);
  const tabStatus = statusName(tab);
  const { usePicker, database, databases, databaseBusy, databaseError, tabDatabases, tabDatabaseShown, tabDatabaseBusy, supportsSchema, schemaPooled, schema, schemas, schemaBusy } = pickers;
  return (
    <>
      {usePicker && (tabStatus === "connected" ? (
        <><span className="bar-picker"><select aria-label={t("database")} title={t("database")} value={database ?? ""} onChange={(e) => void pickers.changeDatabase(e.target.value)} disabled={disabled || databaseBusy || databaseError}>
          <option value="" disabled>{databaseBusy ? t("loadingDatabases") : databaseError ? t("databaseLoadFailed") : t("noDatabase")}</option>
          {database && !databases.includes(database) && <option value={database}>{database}</option>}
          {databases.map((name) => <option key={name} value={name}>{name}</option>)}
        </select></span>{databaseError && <button className="ghost" disabled={disabled || databaseBusy} onClick={pickers.retryDatabases}>{t("retryDatabases")}</button>}</>
      ) : (
        <button className="ghost" disabled={tabStatus === "connecting" || workspaceChanging} onClick={onConnect}>{t("connectToChooseDatabase")}</button>
      ))}
      {tabDatabases && tabStatus === "connected" && (
        <span className="bar-picker"><select
          aria-label={t("database")}
          title={t("databasePostgresHint")}
          name="tab-database"
          value={tabDatabaseShown}
          onChange={(e) => void pickers.changeTabDatabase(e.target.value)}
          disabled={disabled || tabDatabaseBusy}
        >
          {/* A database a `USE` moved the SQL Server session to, which the connection does not
              open: shown as where the session is, never offered (ADR-094 point 4). */}
          {tabDatabaseShown && !tabDatabases.some((d) => d.name === tabDatabaseShown) && (
            <option value={tabDatabaseShown} disabled>{tabDatabaseShown}</option>
          )}
          {/* A database with a connection of its own opens only there (ADR-074 point 3). */}
          {tabDatabases.filter((d) => !d.ownedBy).map((d) => (
            <option key={d.name} value={d.name}>{d.own ? t("databaseOwn", { name: d.name }) : d.name}</option>
          ))}
        </select></span>
      )}
      {supportsSchema && tabStatus === "connected" && (
        <span className="bar-picker"><select
          aria-label={t("schema")}
          title={schemaPooled ? t("schemaPooled") : t("schemaHint")}
          name="schema"
          value={schema ?? ""}
          onChange={(e) => void pickers.changeSchema(e.target.value)}
          disabled={schemaPooled || disabled || schemaBusy}
        >
          <option value="" disabled>{t("noSchema")}</option>
          {schema && !schemas.includes(schema) && <option value={schema}>{schema}</option>}
          {schemas.map((name) => <option key={name} value={name}>{name}</option>)}
        </select></span>
      )}
    </>
  );
}
