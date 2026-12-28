// Settings dialog: personal preferences grouped by category, applied as they change (the app
// behind shows a new theme at once). Per-connection options (such as saving query history)
// live with each connection in the sidebar, not here.

import { DisplaySettings } from "./DisplaySettings";
import { DocsLink } from "./DocsLink";
import { useEffect, useReducer, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { LanguagePreference } from "../i18n";
import { usePreferences, type PreferenceSetting, type ThemePreference } from "../preferences";
import { getVersion } from "@tauri-apps/api/app";
import { useApp, useDialogs } from "../store";
import { questionOpen } from "../tabState";
import { isInstalling, manualUpdateKey, useUpdate } from "../update";
import { UpdateInstallButton, UpdateProblem } from "./UpdateInstall";
import { call, commands, type NamePatternPreview, type NetworkProfileItem } from "../api";
import { ConnectionTypesSettings } from "./ConnectionTypesSettings";
import { PluginsSettings } from "./PluginsSettings";
import { TunnelEditor, type TunnelEditorMode } from "./TunnelEditor";
import { folderNames } from "../folderNames";
import { SnippetSettings } from "./SnippetSettings";
import { ShortcutSettings } from "./ShortcutSettings";
import { ConnectionTransferSettings } from "./ConnectionTransferSettings";
import { TransferSettings } from "./TransferSettings";
import { LogSettings } from "./LogSettings";
import { ScreenBoundary } from "./ScreenBoundary";
import { Icon } from "./Icons";
import { copyDiagnostics, openIssuePage } from "../diagnostics";
import { initialPortRange, portRangeReady, portRangeReducer, typedRange, type PortRange } from "../portRange";
import { commandShortcut, keyText } from "../shortcuts";

type Category = "appearance" | "language" | "explorer" | "connections" | "types" | "masking" | "history" | "network" | "updates" | "plugins" | "scripts" | "editor" | "snippets" | "map" | "shortcuts" | "transfer" | "logs";
const CATEGORIES: Category[] = ["appearance", "language", "explorer", "connections", "types", "masking", "history", "network", "updates", "plugins", "scripts", "editor", "snippets", "map", "shortcuts", "transfer", "logs"];

export function SettingsDialog({ onClose }: { onClose(): void }) {
  const { t } = useTranslation("settings");
  // In the store, so the connection picker can open Settings on Plugins.
  const stored = useApp((s) => s.settingsCategory);
  const category: Category = CATEGORIES.find((c) => c === stored) ?? "appearance";
  const setCategory = (next: Category) => useApp.setState({ settingsCategory: next });

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Dialogs opened on top (trust, passwords…) handle their own Escape.
      if (e.key === "Escape" && !questionOpen(useDialogs.getState())) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div className="modal-backdrop wizard-backdrop">
      <div className="modal wizard settings-dialog" role="dialog" aria-modal="true" aria-labelledby="settings-title">
        <div className="wizard-header">
          <h2 id="settings-title">{t("title")}</h2>
          <button className="ghost" aria-label={t("close")} title={t("close")} onClick={onClose}>
            <Icon name="x" />
          </button>
        </div>
        <ScreenBoundary screen={`settings ${category}`}>
          <Settings category={category} onCategory={setCategory} />
        </ScreenBoundary>
      </div>
    </div>
  );
}

function Settings({ category, onCategory: setCategory }: { category: Category; onCategory(category: Category): void }) {
  const { t } = useTranslation("settings");
  const nav = useRef<HTMLElement>(null);
  // In a small window the menu scrolls: the open section is in sight, also when something else
  // opened it (the connection picker's Plugins).
  useEffect(() => {
    nav.current?.querySelector('[aria-current="page"]')?.scrollIntoView({ block: "nearest" });
  }, [category]);
  return (
    <div className="settings">
      <nav ref={nav} className="settings-nav" aria-label={t("categories")}>
        {CATEGORIES.map((c) => (
          <button key={c} aria-current={c === category ? "page" : undefined} onClick={() => setCategory(c)}>
            {t(`${c}.title`)}
          </button>
        ))}
      </nav>
      <section className="settings-page" aria-labelledby={`settings-${category}`}>
        <h2 id={`settings-${category}`}>{t(`${category}.title`)}</h2>
        {category === "appearance" && <AppearanceSettings />}
        {category === "language" && <LanguageSettings />}
        {category === "explorer" && <ExplorerSettings />}
        {category === "connections" && (
          <>
            <ConnectionSettings />
            <ConnectionTransferSettings />
          </>
        )}
        {category === "types" && <ConnectionTypesSettings />}
        {category === "masking" && <MaskingSettings />}
        {category === "history" && <HistorySettings />}
        {category === "network" && <NetworkSettings />}
        {category === "updates" && <UpdateSettings />}
        {category === "plugins" && <PluginsSettings />}
        {category === "scripts" && <ScriptSettings />}
        {category === "editor" && <EditorSettings />}
        {category === "snippets" && <SnippetSettings />}
        {category === "map" && <MapSettings />}
        {category === "shortcuts" && <ShortcutSettings />}
        {category === "transfer" && <TransferSettings />}
        {category === "logs" && <LogSettings />}
      </section>
    </div>
  );
}

function Choice<T extends string>(props: {
  legend: string;
  name: string;
  value: T;
  options: { value: T; label: string }[];
  disabled: boolean;
  onChange(value: T): void;
}) {
  return (
    <fieldset className="settings-choice" disabled={props.disabled}>
      <legend>{props.legend}</legend>
      {props.options.map((o) => (
        <label key={o.value} className="check">
          <input
            type="radio"
            name={props.name}
            value={o.value}
            checked={props.value === o.value}
            onChange={() => props.onChange(o.value)}
          />
          {o.label}
        </label>
      ))}
    </fieldset>
  );
}

