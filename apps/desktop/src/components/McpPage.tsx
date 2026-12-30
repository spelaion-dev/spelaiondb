// The MCP server page (ADR-033): installing `spelaiondb mcp` in AI clients, what it did, and
// what agents may do. A thin adapter: the core finds the files, computes the change, writes it, and decides
// every permission; this page only shows them and asks.

import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  call,
  commands,
  type McpAccessGroupItem,
  type McpAccessItem,
  type McpClientItem,
  type McpClientsItem,
  type McpApprovalSettingsItem,
  type McpInstallPlanItem,
  type McpSettingsItem,
  type ToolOutputItem,
} from "../api";
import type { McpInstallStateItem, McpServerStateItem } from "../bindings";
import { useApp } from "../store";
import { folderLabels, shownPath } from "../folderLabels";
import { ActivityTab } from "./ActivityTab";
import { TypeBadge } from "./TypeBadge";
import { PageBanner, PageHeader, PagePanel } from "./FullPage";
import { Segmented } from "./Segmented";
import { DialogFooter, DialogFrame } from "./DialogFrame";

type McpTab = "configuration" | "activity" | "security";
const TABS: McpTab[] = ["configuration", "activity", "security"];

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export function McpPage() {
  const { t } = useTranslation("mcp");
  const [tab, setTab] = useState<McpTab>("configuration");
  // The page's state (ADR-104), as the core decides it: read when the page opens, when its
  // section changes and after a client is set up.
  const [serverState, setServerState] = useState<McpServerStateItem | null>(null);
  const loadState = useCallback(() => {
    call(commands.mcpServerState()).then(setServerState, () => setServerState(null));
  }, []);
  useEffect(loadState, [loadState, tab]);
  return (
    <section className="full-page mcp-page" aria-labelledby="mcp-title">
      <PageHeader
        titleId="mcp-title"
        title={t("title")}
        description={t("intro")}
        docs="mcp"
        state={serverState && <ServerStateChip state={serverState} />}
      />
      <Segmented<McpTab>
        className="page-sections"
        label={t("sections")}
        value={tab}
        options={TABS.map((name) => ({ value: name, label: t(`tabs.${name}`) }))}
        onChange={setTab}
      />
      <div className="mcp-section" role="region" aria-label={t(`tabs.${tab}`)}>
        {tab === "configuration" && <ConfigurationTab onInstalled={loadState} />}
        {tab === "activity" && <ActivityTab />}
        {tab === "security" && <SecurityTab />}
      </div>
    </section>
  );
}

/** What this computer proves about the server (ADR-104): never that it runs, which the app
 *  cannot know, since each AI client starts its own. A ring when nothing is set up, filled
 *  otherwise, so the state is not told by color alone. */
function ServerStateChip({ state }: { state: McpServerStateItem }) {
  const { t, i18n } = useTranslation("mcp");
  const dates = useMemo(() => new Intl.DateTimeFormat(i18n.language, { dateStyle: "short", timeStyle: "short" }), [i18n.language]);
  let tone: string;
  let text: string;
  let hint: string;
  switch (state.kind) {
    case "notSetUp":
      tone = "status-chip-neutral";
      text = t("state.notSetUp");
      hint = t("state.notSetUpHint");
      break;
    case "setUp":
      tone = "status-chip-success status-chip-dot-filled";
      text = t("state.setUp", { count: state.clients });
      hint = t("state.setUpHint");
      break;
    case "called": {
      const time = dates.format(new Date(state.atMs));
      tone = "status-chip-success status-chip-dot-filled";
      text = t("state.called", { time });
      hint = t("state.calledHint", { client: state.client, time });
      break;
    }
    default: {
      const never: never = state;
      return never;
    }
  }
  return (
    <span className={`status-chip status-chip-dot mcp-server-state ${tone}`} title={hint}>
      {text}
    </span>
  );
}

// --- Configuration ----------------------------------------------------------------------

/** Each client's state as a status chip: set up, set up otherwise, with a command that goes away
 *  or unreadable (a risk), or not yet (neutral). */
