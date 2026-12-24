// The `e2e` feature of spelaion-desktop (src-tauri/src/webview_args.rs, SDB-155), run by
// `npm run build` with `node --test`. With it the app passes WebView2 the smoke test's switches,
// among them a debugging port that controls the page, so it must exist only in the builds made
// for the smoke. These tests read the sources and the workflows:
// - reading SPELAION_E2E_WEBVIEW2_ARGUMENTS is compiled only with the feature;
// - the feature is off by default, and no workflow but the Windows smoke turns it on (never the
//   release workflow): the weekly run of each step alone (smoke-windows-alone.yml, SDB-655) is
//   the same smoke, with the same build and nothing published;
// - the Windows smoke builds with it, and smoke.mjs asks for its switches through it;
// - the test keychain (SDB-538) exists only through it: spelaion-config's `test-keychain`
//   feature is off by default and only this feature turns it on, the code that installs it and
//   reads SPELAION_E2E_KEYCHAIN is compiled only behind the gates, and nothing else calls it.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

const desktop = resolve(import.meta.dirname, "..");
const root = resolve(desktop, "../..");
const workflows = join(root, ".github/workflows");
const read = (path) => readFileSync(path, "utf8");
const GATE = '#[cfg(feature = "e2e")]';
// The workflows that build the app for the smoke test and publish none of it.
const SMOKE_WORKFLOWS = ["smoke-windows.yml", "smoke-windows-alone.yml"];

/** The attribute lines right above line `index`, skipping doc comments and other attributes. */
function attributesAbove(lines, index) {
  const found = [];
  for (let i = index - 1; i >= 0; i--) {
    const line = lines[i].trim();
    if (line.startsWith("///") || line.startsWith("//")) continue;
    if (line.startsWith("#[")) {
      found.push(line);
      continue;
    }
    break;
  }
  return found;
}

test("reading the variable is compiled only with the e2e feature", () => {
  const args = read(join(desktop, "src-tauri/src/webview_args.rs")).split("\n");
  for (const item of ["pub(crate) const SWITCH", "pub(crate) fn from_env"]) {
    const index = args.findIndex((line) => line.startsWith(item));
    assert.ok(index >= 0, `webview_args.rs has ${item}`);
    assert.ok(attributesAbove(args, index).includes(GATE), `${item} is behind ${GATE}`);
  }
  assert.equal(args.filter((line) => line.includes("std::env::var")).length, 1, "only from_env reads the environment");

  // Every use outside the module sits behind the gate too (a gated item used ungated would not
  // compile without the feature; this keeps a new reader of the variable from slipping in).
  const sources = join(desktop, "src-tauri/src");
  for (const name of readdirSync(sources, { recursive: true })) {
    if (!name.endsWith(".rs") || name.endsWith("webview_args.rs")) continue;
    const lines = read(join(sources, name)).split("\n");
    assert.ok(!lines.some((line) => line.includes("SPELAION_E2E_WEBVIEW2_ARGUMENTS")), `${name} names the variable itself`);
    lines.forEach((line, index) => {
      if (!/webview_args::(from_env|SWITCH)/.test(line)) return;
      const before = lines.slice(Math.max(0, index - 6), index).map((l) => l.trim());
      assert.ok(before.includes(GATE), `${name}:${index + 1} uses webview_args behind ${GATE}`);
    });
  }
});

