// Step selection for the Windows smoke test (SDB-618): --list, --from, --only and --skip.
//
// smoke.mjs is one long script: each step starts with a `step("…")` call inside its main `try`
// block and runs until the next one. To run some steps only, this file reads smoke.mjs with
// TypeScript's parser, writes a copy beside it without the bodies of the steps left out, and
// runs that copy. Nothing changes in a run without these flags: smoke.mjs then never imports
// the parser.
//
// - The code before the first step (starting the app, the fixtures) always runs, and so do the
//   steps marked `step("…", { setup: true })`.
// - A step that reads what an earlier one leaves (a connection it added, a tab it opened, a
//   variable it set) says so: `step("…", { needs: ["<part of that step's name>"] })`. A selected
//   step brings the steps it needs along, and the run says which.
// - A `step` call nested in a block belongs to the step whose code surrounds it, except one
//   that is the first statement of an `if` or a block at the top level: that statement is a step
//   of its own (the Kubernetes steps), named after its first nested step.
// - The copy keeps every line where it was, so a stack trace's line numbers are smoke.mjs's.
// - A variable a step declares at the top level is declared at the start of the `try` block
//   instead, so a later step that only assigns it still runs when the declaring one is left out.
// - In a step left out, function declarations stay, and so do the variables whose value costs
//   nothing to make: functions, constants, locators (`page.locator(…)`, `getByRole(…)`…) and
//   `join(…)`, with no `await` (one that fails leaves its variable undefined). A later step's
//   helpers (`copied`, `pixel`…) are then still there.
// - A statement labelled `shared:` at a step's top level runs even when its step is left out
//   (the clipboard capture every later copy reads).
// - Before the run, a selected step that reads a variable a left-out step sets (the first use in
//   the step is not an assignment) is named as a warning: it may need a `needs`.

import { spawn, spawnSync } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

const USAGE = `Usage: node e2e/smoke.mjs [screenshots-dir] [--list] [--from <step>] [--only <step>]... [--skip <step>]...
  --check-needs    check, without starting the app, that no step reads a variable that a step
                   it does not say it needs sets (SDB-623), and exit
  --each-alone     run every step (or the ones --from, --only and --skip name) alone, with what
                   it needs, each in a run of its own, and list the ones that fail alone: a
                   missing \`needs\` (SDB-655). A failure is run once more first, to leave flakes
                   out. SPELAION_E2E_UNTIL leaves out that step and the ones after it
  --shard i/n      with --each-alone, only every n-th of those steps, starting at the i-th
  --changed-since <ref>
                   with --each-alone, only the steps whose lines differ from <ref> (git diff)
  --list           print every step with its number and exit (the app is not started); with
                   --from, --only or --skip, print what would run and exit
  --from <step>    start at that step and run every step after it
  --only <step>    run only that step (repeat it for more); with --from, both are run
  --skip <step>    leave that step out (repeat it for more)
<step> is a case-insensitive part of a step's name, or a /regular expression/. The code before
the first step and the setup steps always run; a step's \`needs\` are run with it.`;

/** The command line, split into the screenshots folder and the step selection. Without any
 *  of the flags, `screenshots` is `process.argv[2]`, as before. */
export function parseStepArguments(args) {
  const selection = { screenshots: undefined, list: false, checkNeeds: false, eachAlone: false, shard: undefined, changedSince: undefined, from: undefined, only: [], skip: [] };
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    const value = () => {
      const next = args[++i];
      if (next === undefined || next.startsWith("--")) fail(`${arg} needs a step name`, true);
      return next;
    };
    if (arg === "--list") selection.list = true;
    else if (arg === "--check-needs") selection.checkNeeds = true;
    else if (arg === "--each-alone") selection.eachAlone = true;
    else if (arg === "--shard") {
      const match = /^(\d+)\/(\d+)$/.exec(value());
      if (!match || Number(match[1]) < 1 || Number(match[1]) > Number(match[2])) fail("--shard needs i/n, with 1 <= i <= n (for example 2/4)", true);
      selection.shard = { index: Number(match[1]), count: Number(match[2]) };
    } else if (arg === "--changed-since") selection.changedSince = value();
    else if (arg === "--from") {
      if (selection.from !== undefined) fail("--from is given twice", true);
      selection.from = value();
    } else if (arg === "--only") selection.only.push(value());
    else if (arg === "--skip") selection.skip.push(value());
    else if (arg === "--help" || arg === "-h") {
      console.log(USAGE);
      process.exit(0);
    } else if (arg.startsWith("--")) fail(`unknown option ${arg}`, true);
    else if (selection.screenshots === undefined) selection.screenshots = arg;
    else fail(`unexpected argument ${arg}`, true);
  }
  selection.active = selection.from !== undefined || selection.only.length > 0 || selection.skip.length > 0;
  return selection;
}

