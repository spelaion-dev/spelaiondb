// Every engine of the "add connection" picker has a mark or a decision that it has none
// (SDB-363), run by `npm run build` with `node --test`. The engines are read from the core's
// catalogue (`spelaion-core`'s `catalog.rs`) and their names from `spelaion-config`'s
// `Engine::as_str`, so an engine added there fails here until `assets/engines/marks.json`
// gives it a mark (a licensed file, listed in that folder's README) or says why it has none.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "../../..");
const assets = resolve(import.meta.dirname, "../src/assets/engines");
const table = JSON.parse(readFileSync(resolve(assets, "marks.json"), "utf8"));
const readme = readFileSync(resolve(assets, "README.md"), "utf8");

/** The ids of the picker's entries, as `engine_catalog` lists them. */
function catalogIds() {
  const source = readFileSync(resolve(root, "crates/spelaion-core/src/catalog.rs"), "utf8");
  const body = source.slice(source.indexOf("pub fn engine_catalog"), source.indexOf("#[cfg(test)]"));
  assert.ok(body.length > 0, "engine_catalog found in catalog.rs");
  const model = readFileSync(resolve(root, "crates/spelaion-config/src/model.rs"), "utf8");
  const names = new Map([...model.matchAll(/Engine::(\w+) => "([a-z0-9-]+)",/g)].map((m) => [m[1], m[2]]));
  const ids = [];
  for (const m of body.matchAll(/supported\(\s*Engine::(\w+)/g)) {
    assert.ok(names.has(m[1]), `Engine::${m[1]} has a name in Engine::as_str`);
    ids.push(names.get(m[1]));
  }
  for (const m of body.matchAll(/kind_of\(\s*Engine::\w+,\s*"([^"]+)"/g)) ids.push(m[1]);
  for (const m of body.matchAll(/planned\(\s*"([^"]+)"/g)) ids.push(m[1]);
  for (const m of body.matchAll(/\bid:\s*"([^"]+)"/g)) ids.push(m[1]);
  return ids;
}

test("every engine and kind of the catalogue has a mark or a decision that it has none", () => {
  const ids = catalogIds();
  // The reader itself: the catalogue has the engines it is known to have.
  for (const id of ["postgres", "tidb", "file-folder", "snowflake", "meilisearch"]) assert.ok(ids.includes(id), id);
  const missing = ids.filter((id) => !(id in table.marks) && !(id in table.without));
  assert.deepEqual(missing, [], "add a licensed mark to marks.json, or the engine to its `without` list with the reason");
  // Nothing in the table that the catalogue does not have (a renamed engine).
  const stale = [...Object.keys(table.marks), ...Object.keys(table.without)].filter((id) => !ids.includes(id));
  assert.deepEqual(stale, []);
});

test("an engine has a mark or a reason, never both, and the list without one stays short", () => {
  for (const id of Object.keys(table.without)) assert.ok(!(id in table.marks), id);
  for (const [id, entry] of Object.entries(table.without)) {
    assert.ok(["base", "folder", "database"].includes(entry.shows), `${id}: ${entry.shows}`);
    assert.ok(entry.why.length > 10, `${id} says why it has no mark`);
  }
  // 17 with Firestore (SDB-336), OrientDB (SDB-346) and Harper (SDB-335): neither package has
  // their marks, and Firebase's is another product's; and Oracle (ADR-105), whose only mark
  // cannot be read at the explorer's size.
  assert.ok(Object.keys(table.without).length <= 17, "most engines have a mark: look for one before adding to the list");
});

test("Oracle shows the database icon, as an engine without a mark does (ADR-105)", () => {
  assert.ok(!("oracle" in table.marks), "Oracle's wordmark is about 2px tall at 18px");
  assert.ok(!("oracle" in table.tints));
  assert.ok(!table.colored.includes("oracle"));
  assert.equal(table.without.oracle?.shows, "database");
  // MySQL keeps its dolphin: thin at 18px, but recognisable.
  assert.equal(table.marks.mysql, "mysql-original.svg");
});

test("a mark is multicolored or one color with its tints, never both (ADR-099)", () => {
  for (const id of table.colored) assert.ok(id in table.marks, id);
  for (const id of Object.keys(table.tints)) assert.ok(id in table.marks, id);
  for (const [id, file] of Object.entries(table.marks)) {
    const colored = table.colored.includes(id);
    assert.notEqual(colored, id in table.tints, `${id} is in exactly one of \`colored\` and \`tints\``);
    const svg = readFileSync(resolve(assets, file), "utf8");
    const paints = new Set([...svg.matchAll(/\b(?:fill|stroke|stop-color)="([^"]+)"/g)]
      .map((m) => m[1].toLowerCase()).filter((paint) => paint !== "none"));
    if (colored) {
      // Its own colors are what is drawn: a gradient, or more than one paint.
      assert.ok(paints.size > 1 || /Gradient/.test(svg), `${file} is multicolored: ${[...paints]}`);
    } else {
      // Drawn as a mask, so only its shape counts; a paint it names is its brand color.
      assert.ok(paints.size <= 1, `${file} is one color: ${[...paints]}`);
      for (const paint of paints) assert.equal(paint, table.tints[id].brand.toLowerCase(), `${file}'s color is its brand`);
    }
  }
});

test("every mark is a file of the folder, credited in its README, with nothing that runs", () => {
  for (const [id, file] of Object.entries(table.marks)) {
    const path = resolve(assets, file);
    assert.ok(existsSync(path), `${id}: ${file}`);
    assert.ok(readme.includes(`\`${file}\``), `${file} is credited in assets/engines/README.md`);
    const svg = readFileSync(path, "utf8");
    assert.match(svg, /^\s*(<\?xml[^>]*>\s*)?<svg[\s>]/, `${file} is an SVG`);
    // Shown as <img> or a CSS mask, where scripts never run; still, a mark holds only shapes.
    assert.doesNotMatch(svg, /<script|\bon[a-z]+\s*=|javascript:|<foreignObject|xlink:href\s*=\s*"(?!#)|href\s*=\s*"(?!#)/i, file);
  }
});

test("every file of the folder is a mark some engine shows, and only those are credited", () => {
  // A file no engine shows would still ship in the bundle and need its credit: it leaves.
  const shown = new Set(Object.values(table.marks));
  const unused = readdirSync(assets).filter((file) => file.endsWith(".svg") && !shown.has(file));
  assert.deepEqual(unused, []);
  const credited = [...readme.matchAll(/^\| `([^`]+\.svg)` \|/gm)].map((m) => m[1]).filter((file) => !shown.has(file));
  assert.deepEqual(credited, [], "a README row for a file no engine shows");
});