const STATE_TONES: Record<McpInstallStateItem, string> = {
  noFile: "status-chip-neutral",
  notInstalled: "status-chip-neutral",
  installed: "status-chip-success",
  different: "status-chip-warning",
  fleeting: "status-chip-warning",
  unreadable: "status-chip-warning",
};

/** What a client's button does. */
function changeOf(state: McpInstallStateItem, hasCommand: boolean): "install" | "update" | "remove" {
  switch (state) {
    case "different":
      return "update";
    // With no command that stays to give it, its entry can only go.
    case "fleeting":
      return hasCommand ? "update" : "remove";
    case "noFile":
    case "notInstalled":
    case "installed":
    case "unreadable":
      return "install";
    default: {
      const never: never = state;
      return never;
    }
  }
}

function ConfigurationTab({ onInstalled }: { onInstalled(): void }) {
  const { t } = useTranslation("mcp");
  const [clients, setClients] = useState<McpClientsItem | null>(null);
  const [selected, setSelected] = useState("claude-desktop");
  const [error, setError] = useState<string | null>(null);
  const [plan, setPlan] = useState<McpInstallPlanItem | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const load = useCallback(() => {
    setError(null);
    call(commands.mcpClients()).then(setClients, (e: unknown) => setError(message(e)));
  }, []);
  useEffect(load, [load]);

  async function review(client: McpClientItem) {
    setNotice(null);
    setError(null);
    try {
      setPlan(await call(commands.mcpPlanInstall(client.id)));
    } catch (e) {
      setError(message(e));
    }
  }

  const current = clients?.clients.find((c) => c.id === selected) ?? clients?.clients[0] ?? null;
  return (
    <div className="mcp-configuration">
      {clients && !clients.cli && (
        <PageBanner tone="warning" role="alert">
          {t("config.noCli")}
        </PageBanner>
      )}
      {error && <p className="error" role="alert">{error}</p>}
      {notice && <p className="mcp-notice" role="status">{notice}</p>}
      <div className="mcp-configuration-panels">
        <PagePanel title={t("config.clients")} titleId="mcp-clients-title" className="mcp-clients">
          {clients?.cli && (
            <p className="muted mcp-cli">
              {t(`config.cli.${clients.cli.source}`)} <code>{shownPath(clients.cli.path)}</code>
            </p>
          )}
          <ul className="page-list page-list-select mcp-client-list" aria-label={t("config.clients")}>
            {clients?.clients.map((client) => (
              <li key={client.id}>
                <div
                  className={`mcp-client-row${client.id === current?.id ? " selected" : ""}`}
                  role="group"
                  aria-label={client.name}
                  onClick={() => setSelected(client.id)}
                >
                  <div className="mcp-client-text">
                    <div className="mcp-client-head">
                      <button className="link mcp-client-name" aria-pressed={client.id === current?.id} onClick={() => setSelected(client.id)}>
                        {client.name}
                      </button>
                      <span className={`status-chip mcp-state ${STATE_TONES[client.state]}`}>{t(`config.state.${client.state}`)}</span>
                    </div>
                    <code className="mcp-client-path" title={client.path}>{client.path}</code>
                    {client.problem && <p className="error mcp-client-problem">{client.problem}</p>}
                    {client.state === "fleeting" && <p className="error mcp-client-problem">{t("config.fleeting", { client: client.name })}</p>}
                  </div>
                  <button
                    disabled={(!clients.cli && client.state !== "fleeting") || client.state === "installed" || client.state === "unreadable"}
                    onClick={(e) => {
                      e.stopPropagation();
                      setSelected(client.id);
                      void review(client);
                    }}
                  >
                    {t(`config.${changeOf(client.state, clients.cli !== null)}`)}
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </PagePanel>
        {current && <ManualConfig client={current} />}
      </div>
      {plan && (
        <InstallDialog
          plan={plan}
          name={clients?.clients.find((c) => c.id === plan.client)?.name ?? plan.client}
          onClose={() => setPlan(null)}
          onDone={(text) => {
            setPlan(null);
            setNotice(text);
            load();
            onInstalled();
          }}
        />
      )}
    </div>
  );
}

function CopyButton({ text, label }: { text: string; label: string }) {
  const { t } = useTranslation("mcp");
  const [copied, setCopied] = useState(false);
  return (
    <button
      onClick={() => {
        void navigator.clipboard.writeText(text).then(() => {
          setCopied(true);
          window.setTimeout(() => setCopied(false), 1500);
        });
      }}
      aria-label={label}
    >
      {copied ? t("config.copied") : t("config.copy")}
    </button>
  );
}

function ManualConfig({ client }: { client: McpClientItem }) {
  const { t } = useTranslation("mcp");
  return (
    <PagePanel as="aside" title={t("config.manualFor", { client: client.name })} titleId="mcp-manual-title" className="mcp-manual">
      <div className="page-panel-body">
        <p className="muted">{t(client.manualLanguage === "toml" ? "config.manualToml" : "config.manualJson", { path: client.path })}</p>
        <div className="mcp-code">
          <pre aria-label={t("config.manualConfig")}>{client.manualConfig}</pre>
          <CopyButton text={client.manualConfig} label={t("config.copyConfig")} />
        </div>
        {client.addCommand && (
          <>
            <p className="muted">{t("config.orCommand")}</p>
            <div className="mcp-code">
              <pre aria-label={t("config.addCommand")}>{client.addCommand}</pre>
              <CopyButton text={client.addCommand} label={t("config.copyCommand")} />
            </div>
          </>
        )}
      </div>
    </PagePanel>
  );
}

function InstallDialog({ plan, name, onClose, onDone }: { plan: McpInstallPlanItem; name: string; onClose(): void; onDone(notice: string): void }) {
  const { t } = useTranslation("mcp");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  async function apply() {
    setBusy(true);
    setError(null);
    try {
      const done = await call(commands.mcpApplyInstall(plan.client, plan.fingerprint));
      if (plan.removes) onDone(t("install.removed", { client: name, backup: done.backup }));
      else onDone(done.backup ? t("install.doneBackup", { client: name, backup: done.backup }) : t("install.done", { client: name }));
    } catch (e) {
      setError(message(e));
      setBusy(false);
    }
  }

  return (
    <DialogFrame
      title={t(plan.removes ? "install.removeTitle" : "install.title", { client: name })}
      className="mcp-install-dialog"
      onClose={onClose}
      closeDisabled={busy}
      footer={
        <DialogFooter>
          <button onClick={onClose} disabled={busy}>{t("install.cancel")}</button>
          <button className="primary" onClick={() => void apply()} disabled={busy}>{t(plan.removes ? "install.remove" : "install.write")}</button>
        </DialogFooter>
      }
    >
      <p>{t(plan.creates ? "install.creates" : "install.changes")} <code>{plan.path}</code></p>
      {!plan.creates && <p className="muted">{t("install.backup")}</p>}
      <pre className="mcp-diff" aria-label={t("install.diff")}>
        {plan.diff.map((line, i) => (
          <span key={i} className={`diff-${line.kind}`}>
            {line.kind === "gap" ? t("install.gap", { count: line.skipped }) : `${line.kind === "added" ? "+" : line.kind === "removed" ? "-" : " "} ${line.text}`}
            {"\n"}
          </span>
        ))}
      </pre>
      <p className="muted">{t(plan.removes ? "install.removeWhy" : "install.restart", { client: name })}</p>
      {error && <p className="error" role="alert">{error}</p>}
    </DialogFrame>
  );
}

// --- Security ---------------------------------------------------------------------------

function SecurityTab() {
  const { t } = useTranslation("mcp");
  const [settings, setSettings] = useState<McpSettingsItem | null>(null);
  // Each open folder's connections under it, then the personal ones (ADR-075 point 9).
  const [access, setAccess] = useState<McpAccessGroupItem[] | null>(null);
  const [savingRestriction, setSavingRestriction] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** The connection whose functions for agents are shown (ADR-072), read-only. */
  const [functionsOf, setFunctionsOf] = useState<McpAccessItem | null>(null);
  const connectionsRevision = useApp((s) => s.connections);
  const groupNames = useMemo(() => {
    const folders = (access ?? []).flatMap((group) => (group.folder.kind === "repository" ? [group.folder.path] : []));
    const labels = folderLabels(folders);
    let next = 0;
    return (access ?? []).map((group) => {
      switch (group.folder.kind) {
        case "repository":
          return labels[next++];
        case "personal":
          return t("security.access.personal");
        default: {
          const never: never = group.folder;
          return never;
        }
      }
    });
  }, [access, t]);

  const load = useCallback(() => {
    call(commands.mcpSettings()).then(setSettings, (e: unknown) => setError(message(e)));
    call(commands.mcpAccess()).then(setAccess, (e: unknown) => setError(message(e)));
  }, []);
  useEffect(load, [load, connectionsRevision]);

  /** Shows the new value at once, then saves it and reads back what the core kept. */
  async function update(shown: Partial<McpSettingsItem>, change: () => Promise<unknown>) {
    setError(null);
    setSettings((current) => (current ? { ...current, ...shown } : current));
    try {
      await change();
    } catch (e) {
      setError(message(e));
    }
    load();
  }

  async function updateRestriction(connection: McpAccessItem, readOnly: boolean) {
    if (connection.restrictionWorkspace == null) return;
    setError(null);
    setSavingRestriction(true);
    try {
      // By its folder and its id: another folder's connection of the same id keeps its own.
      await call(commands.setMcpConnectionReadOnly({ folder: connection.folder, id: connection.id }, connection.restrictionWorkspace, readOnly));
      setAccess(await call(commands.mcpAccess()));
    } catch (e) {
      setError(message(e));
    } finally {
      setSavingRestriction(false);
    }
  }

  return (
    <div className="mcp-security">
      {error && <p className="error" role="alert">{error}</p>}
      <PagePanel title={t("security.output.title")} titleId="mcp-output-title">
        <div className="page-panel-body">
          <p className="muted">{t("security.output.intro")}</p>
          <fieldset className="settings-choice" disabled={!settings} aria-labelledby="mcp-output-title">
            {(["json", "toon"] as ToolOutputItem[]).map((format) => (
              <label key={format}>
                <input
                  type="radio"
                  name="mcp-output"
                  checked={settings?.outputFormat === format}
                  onChange={() => void update({ outputFormat: format }, () => call(commands.setMcpOutputFormat(format)))}
                />
                <span>
                  <strong>{t(`security.output.${format}`)}</strong> <span className="muted">{t(`security.output.${format}Hint`)}</span>
                </span>
              </label>
            ))}
          </fieldset>
        </div>
      </PagePanel>
      <PagePanel title={t("security.readOnly.title")} titleId="mcp-readonly-title">
        <div className="page-panel-body">
          <label className="mcp-switch">
            <input
              type="checkbox"
              role="switch"
              checked={settings?.readOnly ?? false}
              disabled={!settings}
              onChange={(e) => {
                const on = e.currentTarget.checked;
                void update({ readOnly: on }, () => call(commands.setMcpReadOnly(on)));
              }}
            />
            <span>{t("security.readOnly.switch")}</span>
          </label>
          <p className="muted">{t("security.readOnly.hint")}</p>
        </div>
      </PagePanel>
      <ApprovalSettings onSaved={load} />
      <PagePanel title={t("security.access.title")} titleId="mcp-access-title">
        <p className="muted page-panel-note">{t("security.access.oneFolder")}</p>
        <table className="mcp-access" aria-label={t("security.access.title")}>
          <thead>
            <tr>
              <th>{t("security.access.connection")}</th>
              <th>{t("security.access.agents")}</th>
              <th>{t("security.access.restriction")}</th>
              <th>{t("security.access.functions")}</th>
              <th>{t("security.access.type")}</th>
            </tr>
          </thead>
          {access?.every((group) => group.connections.length === 0) && (
            <tbody>
              <tr>
                <td colSpan={5} className="muted">{t("security.access.none")}</td>
              </tr>
            </tbody>
          )}
          {access?.map((group, index) => {
            const name = groupNames[index];
            return group.connections.length === 0 && group.folder.kind === "personal" ? null : (
            <tbody key={group.folder.kind === "repository" ? group.folder.root : ""} aria-label={name} data-folder={group.folder.kind === "repository" ? group.folder.root : ""}>
              <tr className="mcp-folder-row">
                <th colSpan={5} scope="rowgroup">
                  <span title={group.folder.kind === "repository" ? shownPath(group.folder.path) : undefined}>{name}</span>
                  {group.folder.kind === "repository" && !group.folder.trusted && <span className="muted"> · {t("security.access.folderUntrusted")}</span>}
                </th>
              </tr>
              {group.connections.length === 0 && (
                <tr>
                  <td colSpan={5} className="muted">{t("security.access.noneInFolder")}</td>
                </tr>
              )}
            {group.connections.map((c) => (
              <tr key={c.id} data-connection={c.id}>
                <td>
                  <div>{c.name}</div>
                  <code className="muted">{c.id}</code>
                </td>
                <td>
                  <div className={`mcp-access-${c.visibility === "visible" ? c.access : "hidden"}`}>
                    {c.visibility === "visible" ? t(`security.access.${c.access}`) : t(`security.access.${c.visibility}`)}
                  </div>
                  {c.visibility === "visible" && c.reason && <div className="muted">{t(`security.access.because.${c.reason}`)}</div>}
                    </td>
                <td>
                  <label className="mcp-switch">
                    <input
                      type="checkbox"
                      aria-label={t("security.access.restrict", { name: c.name })}
                      checked={c.readOnlyOverride ?? true}
                      disabled={c.readOnlyOverride == null || savingRestriction}
                      onChange={(e) => void updateRestriction(c, e.currentTarget.checked)}
                    />
                    <span>{t("security.access.readOnly")}</span>
                  </label>
                </td>
                <td>
                  {c.functions.length === 0 ? (
                    <span className="muted">{t("security.access.noFunctions")}</span>
                  ) : (
                    <button
                      type="button"
                      className="link"
                      aria-label={t("security.access.showFunctions", { name: c.name, count: c.functions.length })}
                      onClick={() => setFunctionsOf(c)}
                    >
                      {t("security.access.functionCount", { count: c.functions.length })}
                    </button>
                  )}
                </td>
                <td>
                  {c.kind ? (
                    <>
                      <TypeBadge type={c.kind} small />
                      <div className="muted">{safeguards(c, t)}</div>
                    </>
                  ) : (
                    <span className="muted">—</span>
                  )}
                </td>
              </tr>
            ))}
            </tbody>
            );
          })}
        </table>
        <p className="muted page-panel-note">{t("security.access.change")}</p>
      </PagePanel>
      {functionsOf && <FunctionsDialog connection={functionsOf} onClose={() => setFunctionsOf(null)} />}
    </div>
  );
}

/** A connection's `[mcp] functions` (ADR-072, point 3), as its file names them: read here,
 *  changed only where the file is (the connection form for a personal connection, the
 *  repository's file for a repository's, which its team reviews). */
function FunctionsDialog({ connection, onClose }: { connection: McpAccessItem; onClose(): void }) {
  const { t } = useTranslation("mcp");
  return (
    <DialogFrame
      title={t("security.functions.title", { name: connection.name })}
      description={t("security.functions.intro")}
      onClose={onClose}
      onKeyDown={(e) => {
        if (e.key === "Escape") { e.stopPropagation(); onClose(); }
      }}
      footer={
        <DialogFooter>
          <button onClick={onClose}>{t("security.functions.close")}</button>
        </DialogFooter>
      }
    >
      <ul className="mcp-functions" aria-label={t("security.functions.list")}>
        {connection.functions.map((entry) => (
          <li key={entry}>
            <code>{entry}</code>
          </li>
        ))}
      </ul>
      <p className="muted">{connection.personal ? t("security.functions.changePersonal") : t("security.functions.changeRepository")}</p>
    </DialogFrame>
  );
}

/** How the user asks to approve agents' writes (ADR-071): the mode and the wait, which every
 *  `spelaiondb mcp` reads on each call, and how this app tells a request arrived. Saved as they
 *  change; the core refuses a wait out of bounds and says why. */
function ApprovalSettings({ onSaved }: { onSaved(): void }) {
  const { t } = useTranslation("mcp");
  const [settings, setSettings] = useState<McpApprovalSettingsItem | null>(null);
  /** The wait as typed, kept while it cannot be saved. */
  const [wait, setWait] = useState("");
  const [waitError, setWaitError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(() => {
    call(commands.mcpApprovalSettings()).then(
      (loaded) => {
        setSettings(loaded);
        setWait(String(loaded.waitSeconds));
      },
      (e: unknown) => setError(message(e)),
    );
  }, []);
  useEffect(load, [load]);

  async function save(changed: Partial<McpApprovalSettingsItem>) {
    if (!settings) return;
    const next = { ...settings, ...changed };
    setError(null);
    setSettings(next);
    try {
      await call(commands.setMcpApprovalSettings(next));
    } catch (e) {
      setError(message(e));
    }
    load();
    // What agents can do on each connection follows the mode.
    onSaved();
  }

  function saveWait() {
    const seconds = Number(wait);
    if (!Number.isInteger(seconds) || seconds < 10 || seconds > 600) {
      setWaitError(t("security.approval.waitRange"));
      return;
    }
    setWaitError(null);
    if (seconds !== settings?.waitSeconds) void save({ waitSeconds: seconds });
  }

  const toggle = (name: "ask" | "notify" | "raiseWindow", label: string) => (
    <label className="mcp-switch">
      <input type="checkbox" role="switch" checked={settings?.[name] ?? false} disabled={!settings} onChange={(e) => void save({ [name]: e.currentTarget.checked })} />
      <span>{label}</span>
    </label>
  );

  return (
    <PagePanel title={t("security.approval.title")} titleId="mcp-approval-title">
      <div className="page-panel-body mcp-approval-settings">
        {error && <p className="error" role="alert">{error}</p>}
        {toggle("ask", t("security.approval.ask"))}
        <p className="muted">{t("security.approval.askHint")}</p>
        <label className="mcp-approval-wait">
          <span>{t("security.approval.wait")}</span>
          <input
            type="number"
            min={10}
            max={600}
            step={1}
            value={wait}
            disabled={!settings}
            aria-invalid={waitError !== null}
            aria-describedby="mcp-approval-wait-hint"
            onChange={(e) => setWait(e.currentTarget.value)}
            onBlur={saveWait}
            onKeyDown={(e) => {
              if (e.key === "Enter") saveWait();
            }}
          />
          <span className="muted">{t("security.approval.seconds")}</span>
        </label>
        {waitError ? (
          <p className="error" role="alert" id="mcp-approval-wait-hint">{waitError}</p>
        ) : (
          <p className="muted" id="mcp-approval-wait-hint">{t("security.approval.waitHint")}</p>
        )}
        {toggle("notify", t("security.approval.notify"))}
        {toggle("raiseWindow", t("security.approval.raise"))}
        <p className="muted">{t("security.approval.prefsHint")}</p>
      </div>
    </PagePanel>
  );
}

function safeguards(c: McpAccessItem, t: (key: string, options?: Record<string, unknown>) => string): string {
  const s = c.kind?.safeguards;
  if (!s) return "";
  const parts: string[] = [];
  if (s.confirmExecution) parts.push(t("security.safeguards.confirmExecution"));
  if (s.confirmDataChanges) parts.push(t("security.safeguards.confirmDataChanges"));
  if (s.manualCommit) parts.push(t("security.safeguards.manualCommit"));
  if (s.smartCommit) parts.push(t("security.safeguards.smartCommit"));
  if (s.confirmAgentWrites) parts.push(t("security.safeguards.confirmAgentWrites"));
  if (s.closeIdleAfter) parts.push(t("security.safeguards.closeIdle", { minutes: Math.round(s.closeIdleAfter / 60) }));
  return parts.length ? parts.join(" · ") : t("security.safeguards.none");
}