function fail(message, usage = false) {
  console.error(`smoke.mjs: ${message}${usage ? `\n\n${USAGE}` : ""}`);
  process.exit(2);
}

/** The steps of `file`: each one a unit that runs or not, with the steps nested in it. */
export async function readSteps(file) {
  const { default: ts } = await import("typescript");
  const text = readFileSync(file, "utf8");
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.JS);
  const line = (pos) => source.getLineAndCharacterOfPosition(pos).line + 1;

  const stepCall = (node) => {
    if (!ts.isExpressionStatement(node) || !ts.isCallExpression(node.expression)) return null;
    const call = node.expression;
    if (!ts.isIdentifier(call.expression) || call.expression.text !== "step") return null;
    const [name, meta] = call.arguments;
    if (!name || !ts.isStringLiteralLike(name)) throw new Error(`${file}:${line(node.getStart())}: a step's name must be a string literal`);
    const step = { name: name.text, line: line(node.getStart()), needs: [], setup: false };
    if (meta) {
      if (!ts.isObjectLiteralExpression(meta)) throw new Error(`${file}:${step.line}: a step's options must be an object literal`);
      for (const property of meta.properties) {
        const key = property.name && ts.isIdentifier(property.name) ? property.name.text : null;
        if (key === "setup" && ts.isPropertyAssignment(property) && property.initializer.kind === ts.SyntaxKind.TrueKeyword) step.setup = true;
        else if (key === "needs" && ts.isPropertyAssignment(property) && ts.isArrayLiteralExpression(property.initializer)
          && property.initializer.elements.every((element) => ts.isStringLiteralLike(element))) {
          step.needs = property.initializer.elements.map((element) => element.text);
        } else throw new Error(`${file}:${step.line}: a step's options are \`setup: true\` and \`needs: ["…"]\` (string literals)`);
      }
    }
    return step;
  };
  // The step a top-level statement starts: a step call, or an `if` or block whose first
  // statement starts one.
  const startedStep = (node) => {
    const step = stepCall(node);
    if (step) return step;
    if (ts.isIfStatement(node)) return startedStep(node.thenStatement);
    if (ts.isBlock(node) && node.statements.length) return startedStep(node.statements[0]);
    return null;
  };
  const nestedSteps = (node, found = []) => {
    const step = stepCall(node);
    if (step) found.push(step);
    ts.forEachChild(node, (child) => void nestedSteps(child, found));
    return found;
  };

  const block = source.statements.find((statement) => ts.isTryStatement(statement) && nestedSteps(statement.tryBlock).length)?.tryBlock;
  if (!block) throw new Error(`${file}: no try block with step() calls`);
  const units = [];
  for (const statement of block.statements) {
    const started = startedStep(statement);
    if (started) units.push({ index: units.length + 1, name: started.name, line: started.line, steps: [], statements: [] });
    const unit = units.at(-1);
    if (!unit) continue; // before the first step: always runs
    unit.statements.push(statement);
    unit.steps.push(...nestedSteps(statement));
  }
  for (const unit of units) {
    unit.setup = unit.steps.some((step) => step.setup);
    unit.needPatterns = unit.steps.flatMap((step) => step.needs);
  }
  for (const unit of units) {
    unit.needs = unit.needPatterns.map((pattern) => {
      const matched = matchUnits(units, pattern);
      if (matched.length !== 1) {
        throw new Error(`${file}:${unit.line}: needs "${pattern}" must name exactly one step, and it names ${matched.length}${matched.length ? `: ${matched.map(describe).join("; ")}` : closeNames(units, pattern)}`);
      }
      if (matched[0].index >= unit.index) throw new Error(`${file}:${unit.line}: needs "${pattern}", which is not an earlier step`);
      return matched[0];
    });
  }
  return { ts, text, source, block, units };
}