function SaveError({ setting }: { setting: PreferenceSetting }) {
  const { t } = useTranslation("settings");
  const error = usePreferences((s) => s.error);
  if (error?.setting !== setting) return null;
  return (
    <p className="error small" role="alert">
      {t(error.phase === "load" ? "loadError" : "saveError")} {error.detail}
    </p>
  );
}

function AppearanceSettings() {
  const { t } = useTranslation("settings");
  const theme = usePreferences((s) => s.theme);
  // Only while loading: a change made while another saves waits for it (SDB-83).
  const busy = usePreferences((s) => s.loading);
  const setTheme = usePreferences((s) => s.setTheme);
  const interfaceSize = usePreferences((s) => s.interfaceSize);
  const steps = usePreferences((s) => s.steps);
  const setInterfaceSize = usePreferences((s) => s.setInterfaceSize);
  return (
    <>
      <Choice<ThemePreference>
        legend={t("appearance.theme")}
        name="theme"
        value={theme}
        disabled={busy}
        options={[
          { value: "system", label: t("appearance.system") },
          { value: "light", label: t("appearance.light") },
          { value: "dark", label: t("appearance.dark") },
        ]}
        onChange={(v) => void setTheme(v)}
      />
      <p className="muted small">{t("appearance.hint")}</p>
      <SaveError setting="theme" />
      {/* SDB-389: the whole window at this scale (the webview's zoom, applied by the core). */}
      <label className="field">
        <span>{t("appearance.interfaceSize")}</span>
        <select name="interfaceSize" value={interfaceSize} disabled={busy} onChange={(e) => void setInterfaceSize(Number(e.target.value))}>
          {steps.interfaceSizes.map((size) => <option key={size} value={size}>{t(size === steps.defaultInterfaceSize ? "appearance.normalSize" : "appearance.percent", { value: size })}</option>)}
        </select>
      </label>
      <p className="muted small">{t("appearance.interfaceSizeHint")}</p>
      <SaveError setting="interfaceSize" />
      <GridSettings />
      <DisplaySettings />
    </>
  );
}

/** The editor's tabs (ADR-036): they always come back after a restart, disconnected; this
 *  only chooses whether their connections connect again (never run anything). */
function EditorSettings() {
  const { t } = useTranslation("settings");
  const preferences = usePreferences((s) => s.editor);
  const setEditor = usePreferences((s) => s.setEditor);
  const reconnect = usePreferences((s) => s.reconnectOnStart);
  const busy = usePreferences((s) => s.loading);
  const setReconnect = usePreferences((s) => s.setReconnectOnStart);
  const zooms = usePreferences((s) => s.steps.editorZooms);
  return (
    <>
      <fieldset disabled={busy} className="settings-choice">
        <legend>{t("editor.display")}</legend>
        <label className="field"><span>{t("editor.font")}</span>
          <select name="editorFont" value={preferences.font} onChange={(e) => void setEditor({ ...preferences, font: e.target.value })}>
            {["system", "Consolas", "Cascadia Code", "Courier New"].map((font) => <option key={font} value={font}>{font === "system" ? t("editor.systemFont") : font}</option>)}
          </select>
        </label>
        <div className="form-pair">
          {(["fontSize", "lineHeight", "tabSize"] as const).map((key) => <label className="field" key={key}><span>{t(`editor.${key}`)}</span>
            <select name={`editor-${key}`} value={preferences[key]} onChange={(e) => {
              const value = Number(e.target.value);
              void setEditor({ ...preferences, [key]: value, ...(key === "fontSize" && value > preferences.lineHeight ? { lineHeight: [14, 16, 18, 20, 22, 24, 28, 32, 40, 48].find((height) => height >= value)! } : {}) });
            }}>
              {(key === "tabSize" ? [1, 2, 3, 4, 6, 8] : key === "fontSize" ? [10, 11, 12, 13, 14, 15, 16, 18, 20, 24, 28, 32] : [14, 16, 18, 20, 22, 24, 28, 32, 40, 48].filter((n) => n >= preferences.fontSize)).map((n) => <option key={n} value={n}>{n}</option>)}
            </select>
          </label>)}
        </div>
        <label className="field"><span>{t("editor.zoom")}</span>
          <select name="editor-zoom" value={preferences.zoom} onChange={(e) => void setEditor({ ...preferences, zoom: Number(e.target.value) })}>
            {zooms.map((zoom) => <option key={zoom} value={zoom}>{t("appearance.percent", { value: zoom })}</option>)}
          </select>
        </label>
        <p className="muted small">{t("editor.zoomHint", { zoomIn: commandShortcut("editor.zoomIn"), zoomOut: commandShortcut("editor.zoomOut"), zoomReset: commandShortcut("editor.zoomReset") })}</p>
        {(["lineNumbers", "wordWrap"] as const).map((key) => <label className="check" key={key}><input type="checkbox" name={`editor-${key}`} checked={preferences[key]} onChange={(e) => void setEditor({ ...preferences, [key]: e.target.checked })} />{t(`editor.${key}`)}</label>)}
      </fieldset>
      <fieldset disabled={busy} className="settings-choice">
        <legend>{t("editor.formatter")}</legend>
        {(["keywordCase", "indent", "commaPosition"] as const).map((key) => <label className="field" key={key}><span>{t(`editor.${key}`)}</span>
          <select name={`editor-${key}`} value={preferences[key]} onChange={(e) => void setEditor({ ...preferences, [key]: key === "indent" ? Number(e.target.value) : e.target.value })}>
            {(key === "indent" ? [1, 2, 3, 4, 6, 8] : key === "keywordCase" ? ["preserve", "upper", "lower"] : ["trailing", "leading"]).map((value) => <option key={value} value={value}>{typeof value === "number" ? value : t(`editor.${value}`)}</option>)}
          </select>
        </label>)}
      </fieldset>
      <p className="muted small">{t("editor.snippets", { next: keyText("snippetNext"), previous: keyText("snippetPrevious") })}</p>
      <p className="muted small">{t("editor.restoreHint")}</p>
      <label className="check">
        <input type="checkbox" name="reconnectOnStart" checked={reconnect} disabled={busy} onChange={(e) => void setReconnect(e.target.checked)} />
        {t("editor.reconnect")}
      </label>
      <p className="muted small">{t("editor.reconnectHint")}</p>
      <SaveError setting="editor" />
    </>
  );
}

