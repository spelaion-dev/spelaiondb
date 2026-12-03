// What the workspace shows with no tab open (ADR-100, point 3): a centered column in a `--line`
// panel, with the title, one sentence, the welcome commands of the registry (New query primary,
// its shortcut inside the button), the recent files as one bordered list and one muted line of
// shortcuts. Every action and every key comes from the command registry; the recent files are
// the core's list, the same the file menu and the palette show.

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { RecentFileItem } from "../api";
import { commandKeys, commandSpec, type CommandId } from "../commandRegistry";
import { activeContext, runCommand } from "../commands";
import { ariaKeyShortcuts, commandShortcut, commandTitle } from "../shortcuts";
import { RECENT_FILES_EVENT, openFilePath, recentFiles } from "../sqlFiles";
import { Icon } from "./Icons";

/** The recent files as the welcome screen has them: none shown until the core answers. */
type Recent = { kind: "loading" } | { kind: "ready"; files: RecentFileItem[] };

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

/** The recent files as one bordered list; nothing while they load or when there are none. */
function RecentList({ recent }: { recent: Recent }) {
  const { t } = useTranslation("app");
  switch (recent.kind) {
    case "loading":
      return null;
    case "ready":
      if (recent.files.length === 0) return null;
      return (
        <div className="welcome-recent">
          <h2 className="welcome-recent-title" id="welcome-recent-title">{t("files.recent")}</h2>
          <ul className="welcome-recent-list" aria-labelledby="welcome-recent-title">
            {recent.files.map((file) => (
              <li key={file.path}>
                <button type="button" className="welcome-recent-row" title={file.path} onClick={() => void openFilePath(file.path)}>
                  <Icon name="file" className="welcome-recent-icon" />
                  <span className="welcome-recent-name">{file.name}</span>
                  <span className="welcome-recent-detail">{file.path}</span>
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
