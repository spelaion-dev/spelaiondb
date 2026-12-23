// What the workspace shows with no tab open (ADR-100, point 3): a centered column in a `--line`
// panel, with the title, one sentence, the welcome commands of the registry (New query primary,
// its shortcut inside the button), the recent connections and the recent files, each as one
// bordered list, and one muted line of shortcuts. Every action and every key comes from the
// command registry. The recent connections are the core's (SDB-603), shown as the explorer
// lists them now (`recentConnections.ts`), and open a query as the explorer's New query does;
// the recent files are the core's list, the same the file menu and the palette show.

import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { call, commands, type RecentFileItem } from "../api";
import type { RecentConnectionItem_Serialize } from "../bindings";
import { commandKeys, commandSpec, type CommandId } from "../commandRegistry";
import { activeContext, runCommand } from "../commands";
import { newQueryOnConnection } from "../connect";
import { connectionTag, keyOf } from "../connectionIdentity";
import { recentDetail, shownRecentConnections, usedWhen, type ShownRecentConnection } from "../recentConnections";
import { ariaKeyShortcuts, commandShortcut, commandTitle } from "../shortcuts";
import { RECENT_FILES_EVENT, openFilePath, recentFiles } from "../sqlFiles";
import { useApp } from "../store";
import { shownPath } from "../folderLabels";
import { EngineIcon } from "./EngineIcon";
import { Icon } from "./Icons";
import { TypeBadge } from "./TypeBadge";

/** The recent files as the welcome screen has them: none shown until the core answers. */
type Recent = { kind: "loading" } | { kind: "ready"; files: RecentFileItem[] };

/** The recent connections as the core keeps them: none shown until it answers. */
type RecentUsed = { kind: "loading" } | { kind: "ready"; used: RecentConnectionItem_Serialize[] };

export function WelcomeScreen() {
  const { t } = useTranslation("app");
  const [recent, setRecent] = useState<Recent>({ kind: "loading" });
  useEffect(() => {
    let alive = true;
    // Only files still on disk, as the palette lists them; the file menu offers to forget the rest.
    const load = () => void recentFiles().then((files) => alive && setRecent({ kind: "ready", files: files.filter((file) => file.exists) }));
    load();
    window.addEventListener(RECENT_FILES_EVENT, load);
    return () => {
      alive = false;
      window.removeEventListener(RECENT_FILES_EVENT, load);
    };
  }, []);
  const [used, setUsed] = useState<RecentUsed>({ kind: "loading" });
  // Read again when the explorer connects or disconnects one, which may have put it first.
  const explorerConnected = useApp((s) => s.explorerConnected);
  useEffect(() => {
    let alive = true;
    void call(commands.recentConnections())
      .catch(() => [])
      .then((items) => alive && setUsed({ kind: "ready", used: items }));
    return () => {
      alive = false;
    };
  }, [explorerConnected]);
  const keys = (["palette.show", "object.openByName"] as const)
    .map((id) => ({ id, shortcut: commandShortcut(id) }))
    .filter((key) => key.shortcut !== "");
  return (
    <div className="welcome-screen">
      <section className="welcome-panel" aria-labelledby="welcome-title">
        <div className="welcome">
          <h1 id="welcome-title">SpelaionDB</h1>
          <p className="welcome-sentence">{t("welcome")}</p>
          <div className="welcome-actions">
            <WelcomeButton command="tab.new" primary />
            <WelcomeButton command="connection.add" />
            <WelcomeButton command="file.open" />
          </div>
          <RecentConnections used={used} />
          <RecentList recent={recent} />
          {keys.length > 0 && (
            <p className="welcome-keys">
              {keys.map((key, at) => (
                <span key={key.id}>
                  {at > 0 && " · "}
                  {t(key.id === "palette.show" ? "welcomeScreen.paletteKeys" : "welcomeScreen.openObjectKeys", { shortcut: key.shortcut })}
                </span>
              ))}
            </p>
          )}
        </div>
      </section>
    </div>
  );
}

/** A welcome screen action: a command of the registry, named as in the palette. The primary one
 *  shows its shortcut inside the button. */