/** Longest pause before "Run anyway" the core accepts (`ScriptPreferences::MAX_CONFIRM_DELAY`). */
const MAX_CONFIRM_DELAY = 10;

/** How scripts run from the editor (ADR-035): what a run does when a statement fails, the pause
 *  before "Run anyway" in a risky statement's confirmation, and the opt-in notification when a
 *  long run finishes in the background. */
function ScriptSettings() {
  const { t } = useTranslation("settings");
  const script = usePreferences((s) => s.script);
  const busy = usePreferences((s) => s.loading);
  const setScript = usePreferences((s) => s.setScript);
  const [after, setAfter] = useState(String(script.notifyAfterSeconds));
  useEffect(() => setAfter(String(script.notifyAfterSeconds)), [script.notifyAfterSeconds]);
  const [delay, setDelay] = useState(String(script.confirmDelaySeconds));
  useEffect(() => setDelay(String(script.confirmDelaySeconds)), [script.confirmDelaySeconds]);
  const saveDelay = () => {
    const seconds = Math.trunc(Number(delay));
    if (delay.trim() !== "" && Number.isFinite(seconds) && seconds >= 0 && seconds <= MAX_CONFIRM_DELAY) {
      if (seconds !== script.confirmDelaySeconds) void setScript({ ...script, confirmDelaySeconds: seconds });
    } else {
      setDelay(String(script.confirmDelaySeconds));
    }
  };
  const saveAfter = () => {
    const seconds = Math.trunc(Number(after));
    if (Number.isFinite(seconds) && seconds >= 1 && seconds <= 86400) {
      if (seconds !== script.notifyAfterSeconds) void setScript({ ...script, notifyAfterSeconds: seconds });
    } else {
      setAfter(String(script.notifyAfterSeconds));
    }
  };
  return (
    <>
      <fieldset className="settings-choice" disabled={busy}>
        <legend>{t("scripts.onError")}</legend>
        {(["stop", "continue", "ask"] as const).map((mode) => (
          <label key={mode} className="check">
            <input type="radio" name="scriptOnError" value={mode} checked={script.onError === mode} onChange={() => void setScript({ ...script, onError: mode })} />
            {t(`scripts.mode.${mode}`)}
          </label>
        ))}
      </fieldset>
      <p className="muted small">{t("scripts.onErrorHint")}</p>
      <label className="check">
        <input type="checkbox" name="scriptStatementSavepoints" checked={script.statementSavepoints} disabled={busy} onChange={(e) => void setScript({ ...script, statementSavepoints: e.target.checked })} />
        {t("scripts.statementSavepoints")}
      </label>
      <p className="muted small">{t("scripts.statementSavepointsHint")}</p>
      <label className="field port">
        <span>{t("scripts.confirmDelay")}</span>
        <input
          type="number"
          name="scriptConfirmDelay"
          min={0}
          max={MAX_CONFIRM_DELAY}
          value={delay}
          disabled={busy}
          onChange={(e) => setDelay(e.target.value)}
          onBlur={saveDelay}
          onKeyDown={(e) => e.key === "Enter" && saveDelay()}
        />
      </label>
      <p className="muted small">{t("scripts.confirmDelayHint")}</p>
      <fieldset className="settings-choice" disabled={busy}>
        <legend>{t("scripts.notifications")}</legend>
        <label className="check">
          <input type="checkbox" name="scriptNotify" checked={script.notify} onChange={(e) => void setScript({ ...script, notify: e.target.checked })} />
          {t("scripts.notify")}
        </label>
        <label className="field port">
          <span>{t("scripts.notifyAfter")}</span>
          <input
            type="number"
            name="scriptNotifyAfter"
            min={1}
            max={86400}
            value={after}
            disabled={!script.notify}
            onChange={(e) => setAfter(e.target.value)}
            onBlur={saveAfter}
            onKeyDown={(e) => e.key === "Enter" && saveAfter()}
          />
        </label>
      </fieldset>
      <p className="muted small">{t("scripts.notifyHint")}</p>
      <SaveError setting="script" />
    </>
  );
}

/** The map's background (ADR-045, ADR-085): tiles from a server the user names or OpenStreetMap,
 *  off by default. The server's fields are saved when they lose focus and the core accepts them
 *  (all of them empty removes the server); tiles can be turned on only once a server is saved.
 *  "Use OpenStreetMap" fills the server from the core's preset and turns tiles on: that click is
 *  the user's opt-in. */
