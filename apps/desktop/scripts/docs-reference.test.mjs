// The keyboard shortcuts page of the docs against the command registry (SDB-687): a new or
// changed shortcut, or a renamed command, fails this test until the page is rewritten with
// `node scripts/docs-reference.mjs` and committed.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { COMMANDS } from "../src/commandRegistry.ts";
import { renderShortcuts, SHORTCUTS_PAGE } from "./docs-reference.mjs";

test("docs/reference/shortcuts.md is what the registry and the English locale say", () => {
  const committed = readFileSync(SHORTCUTS_PAGE, "utf8").replaceAll("\r\n", "\n");
  assert.equal(
    committed,
    renderShortcuts(),
    "docs/reference/shortcuts.md is stale: run `node scripts/docs-reference.mjs` in apps/desktop and commit the page",
  );
});

test("the page has the macOS column and no placeholder", () => {
  const page = renderShortcuts();
  assert.ok(page.includes("macOS") && page.includes("⌘"));
  assert.equal(page.includes("{{"), false);
  // One table row per command that has default keys.
  const rows = page.split("\n").filter((line) => /^\| .* \| .* \| .* \|$/.test(line) && !line.startsWith("| Command") && !line.startsWith("| ---"));
  assert.equal(rows.length, COMMANDS.filter((command) => command.shortcut).length);
});