function matcher(pattern) {
  const regex = /^\/(.+)\/([a-z]*)$/.exec(pattern);
  if (regex) {
    let re;
    try {
      re = new RegExp(regex[1], regex[2].includes("i") ? regex[2] : regex[2] + "i");
    } catch (e) {
      fail(`${pattern} is not a regular expression: ${e.message}`);
    }
    return (name) => re.test(name);
  }
  const lower = pattern.toLowerCase();
  return (name) => name.toLowerCase().includes(lower);
}

/** The units with a step whose name matches `pattern`. */
function matchUnits(units, pattern) {
  const matches = matcher(pattern);
  return units.filter((unit) => unit.steps.some((step) => matches(step.name)));
}

function describe(unit) {
  return `#${unit.index} "${unit.name}"`;
}

/** Edits (insert, delete, replace) that turn `a` into `b`. */
function distance(a, b) {
  let row = Array.from({ length: b.length + 1 }, (_, j) => j);
  for (let i = 1; i <= a.length; i++) {
    const next = [i];
    for (let j = 1; j <= b.length; j++) next[j] = Math.min(row[j] + 1, next[j - 1] + 1, row[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
    row = next;
  }
  return row[b.length];
}

const wordsOf = (text) => text.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((word) => word.length > 2);

/** The step names nearest to a pattern that matched none, for its error: those with the most of
 *  its words, each found as it is or with a typo (one edit per four letters, none in shorter words). */
function closeNames(units, pattern) {
  const words = wordsOf(pattern);
  const near = (word, nameWords) => nameWords.some((other) => other.includes(word) || distance(word, other) <= Math.floor(word.length / 4));
  const names = units.flatMap((unit) => unit.steps.map((step) => ({ unit, name: step.name })));
  const scored = names
    .map((entry) => {
      const nameWords = wordsOf(entry.name);
      return { ...entry, score: words.filter((word) => near(word, nameWords)).length };
    })
    .filter((entry) => entry.score > 0)
    .sort((a, b) => b.score - a.score || a.unit.index - b.unit.index)
    .slice(0, 8);
  if (!scored.length) return ". No step name shares a word with it: see --list.";
  return `. The closest names:\n${scored.map((entry) => `  #${entry.unit.index} ${entry.name}`).join("\n")}`;
}

function resolve(units, pattern, flag) {
  const matched = matchUnits(units, pattern);
  if (!matched.length) fail(`${flag} "${pattern}" matches no step${closeNames(units, pattern)}`);
  return matched;
}

/** Which units run, and why the ones nobody named do. */
export function selectSteps(units, selection) {
  const chosen = new Set();
  if (selection.from === undefined && !selection.only.length) units.forEach((unit) => chosen.add(unit));
  if (selection.from !== undefined) {
    const matched = resolve(units, selection.from, "--from");
    if (matched.length > 1) fail(`--from "${selection.from}" matches ${matched.length} steps; give more of the name:\n${matched.map((unit) => `  ${describe(unit)}`).join("\n")}`);
    units.filter((unit) => unit.index >= matched[0].index).forEach((unit) => chosen.add(unit));
  }
  for (const pattern of selection.only) resolve(units, pattern, "--only").forEach((unit) => chosen.add(unit));
  const skipped = new Set();
  for (const pattern of selection.skip) {
    for (const unit of resolve(units, pattern, "--skip")) {
      if (unit.setup) fail(`--skip "${pattern}" names ${describe(unit)}, a setup step every run needs`);
      skipped.add(unit);
    }
  }
  for (const unit of skipped) chosen.delete(unit);

  // Setup steps always run; a chosen step brings what it needs, and what that needs.
  const reasons = new Map();
  for (const unit of units) if (unit.setup && !chosen.has(unit)) reasons.set(unit, "setup");
  const pending = [...chosen, ...reasons.keys()];
  const run = new Set(pending);
  while (pending.length) {
    const unit = pending.pop();
    for (const needed of unit.needs) {
      if (skipped.has(needed)) fail(`${describe(unit)} needs ${describe(needed)}, which --skip leaves out`);
      if (run.has(needed)) continue;
      run.add(needed);
      reasons.set(needed, `needed by ${describe(unit)}`);
      pending.push(needed);
    }
  }
  return { run, reasons, skipped };
}

/** The names a variable statement declares, its patterns included. */
function boundNames(ts, declarationList) {
  const names = [];
  const walk = (name) => {
    if (ts.isIdentifier(name)) names.push(name.text);
    else for (const element of name.elements) if (!ts.isOmittedExpression(element)) walk(element.name);
  };
  for (const declaration of declarationList.declarations) walk(declaration.name);
  return names;
}

// Calls that only describe something (a Playwright locator, a path): no effect when made.
const LAZY_CALLS = new Set(["locator", "getByRole", "getByText", "getByLabel", "getByTitle", "getByPlaceholder", "getByTestId", "filter", "first", "last", "nth", "and", "or", "join"]);

/** Whether an initializer costs nothing to evaluate: no await, no other call, no assignment. */
function isLight(ts, node) {
  let light = true;
  const visit = (n) => {
    if (!light || ts.isArrowFunction(n) || ts.isFunctionExpression(n)) return; // not run when declared
    if (ts.isAwaitExpression(n) || ts.isNewExpression(n) || ts.isYieldExpression(n) || ts.isTaggedTemplateExpression(n)
      || ts.isDeleteExpression(n)
      || (ts.isBinaryExpression(n) && n.operatorToken.kind >= ts.SyntaxKind.FirstAssignment && n.operatorToken.kind <= ts.SyntaxKind.LastAssignment)
      || ((ts.isPrefixUnaryExpression(n) || ts.isPostfixUnaryExpression(n)) && (n.operator === ts.SyntaxKind.PlusPlusToken || n.operator === ts.SyntaxKind.MinusMinusToken))) {
      light = false;
      return;
    }
    if (ts.isCallExpression(n)) {
      const callee = n.expression;
      const name = ts.isPropertyAccessExpression(callee) ? callee.name.text : ts.isIdentifier(callee) ? callee.text : null;
      if (!LAZY_CALLS.has(name)) {
        light = false;
        return;
      }
    }
    ts.forEachChild(n, visit);
  };
  visit(node);
  return light;
}

const lightStatement = (ts, statement) =>
  statement.declarationList.declarations.every((declaration) => !declaration.initializer || isLight(ts, declaration.initializer));

const isShared = (ts, statement) => ts.isLabeledStatement(statement) && statement.label.text === "shared";

/** smoke.mjs with only the units in `run`: the others' statements become empty lines. */
export function selectedSource({ ts, text, source, block, units }, run) {
  const edits = []; // [start, end, replacement], not overlapping
  const hoisted = [];
  const blank = (start, end) => text.slice(start, end).replace(/[^\n]/g, "");
  for (const unit of units) {
    for (const statement of unit.statements) {
      const start = statement.getStart(source);
      if (ts.isFunctionDeclaration(statement) || isShared(ts, statement)) continue; // kept as they are
      if (ts.isVariableStatement(statement)) {
        hoisted.push(...boundNames(ts, statement.declarationList));
        const kept = run.has(unit);
        if (kept || lightStatement(ts, statement)) {
          // `const a = x, { b } = y;` → `;(a = x, { b } = y);`: an assignment to the hoisted names;
          // in a step left out, `;try { (a = x) } catch {};`.
          const list = statement.declarationList;
          const keyword = list.getFirstToken(source);
          edits.push([keyword.getStart(source), keyword.getEnd(), kept ? ";(" : ";try { ("]);
          edits.push([list.getEnd(), list.getEnd(), kept ? ")" : ") } catch {}"]);
          continue;
        }
      } else if (ts.isClassDeclaration(statement)) {
        throw new Error(`smoke.mjs:${unit.line}: a class declared at a step's top level is not supported by step selection; declare it before the first step`);
      }
      if (!run.has(unit)) edits.push([start, statement.getEnd(), blank(start, statement.getEnd())]);
    }
  }
  const open = block.getStart(source) + 1;
  if (hoisted.length) edits.push([open, open, ` let ${hoisted.join(", ")};`]);
  edits.sort((a, b) => b[0] - a[0] || b[1] - a[1]);
  let out = text;
  for (const [start, end, replacement] of edits) out = out.slice(0, start) + replacement + out.slice(end);
  return out;
}

/** The variables each selected step reads first (before assigning them) whose value comes from
 *  a step left out: a hint that the step may need that one.
 *
 *  A step sets a variable when it declares it with a value that costs something, or assigns it
 *  anywhere outside a function (`panel = await newQuery(…)`): a variable declared cheaply
 *  (`let panel;`) is reassigned by many steps, and that is the main hidden link between them
 *  (SDB-623). The step a read depends on is the last one before it that sets the variable. */
export function unmetReads({ ts, units }, run) {
  const topNames = new Set(); // the variables declared at a step's top level
  for (const unit of units) {
    for (const statement of unit.statements) {
      if (ts.isVariableStatement(statement)) boundNames(ts, statement.declarationList).forEach((name) => topNames.add(name));
    }
  }
  const setters = new Map(); // name → the units that set it, in order
  const note = (name, unit) => {
    const list = setters.get(name) ?? [];
    if (list.at(-1) !== unit) list.push(unit);
    setters.set(name, list);
  };
  for (const unit of units) {
    const walk = (node) => {
      if (ts.isArrowFunction(node) || ts.isFunctionExpression(node) || ts.isFunctionDeclaration(node)) return; // not run by the step
      if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.EqualsToken && ts.isIdentifier(node.left) && topNames.has(node.left.text)) {
        note(node.left.text, unit);
      }
      ts.forEachChild(node, walk);
    };
    for (const statement of unit.statements) {
      if (ts.isVariableStatement(statement) && !lightStatement(ts, statement)) {
        for (const name of boundNames(ts, statement.declarationList)) note(name, unit);
      }
      walk(statement);
    }
  }
  const unmet = [];
  for (const unit of units) {
    if (!run.has(unit)) continue;
    const first = new Map();
    const visit = (node) => {
      if (ts.isIdentifier(node) && setters.has(node.text) && !first.has(node.text)) {
        const parent = node.parent;
        const isName = (ts.isPropertyAccessExpression(parent) || ts.isPropertyAssignment(parent) || ts.isMethodDeclaration(parent)) && parent.name === node;
        const declares = (ts.isVariableDeclaration(parent) || ts.isParameter(parent) || ts.isBindingElement(parent)) && parent.name === node;
        const assigns = ts.isBinaryExpression(parent) && parent.left === node && parent.operatorToken.kind === ts.SyntaxKind.EqualsToken;
        if (!isName) first.set(node.text, declares || assigns ? "set" : "read");
      }
      ts.forEachChild(node, visit);
    };
    unit.statements.forEach(visit);
    for (const [name, use] of first) {
      if (use !== "read") continue;
      const from = setters.get(name).filter((setter) => setter.index < unit.index).at(-1);
      if (from && !run.has(from)) unmet.push({ unit, name, from });
    }
  }
  return unmet;
}

/** The steps that run with `unit` alone: the setup steps, and what it needs, and what that needs. */
function runAlone(units, unit) {
  const run = new Set(units.filter((other) => other.setup));
  const pending = [unit];
  while (pending.length) {
    const next = pending.pop();
    if (run.has(next) && next !== unit) continue;
    run.add(next);
    pending.push(...next.needs.filter((needed) => !run.has(needed)));
  }
  return run;
}

/** `--check-needs`: each step run alone must not read a variable that a step it does not need
 *  sets. Static: the app is not started. Returns the exit code. */
function checkNeeds({ ts, units }) {
  const steps = { ts, units };
  let problems = 0;
  for (const unit of units) {
    if (unit.setup) continue;
    for (const { name, from } of unmetReads(steps, runAlone(units, unit)).filter((found) => found.unit === unit)) {
      problems++;
      console.log(`#${unit.index} "${unit.name}" reads \`${name}\`, set by ${describe(from)}: add \`needs: ["…"]\` for it`);
    }
  }
  console.log(problems ? `\n${problems} read(s) of a variable a step does not say it needs.` : `All ${units.length} steps read only what they declare or need.`);
  return problems ? 1 : 0;
}

function printList(units) {
  for (const unit of units) {
    const marks = [unit.setup && "setup", unit.needs.length && `needs ${unit.needs.map((needed) => `#${needed.index}`).join(", ")}`].filter(Boolean);
    console.log(`${String(unit.index).padStart(3)}  ${unit.name}${marks.length ? `  [${marks.join("; ")}]` : ""}`);
    for (const step of unit.steps.slice(1)) console.log(`       └ ${step.name}  (runs with #${unit.index})`);
  }
}

function printPlan(units, { run, reasons, skipped }, heading) {
  const named = units.filter((unit) => run.has(unit) && !reasons.has(unit));
  const added = units.filter((unit) => reasons.has(unit));
  const left = units.filter((unit) => !run.has(unit));
  console.log(`${heading}: ${run.size} of ${units.length} steps run, ${left.length} left out${skipped.size ? ` (${skipped.size} by --skip)` : ""}.`);
  const shown = named.length > 20 ? [...named.slice(0, 3), null, ...named.slice(-3)] : named;
  console.log("  selected:");
  for (const unit of shown) console.log(unit ? `    ${describe(unit)}` : `    … ${named.length - 6} more`);
  if (added.length) {
    console.log("  run as well:");
    for (const unit of added) console.log(`    ${describe(unit)}: ${reasons.get(unit)}`);
  }
  if (skipped.size) {
    console.log("  skipped by --skip:");
    for (const unit of units.filter((u) => skipped.has(u))) console.log(`    ${describe(unit)}`);
  }
}

/** The units of `file` whose lines differ between `ref` and HEAD. */
function changedUnits(file, units, ref) {
  const run = spawnSync("git", ["diff", "-U0", ref, "HEAD", "--", file], { encoding: "utf8", cwd: dirname(file) });
  if (run.status !== 0) fail(`--changed-since ${ref}: git diff failed: ${(run.stderr || run.error?.message || "").trim()}`);
  const lines = [];
  for (const hunk of run.stdout.matchAll(/^@@ -\S+ \+(\d+)(?:,(\d+))? @@/gm)) {
    const start = Number(hunk[1]);
    const length = hunk[2] === undefined ? 1 : Number(hunk[2]);
    for (let line = start; line < start + Math.max(length, 1); line++) lines.push(line);
  }
  return units.filter((unit, i) => {
    const end = i + 1 < units.length ? units[i + 1].line - 1 : Infinity;
    return lines.some((line) => line >= unit.line && line <= end);
  });
}

/** The environment of one step's run alone: without SPELAION_E2E_UNTIL, which `--each-alone`
 *  has already applied to the steps it chose. smoke.mjs checks it against its own file, and the
 *  copy a run alone starts does not have the step it names (SDB-656). */
export function aloneEnv(env) {
  const { SPELAION_E2E_UNTIL: _applied, ...rest } = env;
  return rest;
}

/** `--each-alone`: every chosen step in a run of its own. Returns the exit code. */
async function runEachAlone(file, steps, selection) {
  const { units } = steps;
  const chosen = selectSteps(units, selection);
  let candidates = units.filter((unit) => chosen.run.has(unit) && !chosen.reasons.has(unit) && !unit.setup);
  const until = process.env.SPELAION_E2E_UNTIL;
  if (until) {
    const stop = units.find((unit) => unit.steps.some((step) => step.name.startsWith(until)));
    if (!stop) fail(`SPELAION_E2E_UNTIL="${until}" is not the start of any step's name`);
    candidates = candidates.filter((unit) => unit.index < stop.index);
  }
  if (selection.changedSince !== undefined) {
    const changed = new Set(changedUnits(file, units, selection.changedSince));
    candidates = candidates.filter((unit) => changed.has(unit));
  }
  if (selection.shard) candidates = candidates.filter((_, position) => position % selection.shard.count === selection.shard.index - 1);
  console.log(`Each step alone: ${candidates.length} steps${selection.shard ? ` (shard ${selection.shard.index} of ${selection.shard.count})` : ""}${selection.changedSince !== undefined ? `, those changed since ${selection.changedSince}` : ""}.`);
  if (selection.list) {
    for (const unit of candidates) console.log(`  ${describe(unit)}`);
    return 0;
  }
  const exact = (name) => "/^" + name.replace(/[.*+?^${}()|[\]\\/]/g, "\\$&") + "$/";
  const once = (unit) =>
    new Promise((done) => {
      const started = Date.now();
      const child = spawn(process.execPath, [file, "--only", exact(unit.name)], { stdio: ["ignore", "pipe", "pipe"], env: aloneEnv(process.env) });
      let output = "";
      child.stdout.on("data", (chunk) => void (output += chunk));
      child.stderr.on("data", (chunk) => void (output += chunk));
      child.on("exit", (code) => done({ ok: code === 0, seconds: Math.round((Date.now() - started) / 1000), tail: output.trim().split("\n").slice(-12).join("\n") }));
    });
  const failed = [];
  const flaky = [];
  for (const [position, unit] of candidates.entries()) {
    let result = await once(unit);
    let retried = false;
    if (!result.ok) {
      retried = true;
      result = await once(unit);
    }
    console.log(`[${position + 1}/${candidates.length}] ${result.ok ? (retried ? "FLAKY" : "ok   ") : "FAILED"} ${describe(unit)} (${result.seconds} s)`);
    if (!result.ok) {
      failed.push(unit);
      console.log(result.tail.split("\n").map((line) => `    ${line}`).join("\n"));
    } else if (retried) flaky.push(unit);
  }
  console.log("");
  if (flaky.length) console.log(`Passed only on the second run alone (a flake, not a missing need): ${flaky.map((unit) => `#${unit.index}`).join(", ")}`);
  if (failed.length) {
    console.log(`${failed.length} step(s) fail alone twice: they probably need a step they do not say (\`needs\`) or state an earlier step leaves:`);
    for (const unit of failed) console.log(`  ${describe(unit)}`);
    return 1;
  }
  console.log(`All ${candidates.length} steps pass alone.`);
  return 0;
}

/** Handles --list and a step selection; returns the exit code. */
export async function runSelectedSteps(file, selection) {
  let steps;
  try {
    steps = await readSteps(file);
  } catch (e) {
    console.error(`smoke.mjs: ${e.message}`);
    return 2;
  }
  if (selection.checkNeeds) return checkNeeds(steps);
  if (selection.eachAlone) return runEachAlone(file, steps, selection);
  if (selection.list && !selection.active) {
    printList(steps.units);
    return 0;
  }
  const chosen = selectSteps(steps.units, selection);
  printPlan(steps.units, chosen, "Step selection");
  const unmet = unmetReads(steps, chosen.run);
  if (unmet.length) {
    console.log("  warning: these selected steps read a variable a step left out sets (they may need it: `needs`):");
    for (const { unit, name, from } of unmet) console.log(`    ${describe(unit)} reads \`${name}\` from ${describe(from)}`);
  }
  if (selection.list) return 0; // --list with a selection: the plan only, nothing runs
  console.log("");
  // Beside smoke.mjs, so its imports and paths (import.meta.dirname) stay the same.
  const copy = join(dirname(file), `${basename(file, ".mjs")}.selected.mjs`);
  writeFileSync(copy, selectedSource(steps, chosen.run));
  // Ctrl+C reaches the child too; this process waits for it to end, then removes the copy.
  process.on("SIGINT", () => {});
  const child = spawn(process.execPath, [copy, ...(selection.screenshots === undefined ? [] : [selection.screenshots])], {
    stdio: "inherit",
    // Lets a step that counts what earlier steps left (the history) count from where it starts.
    env: { ...process.env, SPELAION_E2E_SELECTED: "1" },
  });
  const code = await new Promise((done) => child.on("exit", (exit, signal) => done(exit ?? (signal ? 1 : 0))));
  rmSync(copy, { force: true });
  console.log("");
  printPlan(steps.units, chosen, code === 0 ? "Passed with a step selection" : "Failed with a step selection");
  return code;
}
