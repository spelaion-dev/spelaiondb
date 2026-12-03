// Every icon goes through `components/Icons.tsx` (SDB-73, docs/ui-guidelines.md "Icons"), run by
// `npm run build` with `node --test`: a component that imports `lucide-react` itself would bring
// its own size and stroke, and icons the shared list does not name.
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import test from "node:test";

const src = resolve(import.meta.dirname, "../src");

function sources(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return sources(path);
    return /\.(ts|tsx)$/.test(name) ? [path] : [];
  });
}

test("only Icons.tsx imports lucide-react", () => {
  const importers = sources(src)
    .filter((path) => /from\s+["']lucide-react(\/[^"']*)?["']/.test(readFileSync(path, "utf8")))
    .map((path) => relative(src, path).replaceAll("\\", "/"));
  assert.deepEqual(importers, ["components/Icons.tsx"]);
});

// ADR-099: one lighter stroke, set once in Icons.tsx, that `Icon` and the grid's canvas draw with.
test("icons draw with the one ICON_STROKE, 1.6", () => {
  const icons = readFileSync(join(src, "components/Icons.tsx"), "utf8");
  assert.match(icons, /export const ICON_STROKE = 1\.6;/);
  assert.match(icons, /strokeWidth=\{ICON_STROKE\} strokeLinecap="round" strokeLinejoin="round"/);
  const handSet = sources(src)
    .filter((path) => /strokeWidth=|absoluteStrokeWidth/.test(readFileSync(path, "utf8")))
    .map((path) => relative(src, path).replaceAll("\\", "/"));
  assert.deepEqual(handSet, ["components/Icons.tsx"]);
  assert.match(readFileSync(join(src, "components/ResultGrid.tsx"), "utf8"), /ctx\.lineWidth = ICON_STROKE;/);
});