test("the feature is off by default and only the Windows smoke turns it on", () => {
  const manifest = read(join(desktop, "src-tauri/Cargo.toml"));
  assert.match(manifest, /^e2e = \["spelaion-config\/test-keychain"\]$/m, "Cargo.toml declares e2e, which turns on only the test keychain");
  const defaults = manifest.match(/^default = \[(.*)\]$/m);
  assert.ok(!defaults || !defaults[1].includes("e2e"), "e2e is not a default feature");
  const conf = read(join(desktop, "src-tauri/tauri.conf.json"));
  assert.ok(!/\be2e\b/.test(conf), "tauri.conf.json turns on no e2e feature");
  assert.ok(!/features[^\n]*e2e/.test(read(join(desktop, "package.json"))), "package.json builds without e2e");

  for (const name of readdirSync(workflows).filter((file) => file.endsWith(".yml"))) {
    const text = read(join(workflows, name));
    const mentions = /spelaion-desktop\/e2e|--features[^\n]*\be2e\b/.test(text);
    if (SMOKE_WORKFLOWS.includes(name)) {
      // What these upload is the smoke's screenshots and logs, never the build with the port.
      const lines = text.split("\n");
      lines.forEach((line, index) => {
        if (!/uses:\s*actions\/upload-artifact@/.test(line)) return;
        const paths = [];
        let inPaths = false;
        for (const next of lines.slice(index + 1)) {
          if (/^\s*-\s/.test(next) && !inPaths) break; // the next step
          if (/^\s*path:/.test(next)) {
            inPaths = true;
            if (next.split("path:")[1].trim() !== "|") paths.push(next.split("path:")[1].trim());
            continue;
          }
          if (inPaths) {
            if (!/^\s{12,}\S/.test(next)) break;
            paths.push(next.trim());
          }
        }
        assert.ok(paths.length > 0, `${name}:${index + 1} uploads something this test can read`);
        for (const path of paths) {
          assert.ok(path === "apps/desktop/e2e/screenshots/" || /^\$\{\{ runner\.temp \}\}\/[\w-]+\.log$/.test(path), `${name}:${index + 1} uploads ${path}, not only the smoke's screenshots and logs`);
        }
      });
      assert.match(text, /npx tauri build --no-bundle -- /, `${name} builds without a bundle`);
      continue;
    }
    assert.ok(!mentions, `${name} must not build with the e2e feature`);
  }
});

test("the Windows smoke builds with the feature and hands its switches through it", () => {
  for (const name of SMOKE_WORKFLOWS) {
    const smokeWorkflow = read(join(workflows, name));
    assert.match(smokeWorkflow, /npx tauri build --no-bundle -- [^\n]*--features spelaion-desktop\/e2e/, name);
  }
  const smoke = read(join(desktop, "e2e/smoke.mjs"));
  assert.ok(smoke.includes("SPELAION_E2E_WEBVIEW2_ARGUMENTS: ["), "smoke.mjs passes its switches through the app");
  assert.ok(!/WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:/.test(smoke), "smoke.mjs no longer relies on WebView2's own variable");
});

