// The keyboard shortcuts page of the docs (docs/reference/shortcuts.md), written from the command
// registry (src/commandRegistry.ts) and the English locale, so it says what the app does today
// (SDB-687). `scripts/docs-reference.test.mjs` compares it with the committed file; run this
// script to rewrite it:
//
//   node scripts/docs-reference.mjs
//
// The page is for users. The shortcut map of docs/ui-guidelines.md stays the design source.
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { COMMAND_CATEGORIES, COMMANDS, shortcutLabel, SHORTCUT_PLACES } from "../src/commandRegistry.ts";

const here = import.meta.dirname;
export const SHORTCUTS_PAGE = resolve(here, "../../../docs/reference/shortcuts.md");

const locales = new Map();
/** A string of the English locale, by its key with its namespace (`app:tabs.rename`). */
function english(key) {
  const [namespace, path] = key.split(":");
  if (!locales.has(namespace)) {
    locales.set(namespace, JSON.parse(readFileSync(resolve(here, `../src/locales/en/${namespace}.json`), "utf8")));
  }
  let value = locales.get(namespace);
  for (const part of path.split(".")) value = value?.[part];
  if (typeof value !== "string") throw new Error(`The English locale has no text for ${key}`);
  return value;
}

const keyNames = JSON.parse(readFileSync(resolve(here, "../src/locales/en/shell.json"), "utf8")).keys;
const windows = (shortcut) => shortcutLabel(shortcut, { mac: false, keyName: (key) => keyNames[key] ?? key });
const mac = (shortcut) => shortcutLabel(shortcut, { mac: true, keyName: (key) => keyNames[key] ?? key });

const PLACES = {
  global: { title: "Anywhere in the app", note: "They do nothing while a dialog is open." },
  editor: { title: "SQL editor", note: "The editor must have the focus." },
  grid: { title: "Result grid", note: "The grid must have the focus." },
  none: { title: "Commands without keys", note: "Reached from the command palette and the menus; Settings → Keyboard shortcuts can give them keys." },
};

const CATEGORIES = {
  general: "General",
  tab: "Tabs",
  file: "Files",
  editor: "SQL editor",
  view: "View",
  data: "Data",
};

/** A command's name as the app shows it. A name with a placeholder is not a command's own. */
function name(command) {
  const text = english(command.label);
  if (text.includes("{{")) throw new Error(`The name of ${command.id} has a placeholder: ${text}`);
  return text;
}

/** The text that goes in a table cell. */
const cell = (text) => text.replaceAll("|", "\\|");

export function renderShortcuts() {
  const out = [];
  out.push("# Keyboard shortcuts", "");
  out.push(
    "<!-- Generated from apps/desktop/src/commandRegistry.ts and the English locale. Do not edit by hand: see docs/reference/README.md. -->",
    "",
  );
  out.push(
    "These are the keys every command has when you install the app. Settings → Keyboard shortcuts changes them, and the command palette (Ctrl+Shift+P) lists every command with the keys it has now. On macOS, ⌘ takes the place of Ctrl.",
    "",
  );
  for (const place of SHORTCUT_PLACES) {
    const inPlace = COMMANDS.filter((command) => (place === "none" ? !command.shortcut : command.shortcut && (command.scope ?? "global") === place));
    if (inPlace.length === 0) continue;
    out.push(`## ${PLACES[place].title}`, "", PLACES[place].note, "");
    for (const category of COMMAND_CATEGORIES) {
      const rows = inPlace.filter((command) => command.category === category);
      if (rows.length === 0) continue;
      out.push(`### ${CATEGORIES[category]}`, "");
      if (place === "none") {
        out.push(...rows.map((command) => `- ${cell(name(command))}`), "");
        continue;
      }
      out.push("| Command | Windows and Linux | macOS |", "| --- | --- | --- |");
      for (const command of rows) {
        const fixed = command.fixedKeys ? " (the editor's own keys, they cannot be changed)" : "";
        out.push(`| ${cell(name(command))}${fixed} | ${windows(command.shortcut)} | ${mac(command.shortcut)} |`);
      }
      out.push("");
    }
  }
  return out.join("\n").replace(/\n+$/, "\n");
}

if (process.argv[1] === import.meta.filename) {
  writeFileSync(SHORTCUTS_PAGE, renderShortcuts());
  console.log(`Wrote ${SHORTCUTS_PAGE}`);
}