function MapSettings() {
  const { t } = useTranslation("settings");
  const map = usePreferences((s) => s.map);
  const busy = usePreferences((s) => s.loading);
  const setMap = usePreferences((s) => s.setMap);
  const fromMap = () => ({ tileName: map.tileName, tileUrl: map.tileUrl, tileAttribution: map.tileAttribution, tileAttributionUrl: map.tileAttributionUrl });
  const [draft, setDraft] = useState(fromMap);
  // When a save lands (this page's or another window's), a field takes the saved value only if
  // the person has not changed it since the value saved before: what they are typing in another
  // field is never thrown away by a save that was still on its way (SDB-532).
  const savedBefore = useRef(fromMap());
  useEffect(() => {
    const saved = fromMap();
    const before = savedBefore.current;
    savedBefore.current = saved;
    setDraft((current) => ({
      tileName: current.tileName === before.tileName ? saved.tileName : current.tileName,
      tileUrl: current.tileUrl === before.tileUrl ? saved.tileUrl : current.tileUrl,
      tileAttribution: current.tileAttribution === before.tileAttribution ? saved.tileAttribution : current.tileAttribution,
      tileAttributionUrl: current.tileAttributionUrl === before.tileAttributionUrl ? saved.tileAttributionUrl : current.tileAttributionUrl,
    }));
  }, [map.tileName, map.tileUrl, map.tileAttribution, map.tileAttributionUrl]);
  const saved = map.tileUrl !== "";
  const changed = draft.tileName !== map.tileName || draft.tileUrl !== map.tileUrl || draft.tileAttribution !== map.tileAttribution || draft.tileAttributionUrl !== map.tileAttributionUrl;
  const saveServer = () => {
    if (!changed) return;
    const empty = draft.tileName.trim() === "" && draft.tileUrl === "" && draft.tileAttribution === "" && draft.tileAttributionUrl === "";
    // A half-typed server waits for its other fields; the core checks it once name and address are there.
    if (!empty && (draft.tileName.trim() === "" || draft.tileUrl === "")) return;
    void setMap({ ...draft, tiles: empty ? false : map.tiles });
  };
  const useOpenStreetMap = async () => {
    const preset = await commands.openstreetmapTiles();
    await setMap(preset, true);
  };
  const field = (key: "tileName" | "tileUrl" | "tileAttribution" | "tileAttributionUrl", label: string, hint?: string, placeholder?: string) => (
    <label className="field">
      <span>{label}</span>
      <input
        name={key}
        value={draft[key]}
        placeholder={placeholder}
        spellCheck={false}
        onChange={(e) => setDraft({ ...draft, [key]: e.target.value })}
        onBlur={saveServer}
        onKeyDown={(e) => e.key === "Enter" && saveServer()}
      />
      {hint && <span className="muted small">{hint}</span>}
    </label>
  );
  return (
    <>
      <fieldset className="settings-choice" disabled={busy}>
        <legend>{t("map.background")}</legend>
        <label className="check">
          <input type="checkbox" name="mapTiles" checked={map.tiles} disabled={!saved} onChange={(e) => void setMap({ ...map, tiles: e.target.checked }, true)} />
          {t("map.tiles")}
        </label>
      </fieldset>
      <p className="muted small">{t("map.tilesHint")}</p>
      <p className="muted small">{t("map.whatIsSent")}</p>
      {!saved && <p className="muted small">{t("map.tilesNeedServer")}</p>}
      <div>
        <button className="small" name="useOpenStreetMap" disabled={busy} onClick={() => void useOpenStreetMap()}>{t("map.useOpenStreetMap")}</button>
        <p className="muted small">{t("map.openStreetMapHint")}</p>
      </div>
      <fieldset className="settings-choice">
        <legend>{t("map.server")}</legend>
        {field("tileName", t("map.name"))}
        {field("tileUrl", t("map.url"), t("map.urlHint"), "https://tiles.example.com/{z}/{x}/{y}.png")}
        {field("tileAttribution", t("map.attribution"), t("map.attributionHint"))}
        {field("tileAttributionUrl", t("map.attributionUrl"), t("map.attributionUrlHint"), "https://tiles.example.com/copyright")}
        {saved && (
          <div>
            <button className="small" disabled={busy} onClick={() => void setMap({ tiles: false, tileName: "", tileUrl: "", tileAttribution: "", tileAttributionUrl: "" })}>{t("map.remove")}</button>
          </div>
        )}
      </fieldset>
      <SaveError setting="map" />
    </>
  );
}

/** The most result tabs an editor tab may be set to keep (the core refuses more). */
const MAX_RESULT_TABS = 100;
/** The bounds of the grid's own font size, in pixels (the store refuses others). */
const MIN_GRID_FONT = 10;
const MAX_GRID_FONT = 20;

/** How the result grid draws its cells (zebra rows, NULL and booleans) and how many result
 *  tabs an editor tab keeps. */
