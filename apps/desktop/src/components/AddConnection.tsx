// "Add connection" wizard: 1) pick a database from the catalog, grouped by category;
// 2) fill in the engine's form, test it and save it. Validation and writing the file live
// in the core: this only collects what the user typed.

import { useCallback, useEffect, useRef, useState } from "react";
import { explorerSession } from "../windowContext";
import { type ConnectionKey, listedConnection, tabOnConnection } from "../connectionKey";
import { useTranslation } from "react-i18next";
import {
  call,
  commands,
  type ConnectionDraft,
  type EngineChangeItem,
  type EngineItem,
  type PasswordMode,
  type PoolerItem,
  type TlsModeItem,
  type TunnelItem,
  type UrlFields,
} from "../api";
import { tagsInUse } from "../connectionInfo";
import { tlsWarningText } from "../tlsWarning";
import type { AgentWritesItem, ConnectionFieldItem, ConnectionNameCheckItem, ConnectionTypeItem, FieldProblemItem, FunctionEntryProblemItem, TlsWarningItem } from "../bindings";
import { Icon } from "./Icons";
import { type ConnectionDialog, useApp, useDialogs } from "../store";
import { DISCONNECTED, questionOpen } from "../tabState";
import { ConnectionTypePicker, pickedType, useConnectionTypes } from "./ConnectionTypePicker";
import { EngineIcon } from "./EngineIcon";
import { TagInput } from "./TagInput";
import { refreshConnections } from "./Sidebar";
import { chooseFolder, chooseOpenFile, chooseSavePath } from "../dialogs";
import { confirmOpenTransactions, reviewChanges } from "../connect";
import { useKeychain } from "../keychain";
import { KeychainNote } from "./KeychainNote";
import { ensureEditorAccess } from "../connectionCopies";
import { saveHistoryPreference } from "../historyPreference";
import { fieldList } from "../fieldNames";
import { ConnectionImport, IMPORT_CLIENTS, type ImportClientId } from "./ConnectionImport";
import { ImportSources } from "./ImportSources";
import { TunnelEditor, type TunnelEditorMode } from "./TunnelEditor";
import { SaveInChoices, defaultRepository, firstFileHint } from "./SaveInChoices";
import { folderNames } from "../folderNames";
import { EMPTY_KUBERNETES, KubernetesTab, withoutProfileFields } from "./KubernetesTab";
import { ConnectionTestLog, TestSummary, useConnectionTest } from "./ConnectionTestLog";
import { installText, openPluginsPage, pluginNeeded, usePlugins } from "../plugins";
import { keyText } from "../shortcuts";

// "external": the engines of plugins the user added, which are not part of SpelaionDB (ADR-055).
const CATEGORIES = ["relational", "analytical", "nosql", "external"] as const;
const TLS_MODES: TlsModeItem[] = ["disable", "prefer", "require", "verify-ca", "verify-full"];

const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** File types of the embedded engines, for the open and save dialogs. */
const DATABASE_FILES: Record<string, { name: string; extensions: string[]; fallback: string }> = {
  sqlite: { name: "SQLite", extensions: ["sqlite", "db", "sqlite3", "db3"], fallback: "database.sqlite" },
  duckdb: { name: "DuckDB", extensions: ["duckdb", "db", "ddb"], fallback: "database.duckdb" },
  // Through the JDBC bridge (ADR-059): an H2 database is its `.mv.db` file, an HSQLDB one is
  // named by its `.script` (or `.properties`) file.
  h2: { name: "H2", extensions: ["db"], fallback: "database.mv.db" },
  hsqldb: { name: "HSQLDB", extensions: ["script", "properties"], fallback: "database.script" },
};
/** The engines opened through the JDBC bridge, whose form says what that needs. */
const JDBC_BRIDGED = new Set(["h2", "hsqldb"]);