function WelcomeButton({ command, primary = false }: { command: CommandId; primary?: boolean }) {
  const { t } = useTranslation();
  const spec = commandSpec(command);
  const label = t(spec.label);
  const keys = commandKeys(spec);
  const shortcut = commandShortcut(command);
  return (
    <button
      className={primary ? "primary" : undefined}
      data-command={command}
      title={commandTitle(label, command)}
      aria-label={label}
      aria-keyshortcuts={keys ? ariaKeyShortcuts(keys) : undefined}
      onClick={() => runCommand(command, activeContext("menu"))}
    >
      <span>{label}</span>
      {primary && shortcut && <kbd className="welcome-button-keys" aria-hidden="true">{shortcut}</kbd>}
    </button>
  );
}

/** The recent connections the explorer lists now, as one bordered list (logo, name, detail, the
 *  type's badge, when); nothing while they load or when there are none. A row opens a query on
 *  its connection as the explorer's New query does: trust, passwords, host keys and every
 *  question come on that path, and nothing is run. */
function RecentConnections({ used }: { used: RecentUsed }) {
  const { t } = useTranslation("app");
  const connections = useApp((s) => s.connections);
  const rows = useMemo(() => (used.kind === "ready" ? shownRecentConnections(used.used, connections) : []), [used, connections]);
  switch (used.kind) {
    case "loading":
      return null;
    case "ready":
      if (rows.length === 0) return null;
      return (
        <div className="welcome-recent welcome-recent-connections">
          <h2 className="welcome-recent-title" id="welcome-recent-connections-title">{t("welcomeScreen.recentConnections")}</h2>
          <ul className="welcome-recent-list" aria-labelledby="welcome-recent-connections-title">
            {rows.map((row) => (
              <RecentConnectionRow key={connectionTag(keyOf(row.connection))} row={row} />
            ))}
          </ul>
        </div>
      );
    default: {
      const unreachable: never = used;
      return unreachable;
    }
  }
}

function RecentConnectionRow({ row }: { row: ShownRecentConnection }) {
  const { t, i18n } = useTranslation("app");
  const { connection, usedMs } = row;
  const when = usedWhen(usedMs, Date.now());
  const whenText = new Intl.RelativeTimeFormat(i18n.language, { numeric: "auto" }).format(when.value, when.unit);
  const at = new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium", timeStyle: "short" }).format(usedMs);
  const detail = recentDetail(connection);
  return (
    <li>
      <button
        type="button"
        className="welcome-recent-row"
        data-recent-connection={connection.id}
        title={t("welcomeScreen.openRecentConnection", { name: connection.name })}
        onClick={() => void newQueryOnConnection(keyOf(connection))}
      >
        <EngineIcon engine={connection.engineMark} fallback={connection.engine} />
        <span className="welcome-recent-name">{connection.name}</span>
        <span className="welcome-recent-detail" title={detail}>{detail}</span>
        {connection.kind && <TypeBadge type={connection.kind} />}
        <span className="welcome-recent-when" title={t("welcomeScreen.usedAt", { when: at })}>{whenText}</span>
      </button>
    </li>
  );
}

/** The recent files as one bordered list; nothing while they load or when there are none. */
function RecentList({ recent }: { recent: Recent }) {
  const { t } = useTranslation("app");
  switch (recent.kind) {
    case "loading":
      return null;
    case "ready":
      if (recent.files.length === 0) return null;
      return (
        <div className="welcome-recent welcome-recent-files">
          <h2 className="welcome-recent-title" id="welcome-recent-title">{t("files.recent")}</h2>
          <ul className="welcome-recent-list" aria-labelledby="welcome-recent-title">
            {recent.files.map((file) => (
              <li key={file.path}>
                <button type="button" className="welcome-recent-row" title={file.path} onClick={() => void openFilePath(file.path)}>
                  <Icon name="file" className="welcome-recent-icon" />
                  <span className="welcome-recent-name">{file.name}</span>
                  <span className="welcome-recent-detail">{shownPath(file.path)}</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      );
    default: {
      const unreachable: never = recent;
      return unreachable;
    }
  }
}