function GridSettings() {
  const { t } = useTranslation("settings");
  const grid = usePreferences((s) => s.grid);
  const busy = usePreferences((s) => s.loading);
  const setGrid = usePreferences((s) => s.setGrid);
  const [tabs, setTabs] = useState(String(grid.resultTabs));
  useEffect(() => setTabs(String(grid.resultTabs)), [grid.resultTabs]);
  const [font, setFont] = useState(String(grid.fontSize));
  useEffect(() => setFont(String(grid.fontSize)), [grid.fontSize]);
  const saveFont = () => {
    const size = Math.trunc(Number(font));
    if (font.trim() !== "" && Number.isFinite(size) && size >= MIN_GRID_FONT && size <= MAX_GRID_FONT) {
      if (size !== grid.fontSize) void setGrid({ ...grid, fontSize: size });
    } else {
      setFont(String(grid.fontSize));
    }
  };
  const saveTabs = () => {
    const count = Math.trunc(Number(tabs));
    if (tabs.trim() !== "" && Number.isFinite(count) && count >= 1 && count <= MAX_RESULT_TABS) {
      if (count !== grid.resultTabs) void setGrid({ ...grid, resultTabs: count });
    } else {
      setTabs(String(grid.resultTabs));
    }
  };
  return (
    <>
      <fieldset className="settings-choice" disabled={busy}>
        <legend>{t("appearance.grid")}</legend>
        <label className="check">
          <input type="checkbox" name="zebra" checked={grid.zebra} onChange={(e) => void setGrid({ ...grid, zebra: e.target.checked })} />
          {t("appearance.zebra")}
        </label>
        <label className="check">
          <input type="checkbox" name="nullText" checked={grid.nullText} onChange={(e) => void setGrid({ ...grid, nullText: e.target.checked })} />
          {t("appearance.nullText")}
        </label>
        <label className="check">
          <input type="checkbox" name="boolCheckboxes" checked={grid.boolCheckboxes} onChange={(e) => void setGrid({ ...grid, boolCheckboxes: e.target.checked })} />
          {t("appearance.boolCheckboxes")}
        </label>
        <label className="check">
          <input type="checkbox" name="colorize" checked={grid.colorize} onChange={(e) => void setGrid({ ...grid, colorize: e.target.checked })} />
          {t("appearance.colorize")}
        </label>
        <label className="check">
          <input type="checkbox" name="headerType" checked={grid.headerType} onChange={(e) => void setGrid({ ...grid, headerType: e.target.checked })} />
          {t("appearance.headerType")}
        </label>
        <label className="check">
          <input type="checkbox" name="headerComment" checked={grid.headerComment} onChange={(e) => void setGrid({ ...grid, headerComment: e.target.checked })} />
          {t("appearance.headerComment")}
        </label>
      </fieldset>
      <p className="muted small">{t("appearance.gridHint")}</p>
      <label className="field port">
        <span>{t("appearance.gridFontSize")}</span>
        <input
          type="number"
          name="gridFontSize"
          min={MIN_GRID_FONT}
          max={MAX_GRID_FONT}
          value={font}
          disabled={busy}
          onChange={(e) => setFont(e.target.value)}
          onBlur={saveFont}
          onKeyDown={(e) => e.key === "Enter" && saveFont()}
        />
      </label>
      <p className="muted small">{t("appearance.gridFontSizeHint", { min: MIN_GRID_FONT, max: MAX_GRID_FONT })}</p>
      <label className="field port">
        <span>{t("appearance.resultTabs")}</span>
        <input
          type="number"
          name="resultTabs"
          min={1}
          max={MAX_RESULT_TABS}
          value={tabs}
          disabled={busy}
          onChange={(e) => setTabs(e.target.value)}
          onBlur={saveTabs}
          onKeyDown={(e) => e.key === "Enter" && saveTabs()}
        />
      </label>
      <p className="muted small">{t("appearance.resultTabsHint", { max: MAX_RESULT_TABS })}</p>
      <SaveError setting="grid" />
    </>
  );
}

function LanguageSettings() {
  const { t } = useTranslation("settings");
  const language = usePreferences((s) => s.language);
  const busy = usePreferences((s) => s.loading);
  const setLanguage = usePreferences((s) => s.setLanguage);
  return (
    <>
      <Choice<LanguagePreference>
        legend={t("language.label")}
        name="language"
        value={language}
        disabled={busy}
        options={[
          { value: "system", label: t("language.system") },
          // Language names are written in their own language, whatever the current one.
          { value: "en", label: "English" },
          { value: "es", label: "Español" },
        ]}
        onChange={(v) => void setLanguage(v)}
      />
      <p className="muted small">{t("language.hint")}</p>
      <SaveError setting="language" />
    </>
  );
}

/** How many the core keeps (`MAX_RECENT_CONNECTIONS` in the store). */
const MAX_RECENT_CONNECTIONS = 20;

function ExplorerSettings() {
  const { t } = useTranslation("settings");
  const explorer = usePreferences((s) => s.explorer);
  const busy = usePreferences((s) => s.loading);
  const setExplorer = usePreferences((s) => s.setExplorer);
  const [recent, setRecent] = useState(String(explorer.recentConnections));
  useEffect(() => setRecent(String(explorer.recentConnections)), [explorer.recentConnections]);
  const saveRecent = () => {
    const count = Math.trunc(Number(recent));
    if (recent.trim() !== "" && Number.isFinite(count) && count >= 1 && count <= MAX_RECENT_CONNECTIONS) {
      if (count !== explorer.recentConnections) void setExplorer({ ...explorer, recentConnections: count });
    } else {
      setRecent(String(explorer.recentConnections));
    }
  };
  return (
    <>
      <label className="check">
        <input
          type="checkbox"
          name="showSystem"
          checked={explorer.showSystem}
          disabled={busy}
          onChange={(e) => void setExplorer({ ...explorer, showSystem: e.target.checked })}
        />
        {t("explorer.showSystem")}
      </label>
      <p className="muted small">{t("explorer.showSystemHint")}</p>
      <fieldset className="settings-choice" disabled={busy}>
        <legend>{t("explorer.sorting")}</legend>
        <label className="check">
          <input
            type="checkbox"
            name="sortAlphabetically"
            checked={explorer.sortAlphabetically}
            onChange={(e) => void setExplorer({ ...explorer, sortAlphabetically: e.target.checked })}
          />
          {t("explorer.sortAlphabetically")}
        </label>
        <label className="check">
          <input
            type="checkbox"
            name="sortIgnoreCase"
            checked={explorer.sortIgnoreCase}
            disabled={!explorer.sortAlphabetically}
            onChange={(e) => void setExplorer({ ...explorer, sortIgnoreCase: e.target.checked })}
          />
          {t("explorer.sortIgnoreCase")}
        </label>
        <label className="check">
          <input
            type="checkbox"
            name="foldersFirst"
            checked={explorer.foldersFirst}
            onChange={(e) => void setExplorer({ ...explorer, foldersFirst: e.target.checked })}
          />
          {t("explorer.foldersFirst")}
        </label>
      </fieldset>
      <p className="muted small">{t("explorer.sortingHint")}</p>
      <label className="check">
        <input
          type="checkbox"
          name="serverSideFilters"
          checked={explorer.serverSideFilters}
          disabled={busy}
          onChange={(e) => void setExplorer({ ...explorer, serverSideFilters: e.target.checked })}
        />
        {t("explorer.serverSideFilters")}
      </label>
      <p className="muted small">{t("explorer.serverSideFiltersHint")}</p>
      <label className="field port">
        <span>{t("explorer.recentConnections")}</span>
        <input
          type="number"
          name="recentConnections"
          min={1}
          max={MAX_RECENT_CONNECTIONS}
          value={recent}
          disabled={busy}
          onChange={(e) => setRecent(e.target.value)}
          onBlur={saveRecent}
          onKeyDown={(e) => e.key === "Enter" && saveRecent()}
        />
      </label>
      <p className="muted small">{t("explorer.recentConnectionsHint", { max: MAX_RECENT_CONNECTIONS })}</p>
      <SaveError setting="explorer" />
    </>
  );
}