test("the test keychain exists only in a build with the e2e feature (SDB-538)", () => {
  const config = join(root, "crates/spelaion-config");
  const KEYCHAIN_GATE = '#[cfg(feature = "test-keychain")]';
  // The feature: declared empty, off by default, and turned on by no manifest but the app's e2e.
  const configManifest = read(join(config, "Cargo.toml"));
  assert.match(configManifest, /^test-keychain = \[\]$/m, "spelaion-config declares test-keychain = []");
  const defaults = configManifest.match(/^default = \[(.*)\]$/m);
  assert.ok(!defaults || !defaults[1].includes("test-keychain"), "test-keychain is not a default feature");
  const manifests = execFileSync("git", ["ls-files", "--", "*Cargo.toml"], { cwd: root, encoding: "utf8" }).split("\n").filter(Boolean);
  assert.ok(manifests.includes("apps/desktop/src-tauri/Cargo.toml"), "git lists the app's manifest");
  for (const manifest of manifests) {
    const lines = read(join(root, manifest)).split("\n").filter((line) => line.includes("test-keychain") && !line.trim().startsWith("#"));
    if (manifest === "crates/spelaion-config/Cargo.toml") {
      assert.deepEqual(lines, ["test-keychain = []"], `${manifest} only declares the feature`);
    } else if (manifest === "apps/desktop/src-tauri/Cargo.toml") {
      assert.deepEqual(lines, ['e2e = ["spelaion-config/test-keychain"]'], `${manifest} turns it on only with e2e`);
    } else {
      assert.deepEqual(lines, [], `${manifest} must not turn on test-keychain`);
    }
  }
  for (const name of readdirSync(workflows).filter((file) => file.endsWith(".yml"))) {
    assert.ok(!read(join(workflows, name)).includes("test-keychain"), `${name} must not build with test-keychain`);
  }

  // spelaion-config: the store compiles for its own unit tests, but the function that installs
  // it, and the hook it goes through, only with the feature.
  const lib = read(join(config, "src/lib.rs")).split("\n");
  const moduleLine = lib.findIndex((line) => line === "mod test_keychain;");
  assert.ok(moduleLine >= 0, "lib.rs declares mod test_keychain");
  assert.ok(attributesAbove(lib, moduleLine).includes('#[cfg(any(test, feature = "test-keychain"))]'), "mod test_keychain is only for tests and the feature");
  const reexport = lib.findIndex((line) => line.includes("use_test_keychain"));
  assert.ok(reexport >= 0 && attributesAbove(lib, reexport).includes(KEYCHAIN_GATE), "use_test_keychain is exported only with the feature");
  const store = read(join(config, "src/test_keychain.rs")).split("\n");
  const install = store.findIndex((line) => line.startsWith("pub fn use_test_keychain"));
  assert.ok(install >= 0 && attributesAbove(store, install).includes(KEYCHAIN_GATE), "use_test_keychain is behind the feature");
  const secrets = read(join(config, "src/secrets.rs")).split("\n");
  const hook = secrets.findIndex((line) => line.startsWith("pub(crate) fn choose_store"));
  assert.ok(hook >= 0 && attributesAbove(secrets, hook).includes(KEYCHAIN_GATE), "choose_store is behind the feature");
  // keyring-core's default store is set in two places only: the system's (ensure_store) and
  // the gated hook; and only the gated installer calls the hook.
  for (const name of readdirSync(join(config, "src"), { recursive: true })) {
    if (!name.endsWith(".rs")) continue;
    const text = read(join(config, "src", name));
    const sets = (text.match(/set_default_store\(/g) ?? []).length;
    assert.equal(sets, name === "secrets.rs" ? 2 : 0, `${name} sets keyring-core's default store ${sets} times`);
    if (name !== "secrets.rs" && name !== "test_keychain.rs") assert.ok(!text.includes("choose_store"), `${name} calls choose_store`);
  }

  // The app: only e2e_keychain.rs reads the variable and installs the file, and the module and
  // its one use are behind the e2e gate.
  const sources = join(desktop, "src-tauri/src");
  const module = read(join(sources, "e2e_keychain.rs"));
  assert.equal(module.split("\n").filter((line) => line.includes("std::env::var")).length, 1, "only from_env reads the environment");
  for (const name of readdirSync(sources, { recursive: true })) {
    if (!name.endsWith(".rs") || name.endsWith("e2e_keychain.rs")) continue;
    const lines = read(join(sources, name)).split("\n");
    assert.ok(!lines.some((line) => line.includes("SPELAION_E2E_KEYCHAIN") || line.includes("use_test_keychain")), `${name} names the test keychain itself`);
    lines.forEach((line, index) => {
      if (!/\bmod e2e_keychain;|e2e_keychain::/.test(line)) return;
      assert.ok(attributesAbove(lines, index).includes(GATE) || lines.slice(Math.max(0, index - 3), index).map((l) => l.trim()).includes(GATE), `${name}:${index + 1} uses e2e_keychain behind ${GATE}`);
    });
  }
  assert.ok(read(join(desktop, "e2e/smoke.mjs")).includes("SPELAION_E2E_KEYCHAIN: "), "smoke.mjs gives the app its test keychain");
});