export function AddConnection({ dialog }: { dialog: ConnectionDialog }) {
  const { t } = useTranslation("connections");
  const close = () => useApp.getState().setConnectionDialog(null);
  const editing = dialog.kind === "edit" ? dialog.connection : null;
  const [engines, setEngines] = useState<EngineItem[]>([]);
  const [engine, setEngine] = useState<EngineItem | null>(null);
  /** The server picked when it is a kind of another engine's connection (CockroachDB is a
   *  PostgreSQL connection, SDB-169): it names the form, the connection is `engine`'s. */
  const [kind, setKind] = useState<EngineItem | null>(null);
  const [prefill, setPrefill] = useState<UrlFields | null>(null);
  const [importing, setImporting] = useState<Importing>(dialog.kind === "add" && dialog.imports === true ? { kind: "list" } : { kind: "none" });
  const [initial, setInitial] = useState<ConnectionDraft | null>(null);
  const [revision, setRevision] = useState<string | null>(null);
  /** Whether the keychain holds the edited connection's password (never its value). */
  const [passwordStored, setPasswordStored] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  /** The engine the edited connection has on disk, and what switching it did (ADR-030). */
  const [savedEngine, setSavedEngine] = useState<string | null>(null);
  const [engineChange, setEngineChange] = useState<EngineChangeItem | null>(null);
  const [carriedPassword, setCarriedPassword] = useState("");

  /** The core maps the form to another engine; the form starts again with the result. */
  async function changeEngine(next: EngineItem, current: ConnectionDraft, password: string) {
    const mapped = await call(commands.changeConnectionEngine(current, next.id));
    setInitial(mapped.draft as ConnectionDraft);
    setEngine(next);
    setKind(engines.find((e) => e.id === (mapped.draft.fileFolder ? "file-folder" : mapped.draft.engineKind)) ?? null);
    setCarriedPassword(password);
    setEngineChange(next.id === savedEngine ? null : mapped.change);
  }

  useEffect(() => {
    void commands.engineCatalog().then(async (catalog) => {
      setEngines(catalog);
      if (!editing) return;
      try {
        if (!(await ensureEditorAccess(editing))) { close(); return; }
        // The "Serialize" variant only differs in optional markers: same fields.
        const edited = await call(commands.connectionDraft(editing));
        const draft = edited.draft as ConnectionDraft;
        setRevision(edited.revision);
        setPasswordStored(edited.passwordStored);
        setInitial(draft);
        setSavedEngine(draft.engine);
        // An engine of someone else's plugin is found by its name; one no added plugin serves
        // cannot be edited here, and says why.
        const found =
          draft.engine === "external"
            ? catalog.find((e) => e.externalEngine != null && e.externalEngine === draft.externalEngine)
            : catalog.find((e) => e.id === draft.engine);
        if (!found && draft.engine === "external") {
          setLoadError(t("externalMissing", { engine: draft.externalEngine ?? "" }));
          return;
        }
        setEngine(found ?? null);
        // A folder of files (SDB-316) is shown as its catalog entry, like when it was added.
        setKind(catalog.find((e) => e.id === (draft.fileFolder ? "file-folder" : draft.engineKind)) ?? null);
      } catch (e) {
        setLoadError(errorText(e));
      }
    });
    const onKey = (e: KeyboardEvent) => {
      // Dialogs opened on top (trust, SSH fingerprint…) handle their own Escape.
      if (e.key === "Escape" && !questionOpen(useDialogs.getState())) close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  return (
    <div className="modal-backdrop wizard-backdrop">
      <div className="modal wizard" role="dialog" aria-modal="true" aria-label={t("title")}>
        <div className="wizard-header">
          <h2>
            {engine && <EngineBadge engine={kind ?? engine} />}
            {editing
              ? t("editTitle", { name: initial?.name ?? editing.id })
              : importing.kind === "list"
                ? t("importer.sources.title")
                : importing.kind === "client"
                  ? t("importer.title", { client: IMPORT_CLIENTS.find((c) => c.id === importing.client)?.label })
                  : engine
                  ? t("formTitle", { engine: (kind ?? engine).name })
                  : t("title")}
          </h2>
          <button className="ghost" aria-label={t("close")} title={t("close")} onClick={close}>
            <Icon name="x" />
          </button>
        </div>
        {loadError ? (
          <p className="error wizard-error" role="alert">{loadError}</p>
        ) : editing ? (
          engine &&
          initial &&
          revision !== null && (
            <>
              {dialog.kind === "edit" && dialog.notice && (
                <p className="banner wizard-notice" role="status">
                  {dialog.notice}
                </p>
              )}
              <ConnectionForm
                // Another engine is another form, started from what the core mapped.
                key={engine.id}
                engine={engine}
                editing={editing}
                initial={initial}
                initialPassword={carriedPassword}
                revision={revision}
                passwordStored={passwordStored}
                // A kind (SDB-169) is its engine's connection: switching is between engines.
                engines={engines.filter((e) => e.available && e.engine === e.id)}
                savedEngine={savedEngine ?? engine.id}
                engineChange={engineChange}
                onChangeEngine={changeEngine}
                onCancel={close}
                onSaved={close}
              />
            </>
          )
        ) : importing.kind === "list" ? (
          <ImportSources onPick={(client, path) => setImporting({ kind: "client", client, path })} onBack={() => setImporting({ kind: "none" })} />
        ) : importing.kind === "client" ? (
          <ConnectionImport client={importing.client} initialDir={importing.path} onBack={() => setImporting({ kind: "list" })} onDone={close} />
        ) : engine ? (
          <ConnectionForm
            engine={engine}
            fileFolder={kind?.access === "folder"}
            engineKind={kind?.access === "network" ? kind.id : null}
            prefill={prefill ?? undefined}
            onBack={() => {
              setEngine(null);
              setKind(null);
              setPrefill(null);
            }}
            onCancel={close}
            onSaved={close}
          />
        ) : (
          <EnginePicker
            engines={engines}
            onImport={() => setImporting({ kind: "list" })}
            onPick={(picked, fields) => {
              const base = connectionEngine(engines, picked);
              if (!base) return;
              setKind(base === picked ? null : picked);
              // A kind starts from its server's port, user and database; the rest is the form's.
              setPrefill(
                fields ??
                  (base === picked
                    ? null
                    : {
                        engine: base.id,
                        host: "",
                        port: picked.defaultPort,
                        database: picked.defaultDatabase ?? "",
                        user: picked.defaultUser ?? "",
                        password: null,
                        tlsMode: null,
                      }),
              );
              setEngine(base);
            }}
          />
        )}
      </div>
    </div>
  );
}

/** Which import view the dialog shows (SDB-446): none (adding a connection), the list of
 *  clients, or one client's preview, from where it keeps its connections or a folder or file
 *  chosen on its row. */
type Importing =
  | { kind: "none" }
  | { kind: "list" }
  | { kind: "client"; client: ImportClientId; path: string | null };

function EngineBadge({ engine }: { engine: EngineItem }) {
  return (
    <EngineIcon engine={engine.id} fallback={engine.engine} />
  );
}

/** The catalog entry whose form a picked entry opens: itself, or for a kind of another
 *  engine's connection (SDB-169), that engine's. */
function connectionEngine(engines: EngineItem[], picked: EngineItem): EngineItem | null {
  // An engine of someone else's plugin is its own form.
  if (picked.externalEngine) return picked;
  if (!picked.engine || picked.engine === picked.id) return picked;
  return engines.find((e) => e.id === picked.engine && e.available) ?? null;
}

function EnginePicker({
  engines,
  onPick,
  onImport,
}: {
  engines: EngineItem[];
  onPick(engine: EngineItem, fields?: UrlFields): void;
  /** Opens the list of clients to import connections from (SDB-446). */
  onImport(): void;
}) {
  const { t } = useTranslation("connections");
  const { t: settings, i18n } = useTranslation("settings");
  const [search, setSearch] = useState("");
  const [url, setUrl] = useState("");
  const [urlError, setUrlError] = useState<string | null>(null);
  // Which engines need a plugin that is not installed: the core's overview, only shown here.
  const plugins = usePlugins((s) => s.overview);
  useEffect(() => void usePlugins.getState().load(), []);
  async function applyUrl() {
    setUrlError(null);
    try {
      const fields = await call(commands.parseConnectionUrl(url));
      const engine = engines.find((e) => e.id === fields.engine && e.available);
      const needed = engine ? pluginNeeded(plugins, engine.id) : null;
      if (engine && needed) setUrlError(t("needsPluginNote", { engine: engine.name, plugin: needed.name }));
      else if (engine) onPick(engine, fields);
      else setUrlError(t("url.unsupported"));
    } catch (e) {
      setUrlError(errorText(e));
    }
  }
  const query = search.trim().toLowerCase();
  const visible = engines.filter((e) => e.name.toLowerCase().includes(query));
  return (
    <div className="engine-picker">
      <p className="muted">{t("pickHint")}</p>
      <input
        type="search"
        autoFocus
        placeholder={t("search")}
        aria-label={t("search")}
        value={search}
        onChange={(e) => setSearch(e.target.value)}
      />
      <form
        className="url-import"
        onSubmit={(e) => {
          e.preventDefault();
          void applyUrl();
        }}
      >
        <input
          type="text"
          placeholder="postgres://user@host:5432/database"
          aria-label={t("url.label")}
          value={url}
          onChange={(e) => {
            setUrl(e.target.value);
            setUrlError(null);
          }}
          spellCheck={false}
          autoComplete="off"
        />
        <button type="submit" disabled={!url.trim()}>
          {t("url.use")}
        </button>
      </form>
      {urlError && (
        <p className="error small" role="alert">
          {urlError}
        </p>
      )}
      <div className="import-row">
        <button type="button" onClick={onImport}>
          {t("importer.open")}
        </button>
      </div>
      <div className="engine-groups">
        {CATEGORIES.map((category) => {
          const items = visible.filter((e) => e.category === category);
          if (items.length === 0) return null;
          return (
            <section key={category} aria-labelledby={`engines-${category}`}>
              <h3 id={`engines-${category}`}>{t(`categories.${category}`)}</h3>
              <div className="engine-grid">
                {items.map((e) => {
                  const needed = e.available && !e.notOurs ? pluginNeeded(plugins, e.engine ?? e.id) : null;
                  const notOurs = e.notOurs
                    ? t("notOursHint", { engine: e.name, plugin: e.notOurs.plugin, version: e.notOurs.version, author: e.notOurs.author })
                    : null;
                  // Its plugin's download, when one runs, wherever it was started.
                  const downloading = needed?.install.kind === "downloading" ? installText(needed, settings, i18n.language) : null;
                  // What the engine cannot do yet, said on its card (SDB-319): empty for most.
                  const limitation = t(`limitations.${e.id}`, { defaultValue: "" });
                  return (
                    <button
                      key={e.id}
                      className="engine-card"
                      disabled={!e.available}
                      // An engine whose plugin is not installed sends to Settings > Plugins.
                      onClick={() => (needed ? openPluginsPage() : onPick(e))}
                      title={[
                        e.notOurs
                          ? [notOurs, e.notOurs.refused].filter(Boolean).join(" ")
                          : !e.available
                          ? t("comingSoonHint", { engine: e.name })
                          : needed
                            ? [t("needsPluginHint", { engine: e.name, plugin: needed.name }), downloading].filter(Boolean).join(" ")
                            : e.name,
                        limitation,
                      ]
                        .filter(Boolean)
                        .join(" ")}
                      data-needs-plugin={needed ? needed.name : undefined}
                      data-plugin-install={needed ? needed.install.kind : undefined}
                    >
                      <EngineBadge engine={e} />
                      <span className="engine-card-name">{e.name}</span>
                      {e.notOurs && <span className="engine-card-soon">{t("notOurs")}</span>}
                      {!e.available && !e.notOurs && <span className="engine-card-soon">{t("comingSoon")}</span>}
                      {needed && <span className="engine-card-soon">{downloading ? t("pluginDownloading") : t("needsPlugin")}</span>}
                      {limitation && <span className="engine-card-soon">{limitation}</span>}
                    </button>
                  );
                })}
              </div>
            </section>
          );
        })}
        {visible.length === 0 && <p className="muted">{t("noMatches")}</p>}
      </div>
    </div>
  );
}

/** How the form asks for credentials, like DBeaver's "Authentication" selector. */
type AuthMethod = "password" | "env" | "none" | "other" | "token";
/** Short-lived tokens from a cloud provider's CLI (ADR-022): the core writes the command. */
type CloudToken = "awsRds" | "azureAd" | "googleCloudSql";
const CLOUD_TOKENS: CloudToken[] = ["awsRds", "azureAd", "googleCloudSql"];
/** Engines that log in with a client certificate or a cloud token. */
const PASSWORDLESS_ENGINES = ["postgres", "mysql", "mariadb"];
type FormTab = "main" | "ssl" | "ssh" | "kubernetes" | "session" | "options";

/** The tab each field the core may ask for is in; the name is above the tabs (SDB-741). */
const FIELD_TAB: Record<ConnectionFieldItem, FormTab | null> = {
  name: null,
  host: "main",
  database: "main",
  user: "main",
  passwordVariable: "main",
  kubernetesResource: "kubernetes",
};

/** A choice the form took off because the folder chosen in "Save in" does not have it
 *  (SDB-529): its network profile (SSH or Kubernetes) or its connection type, by name. */
type DroppedChoice = { kind: "tunnel" | "kubernetes" | "type"; name: string };
const DROPPED_TEXT: Record<DroppedChoice["kind"], string> = {
  tunnel: "fields.droppedTunnel",
  kubernetes: "fields.droppedKubernetes",
  type: "fields.droppedType",
};

/** Which other databases of its server a PostgreSQL or SQL Server connection opens (ADR-074,
 *  ADR-094). */
type OtherDatabasesChoice = "own" | "named" | "all";
const OTHER_DATABASES: OtherDatabasesChoice[] = ["own", "named", "all"];

function otherDatabasesLabel(choice: OtherDatabasesChoice, database: string, sqlserver: boolean, t: (key: string, options?: Record<string, string>) => string): string {
  switch (choice) {
    // On SQL Server "its own only" keeps the tab's picker over every database (ADR-094 point 2).
    case "own":
      if (sqlserver) return database.trim() ? t("fields.otherDatabasesOwnSqlserver", { database: database.trim() }) : t("fields.otherDatabasesOwnUnnamedSqlserver");
      return database.trim() ? t("fields.otherDatabasesOwn", { database: database.trim() }) : t("fields.otherDatabasesOwnUnnamed");
    case "named": return t("fields.otherDatabasesNamed");
    case "all": return t("fields.otherDatabasesAll");
    default: { const never: never = choice; return never; }
  }
}

/** How a SQL Server LocalDB instance is named in place of a host (ADR-068). */
const LOCALDB_PREFIX = "(localdb)\\";
/** The instance every LocalDB installation has. */
const LOCALDB_DEFAULT = "MSSQLLocalDB";
/** What agents can do on the connection with the form's choice (ADR-019, ADR-071). */
function agentWritesHint(choice: AgentWritesItem, engineWrites: boolean, t: (key: string) => string): string {
  if (!engineWrites) return t("fields.mcpWritesUnavailable");
  switch (choice) {
    case "deny":
      return t("fields.mcpHint");
    case "confirm":
      return t("fields.mcpConfirmHint");
    case "allow":
      return t("fields.mcpWriteHint");
    default: {
      const unknown: never = choice;
      return unknown;
    }
  }
}

/** The instance's name in a LocalDB host, or the host as it is when it names none. */
function localdbName(host: string): string {
  return host.slice(0, LOCALDB_PREFIX.length).toLowerCase() === LOCALDB_PREFIX ? host.slice(LOCALDB_PREFIX.length) : host;
}

/** The core's limit (`ConnectionFile::MAX_DESCRIPTION`); the core checks it again. */
const DESCRIPTION_MAX = 2000;
/** The core's limits (`SessionConfig::MAX_SETUP`, `MAX_SCHEMA`); the core checks them again. */
const SETUP_MAX = 20000;
const SCHEMA_MAX = 128;
/** An example of each engine's session setup, shown while the field is empty (SQL, not prose). */
const SETUP_EXAMPLES: Record<string, string> = {
  postgres: "SET search_path TO app, public;\nSET TIME ZONE 'UTC';",
  mysql: "SET time_zone = '+00:00';",
  mariadb: "SET time_zone = '+00:00';",
  sqlserver: "SET DATEFORMAT ymd;\nSET LOCK_TIMEOUT 5000;",
  duckdb: "SET TimeZone = 'UTC';",
  clickhouse: "SET session_timezone = 'UTC';\nSET max_execution_time = 60;",
  trino: "SET SESSION query_max_run_time = '10m';",
  oracle: "ALTER SESSION SET NLS_DATE_FORMAT = 'YYYY-MM-DD HH24:MI:SS';",
  libsql: "PRAGMA foreign_keys = ON;",
  presto: "SET SESSION query_max_run_time = '10m';",
  databend: "SET timezone = 'UTC';",
  sqlite: "PRAGMA foreign_keys = ON;",
};

/** `labelId` names the label's text, for a control that must take its name from it alone
 *  (`aria-labelledby`): a label wrapping a text box otherwise adds the box's value to its name. */
function Field({
  label,
  children,
  className,
  labelId,
}: {
  label: string;
  children: React.ReactNode;
  className?: string;
  labelId?: string;
}) {
  return (
    <label className={`field ${className ?? ""}`}>
      <span id={labelId}>{label}</span>
      {children}
    </label>
  );
}

/** What switching the engine kept, changed and dropped, shown before saving (ADR-030). */
function EngineChangeSummary({ change, engines }: { change: EngineChangeItem; engines: EngineItem[] }) {
  const { t } = useTranslation("connections");
  const engineName = (id: string) => engines.find((e) => e.id === id)?.name ?? id;
  const shown = (value: string | null) => value ?? t("engineChange.none");
  return (
    <div className="banner engine-change" role="status" aria-label={t("engineChange.title")}>
      <strong>{t("engineChange.summary", { from: engineName(change.from), to: engineName(change.to) })}</strong>
      {change.kept.length > 0 && <p>{t("engineChange.kept", { fields: fieldList(change.kept) })}</p>}
      {change.changed.length > 0 && (
        <p>
          {t("engineChange.changed", {
            fields: change.changed.map((c) => `${fieldList([c.field])}: ${shown(c.before)} → ${shown(c.after)}`).join("; "),
          })}
        </p>
      )}
      {change.dropped.length > 0 && <p>{t("engineChange.dropped", { fields: fieldList(change.dropped) })}</p>}
      {change.required.length > 0 && <p className="error">{t("engineChange.required", { fields: fieldList(change.required) })}</p>}
      <p className="muted small">{t("engineChange.hint")}</p>
    </div>
  );
}

function authFrom(mode: PasswordMode): AuthMethod {
  switch (mode) {
    case "keychain":
    case "prompt":
      return "password";
    case "env":
      return "env";
    case "other":
      return "other";
    case "none":
      return "none";
    case "awsRds":
    case "azureAd":
    case "googleCloudSql":
      return "token";
  }
}

function ConnectionForm(props: {
  engine: EngineItem;
  /** Identifier of the connection being edited; absent when adding one. */
  editing?: ConnectionKey;
  initial?: ConnectionDraft;
  revision?: string;
  /** Editing: whether the keychain holds its password, so leaving the field empty keeps one. */
  passwordStored?: boolean;
  /** Values read from a pasted connection URL. */
  prefill?: UrlFields;
  /** A new DuckDB connection to a folder of CSV, TSV and Parquet files (SDB-316). */
  fileFolder?: boolean;
  engineKind?: string | null;
  /** A password typed before the engine was switched, kept in the new form. */
  initialPassword?: string;
  /** Editing: the engines it can switch to, the one on disk, and what the last switch did. */
  engines?: EngineItem[];
  savedEngine?: string;
  engineChange?: EngineChangeItem | null;
  onChangeEngine?(engine: EngineItem, current: ConnectionDraft, password: string): Promise<void>;
  onBack?(): void;
  onCancel(): void;
  onSaved(): void;
}) {
  const { engine } = props;
  const { t } = useTranslation("connections");
  const workspace = useApp((s) => s.workspace);
  const hasWorkspace = Boolean(workspace?.workspace);
  /** Tags other connections already use, offered while typing a new one. */
  const connections = useApp((s) => s.connections);
  const knownTags = tagsInUse(connections);
  const network = engine.access === "network";
  // An H2 or HSQLDB file has users of its own (SDB-544): an optional user and password, and
  // without a user the core logs in as the administrator it names.
  const fileAdmin = engine.access === "file" ? engine.fileAdmin : null;
  const fileLogin = fileAdmin !== null;
  // SQL Server LocalDB (ADR-068): the instance is named in place of a host and reached through
  // its pipe on this machine, so there is no port, tunnel, Kubernetes or certificate to set.
  const localdb = (props.initial?.engineKind ?? props.engineKind) === "localdb";
  // Firestore and Spanner (ADR-095): without a host it is Google's own, whose host, port and
  // TLS the core fixes and whose credential is a service account key or an access token; with a
  // host it is the emulator, which takes no credential.
  const firestore = engine.id === "firestore";
  const spanner = engine.id === "spanner";
  const google = firestore || spanner;
  // A SQLite file may be on a server, opened there through an SSH tunnel (ADR-018).
  const remoteFile = engine.id === "sqlite";
  const tunnelsAllowed = (network && !localdb) || remoteFile;
  const [tab, setTab] = useState<FormTab>("main");
  const [tunnels, setTunnels] = useState<TunnelItem[]>([]);
  const { initial, editing, prefill } = props;
  // A folder of files is always read-only, never shown to agents and has no session setup:
  // the core sets its session up to read that folder alone (SDB-316).
  const fileFolder = initial ? initial.fileFolder : Boolean(props.fileFolder);
  // A new LocalDB connection logs in with the Windows account: no user and no password.
  const [auth, setAuth] = useState<AuthMethod>(initial ? authFrom(initial.passwordMode) : network && !localdb ? "password" : "none");
  const [cloudToken, setCloudToken] = useState<CloudToken>(
    initial && (CLOUD_TOKENS as string[]).includes(initial.passwordMode) ? (initial.passwordMode as CloudToken) : "awsRds",
  );
  const passwordless = PASSWORDLESS_ENGINES.includes(engine.id);
  const [savePassword, setSavePassword] = useState(initial ? initial.passwordMode !== "prompt" : true);
  // Without a system keychain a new connection asks for its password; an edited one keeps
  // what its file says (a repository file is the team's) unless the user unticks it.
  const keychain = useKeychain();
  useEffect(() => {
    if (keychain === "missing" && !initial) setSavePassword(false);
  }, [keychain, initial]);
  const [useTunnel, setUseTunnel] = useState(Boolean(initial?.tunnel));
  // Kubernetes and an SSH tunnel exclude each other (the core rejects both).
  const [useKubernetes, setUseKubernetes] = useState(Boolean(initial?.kubernetes));
  const [kubernetes, setKubernetes] = useState(initial?.kubernetes ?? EMPTY_KUBERNETES);
  // The Kubernetes network profile the connection uses (ADR-050); "" for its own settings.
  // A saved connection's profile is known once the profiles are listed.
  const [kubeProfile, setKubeProfile] = useState("");
  const initialProfileSeen = useRef(false);
  const [password, setPassword] = useState(prefill?.password ?? props.initialPassword ?? "");
  /** The user edited the name: the pattern never writes it again in this form, even emptied
   *  (ADR-116); its suggestion is then the field's placeholder. */
  const [nameTyped, setNameTyped] = useState(Boolean(editing));
  const [nameSuggestion, setNameSuggestion] = useState<string | null>(null);
  const [engineError, setEngineError] = useState<string | null>(null);
  // The step-by-step test (ADR-032); `testError` is a failure before any step could run.
  const test = useConnectionTest();
  const [testError, setTestError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [fileError, setFileError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  /** The open folder a new repository connection goes into (its root, ADR-075). */
  const [repository, setRepository] = useState<string | null>(() => defaultRepository(useApp.getState().openFolders));
  const [draft, setDraft] = useState<Omit<ConnectionDraft, "passwordMode" | "tunnel" | "kubernetes">>(() => initial ?? {
    personal: !hasWorkspace,
    folder: "",
    name: prefill ? prefill.database.split(/[\\/]/).pop() || prefill.host : "",
    description: "",
    tags: [],
    // An engine of someone else's plugin is saved as `external`, named by `externalEngine`.
    engine: engine.externalEngine ? "external" : engine.id,
    engineKind: props.engineKind ?? null,
    externalEngine: engine.externalEngine ?? null,
    env: "",
    host: prefill?.host || (localdb ? `${LOCALDB_PREFIX}${LOCALDB_DEFAULT}` : network && !["firestore", "spanner"].includes(engine.id) ? "localhost" : ""),
    port: prefill?.port ?? null,
    database: prefill?.database ?? "",
    fileFolder,
    pooler: null,
    cleartextPassword: false,
    databases: [],
    allDatabases: false,
    user: prefill?.user ?? "",
    passwordEnv: "",
    passwordOther: "",
    tlsMode: prefill?.tlsMode ?? "prefer",
    tlsCa: "",
    tlsCert: "",
    tlsKey: "",
    readOnly: fileFolder,
    mcpExposed: false,
    mcpWrites: "deny",
    sqlite3: "",
    localPort: null,
    // New connections keep idle sessions alive (ADR-028); 0 or empty turns it off.
    keepalive: network ? 300 : null,
    connectTimeout: null,
    statementTimeout: null,
    sessionSetup: "",
    ignoreSetupErrors: false,
    defaultSchema: "",
    isolation: null,
    maskAlways: [],
    maskNever: [],
    mcpFunctions: [],
  });
  const [tunnel, setTunnel] = useState(initial?.tunnel ?? "");
  // The open folder the form reads (ADR-075 point 4, SDB-529): the edited connection's, the one
  // chosen in "Save in" for a new repository connection, or null for a personal one (the shown
  // folder's configuration). Its network profiles, types, test and trust are that folder's
  // alone with the personal layer, as saving checks.
  const openFolders = useApp((s) => s.openFolders);
  const formFolder: string | null = editing ? editing.folder : draft.personal ? null : repository;
  const formFolderItem = formFolder === null ? undefined : openFolders.find((folder) => folder.root === formFolder);
  const formTrusted = formFolderItem ? formFolderItem.trusted : Boolean(workspace?.trusted);
  const formFolderName = formFolder === null ? "" : (folderNames(openFolders).get(formFolder) ?? formFolder);
  // A personal connection's pickers list what it may use with every open folder, as connecting
  // resolves it (ADR-075, SDB-659): the personal profiles and types and every open folder's.
  const formPersonal = draft.personal;
  // What the newly chosen folder does not have is taken off and said, never kept silently.
  const [dropped, setDropped] = useState<DroppedChoice[]>([]);
  const resolveDropped = (kind: DroppedChoice["kind"]) => setDropped((list) => list.filter((item) => item.kind !== kind));
  useEffect(() => setDropped([]), [formFolder]);
  // Types and what they do come from the core (ADR-029), for the form's folder.
  const connectionTypes = useConnectionTypes(formFolder, formPersonal);
  // A type the folder before had and the newly chosen one has not is not kept as a plain label.
  const typesBefore = useRef<ConnectionTypeItem[]>([]);
  useEffect(() => {
    const before = typesBefore.current;
    typesBefore.current = connectionTypes;
    const lost = before.find((type) => type.id === draft.env);
    if (!lost || connectionTypes.some((type) => type.id === lost.id)) return;
    setDraft((d) => (d.env === lost.id ? { ...d, env: "" } : d));
    setDropped((list) => [...list.filter((item) => item.kind !== "type"), { kind: "type", name: lost.name }]);
    // Only a new list of types.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connectionTypes]);
  const editedConnection = useApp((s) => (editing ? listedConnection(s.connections, editing) : undefined));
  const savedType = editing && initial ? { env: initial.env, kind: editedConnection?.kind ?? null } : null;
  // Personal, in the local store and never in the file: saved with the form, apart from it.
  const savedHistory = editedConnection?.historyEnabled ?? true;
  const [historyEnabled, setHistoryEnabled] = useState(savedHistory);

  const [tunnelEditor, setTunnelEditor] = useState<TunnelEditorMode | null>(null);
  // Only the answer to the latest request is used: a folder chosen later is never overwritten.
  const tunnelsAsked = useRef(0);
  async function loadTunnels(select?: string) {
    const asked = ++tunnelsAsked.current;
    try {
      const list = await call(commands.listTunnels(formFolder, formPersonal));
      if (asked !== tunnelsAsked.current) return;
      setTunnels(list);
      const ssh = list.filter((item) => !item.kubernetes);
      const kube = list.filter((item) => item.kubernetes);
      let usesKubernetes = useKubernetes;
      let usesTunnel = useTunnel;
      // A saved connection through a Kubernetes profile: its Kubernetes tab, not the SSH one.
      if (!initialProfileSeen.current) {
        initialProfileSeen.current = true;
        if (initial?.tunnel && kube.some((item) => item.name === initial.tunnel)) {
          setKubeProfile(initial.tunnel);
          setUseKubernetes(true);
          setUseTunnel(false);
          usesKubernetes = true;
          usesTunnel = false;
        }
      }
      const selectKube = select !== undefined && kube.some((item) => item.name === select);
      if (selectKube) setKubeProfile(select);
      // A profile the form's folder does not have (another folder chosen in "Save in") is taken
      // off and said: the Kubernetes route keeps only its own settings, the SSH tunnel is off.
      if (select === undefined && usesKubernetes && kubeProfile && !kube.some((item) => item.name === kubeProfile)) {
        setDropped((list) => [...list.filter((item) => item.kind !== "kubernetes"), { kind: "kubernetes", name: kubeProfile }]);
      }
      if (select === undefined && usesTunnel && !usesKubernetes && tunnel && !ssh.some((item) => item.name === tunnel)) {
        setUseTunnel(false);
        setDropped((list) => [...list.filter((item) => item.kind !== "tunnel"), { kind: "tunnel", name: tunnel }]);
      }
      setKubeProfile((current) => (current && !kube.some((item) => item.name === current) ? "" : current));
      setTunnel((current) => {
        const wanted = selectKube ? current : (select ?? current);
        return ssh.some((item) => item.name === wanted) ? wanted : (ssh[0]?.name ?? "");
      });
    } catch {
      if (asked === tunnelsAsked.current) setTunnels([]);
    }
  }
  useEffect(() => {
    if (tunnelsAllowed) void loadTunnels();
    // Again for each folder the form reads (SDB-529).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [network, formFolder, formPersonal]);
  const sshTunnels = tunnels.filter((item) => !item.kubernetes);
  const kubeProfiles = tunnels.filter((item) => item.kubernetes);
  const selectedTunnel = sshTunnels.find((item) => item.name === tunnel);
  const selectedKubeProfile = kubeProfiles.find((item) => item.name === kubeProfile);

  const changed = () => {
    test.clear();
    setTestError(null);
    setSaveError(null);
  };
  const update = (patch: Partial<typeof draft>) => {
    setDraft((d) => ({ ...d, ...patch }));
    changed();
  };
  const setPort = useCallback((port: number) => {
    setDraft((d) => ({ ...d, port }));
    test.clear();
    setTestError(null);
    setSaveError(null);
  }, []);

  // SDB-396: a pooler is PostgreSQL's, the cleartext password plugin MySQL's and MariaDB's,
  // and a list of databases is chosen where the server has several to pick from.
  const pooler = engine.id === "postgres";
  const transactionPooled = pooler && draft.pooler === "transaction";
  const cleartext = engine.id === "mysql" || engine.id === "mariadb";
  // MySQL's and MariaDB's list only narrows what is shown; SQL Server's also says what opens.
  const choosesDatabases = cleartext;
  // ADR-074, ADR-094: a PostgreSQL or SQL Server connection opens only its own database, the ones
  // it names, or all of its server's; never behind a pooler (the core refuses it). Picked here,
  // the choice wins over what the draft implies, so "these databases" holds while its list is
  // still empty.
  const sqlserverDatabases = engine.id === "sqlserver";
  const opensDatabases = engine.id === "postgres" || sqlserverDatabases;
  const [databaseChoice, setDatabaseChoice] = useState<OtherDatabasesChoice | null>(null);
  const otherDatabases: OtherDatabasesChoice = databaseChoice ?? (draft.allDatabases ? "all" : draft.databases.some((name) => name.trim()) ? "named" : "own");
  // A hint only: the core checks when it opens (a certificate checked, or a profile with SSH
  // hops; a profile with only a proxy or SSM is refused there).
  const cleartextSafeRoute = draft.tlsMode === "verify-ca" || draft.tlsMode === "verify-full" || (useTunnel && !useKubernetes);
  // Agents write only on an exposed connection that is not read-only (ADR-019), on an engine
  // whose writes the core can run (SDB-325); unattended or after a person approves (ADR-071).
  const agentWrites: AgentWritesItem = draft.mcpExposed && !draft.readOnly && engine.agentWrites ? draft.mcpWrites : "deny";
  const selectedType = pickedType(connectionTypes, draft.env, savedType);
  // The type may ask for approval itself: the core then asks whatever the connection says.
  const typeApproves = Boolean(selectedType?.safeguards.confirmAgentWrites);
  // A Spanner file may name Google's host: it is Google's own all the same.
  const googleHost = spanner && draft.host.trim().toLowerCase() === "spanner.googleapis.com";
  const emulator = google && draft.host.trim() !== "" && !googleHost;
  // What the core receives: the form's choices mapped to the configuration format.
  const passwordMode: PasswordMode =
    (!network && !fileLogin) || auth === "none"
      ? "none"
      : auth === "env"
        ? "env"
        : auth === "other"
          ? "other"
          : auth === "token"
            ? cloudToken
            : savePassword
              ? "keychain"
              : "prompt";
  const request: ConnectionDraft = {
    ...draft,
    // The core makes a folder read-only and hides it from agents whatever the file says; the
    // file says so too, so what is written is what happens.
    readOnly: draft.readOnly || fileFolder,
    mcpExposed: draft.mcpExposed && !fileFolder,
    mcpWrites: fileFolder ? "deny" : agentWrites,
    passwordMode,
    tunnel: tunnelsAllowed && network && useKubernetes ? kubeProfile : tunnelsAllowed && useTunnel ? tunnel : "",
    sqlite3: remoteFile && useTunnel ? draft.sqlite3 : "",
    localPort: tunnelsAllowed && network && useTunnel && !useKubernetes ? (draft.localPort ?? null) : null,
    kubernetes: tunnelsAllowed && network && useKubernetes ? kubernetes : null,
    // A LocalDB instance has no port and no certificate to verify (the core refuses both).
    ...(localdb ? { port: null, tlsCa: "", tlsMode: draft.tlsMode === "verify-ca" || draft.tlsMode === "verify-full" ? "prefer" : draft.tlsMode } : {}),
    // A Google engine has no user and no TLS of the file's; the emulator takes no credential,
    // and Google's own has no port of the file's (the core refuses each, ADR-095).
    ...(google
      ? {
          user: "",
          tlsMode: "prefer" as TlsModeItem,
          tlsCa: "",
          tlsCert: "",
          tlsKey: "",
          port: emulator ? draft.port : null,
          passwordMode: emulator ? ("none" as PasswordMode) : passwordMode === "none" ? ("prompt" as PasswordMode) : passwordMode,
        }
      : {}),
    // ADR-056: nothing of what such an engine has not got yet is saved (the form hides it, but
    // a connection whose engine was changed may still carry it).
    ...(engine.sql
      ? {}
      : { readOnly: false, mcpExposed: false, mcpWrites: "deny" as AgentWritesItem, sessionSetup: "", ignoreSetupErrors: false, defaultSchema: "", isolation: null }),
    // Neither is offered where the core has no read barrier (Oracle, libSQL, Flight SQL).
    ...(engine.readBarrier ? {} : { readOnly: false, mcpExposed: false, mcpWrites: "deny" as AgentWritesItem }),
    // SDB-396: each only on the engine that has it, as the core checks.
    pooler: pooler ? draft.pooler : null,
    cleartextPassword: cleartext && draft.cleartextPassword,
    databases: choosesDatabases || (opensDatabases && otherDatabases === "named") ? draft.databases : [],
    allDatabases: opensDatabases && otherDatabases === "all",
    // A pooler in transaction mode keeps nothing set for the session (the core refuses it).
    ...(transactionPooled
      ? { readOnly: false, sessionSetup: "", ignoreSetupErrors: false, defaultSchema: "", isolation: null }
      : {}),
  };
  const typedPassword = auth === "password" && !emulator ? password : "";
  const busy = saving || test.running;

  // A TLS mode that does not check the server, on a host that is not this machine (SDB-395):
  // the core decides it from what is typed, and says it again with the test's result.
  const [tlsWarning, setTlsWarning] = useState<TlsWarningItem | null>(null);
  const [testTlsWarning, setTestTlsWarning] = useState<TlsWarningItem | null>(null);
  const tlsKey = JSON.stringify([formFolder, request.personal, request.engine, request.host, request.user, request.tlsMode, request.tunnel, request.kubernetes !== null, request.fileFolder, request.sqlite3]);
  useEffect(() => {
    let current = true;
    const timer = window.setTimeout(() => {
      call(commands.draftTlsWarning(request, formFolder))
        .then((warning) => { if (current) setTlsWarning(warning); })
        .catch(() => { if (current) setTlsWarning(null); });
    }, 250);
    return () => { current = false; window.clearTimeout(timer); };
    // Only what the rule reads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tlsKey]);
  // The entries of `[mcp] functions` the core refuses, with its reason (ADR-072, point 3): asked
  // while the field is typed in; saving checks the same again.
  const [functionProblems, setFunctionProblems] = useState<FunctionEntryProblemItem[]>([]);
  const functionsKey = JSON.stringify(draft.mcpFunctions);
  useEffect(() => {
    let current = true;
    const timer = window.setTimeout(() => {
      commands.connectionFunctionProblems(draft.mcpFunctions)
        .then((problems) => { if (current) setFunctionProblems(problems); })
        .catch(() => { if (current) setFunctionProblems([]); });
    }, 250);
    return () => { current = false; window.clearTimeout(timer); };
    // Only the entries.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [functionsKey]);
  const tlsNote = (warning: TlsWarningItem | null, className = "") =>
    warning && (
      <p className={`tls-warning small${className}`} role="status">
        <Icon name="shieldAlert" />
        <span>{tlsWarningText(t, warning)}</span>
      </p>
    );

  // A new connection is named by the personal pattern (ADR-030) until the user edits the name;
  // from then on the suggestion is only the placeholder (ADR-116).
  const suggestKey = JSON.stringify([request.engine, request.host, request.port, request.database, request.user, request.env]);
  useEffect(() => {
    // An existing connection keeps its name: the pattern never names it.
    if (editing) return;
    let current = true;
    call(commands.suggestConnectionName(request))
      .then((name) => {
        if (!current) return;
        setNameSuggestion(name);
        if (!nameTyped && name !== null) setDraft((d) => ({ ...d, name }));
      })
      .catch(() => undefined);
    return () => {
      current = false;
    };
    // Only what the pattern reads, and whether the user took the name over.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [suggestKey, nameTyped, editing]);

  // Whether the name is taken where the connection would be saved: the core's answer (ADR-116),
  // asked as the name is typed, kept with what it was asked for so an answer about an older
  // name is never shown. Saving checks the same again.
  const nameCheckKey = JSON.stringify([draft.name, draft.personal, draft.folder, editing?.id ?? null, editing?.folder ?? null, draft.personal ? null : repository]);
  const [nameCheck, setNameCheck] = useState<{ key: string; check: ConnectionNameCheckItem } | null>(null);
  useEffect(() => {
    let current = true;
    const timer = window.setTimeout(() => {
      call(commands.connectionNameCheck(draft.name, draft.personal, draft.folder, editing ?? null, draft.personal ? null : repository))
        .then((check) => {
          if (current) setNameCheck({ key: nameCheckKey, check });
        })
        // Saving gives the error itself.
        .catch(() => undefined);
    }, 250);
    return () => { current = false; window.clearTimeout(timer); };
    // Only what the check reads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [nameCheckKey]);
  const nameTaken: string | null = (() => {
    if (!nameCheck || nameCheck.key !== nameCheckKey) return null;
    switch (nameCheck.check.kind) {
      case "free":
        return null;
      case "taken":
        return nameCheck.check.name;
      default: {
        const unknown: never = nameCheck.check;
        return unknown;
      }
    }
  })();

  // The fields to fill in or to correct, as the core says when Save or Test is pressed (SDB-741):
  // each one is marked where it is. While there are any they are asked for again as the form
  // changes, so a mark goes as soon as its field is right. Saving and testing check the same.
  const form = useRef<HTMLFormElement>(null);
  const [fieldProblems, setFieldProblems] = useState<FieldProblemItem[]>([]);
  const askFieldProblems = () => call(commands.connectionFieldProblems(request, editing ?? null, editing ? null : formFolder));
  const fieldProblemsKey = JSON.stringify([request, formFolder]);
  useEffect(() => {
    if (fieldProblems.length === 0) return;
    let current = true;
    const timer = window.setTimeout(() => {
      askFieldProblems()
        .then((problems) => { if (current) setFieldProblems(problems); })
        .catch(() => undefined);
    }, 250);
    return () => { current = false; window.clearTimeout(timer); };
    // Only what the core reads.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fieldProblemsKey]);
  /** The field to focus once its tab is drawn: a new object each time it is asked. */
  const [focusAsked, setFocusAsked] = useState<{ field: ConnectionFieldItem } | null>(null);
  const formField = (field: ConnectionFieldItem) => form.current?.querySelector<HTMLElement>(`[data-field="${field}"]`) ?? null;
  useEffect(() => {
    if (focusAsked) formField(focusAsked.field)?.focus();
  }, [focusAsked]);
  /** Whether no field keeps the form from being saved or tested; otherwise each one says what it
   *  needs and the first takes the focus, in its tab. */
  async function fieldsReady(): Promise<boolean> {
    const problems = await askFieldProblems();
    setFieldProblems(problems);
    // A field this form does not draw cannot be marked: the core's own error says it.
    const first = problems.find(({ field }) => formField(field) !== null);
    if (!first) return true;
    const itsTab = FIELD_TAB[first.field];
    if (itsTab) setTab(itsTab);
    setFocusAsked({ field: first.field });
    return false;
  }
  const problemOf = (field: ConnectionFieldItem) => fieldProblems.find((problem) => problem.field === field);
  /** What marks a field: which one it is, whether it is wrong, and the text that says why. */
  const fieldMark = (field: ConnectionFieldItem) => ({
    "data-field": field,
    "aria-invalid": problemOf(field) !== undefined,
    "aria-describedby": problemOf(field) ? `connection-problem-${field}` : undefined,
  });
  const fieldProblemText = ({ field, reason }: FieldProblemItem): string => {
    switch (field) {
      case "name":
        return t(reason === "missing" ? "fieldProblems.name" : "fieldProblems.nameUnusable");
      case "host":
        return t("fieldProblems.host");
      case "database":
        if (network) return t(engine.id === "oracle" ? "fieldProblems.serviceName" : "fieldProblems.database");
        return t(fileFolder ? "fieldProblems.fileFolder" : onServer ? "fieldProblems.serverFile" : "fieldProblems.file");
      case "user":
        return t("fieldProblems.user");
      case "passwordVariable":
        return t(reason === "missing" ? "fieldProblems.passwordVariable" : "fieldProblems.passwordVariableUnusable");
      case "kubernetesResource":
        return t("fieldProblems.kubernetesResource");
      default: {
        const unknown: never = field;
        return unknown;
      }
    }
  };
  const fieldNote = (field: ConnectionFieldItem) => {
    const problem = problemOf(field);
    return problem && (
      <span id={`connection-problem-${field}`} className="field-error small">
        <Icon name="warning" />
        <span>{fieldProblemText(problem)}</span>
      </span>
    );
  };

  /** Trusts the open folder `root` (null: the shown one) after the trust dialog, before a
   *  Kubernetes route is used for a connection saved there (ADR-075: that folder only). */
  async function trustForKubernetes(root: string | null): Promise<boolean> {
    const app = useApp.getState();
    const folder = root === null ? undefined : app.openFolders.find((item) => item.root === root);
    if (folder ? folder.trusted : app.workspace?.trusted) return true;
    try {
      const target = folder?.root ?? app.workspace?.workspace ?? null;
      if (!(await useDialogs.getState().askTrust(target))) return false;
      useApp.getState().setWorkspace(await call(commands.trustWorkspace(target ?? "")));
      await refreshConnections();
      return true;
    } catch (e) {
      setSaveError(errorText(e));
      return false;
    }
  }

  async function browse(field: "database" | "tlsCa" | "tlsCert" | "tlsKey") {
    if (field === "database" && fileFolder) {
      const folder = await chooseFolder(t("fields.chooseFileFolder"), draft.database || null);
      if (folder) update({ database: folder });
      return;
    }
    const path = await chooseOpenFile(
      undefined,
      field === "database"
        ? [...databaseFilters(), { name: t("allFiles"), extensions: ["*"] }]
        : [{ name: t("certificates"), extensions: ["pem", "crt", "cer", "key"] }, { name: t("allFiles"), extensions: ["*"] }],
      draft[field],
    );
    if (path) update({ [field]: path });
  }

  function databaseFilters() {
    const files = DATABASE_FILES[engine.id];
    return files ? [{ name: files.name, extensions: files.extensions }] : [];
  }

  /** A new, empty database file created by the core (never over an existing one). */
  async function createDatabase() {
    setFileError(null);
    try {
      // Inside the try: a dialog that fails (a missing permission, no portal on Linux)
      // must show its error, not leave the button doing nothing.
      const path = await chooseSavePath({
        defaultPath: DATABASE_FILES[engine.id]?.fallback ?? "database.db",
        filters: databaseFilters(),
      });
      if (!path) return;
      await call(commands.createDatabase(engine.id, path));
      // H2's file ends in two extensions: `shop.mv.db` is the database `shop`.
      const stem = (path.split(/[\\/]/).pop() ?? "").replace(/(\.mv\.db|\.[^.]*)$/i, "");
      update(draft.name.trim() ? { database: path } : { database: path, name: stem });
    } catch (e) {
      setFileError(e instanceof Error ? e.message : String(e));
    }
  }

  /** The step-by-step test (ADR-032): the core runs and classifies each step and builds the
   *  diagnostics; this answers the questions that come before it and shows the log. */
  async function runTest(networkOnly: boolean) {
    setTestError(null);
    try {
      if (!(await fieldsReady())) return;
      const attempt = () =>
        // A new connection is tested in the folder it would be saved into (SDB-529).
        test.run((job, onStep) => call(commands.testConnection(request, typedPassword || null, editing ?? null, editing ? null : formFolder, networkOnly, job, onStep)));
      let outcome = await attempt();
      if (outcome.kind === "untrusted") {
        if (!(await useDialogs.getState().askTrust(outcome.root))) {
          test.clear();
          return;
        }
        useApp.getState().setWorkspace(await call(commands.trustWorkspace(outcome.root)));
        await refreshConnections();
        outcome = await attempt();
      }
      // The tunnel this connection uses may have changed in the repository.
      const reviewed = await reviewChanges(outcome, attempt);
      if (!reviewed || reviewed.kind !== "tested") {
        test.clear();
        return;
      }
      setTestTlsWarning(reviewed.tlsWarning);
      test.finish(reviewed.report);
    } catch (e) {
      test.clear();
      setTestError(errorText(e));
    }
  }

  async function save() {
    setSaving(true);
    setSaveError(null);
    try {
      if (!(await fieldsReady())) return;
      // Only a saved password reaches the keychain; otherwise it was just for the test.
      const stored = passwordMode === "keychain" && password ? password : null;
      // Changing the engine closes its tabs' sessions: ask first if a transaction is open.
      if (editing && props.savedEngine && props.savedEngine !== engine.id) {
        const sessions = useApp.getState().tabs.filter((tab) => tabOnConnection(tab, editing)).map((tab) => tab.id);
        if (!(await confirmOpenTransactions(sessions, "disconnect"))) return;
      }
      if (editing) {
        // The local setting first: if it cannot change, nothing was written yet.
        if (historyEnabled !== savedHistory) await saveHistoryPreference(editing, historyEnabled);
        await call(commands.updateConnection(editing, request, stored, props.revision ?? ""));
      } else {
        // Into the open folder chosen above, or personal (ADR-075).
        const key = await call(commands.addConnection(request, stored, draft.personal ? null : repository));
        await refreshConnections();
        // The store remembers it per connection (enabled unless set otherwise).
        const added = listedConnection(useApp.getState().connections, key);
        if (added && added.historyEnabled !== historyEnabled) {
          try {
            await saveHistoryPreference(key, historyEnabled);
          } catch (e) {
            // The connection exists: saving this form again would add a second one.
            useApp.getState().setConnectionDialog({ kind: "edit", connection: key, notice: t("fields.historyNotSaved", { error: errorText(e) }) });
            return;
          }
        }
      }
      if (editing && props.savedEngine && props.savedEngine !== engine.id) {
        // Its open sessions belong to the old engine: closed; tabs connect again when run.
        const app = useApp.getState();
        const tabs = app.tabs.filter((tab) => tabOnConnection(tab, editing));
        await Promise.all(
          [...tabs.map((tab) => tab.id), explorerSession(editing)].map((session) => call(commands.disconnect(session)).catch(() => undefined)),
        );
        for (const tab of tabs) app.setConnection(tab.id, DISCONNECTED);
      }
      await refreshConnections();
      props.onSaved();
    } catch (e) {
      setSaveError(errorText(e));
    } finally {
      setSaving(false);
    }
  }

  const onServer = remoteFile && useTunnel;
  // Where the password comes from, as a server's form and an H2 or HSQLDB file's ask it: typed
  // and kept in the keychain or asked each time, a variable, or a reference the file already has.
  const secretFields = (
    <>
      {auth === "password" && (
        <>
          <Field label={google ? t("fields.googleCredential") : t("fields.password")}>
            <input
              type="password"
              name="password"
              value={password}
              autoComplete="off"
              placeholder={editing && initial?.passwordMode === "keychain" && savePassword
                ? props.passwordStored ? t("auth.keepPlaceholder") : keychain === "missing" ? "" : t("auth.notStoredPlaceholder")
                : ""}
              onChange={(e) => { setPassword(e.target.value); changed(); }}
            />
          </Field>
          <label className="check">
            <input
              type="checkbox"
              checked={savePassword}
              disabled={keychain === "missing" && !savePassword}
              onChange={(e) => { setSavePassword(e.target.checked); changed(); }}
            />
            {t("fields.savePassword")}
          </label>
          {keychain !== "missing" && <p className="muted small">{savePassword ? t("auth.savedHint") : t("auth.askHint")}</p>}
          <KeychainNote keychain={keychain} saving={savePassword} />
          {google && <p className="muted small">{t("fields.googleCredentialHint")}</p>}
        </>
      )}
      {auth === "other" && (
        <>
          <Field label={t("fields.passwordOther")}>
            <input type="text" value={draft.passwordOther} readOnly />
          </Field>
          <p className="muted small">{t("auth.otherHint")}</p>
        </>
      )}
      {auth === "env" && (
        <>
          <Field label={t("fields.passwordEnv")}>
            <input type="text" value={draft.passwordEnv} placeholder="PGPASSWORD" onChange={(e) => update({ passwordEnv: e.target.value })} {...fieldMark("passwordVariable")} />
            {fieldNote("passwordVariable")}
          </Field>
          <p className="muted small">{t("auth.envHint")}</p>
        </>
      )}
    </>
  );
  // An engine whose language is not SQL runs no session setup (ADR-056).
  const tabs: FormTab[] = (network && localdb
    ? ["main", "session", "options"] as FormTab[]
    : network && firestore
    ? ["main", "ssh", "session", "options"] as FormTab[]
    : network && spanner
    ? ["main", "ssh", "kubernetes", "session", "options"] as FormTab[]
    : network
    ? ["main", "ssl", "ssh", "kubernetes", "session", "options"] as FormTab[]
    : remoteFile
      ? ["main", "ssh", "session", "options"] as FormTab[]
      : ["main", "session", "options"] as FormTab[])
    // A folder of files has no session setup either: the core sets its session up (SDB-316).
    .filter((t) => (engine.sql && !fileFolder) || t !== "session");
  // Where the session setup may only read and change settings (ADR-037), as the core decides
  // when the session opens: a read-only connection or a type that confirms data changes.
  const setupRestricted = draft.readOnly || Boolean(selectedType?.safeguards.confirmDataChanges);
  const databaseIsSchema = engine.id === "mysql" || engine.id === "mariadb";
  /** A profile in the editor, in the open folder it comes from (ADR-075, SDB-659). */
  const editProfile = (profile: TunnelItem): TunnelEditorMode => ({ kind: "edit", name: profile.name, personal: profile.personal, repository: profile.repository ?? null });
  /** The open folder a profile offered to a personal connection comes from, when several are
   *  open and it is not the form's own (SDB-659). */
  const profileFolder = (item: TunnelItem): string | null =>
    item.repository && item.repository !== formFolder && openFolders.length > 1 ? (folderNames(openFolders).get(item.repository) ?? item.repository) : null;
  /** A new profile from the form: a repository one goes into the form's folder. */
  const newProfile = (kubernetes: boolean): TunnelEditorMode => ({ kind: "add", personal: draft.personal, repository: formFolder, kubernetes });
  /** What the newly chosen folder did not have and the form took off (SDB-529). */
  const droppedNote = (kinds: DroppedChoice["kind"][]) => {
    const shown = dropped.filter((item) => kinds.includes(item.kind));
    return shown.length > 0 ? (
      <p className="banner small" role="status" data-dropped={shown.map((item) => item.kind).join(" ")}>
        {shown.map((item) => (
          <span key={item.kind}>{t(DROPPED_TEXT[item.kind], { name: item.name, place: formFolderName || t("fields.personalPlace") })} </span>
        ))}
      </p>
    ) : null;
  };
  return (
    <>
    <form
      ref={form}
      className="connection-form"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <div className="form-top">
        <Field label={t("fields.name")} className="grow" labelId="connection-name-label">
          <input
            type="text"
            autoFocus
            value={draft.name}
            placeholder={nameSuggestion || t("fields.namePlaceholder", { engine: engine.name })}
            aria-labelledby="connection-name-label"
            {...fieldMark("name")}
            {...(nameTaken !== null ? { "aria-invalid": true, "aria-describedby": "connection-name-taken" } : {})}
            onChange={(e) => {
              update({ name: e.target.value });
              // Typed, deleted or pasted: the name is the user's from now on (ADR-116).
              setNameTyped(true);
            }}
          />
          {nameTaken !== null && (
            <span id="connection-name-taken" className="field-error small" role="alert">
              <Icon name="warning" />
              <span>{t("fields.nameTaken", { name: nameTaken })}</span>
            </span>
          )}
          {nameTaken === null && fieldNote("name")}
        </Field>
        {props.engines && props.onChangeEngine && (
          <Field label={t("fields.engine")}>
            <select
              aria-label={t("fields.engine")}
              value={engine.id}
              disabled={busy}
              onChange={(e) => {
                const next = props.engines?.find((item) => item.id === e.target.value);
                if (!next || !props.onChangeEngine) return;
                setEngineError(null);
                props.onChangeEngine(next, request, password).catch((err: unknown) => setEngineError(errorText(err)));
              }}
            >
              {props.engines.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.name}
                </option>
              ))}
            </select>
          </Field>
        )}
      </div>
      {props.engineChange && <EngineChangeSummary change={props.engineChange} engines={props.engines ?? []} />}
      {engineError && (
        <p className="error small" role="alert">
          {engineError}
        </p>
      )}
      <div className="form-tabs" role="tablist">
        {tabs.map((id) => (
          <button key={id} type="button" role="tab" aria-selected={tab === id} aria-controls={`connection-tab-${id}`} onClick={() => setTab(id)}>
            {t(`tabs.${id}`)}
          </button>
        ))}
      </div>

      <div className="form-scroll">
        <div id="connection-tab-main" role="tabpanel" hidden={tab !== "main"}>
          {network ? (
            <>
              <fieldset>
                <legend>{t("sections.server")}</legend>
                {localdb ? (
                  <>
                    <Field label={t("fields.localdbInstance")}>
                      <input
                        type="text"
                        name="localdbInstance"
                        value={localdbName(draft.host)}
                        placeholder={LOCALDB_DEFAULT}
                        onChange={(e) => update({ host: `${LOCALDB_PREFIX}${e.target.value}` })}
                      />
                    </Field>
                    <p className="muted small">{t("fields.localdbHint")}</p>
                  </>
                ) : (
                <div className="form-pair">
                  <Field label={google ? t("fields.firestoreHost") : t("fields.host")} className="grow">
                    <input
                      type="text"
                      value={draft.host}
                      placeholder={firestore ? t("fields.firestoreHostPlaceholder") : spanner ? t("fields.spannerHostPlaceholder") : ""}
                      onChange={(e) => update({ host: e.target.value })}
                      {...fieldMark("host")}
                    />
                    {fieldNote("host")}
                  </Field>
                  {(!google || emulator) && (
                  <Field label={t("fields.port")} className="port">
                    <input
                      type="number"
                      min={1}
                      max={65535}
                      value={draft.port ?? ""}
                      placeholder={engine.defaultPort ? String(engine.defaultPort) : ""}
                      onChange={(e) => update({ port: e.target.value ? Number(e.target.value) : null })}
                    />
                  </Field>
                  )}
                </div>
                )}
                {firestore && <p className="muted small">{emulator ? t("fields.firestoreEmulatorHint") : t("fields.firestoreGoogleHint")}</p>}
                {spanner && <p className="muted small">{emulator ? t("fields.firestoreEmulatorHint") : t("fields.spannerGoogleHint")}</p>}
                {!localdb && !google && tlsNote(tlsWarning)}
                {/* A libSQL server serves one database per address (ADR-058). */}
                {engine.id !== "libsql" && (
                  <Field label={engine.id === "oracle" ? t("fields.serviceName") : t("fields.database")}>
                    <input
                      type="text"
                      value={draft.database}
                      placeholder={engine.id === "oracle" ? "FREEPDB1" : firestore ? "projects/my-project/databases/(default)" : engine.id === "surrealdb" ? "main/main" : ""}
                      onChange={(e) => update({ database: e.target.value })}
                      {...fieldMark("database")}
                    />
                    {fieldNote("database")}
                  </Field>
                )}
                {useKubernetes && <p className="muted small">{t("kubernetes.mainHint")}</p>}
                {/* The core refuses GizmoSQL's SQLite backend as it connects (SDB-473). */}
                {engine.id === "gizmosql" && <p className="muted small">{t("fields.gizmosqlBackendHint")}</p>}
                {/* One statement per HTTP request: the core refuses a transaction on its own (SDB-346). */}
                {engine.id === "orientdb" && <p className="muted small">{t("fields.orientdbHint")}</p>}
                {/* Listing every database needs a server administrator in CouchDB 3 (SDB-333). */}
                {engine.id === "couchdb" && <p className="muted small">{t("fields.couchdbHint")}</p>}
                {/* An optional bucket, one statement per request, no transactions (SDB-332). */}
                {engine.id === "couchbase" && <p className="muted small">{t("fields.couchbaseHint")}</p>}
                {/* A namespace and a database; one statement or one whole transaction per request (SDB-334). */}
                {engine.id === "surrealdb" && <p className="muted small">{t("fields.surrealdbHint")}</p>}
                {/* An optional database, one statement per request, no cancel (SDB-335). */}
                {engine.id === "harper" && <p className="muted small">{t("fields.harperHint")}</p>}
                {pooler && (
                  <>
                    <Field label={t("fields.pooler")}>
                      <select
                        aria-label={t("fields.pooler")}
                        name="pooler"
                        value={draft.pooler ?? ""}
                        onChange={(e) => update({ pooler: (e.target.value || null) as PoolerItem | null })}
                      >
                        <option value="">{t("pooler.none")}</option>
                        <option value="session">{t("pooler.session")}</option>
                        <option value="transaction">{t("pooler.transaction")}</option>
                      </select>
                    </Field>
                    <p className="muted small">{transactionPooled ? t("pooler.transactionHint") : t("pooler.hint")}</p>
                  </>
                )}
              </fieldset>
              <fieldset>
                <legend>{t("sections.authentication")}</legend>
                {emulator ? (
                  <p className="muted small">{t(spanner ? "fields.spannerEmulatorAuth" : "fields.firestoreEmulatorAuth")}</p>
                ) : (
                <>
                <Field label={t("fields.authentication")}>
                  <select aria-label={t("fields.authentication")} value={auth} onChange={(e) => { setAuth(e.target.value as AuthMethod); changed(); }}>
                    <option value="password">{t("auth.password")}</option>
                    <option value="env">{t("auth.env")}</option>
                    {!google && <option value="none">{t("auth.none")}</option>}
                    {passwordless && <option value="token">{t("auth.token")}</option>}
                    {initial?.passwordMode === "other" && <option value="other">{t("auth.other")}</option>}
                  </select>
                </Field>
                {auth === "token" && (
                  <>
                    <Field label={t("fields.cloudToken")}>
                      <select aria-label={t("fields.cloudToken")} value={cloudToken} onChange={(e) => { setCloudToken(e.target.value as CloudToken); changed(); }}>
                        {CLOUD_TOKENS.map((token) => (
                          <option key={token} value={token}>
                            {t(`cloudToken.${token}`)}
                          </option>
                        ))}
                      </select>
                    </Field>
                    <p className="muted small">{t(`cloudToken.${cloudToken}Hint`)}</p>
                  </>
                )}
                {!google && (
                <Field label={t("fields.user")}>
                  <input type="text" value={draft.user} autoComplete="off" onChange={(e) => update({ user: e.target.value })} {...fieldMark("user")} />
                  {fieldNote("user")}
                </Field>
                )}
                {localdb && <p className="muted small">{t("fields.localdbWindowsAccount")}</p>}
                {/* The core's rule: a SQL login's password crosses LocalDB's pipe without TLS (ADR-068). */}
                {localdb && tlsNote(tlsWarning)}
                {secretFields}
                {cleartext && (
                  <>
                    <label className="check">
                      <input
                        type="checkbox"
                        name="cleartextPassword"
                        checked={draft.cleartextPassword}
                        onChange={(e) => update({ cleartextPassword: e.target.checked })}
                      />
                      {t("fields.cleartextPassword")}
                    </label>
                    <p className="muted small">{t("fields.cleartextPasswordHint")}</p>
                    {draft.cleartextPassword && !cleartextSafeRoute && (
                      <p className="error small" role="alert">{t("fields.cleartextPasswordRoute")}</p>
                    )}
                  </>
                )}
                </>
                )}
              </fieldset>
              {opensDatabases && (
                <fieldset>
                  <legend>{t("sections.otherDatabases")}</legend>
                  <div className="form-row" role="radiogroup" aria-label={t("sections.otherDatabases")}>
                    {OTHER_DATABASES.map((choice) => (
                      <label key={choice} className="check">
                        <input
                          type="radio"
                          name="other-databases"
                          value={choice}
                          checked={otherDatabases === choice}
                          disabled={draft.pooler !== null}
                          onChange={() => {
                            setDatabaseChoice(choice);
                            update({ allDatabases: choice === "all" });
                          }}
                        />
                        {otherDatabasesLabel(choice, draft.database, sqlserverDatabases, t)}
                      </label>
                    ))}
                  </div>
                  {otherDatabases === "named" && draft.pooler === null && (
                    <Field label={t("fields.otherDatabases")}>
                      <textarea
                        className="masking-patterns"
                        name="databases"
                        rows={3}
                        spellCheck={false}
                        value={draft.databases.join("\n")}
                        placeholder={t("fields.otherDatabasesPlaceholder")}
                        onChange={(e) => update({ databases: e.target.value.split("\n") })}
                      />
                    </Field>
                  )}
                  <p className="muted small">{t(draft.pooler !== null ? "fields.otherDatabasesPooler" : sqlserverDatabases ? "fields.otherDatabasesHintSqlserver" : "fields.otherDatabasesHint")}</p>
                </fieldset>
              )}
              {choosesDatabases && (
                <fieldset>
                  <legend>{t("sections.databases")}</legend>
                  {/* One name per line; the core trims them and keeps each once. */}
                  <Field label={t("fields.databases")}>
                    <textarea
                      className="masking-patterns"
                      name="databases"
                      rows={3}
                      spellCheck={false}
                      value={draft.databases.join("\n")}
                      placeholder={t("fields.databasesPlaceholder")}
                      onChange={(e) => update({ databases: e.target.value.split("\n") })}
                    />
                  </Field>
                  <p className="muted small">{t("fields.databasesHint")}</p>
                </fieldset>
              )}
            </>
          ) : (
            fileFolder ? (
            <fieldset>
              <legend>{t("sections.fileFolder")}</legend>
              <div className="form-pair">
                <Field label={t("fields.fileFolder")} className="grow">
                  <input type="text" value={draft.database} onChange={(e) => update({ database: e.target.value })} {...fieldMark("database")} />
                  {fieldNote("database")}
                </Field>
                <button type="button" onClick={() => void browse("database")}>
                  {t("browse")}
                </button>
              </div>
              <p className="muted small">{t("fields.fileFolderHint")}</p>
            </fieldset>
            ) : (
            <fieldset>
              <legend>{t("sections.file")}</legend>
              <div className="form-pair">
                <Field label={onServer ? t("fields.serverFile") : t("fields.file")} className="grow">
                  <input type="text" value={draft.database} placeholder={onServer ? "/srv/app/data.db" : ""} onChange={(e) => update({ database: e.target.value })} {...fieldMark("database")} />
                  {fieldNote("database")}
                </Field>
                {!onServer && (
                  <>
                    <button type="button" onClick={() => void browse("database")}>
                      {t("browse")}
                    </button>
                    <button type="button" onClick={() => void createDatabase()}>
                      {t("newDatabase")}
                    </button>
                  </>
                )}
              </div>
              {fileError && (
                <p className="error small" role="alert">
                  {fileError}
                </p>
              )}
              <p className="muted small">{onServer ? t("fields.serverFileHint") : t("fields.fileHint")}</p>
              {JDBC_BRIDGED.has(engine.id) && <p className="muted small">{t("fields.jdbcHint")}</p>}
            </fieldset>
            )
          )}
          {!network && fileLogin && (
            <fieldset>
              <legend>{t("sections.authentication")}</legend>
              <Field label={t("fields.authentication")}>
                <select aria-label={t("fields.authentication")} value={auth} onChange={(e) => { setAuth(e.target.value as AuthMethod); changed(); }}>
                  <option value="none">{t("auth.none")}</option>
                  <option value="password">{t("auth.password")}</option>
                  <option value="env">{t("auth.env")}</option>
                  {initial?.passwordMode === "other" && <option value="other">{t("auth.other")}</option>}
                </select>
              </Field>
              <Field label={t("fields.user")}>
                <input type="text" name="user" value={draft.user} placeholder={fileAdmin ?? ""} autoComplete="off" onChange={(e) => update({ user: e.target.value })} />
              </Field>
              <p className="muted small">{t("fields.fileLoginHint", { admin: fileAdmin })}</p>
              {secretFields}
            </fieldset>
          )}
        </div>

        {network && (
          <div id="connection-tab-ssl" role="tabpanel" hidden={tab !== "ssl"}>
            <fieldset>
              <legend>{t("sections.ssl")}</legend>
              <Field label={t("fields.tlsMode")}>
                <select aria-label={t("fields.tlsMode")} value={draft.tlsMode} onChange={(e) => update({ tlsMode: e.target.value as TlsModeItem })}>
                  {TLS_MODES.map((mode) => (
                    <option key={mode} value={mode}>
                      {t(`tls.${mode}`)}
                    </option>
                  ))}
                </select>
              </Field>
              <div className="form-pair">
                <Field label={t("fields.tlsCa")} className="grow">
                  <input
                    type="text"
                    value={draft.tlsCa}
                    disabled={draft.tlsMode !== "verify-ca" && draft.tlsMode !== "verify-full"}
                    placeholder={t("fields.tlsCaPlaceholder")}
                    onChange={(e) => update({ tlsCa: e.target.value })}
                  />
                </Field>
                <button type="button" disabled={draft.tlsMode !== "verify-ca" && draft.tlsMode !== "verify-full"} onClick={() => void browse("tlsCa")}>
                  {t("browse")}
                </button>
              </div>
              <p className="muted small">{t("fields.tlsHint")}</p>
              {tlsNote(tlsWarning)}
              {passwordless && (
                <>
                  <div className="form-pair">
                    <Field label={t("fields.tlsCert")} className="grow">
                      <input type="text" value={draft.tlsCert} placeholder={t("fields.tlsCertPlaceholder")} onChange={(e) => update({ tlsCert: e.target.value })} />
                    </Field>
                    <button type="button" onClick={() => void browse("tlsCert")}>
                      {t("browse")}
                    </button>
                  </div>
                  <div className="form-pair">
                    <Field label={t("fields.tlsKey")} className="grow">
                      <input type="text" value={draft.tlsKey} placeholder={t("fields.tlsKeyPlaceholder")} onChange={(e) => update({ tlsKey: e.target.value })} />
                    </Field>
                    <button type="button" onClick={() => void browse("tlsKey")}>
                      {t("browse")}
                    </button>
                  </div>
                  <p className="muted small">{t("fields.clientCertHint")}</p>
                </>
              )}
            </fieldset>
          </div>
        )}

        {tunnelsAllowed && (
          <div id="connection-tab-ssh" role="tabpanel" hidden={tab !== "ssh"}>
            <fieldset>
              <legend>{t("sections.ssh")}</legend>
              <label className="check">
                <input
                  type="checkbox"
                  checked={useTunnel && !useKubernetes}
                  disabled={sshTunnels.length === 0}
                  onChange={(e) => {
                    setUseTunnel(e.target.checked);
                    if (e.target.checked) setUseKubernetes(false);
                    resolveDropped("tunnel");
                    changed();
                  }}
                />
                {remoteFile ? t("fields.useTunnelForFile") : t("fields.useTunnel")}
              </label>
              <div className="form-pair">
                <Field label={t("fields.tunnel")} className="grow">
                  <select aria-label={t("fields.tunnel")} value={tunnel} disabled={!useTunnel || useKubernetes} onChange={(e) => { setTunnel(e.target.value); resolveDropped("tunnel"); changed(); }}>
                    {sshTunnels.map((item) => (
                      <option key={`${item.personal}:${item.name}`} value={item.name}>
                        {item.name}
                        {item.personal ? ` (${t("fields.personal")})` : profileFolder(item) ? ` (${profileFolder(item)})` : ""}
                      </option>
                    ))}
                  </select>
                </Field>
                <button
                  type="button"
                  disabled={!useTunnel || useKubernetes || !selectedTunnel}
                  onClick={() => selectedTunnel && setTunnelEditor(editProfile(selectedTunnel))}
                >
                  {t("tunnel.editButton")}
                </button>
                <button type="button" onClick={() => setTunnelEditor(newProfile(false))}>
                  {t("tunnel.newButton")}
                </button>
              </div>
              <p className="muted small">
                {sshTunnels.length === 0 ? t("fields.noTunnelsHint") : remoteFile ? t("fields.tunnelForFileHint") : t("fields.tunnelHint")}
              </p>
              {droppedNote(["tunnel"])}
              {!remoteFile && (
                <>
                  <Field label={t("fields.localPort")} className="port">
                    <input
                      type="number"
                      min={1}
                      max={65535}
                      value={draft.localPort ?? ""}
                      disabled={!useTunnel || useKubernetes}
                      placeholder={t("fields.localPortPlaceholder")}
                      onChange={(e) => update({ localPort: e.target.value ? Math.trunc(Number(e.target.value)) : null })}
                    />
                  </Field>
                  <p className="muted small">{t("fields.localPortHint")}</p>
                </>
              )}
              {remoteFile && (
                <Field label={t("fields.sqlite3")}>
                  <input type="text" value={draft.sqlite3} disabled={!useTunnel} placeholder="sqlite3" onChange={(e) => update({ sqlite3: e.target.value })} />
                </Field>
              )}
            </fieldset>
          </div>
        )}

        {network && (
          <div id="connection-tab-kubernetes" role="tabpanel" hidden={tab !== "kubernetes"}>
            <KubernetesTab
              mode="connection"
              resourceMark={fieldMark("kubernetesResource")}
              resourceNote={fieldNote("kubernetesResource")}
              enabled={useKubernetes}
              personal={draft.personal}
              editing={editing ?? null}
              trusted={formTrusted}
              profiles={kubeProfiles}
              profileFolder={profileFolder}
              profile={kubeProfile}
              onProfile={(name) => {
                setKubeProfile(name);
                resolveDropped("kubernetes");
                // What the profile sets is no longer the connection's own.
                setKubernetes((k) => withoutProfileFields(k, kubeProfiles.find((item) => item.name === name)?.kubernetes));
                changed();
              }}
              profileActions={
                <>
                  <button
                    type="button"
                    disabled={!useKubernetes || !selectedKubeProfile}
                    onClick={() => selectedKubeProfile && setTunnelEditor(editProfile(selectedKubeProfile))}
                  >
                    {t("tunnel.editButton")}
                  </button>
                  <button type="button" disabled={!useKubernetes} onClick={() => setTunnelEditor(newProfile(true))}>
                    {t("tunnel.newButton")}
                  </button>
                  {droppedNote(["kubernetes"])}
                </>
              }
              onEnabled={(enabled) => {
                void (async () => {
                  if (enabled && !draft.personal && !(await trustForKubernetes(formFolder))) return;
                  setUseKubernetes(enabled);
                  if (enabled) setUseTunnel(false);
                  changed();
                })();
              }}
              value={kubernetes}
              onChange={(next) => {
                setKubernetes(next);
                changed();
              }}
              port={draft.port ?? null}
              defaultPort={engine.defaultPort ?? null}
              onPort={setPort}
            />
          </div>
        )}

        <div id="connection-tab-session" role="tabpanel" hidden={tab !== "session"}>
          {transactionPooled && <p className="banner" role="note">{t("pooler.noSession")}</p>}
          <fieldset disabled={transactionPooled} className="plain-group">
          {(engine.sessionSchema || engine.isolationLevels.length > 0) && (
            <fieldset>
              <legend>{t("sections.session")}</legend>
              {engine.sessionSchema && (
                <>
                  <Field label={databaseIsSchema ? t("fields.defaultDatabase") : t("fields.defaultSchema")}>
                    <input
                      type="text"
                      name="defaultSchema"
                      maxLength={SCHEMA_MAX}
                      value={draft.defaultSchema}
                      placeholder={t("fields.defaultSchemaPlaceholder")}
                      onChange={(e) => update({ defaultSchema: e.target.value })}
                    />
                  </Field>
                  <p className="muted small">{databaseIsSchema ? t("fields.defaultDatabaseHint") : t("fields.defaultSchemaHint")}</p>
                </>
              )}
              {engine.isolationLevels.length > 0 && (
                <>
                  <Field label={t("fields.isolation")}>
                    <select aria-label={t("fields.isolation")} name="isolation" value={draft.isolation ?? ""} onChange={(e) => update({ isolation: e.target.value || null })}>
                      <option value="">{t("isolation.default")}</option>
                      {engine.isolationLevels.map((level) => (
                        <option key={level} value={level}>
                          {t(`isolation.${level}`)}
                        </option>
                      ))}
                    </select>
                  </Field>
                  <p className="muted small">{t("fields.isolationHint")}</p>
                </>
              )}
            </fieldset>
          )}
          <fieldset>
            <legend>{t("sections.setup")}</legend>
            <Field label={t("fields.sessionSetup")}>
              <textarea
                className="session-setup"
                name="sessionSetup"
                rows={6}
                spellCheck={false}
                maxLength={SETUP_MAX}
                value={draft.sessionSetup}
                placeholder={SETUP_EXAMPLES[engine.id] ?? ""}
                onChange={(e) => update({ sessionSetup: e.target.value })}
              />
            </Field>
            <label className="check">
              <input
                type="checkbox"
                name="ignoreSetupErrors"
                checked={draft.ignoreSetupErrors && draft.sessionSetup.trim() !== ""}
                disabled={draft.sessionSetup.trim() === ""}
                onChange={(e) => update({ ignoreSetupErrors: e.target.checked })}
              />
              {t("fields.ignoreSetupErrors")}
            </label>
            <p className="muted small">{t("fields.sessionSetupHint")}</p>
            {setupRestricted && <p className="muted small">{t("fields.sessionSetupRestricted")}</p>}
          </fieldset>
          </fieldset>
        </div>

        <div id="connection-tab-options" role="tabpanel" hidden={tab !== "options"}>
          <fieldset>
            <legend>{t("sections.about")}</legend>
            {/* What kind of connection it is, what it is for, and labels to find it. */}
            <Field label={t("fields.env")}>
              <ConnectionTypePicker types={connectionTypes} env={draft.env} saved={savedType} onChange={(env) => { update({ env }); resolveDropped("type"); }} />
            </Field>
            <Field label={t("fields.description")}>
              <textarea
                className="description"
                rows={3}
                maxLength={DESCRIPTION_MAX}
                value={draft.description}
                placeholder={t("fields.descriptionPlaceholder")}
                onChange={(e) => update({ description: e.target.value })}
              />
            </Field>
            <p className="muted small">{t("fields.descriptionHint")}</p>
            <div className="field">
              <span>{t("fields.tags")}</span>
              <TagInput
                label={t("fields.tags")}
                tags={draft.tags}
                suggestions={knownTags}
                onChange={(tags) => update({ tags })}
              />
            </div>
            <p className="muted small">{t("fields.tagsHint", { enter: keyText("submit") })}</p>
          </fieldset>
          <fieldset>
            <legend>{t("sections.organization")}</legend>
            <div className="form-row" role="radiogroup" aria-label={t("fields.saveIn")}>
              <span>{t("fields.saveIn")}</span>
              {/* One of the open repository folders, or personal (ADR-075). */}
              <SaveInChoices
                name="save-in"
                personal={draft.personal}
                repository={repository}
                disabled={Boolean(editing)}
                labelClassName="check"
                onChoose={(choice) => {
                  if (choice.personal) {
                    update({ personal: true });
                    return;
                  }
                  void (async () => {
                    if (useKubernetes && !(await trustForKubernetes(choice.repository))) return;
                    setRepository(choice.repository);
                    update({ personal: false });
                  })();
                }}
              />
            </div>
            <p className="muted small">
              {editing ? t("fields.fixedLocationHint") : draft.personal ? t("fields.personalHint") : (firstFileHint(t, openFolders, repository) ?? t("fields.projectHint"))}
            </p>
            {droppedNote(["tunnel", "kubernetes", "type"])}
            <Field label={t("fields.folder")}>
              <input type="text" value={draft.folder} disabled={Boolean(editing)} placeholder={t("fields.folderPlaceholder")} onChange={(e) => update({ folder: e.target.value })} />
            </Field>
          </fieldset>
          {network && (
            <fieldset>
              <legend>{t("sections.idle")}</legend>
              <Field label={t("fields.keepalive")} className="port">
                <input
                  type="number"
                  min={0}
                  max={86400}
                  value={draft.keepalive ?? ""}
                  placeholder={t("fields.keepaliveOff")}
                  onChange={(e) => update({ keepalive: e.target.value ? Math.max(0, Math.trunc(Number(e.target.value))) : null })}
                />
              </Field>
              <p className="muted small">{t("fields.keepaliveHint")}</p>
              <Field label={t("fields.connectTimeout")} className="port">
                <input
                  type="number"
                  min={1}
                  max={600}
                  value={draft.connectTimeout ?? ""}
                  placeholder="15"
                  onChange={(e) => update({ connectTimeout: e.target.value ? Math.max(1, Math.trunc(Number(e.target.value))) : null })}
                />
              </Field>
              <p className="muted small">{t("fields.connectTimeoutHint")}</p>
            </fieldset>
          )}
          <fieldset>
            <legend>{t("sections.statements")}</legend>
            <Field label={t("fields.statementTimeout")} className="port">
              <input
                type="number"
                name="statementTimeout"
                min={0}
                max={86400}
                value={draft.statementTimeout ?? ""}
                placeholder={t("fields.statementTimeoutNone")}
                onChange={(e) => update({ statementTimeout: e.target.value ? Math.max(0, Math.trunc(Number(e.target.value))) : null })}
              />
            </Field>
            <p className="muted small">{t("fields.statementTimeoutHint")}</p>
          </fieldset>
          {engine.readBarrier ? <fieldset>
            <legend>{t("sections.safety")}</legend>
            <label className="check">
              <input
                type="checkbox"
                checked={(draft.readOnly || fileFolder) && !transactionPooled}
                disabled={fileFolder || transactionPooled}
                onChange={(e) => update({ readOnly: e.target.checked })}
              />
              {t("fields.readOnly")}
            </label>
            {transactionPooled && <p className="muted small">{t("pooler.noReadOnly")}</p>}
            <label className="check">
              <input type="checkbox" checked={draft.mcpExposed && !fileFolder} disabled={fileFolder} onChange={(e) => update({ mcpExposed: e.target.checked })} />
              {t("fields.mcpExposed")}
            </label>
            {fileFolder && <p className="muted small">{t("fields.fileFolderSafety")}</p>}
            <Field label={t("fields.mcpAccess")}>
              <select
                aria-label={t("fields.mcpAccess")}
                value={agentWrites}
                disabled={!draft.mcpExposed || draft.readOnly || fileFolder || !engine.agentWrites}
                onChange={(e) => update({ mcpWrites: e.target.value as AgentWritesItem })}
              >
                <option value="deny">{t("fields.mcpRead")}</option>
                <option value="confirm">{t("fields.mcpConfirm")}</option>
                <option value="allow">{t("fields.mcpWrite")}</option>
              </select>
            </Field>
            {/* ADR-071, point 3: unattended writes on a production-like type still only warn,
                and the warning points at the choice that asks first. */}
            {agentWrites === "allow" && !typeApproves && selectedType?.safeguards.confirmDataChanges && (
              <p className="banner" role="alert">{t("fields.mcpProdWarning")}</p>
            )}
            <p className="muted small">{agentWritesHint(agentWrites, engine.agentWrites, t)}</p>
            {agentWrites === "allow" && typeApproves && <p className="muted small">{t("fields.mcpTypeApproves")}</p>}
            {/* ADR-072, point 3: one entry per line, as typed; the core checks each one and
                saves them. Nothing is added here but what the person types. */}
            <Field label={t("fields.mcpFunctions")} labelId="mcp-functions-label">
              <textarea
                aria-labelledby="mcp-functions-label"
                className="masking-patterns"
                name="mcpFunctions"
                rows={3}
                spellCheck={false}
                value={draft.mcpFunctions.join("\n")}
                placeholder={t("fields.mcpFunctionsPlaceholder")}
                disabled={fileFolder}
                aria-invalid={functionProblems.length > 0}
                aria-describedby={
                  functionProblems.length > 0 ? "mcp-functions-problems mcp-functions-hint" : "mcp-functions-hint"
                }
                onChange={(e) => update({ mcpFunctions: e.target.value.split("\n") })}
              />
            </Field>
            {functionProblems.length > 0 && (
              <ul
                id="mcp-functions-problems"
                className="error small function-problems"
                role="alert"
                aria-label={t("fields.mcpFunctionsProblems")}
              >
                {functionProblems.map((problem) => (
                  <li key={problem.line}>
                    <Icon name="warning" />
                    <span>
                      <code>{draft.mcpFunctions[problem.line]?.trim() ?? ""}</code> {problem.message}
                    </span>
                  </li>
                ))}
              </ul>
            )}
            <p className="muted small" id="mcp-functions-hint">{t("fields.mcpFunctionsHint")}</p>
            {/* What the engine's read barrier lets through, where it lets something (SDB-319). */}
            {t(`fields.barrierNotes.${engine.engine ?? engine.id}`, { defaultValue: "" }) && (
              <p className="muted small">{t(`fields.barrierNotes.${engine.engine ?? engine.id}`)}</p>
            )}
          </fieldset> : (
            <fieldset>
              <legend>{t("sections.safety")}</legend>
              {/* ADR-056: neither has a barrier on this engine yet, so neither is offered. */}
              <p className="muted small">{engine.sql ? t("fields.noBarrierSafety") : t("fields.noSqlSafety")}</p>
              {/* ADR-079: no dialect of ours, so the standard reading, which is no knowledge of the server. */}
              {engine.standardReading && <p className="muted small">{t("fields.standardReading")}</p>}
            </fieldset>
          )}
          <fieldset>
            <legend>{t("sections.masking")}</legend>
            {/* ADR-051: one pattern per line; the core trims them and checks them. */}
            <Field label={t("fields.maskAlways")}>
              <textarea
                className="masking-patterns"
                name="maskAlways"
                rows={3}
                spellCheck={false}
                value={draft.maskAlways.join("\n")}
                placeholder={t("fields.maskAlwaysPlaceholder")}
                onChange={(e) => update({ maskAlways: e.target.value.split("\n") })}
              />
            </Field>
            <Field label={t("fields.maskNever")}>
              <textarea
                className="masking-patterns"
                name="maskNever"
                rows={2}
                spellCheck={false}
                value={draft.maskNever.join("\n")}
                placeholder={t("fields.maskNeverPlaceholder")}
                onChange={(e) => update({ maskNever: e.target.value.split("\n") })}
              />
            </Field>
            {(selectedType?.maskColumns.length ?? 0) > 0 && (
              <p className="muted small">{t("fields.maskTypeRequires", { type: selectedType?.name ?? "", patterns: selectedType?.maskColumns.join(", ") ?? "" })}</p>
            )}
            <p className="muted small">{t("fields.maskingHint")}</p>
          </fieldset>
          <fieldset>
            <legend>{t("sections.onThisComputer")}</legend>
            <label className="check">
              <input type="checkbox" name="historyEnabled" checked={historyEnabled} onChange={(e) => { setHistoryEnabled(e.target.checked); setSaveError(null); }} />
              {t("fields.history")}
            </label>
            <p className="muted small">{t("fields.historyHint")}</p>
          </fieldset>
        </div>
      </div>

      {test.steps && test.report && tlsNote(testTlsWarning, " tls-warning-test")}
      {test.steps && (
        <ConnectionTestLog steps={test.steps} report={test.report} running={test.running} onStop={test.stop} onClose={test.clear} />
      )}
      <div className="wizard-footer">
        <button type="button" onClick={() => void runTest(false)} disabled={busy}>
          {t("test.button")}
        </button>
        {(network || onServer) && (
          <button type="button" onClick={() => void runTest(true)} disabled={busy}>
            {t("test.network")}
          </button>
        )}
        <div className="test-result" role="status">
          <TestSummary
            steps={test.steps}
            report={test.report}
            running={test.running}
            okText={(report) => (report.networkOnly ? t("testLog.okNetwork") : t("test.ok", { version: report.serverVersion ?? "" }))}
          />
          {testError && <span className="error">{testError}</span>}
          {saveError && <span className="error">{saveError}</span>}
        </div>
        {props.onBack && (
          <button type="button" onClick={props.onBack} disabled={busy}>
            {t("back")}
          </button>
        )}
        <button type="button" onClick={props.onCancel} disabled={saving}>
          {t("cancel")}
        </button>
        <button type="submit" className="primary" disabled={busy || nameTaken !== null}>
          {saving ? t("saving") : editing ? t("saveChanges") : t("save")}
        </button>
      </div>
    </form>
    {tunnelEditor && (
      <TunnelEditor
        mode={tunnelEditor}
        onClose={() => setTunnelEditor(null)}
        onSaved={(saved) => {
          setTunnelEditor(null);
          if (saved.kubernetes) {
            // A Kubernetes profile is used from the Kubernetes tab (ADR-050).
            setUseKubernetes(true);
            setUseTunnel(false);
            setKubernetes((k) => withoutProfileFields(k, saved.kubernetes));
          } else {
            setUseTunnel(true);
            setUseKubernetes(false);
          }
          changed();
          void loadTunnels(saved.name);
        }}
        onDeleted={() => {
          setTunnelEditor(null);
          setUseTunnel(false);
          changed();
          void loadTunnels();
        }}
      />
    )}
    </>
  );
}