function HistorySettings() {
  const { t } = useTranslation("settings");
  const setHistoryOpen = useApp((s) => s.setHistoryOpen);
  return (
    <>
      <p>{t("history.stored")}</p>
      <p>{t("history.perConnection")}</p>
      <p className="muted small">{t("history.audit")}</p>
      <button onClick={() => { setHistoryOpen(true); useApp.getState().closeSettings(); }}>{t("history.open")}</button>
    </>
  );
}

/** Network profiles (tunnel files, ADR-027) and the range of local ports tunnels use. */
function NetworkSettings() {
  return (
    <>
      <NetworkProfiles />
      <PortRange />
    </>
  );
}

/** Every network profile, to create, edit or delete them without opening a connection: every
 *  open folder's, each edited in its own folder (ADR-075, SDB-659), and the personal ones. */
function NetworkProfiles() {
  const { t } = useTranslation("settings");
  const hasWorkspace = Boolean(useApp((s) => s.workspace)?.workspace);
  const openFolders = useApp((s) => s.openFolders);
  const names = folderNames(openFolders);
  /** A repository profile's place: its folder's name when several folders are open. */
  const place = (profile: NetworkProfileItem) =>
    profile.personal ? t("network.personal") : openFolders.length > 1 && profile.repository ? (names.get(profile.repository) ?? profile.repository) : t("network.project");
  const [profiles, setProfiles] = useState<NetworkProfileItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editor, setEditor] = useState<TunnelEditorMode | null>(null);

  function refresh() {
    call(commands.networkProfiles())
      .then((list) => {
        setProfiles(list);
        setError(null);
      })
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  }
  useEffect(refresh, []);

  return (
    <section aria-label={t("network.profiles")}>
      <h3>{t("network.profiles")}</h3>
      <p className="muted small">
        {t("network.profilesIntro")} <DocsLink page="tunnels" />
      </p>
      {error && <p className="error small" role="alert">{error}</p>}
      {profiles && profiles.length === 0 && <p className="muted">{t("network.noProfiles")}</p>}
      {profiles && profiles.length > 0 && (
        <ul className="profile-list">
          {profiles.map((profile) => {
            const route = profile.kubernetes
              ? `Kubernetes: ${profile.kubernetes}`
              : [...(profile.proxy ? [profile.proxy] : []), ...(profile.ssm ? [`AWS SSM ${profile.ssm}`] : []), ...profile.hops].join(" → ");
            return (
              <li key={`${profile.repository ?? ""}:${profile.personal}:${profile.name}`} className="profile-row" aria-label={profile.name}>
                <div className="grow">
                  <strong>{profile.name}</strong>{" "}
                  <span className="muted small">{place(profile)}</span>
                  {profile.before && <div className="small">{t("network.runsFirst", { program: profile.before })}</div>}
                  <div className="mono small">{route || t("network.directRoute")}</div>
                  <div className="muted small">
                    {profile.usedBy.length === 0 ? t("network.unused") : t("network.usedBy", { names: profile.usedBy.join(", ") })}
                  </div>
                </div>
                <button onClick={() => setEditor({ kind: "edit", name: profile.name, personal: profile.personal, repository: profile.repository })}>{t("network.edit")}</button>
              </li>
            );
          })}
        </ul>
      )}
      <button onClick={() => setEditor({ kind: "add", personal: !hasWorkspace, repository: null })}>{t("network.newProfile")}</button>
      {editor && (
        <TunnelEditor
          mode={editor}
          onClose={() => setEditor(null)}
          onSaved={() => {
            setEditor(null);
            refresh();
          }}
          onDeleted={() => {
            setEditor(null);
            refresh();
          }}
        />
      )}
    </section>
  );
}

