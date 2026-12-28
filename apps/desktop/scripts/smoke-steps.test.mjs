// Step selection of the Windows smoke test (e2e/steps.mjs, SDB-618), run by `npm run build` with
// `node --test`. Nobody runs the smoke on every change, so these check without the app that:
// - smoke.mjs's steps are read, every `needs` names exactly one earlier step, and the setup
//   steps are the start and the trust;
// - no argument (or only the screenshots folder) leaves the run as it was;
// - the steps that must run alone bring what they need, and the copy written for each selection
//   is valid JavaScript with every line where smoke.mjs has it;
// - every step run alone reads no variable that only a left-out step sets, also one declared
//   cheaply and reassigned by the steps (`--check-needs` is that check, run from the command line);
// - CI's SPELAION_E2E_UNTIL still names the start of a step;
// - CI runs alone the steps a pull request changed, except on a release pull request (SDB-783).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { aloneEnv, parseStepArguments, readSteps, runSelectedSteps, selectedSource, selectSteps, unmetReads } from "../e2e/steps.mjs";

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
    ["table data: a page by its number", ["SQLite: aggregation", "error with its position underlined", "history: successes, errors", "explorer: view rows and generate SQL", "windows: a tab's results", "table data: pages, WHERE"]],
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

test("a variable a step reassigns is a link between steps, even when it was declared cheaply (SDB-623)", async () => {
  const dir = mkdtempSync(join(tmpdir(), "smoke-steps-"));
  try {
    const file = join(dir, "fixture.mjs");
    writeFileSync(file, [
      "try {",
      '  step("a");',
      "  let panel;",
      "  panel = await open();",
      '  step("b");',
      "  await panel.run();",
      '  step("c", { needs: ["a"] });',
      "  await panel.run();",
      '  step("d");',
      "  panel = await open();",
      "  await panel.run();",
      '  step("x");',
      "  const helper = () => { panel = 1; };",
      '  step("e");',
      "  await panel.run();",
      "} finally {}",
    ].join("\n"));
    const fixture = await readSteps(file);
    const only = (...names) => new Set(fixture.units.filter((unit) => names.includes(unit.name)));
    const unmet = (run) => unmetReads(fixture, run).map(({ unit, name, from }) => `${unit.name} reads ${name} from ${from.name}`);
    // b reads what a assigned; c's need of a covers its read; d sets it before it reads it.
    assert.deepEqual(unmet(only("b")), ["b reads panel from a"]);
    assert.deepEqual(unmet(only("a", "b")), []);
    assert.deepEqual(unmet(only("c")), ["c reads panel from a"]);
    assert.deepEqual(unmet(only("a", "c")), []);
    assert.deepEqual(unmet(only("d")), []);
    // e reads what d assigned last: x's assignment is inside a function, which is not x's.
    assert.deepEqual(unmet(only("e")), ["e reads panel from d"]);
    assert.deepEqual(unmet(only("d", "e")), []);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("--check-needs passes on smoke.mjs and starts no app", async () => {
  // In this process: smoke.mjs itself stops early on a machine that is not Windows.
  const lines = [];
  const log = console.log;
  console.log = (...parts) => void lines.push(parts.join(" "));
  let code;
  try {
    code = await runSelectedSteps(smoke, parseStepArguments(["--check-needs"]));
  } finally {
    console.log = log;
  }
  assert.equal(code, 0, lines.join("\n"));
  assert.match(lines.join("\n"), /^All \d+ steps read only what they declare or need\./m);
});

test("--each-alone --list names every step but the setup, and the shards split them with none twice", async () => {
  const listed = async (...args) => {
    const lines = [];
    const log = console.log;
    console.log = (...parts) => void lines.push(parts.join(" "));
    try {
      assert.equal(await runSelectedSteps(smoke, parseStepArguments(["--each-alone", "--list", ...args])), 0);
    } finally {
      console.log = log;
    }
    return lines.filter((line) => /^ {2}#\d+ /.test(line)).map((line) => Number(/^ {2}#(\d+) /.exec(line)[1]));
  };
  const all = await listed();
  assert.deepEqual(all, steps.units.filter((unit) => !unit.setup).map((unit) => unit.index));
  const shards = [await listed("--shard", "1/3"), await listed("--shard", "2/3"), await listed("--shard", "3/3")];
  assert.deepEqual(shards.flat().sort((a, b) => a - b), all);
  assert.ok(shards.every((shard) => Math.abs(shard.length - all.length / 3) < 1), shards.map((shard) => shard.length).join(", "));
  // The steps before the cut CI runs: the first "direct PostgreSQL" step and later ones are left out.
  process.env.SPELAION_E2E_UNTIL = "direct PostgreSQL";
  try {
    const before = await listed();
    assert.ok(before.length > 40 && before.length < all.length, `${before.length} of ${all.length}`);
    assert.ok(Math.max(...before) < named("direct PostgreSQL"));
  } finally {
    delete process.env.SPELAION_E2E_UNTIL;
  }
});

test("a step's run alone does not get SPELAION_E2E_UNTIL, which its trimmed copy could not find (SDB-656)", () => {
  assert.deepEqual(aloneEnv({ SPELAION_E2E_UNTIL: "direct PostgreSQL", PATH: "p" }), { PATH: "p" });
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

test("CI runs alone the steps a pull request to dev changed, not a release pull request's (SDB-783)", () => {
  const workflow = readFileSync(resolve(desktop, "../../.github/workflows/smoke-windows.yml"), "utf8");
  const condition = /- name: Run alone the steps this pull request changed\r?\n\s+if: (.+?)\r?\n/.exec(workflow)[1];
  // Only comparisons of `github` values joined by &&, which mean the same in JavaScript.
  assert.match(condition, /^github\.\w+ [!=]= '[^']*'( && github\.\w+ [!=]= '[^']*')*$/);
  const runs = (github) => new Function("github", `return ${condition};`)(github);
  assert.equal(runs({ event_name: "pull_request", base_ref: "dev" }), true);
  assert.equal(runs({ event_name: "pull_request", base_ref: "main" }), false);
  // `base_ref` is empty outside a pull request.
  for (const event_name of ["push", "workflow_dispatch"]) assert.equal(runs({ event_name, base_ref: "" }), false);
});
