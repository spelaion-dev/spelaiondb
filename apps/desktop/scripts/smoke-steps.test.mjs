// Step selection of the Windows smoke test (e2e/steps.mjs, SDB-618), run by `npm run build` with
// `node --test`. Nobody runs the smoke on every change, so these check without the app that:
// - smoke.mjs's steps are read, every `needs` names exactly one earlier step, and the setup
//   steps are the start and the trust;
// - no argument (or only the screenshots folder) leaves the run as it was;
// - the steps that must run alone bring what they need, and the copy written for each selection
//   is valid JavaScript with every line where smoke.mjs has it;
// - every step run alone reads no variable that only a left-out step sets;
// - CI's SPELAION_E2E_UNTIL still names the start of a step.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { parseStepArguments, readSteps, selectedSource, selectSteps, unmetReads } from "../e2e/steps.mjs";

const desktop = resolve(import.meta.dirname, "..");
const smoke = join(desktop, "e2e/smoke.mjs");
const steps = await readSteps(smoke);
const select = (only) => selectSteps(steps.units, { from: undefined, only, skip: [] });
const indexes = (run) => [...run].map((unit) => unit.index).sort((a, b) => a - b);
const named = (part) => {
  const found = steps.units.filter((unit) => unit.name.includes(part));
  assert.equal(found.length, 1, part);
  return found[0].index;
};

test("no step flag keeps the run as it was", () => {
  assert.equal(parseStepArguments([]).active, false);
  const shots = parseStepArguments(["C:/shots"]);
  assert.equal(shots.active, false);
  assert.equal(shots.list, false);
  assert.equal(shots.screenshots, "C:/shots");
});

test("the steps, their setup and their needs are read", () => {
  assert.ok(steps.units.length > 150, `${steps.units.length} steps`);
  assert.deepEqual(steps.units.filter((unit) => unit.setup).map((unit) => unit.name), ["startup and untrusted repository", "trust the repository"]);
  for (const unit of steps.units) for (const needed of unit.needs) assert.ok(needed.index < unit.index);
});

test("the steps that must run alone bring what they need", () => {
  const setup = [1, named("trust the repository")];
  const cases = [
    ["explorer: a PostgreSQL connection's databases", []],
    ["editing table data: cells, NULL", ["SHOW FULL PROCESSLIST", "MySQL query pages", "explorer: open a connected query"]],
    ["five million rows", ["DuckDB: a new database file"]],
    ["table data: a page by its number", ["explorer: view rows and generate SQL", "windows: a tab's results", "table data: pages, WHERE"]],
    ["windows: a tab's results", ["explorer: view rows and generate SQL"]],
  ];
  for (const [step, needs] of cases) {
    const { run } = select([step]);
    assert.deepEqual(indexes(run), [...setup, ...needs.map(named), named(step)].sort((a, b) => a - b), step);
    assert.deepEqual(unmetReads(steps, run), [], step);
  }
});

test("every step run alone reads no variable a left-out step sets", () => {
  for (const unit of steps.units) {
    const exact = "/^" + unit.name.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&") + "$/";
    const { run } = selectSteps(steps.units, { from: undefined, only: [exact], skip: [] });
    assert.ok(run.has(unit), unit.name);
    assert.deepEqual(unmetReads(steps, run).map(({ unit: reader, name, from }) => `#${reader.index} reads ${name} from #${from.index}`), [], unit.name);
  }
});

test("a table data tab is found by its exact name, never by a part of it (orders and big_orders)", () => {
  const text = readFileSync(smoke, "utf8");
  assert.doesNotMatch(text, /\.tabbar \.tab\.active", \{ hasText: "(orders|customer)" \}/);
});

test("--skip and --from leave out the steps they name", () => {
  const h2 = named("H2 through the JDBC bridge");
  const skipped = selectSteps(steps.units, { from: undefined, only: [], skip: ["H2 through the JDBC bridge"] });
  assert.equal(skipped.run.size, steps.units.length - 1);
  assert.ok(!indexes(skipped.run).includes(h2));
  const from = selectSteps(steps.units, { from: "five million rows", only: [], skip: [] });
  assert.ok(indexes(from.run).includes(named("DuckDB: a new database file")));
  assert.ok(!indexes(from.run).includes(named("split view: two tabs side by side")));
});

test("each selection's copy is valid JavaScript, line for line", () => {
  const dir = mkdtempSync(join(tmpdir(), "smoke-steps-"));
  try {
    const original = readFileSync(smoke, "utf8").split("\n").length;
    for (const only of [["explorer: a PostgreSQL connection's databases"], ["editing table data: cells"], ["five million rows"], []]) {
      const { run } = only.length ? select(only) : selectSteps(steps.units, { from: undefined, only: [], skip: [] });
      const copy = selectedSource(steps, run);
      assert.equal(copy.split("\n").length, original, "lines stay where they were");
      const file = join(dir, "copy.mjs");
      writeFileSync(file, copy);
      const check = spawnSync(process.execPath, ["--check", file], { encoding: "utf8" });
      assert.equal(check.status, 0, `${only}: ${check.stderr}`);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("CI's SPELAION_E2E_UNTIL is still the start of a step", () => {
  const workflow = readFileSync(resolve(desktop, "../../.github/workflows/smoke-windows.yml"), "utf8");
  const until = /SPELAION_E2E_UNTIL: "(.+)"/.exec(workflow)[1];
  assert.equal(steps.units.filter((unit) => unit.name.startsWith(until)).length, 1);
});