/** The range of local ports SSH tunnels listen on, for a firewall that only allows some. */
/** The pattern new connections are named with (ADR-030), checked and previewed by the core. */
function ConnectionSettings() {
  const { t } = useTranslation("settings");
  const [pattern, setPattern] = useState<string | null>(null);
  const [preview, setPreview] = useState<NamePatternPreview | null>(null);
  const [status, setStatus] = useState<{ kind: "idle" | "saved" } | { kind: "error"; message: string }>({ kind: "idle" });
  const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

  useEffect(() => {
    call(commands.getConnectionNamePattern())
      .then(setPattern)
      .catch((e: unknown) => setStatus({ kind: "error", message: errorText(e) }));
  }, []);
  useEffect(() => {
    if (pattern === null) return;
    let current = true;
    void commands.previewConnectionNamePattern(pattern).then((p) => current && setPreview(p));
    return () => {
      current = false;
    };
  }, [pattern]);

  async function save(next: string | null) {
    try {
      await call(commands.setConnectionNamePattern(next));
      if (next === null) setPattern(await call(commands.getConnectionNamePattern()));
      setStatus({ kind: "saved" });
    } catch (e) {
      setStatus({ kind: "error", message: errorText(e) });
    }
  }

  if (pattern === null) return status.kind === "error" ? <p className="error small" role="alert">{status.message}</p> : null;
  const valid = preview !== null && preview.error === null;
  return (
    <section aria-label={t("connections.namePattern")}>
      <h3>{t("connections.namePattern")}</h3>
      <p>{t("connections.namePatternIntro")}</p>
      <label className="field">
        <span>{t("connections.pattern")}</span>
        <input
          type="text"
          value={pattern}
          spellCheck={false}
          autoComplete="off"
          aria-invalid={!valid}
          onChange={(e) => {
            setPattern(e.target.value);
            setStatus({ kind: "idle" });
          }}
        />
      </label>
      <div className="pattern-variables" aria-label={t("connections.variables")}>
        {preview?.variables.map((name) => (
          <button
            key={name}
            className="small"
            title={t(`connections.variable.${name}`)}
            onClick={() => {
              setPattern(`${pattern}{${name}}`);
              setStatus({ kind: "idle" });
            }}
          >
            {`{${name}}`}
          </button>
        ))}
      </div>
      <p className="muted small">{t("connections.syntax")}</p>
      {preview && preview.unknown.length > 0 && (
        <p className="error small" role="alert">
          {t("connections.unknown", { names: preview.unknown.map((n) => `{${n}}`).join(", ") })}
        </p>
      )}
      {preview?.error && preview.unknown.length === 0 && (
        <p className="error small" role="alert">
          {preview.error}
        </p>
      )}
      {valid && (
        <dl className="pattern-preview" aria-label={t("connections.preview")}>
          <dt>{t("connections.previewServer")}</dt>
          <dd>{preview.server || <span className="muted">{t("connections.previewEmpty")}</span>}</dd>
          <dt>{t("connections.previewFile")}</dt>
          <dd>{preview.file || <span className="muted">{t("connections.previewEmpty")}</span>}</dd>
        </dl>
      )}
      <div className="form-row">
        <button disabled={!valid} onClick={() => void save(pattern)}>
          {t("connections.save")}
        </button>
        <button className="ghost" onClick={() => void save(null)}>
          {t("connections.reset")}
        </button>
      </div>
      {status.kind === "saved" && <p className="small" role="status">{t("connections.saved")}</p>}
      {status.kind === "error" && <p className="error small" role="alert">{status.message}</p>}
      <p className="muted small">{t("connections.hint")}</p>
    </section>
  );
}

/** The user's own masking patterns (ADR-051), `[masking] always` in user.toml: saved when the
 *  box loses focus, for sessions opened from then on. The core checks every pattern. */
function MaskingSettings() {
  const { t } = useTranslation("settings");
  const [text, setText] = useState("");
  const [saved, setSaved] = useState<string | null>(null);
  const [unreadable, setUnreadable] = useState(false);
  const [status, setStatus] = useState<{ kind: "idle" | "saved" } | { kind: "error"; message: string }>({ kind: "idle" });

  useEffect(() => {
    call(commands.userMasking())
      .then((masking) => {
        const joined = masking.patterns.join("\n");
        setText(joined);
        setSaved(joined);
        setUnreadable(masking.unreadable);
      })
      .catch((e: unknown) => setStatus({ kind: "error", message: e instanceof Error ? e.message : String(e) }));
  }, []);

  async function save() {
    if (saved === null || text === saved) return;
    try {
      await call(commands.setUserMasking(text.split("\n")));
      const masking = await call(commands.userMasking());
      const joined = masking.patterns.join("\n");
      setText(joined);
      setSaved(joined);
      setUnreadable(masking.unreadable);
      setStatus({ kind: "saved" });
    } catch (e) {
      setStatus({ kind: "error", message: e instanceof Error ? e.message : String(e) });
    }
  }

  return (
    <section aria-label={t("masking.patterns")}>
      <p>{t("masking.intro")}</p>
      {unreadable && <p className="banner" role="alert">{t("masking.unreadable")}</p>}
      <label className="field">
        <span>{t("masking.patterns")}</span>
        <textarea
          className="masking-patterns"
          name="userMasking"
          rows={5}
          spellCheck={false}
          value={text}
          placeholder={t("masking.placeholder")}
          onChange={(e) => {
            setText(e.target.value);
            setStatus({ kind: "idle" });
          }}
          onBlur={() => void save()}
        />
      </label>
      {status.kind === "saved" && <p className="small" role="status">{t("masking.saved")}</p>}
      {status.kind === "error" && <p className="error small" role="alert">{status.message}</p>}
      <p className="muted small">{t("masking.hint")}</p>
    </section>
  );
}

function PortRange() {
  const { t } = useTranslation("settings");
  const [state, dispatch] = useReducer(portRangeReducer, initialPortRange);
  const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

  // Reads the stored range when the form opens and on Retry; only the latest read counts, and
  // it never overwrites what was typed (portRange.ts).
  const request = state.request;
  useEffect(() => {
    call(commands.tunnelPorts())
      .then((range) => dispatch({ type: "loaded", request, range }))
      .catch((e: unknown) => dispatch({ type: "loadFailed", request, message: errorText(e) }));
  }, [request]);

  async function save(range: PortRange | null) {
    try {
      await call(commands.setTunnelPorts(range));
      dispatch({ type: "saved", range });
    } catch (e) {
      dispatch({ type: "saveFailed", message: errorText(e) });
    }
  }

  const ready = portRangeReady(state);
  const range = typedRange(state);
  return (
    <section aria-label={t("network.ports")}>
      <h3>{t("network.ports")}</h3>
      <p>{t("network.portsIntro")}</p>
      {state.load.kind === "loading" && <p className="muted small" role="status">{t("network.loading")}</p>}
      {state.load.kind === "failed" && (
        <div className="form-row">
          <p className="error small" role="alert">{t("network.loadFailed", { error: state.load.message })}</p>
          <button className="ghost" onClick={() => dispatch({ type: "reload" })}>{t("network.retry")}</button>
        </div>
      )}
      <div className="form-pair">
        <label className="field port">
          <span>{t("network.portMin")}</span>
          <input type="number" min={1} max={65535} value={state.min} disabled={!ready} onChange={(e) => dispatch({ type: "typed", field: "min", value: e.target.value })} />
        </label>
        <label className="field port">
          <span>{t("network.portMax")}</span>
          <input type="number" min={1} max={65535} value={state.max} disabled={!ready} onChange={(e) => dispatch({ type: "typed", field: "max", value: e.target.value })} />
        </label>
      </div>
      <div className="form-row">
        <button disabled={!ready || range === null} onClick={() => range !== null && void save(range)}>
          {t("network.save")}
        </button>
        <button className="ghost" disabled={!ready} onClick={() => void save(null)}>
          {t("network.clear")}
        </button>
      </div>
      {state.status.kind === "saved" && <p className="small" role="status">{t("network.saved")}</p>}
      {state.status.kind === "error" && <p className="error small" role="alert">{state.status.message}</p>}
      <p className="muted small">{t("network.portsHint")}</p>
    </section>
  );
}

function UpdateSettings() {
  const { t } = useTranslation("settings");
  const [version, setVersion] = useState("");
  const status = useUpdate((s) => s.status);
  const checking = useUpdate((s) => s.request.kind === "checking");
  const installing = isInstalling(status);
  const checkAtStartup = useUpdate((s) => s.checkAtStartup);
  const check = useUpdate((s) => s.check);
  const setCheckAtStartup = useUpdate((s) => s.setCheckAtStartup);
  const showNotes = useUpdate((s) => s.showNotes);
  const openReleasesPage = useUpdate((s) => s.openReleasesPage);
  useEffect(() => {
    void getVersion().then(setVersion);
  }, []);
  // Know at once whether this build can update at all; with no endpoint nothing is requested.
  useEffect(() => {
    if (useUpdate.getState().status.kind === "unknown") void useUpdate.getState().check();
  }, []);
  const unavailable = status?.kind === "unavailable";
  const manual = status?.kind === "available" ? manualUpdateKey(status.method) : null;
  return (
    <>
      <p>
        {t("updates.version", { version })}
        {" · "}
        <DocsLink page="home" />
      </p>
      {unavailable ? (
        <p className="muted small" role="status">{t("updates.unavailable")}</p>
      ) : (
        <>
          <label className="check">
            <input type="checkbox" checked={checkAtStartup} onChange={(e) => void setCheckAtStartup(e.target.checked)} />
            {t("updates.atStartup")}
          </label>
          <div>
            <button disabled={checking || installing} onClick={() => void check()}>
              {checking ? t("updates.checking") : t("updates.check")}
            </button>
          </div>
          <p className="small" role="status">
            {status?.kind === "upToDate" && t("updates.upToDate")}
            {status?.kind === "available" && t("updates.available", { version: status.version })}
          </p>
          {manual && <p className="small">{t(`updates.${manual}`)}</p>}
          {/* Installed from here too, without closing the dialog for the notice behind it. */}
          {status?.kind === "available" && (
            <div>
              <button disabled={installing} onClick={showNotes}>{t("updates.notesAction")}</button>{" "}
              {manual ? (
                <button className="primary" onClick={() => void openReleasesPage()}>{t("updates.openReleases")}</button>
              ) : (
                <UpdateInstallButton namespace="settings" group="updates" />
              )}
            </div>
          )}
          {!manual && <p className="muted small">{t("updates.hint")}</p>}
        </>
      )}
      <UpdateProblem namespace="settings" group="updates" className="error small" />
      <ReportProblem />
    </>
  );
}

/** "Copy diagnostic info" and the GitHub issue page, next to the version (SDB-398). */
function ReportProblem() {
  const { t } = useTranslation("settings");
  const [note, setNote] = useState<{ text: string; failed: boolean } | null>(null);
  const detail = (e: unknown) => (e instanceof Error ? e.message : String(e));
  return (
    <fieldset className="settings-choice">
      <legend>{t("updates.problem")}</legend>
      <p className="muted small">{t("updates.problemHint")}</p>
      <div>
        <button onClick={() => copyDiagnostics().then(() => setNote({ text: t("updates.diagnosticsCopied"), failed: false }), (e: unknown) => setNote({ text: t("updates.diagnosticsError", { detail: detail(e) }), failed: true }))}>
          {t("app:commands.copyDiagnostics")}
        </button>{" "}
        <button onClick={() => openIssuePage().catch((e: unknown) => setNote({ text: t("updates.openIssueError", { detail: detail(e) }), failed: true }))}>
          {t("app:commands.openIssue")}
        </button>
      </div>
      {note && <p className={note.failed ? "error small" : "small"} role="status">{note.text}</p>}
    </fieldset>
  );
}
