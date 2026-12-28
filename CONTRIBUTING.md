# Contributing to SpelaionDB

Thanks for wanting to help. Bug reports, ideas and pull requests are all welcome.

## Before you start
- **Read [`AGENTS.md`](AGENTS.md).** It holds the project's rules: where each piece lives, what
  must never happen (secrets in logs or files, security decided outside the core, a changed SSH
  key accepted with one click…) and what "done" means. It is written for AI coding agents,
  which write most of this code, and it applies to people just the same.
- **Decisions live in [`docs/adr/`](docs/adr/README.md).** If a change contradicts an ADR,
  propose a new ADR that supersedes it instead of working around it.
- **Big changes:** open an issue first, so we can agree on the approach before you spend time on
  it.
- **Where work is tracked:** the maintainers plan and track their work in Plane; GitHub issues
  are where anyone else reports bugs and proposes ideas. An issue we accept is linked from
  Plane, so it is not done twice.
- Everything in the repository is in English: code, comments, docs, UI text, tests and commit
  messages.

## Building and testing
With Rust, Node and the [Tauri prerequisites](https://tauri.app/start/prerequisites/), see
"Build from source" in the [README](README.md). The checks a pull request must pass:

```bash
cargo fmt --all --check
```

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

The tests need real databases and SSH bastions, which run in Docker (see
[`testing/docker`](testing/docker/README.md)). Without their variables the tests that need them
are skipped, and a skipped test does not count as tested:

```bash
bash testing/docker/gen-keys.sh
```

```bash
docker compose -f testing/docker/compose.yaml up -d --build --wait
```

```bash
SPELAION_TEST_PG=127.0.0.1:15432 SPELAION_TEST_MYSQL=127.0.0.1:13306 SPELAION_TEST_MARIADB=127.0.0.1:13307 SPELAION_TEST_MSSQL=127.0.0.1:11433 SPELAION_TEST_CLICKHOUSE=127.0.0.1:18123 SPELAION_TEST_ORACLE=127.0.0.1:11521 SPELAION_TEST_LIBSQL=127.0.0.1:18095 SPELAION_TEST_NEO4J=127.0.0.1:17474 SPELAION_TEST_DATABEND=127.0.0.1:18320 SPELAION_TEST_SPANNER=127.0.0.1:19021 SPELAION_TEST_GIZMOSQL=127.0.0.1:31337 SPELAION_TEST_GIZMOSQL_SQLITE=127.0.0.1:31338 SPELAION_TEST_SSH=127.0.0.1:2221 SPELAION_TEST_SSH_PQ=127.0.0.1:2231 SPELAION_TEST_MONGO=127.0.0.1:27017 SPELAION_TEST_REDIS=127.0.0.1:16379 SPELAION_TEST_CASSANDRA=127.0.0.1:19142 SPELAION_TEST_TDENGINE=127.0.0.1:16141 SPELAION_TEST_FIREBIRD=127.0.0.1:13150 cargo test --workspace
```

Hive, Trino, Presto, InfluxDB, OrientDB and Couchbase run in a separate phase to leave memory for the compiler. After the
default workspace tests, follow the isolated warehouse phase in
[the test environment](testing/docker/README.md#ci-memory-budget); the workspace pass alone
does not test these engines.

- Property tests (SDB-156) generate the inputs of the splitters, the placeholder scanner, the
  barriers and the readers of untrusted files: `crates/spelaion-dialect/tests/split_properties.rs`,
  `crates/spelaion-core/tests/properties.rs` and `crates/spelaion-config/tests/reader_properties.rs`.
  In `cargo test` they run a bounded number of cases with a fixed seed, so CI is the same every
  time and a failure prints its smallest input. For a long run on your machine, set
  `SPELAION_FUZZ_CASES` (a random seed each run; `PROPTEST_RNG_SEED` fixes one), for example
  `SPELAION_FUZZ_CASES=100000 cargo test -p spelaion-dialect --test split_properties`. A long run
  never goes in a pull request's job. What one finds becomes a regression test, `#[ignore]`d
  with its reason until its own fix.
- Two tests write the system's real keychain, so `cargo test` skips them; CI's Windows job runs
  them (SDB-715). If you change how passwords are stored, run them too, with
  `cargo test -p spelaion-config --test config -- --ignored system_keychain`: each deletes its own
  entry and never touches one it did not create. On Linux, run them inside a D-Bus session of
  their own with a test Secret Service.
- If dependencies change: `cargo deny check`.
- If the desktop app changes: `npm run build` in `apps/desktop` with no type errors and, if the
  UI changes, the smoke test (`node e2e/smoke.mjs` on Windows, `node e2e/smoke-linux.mjs` on
  Linux, after building the app and the CLI as [below](#release-build-the-app-and-the-cli); see
  [The smoke test](#the-smoke-test)).
- If something could not be tested (an OS you do not have, Pageant…), say so in the pull
  request.

### Memory and jobs
The core compiles SQLite (bundled, from its C sources) and no other engine, and a full build
still needs a lot of memory:

- **Debug builds** (`cargo clippy`, `cargo test`, `npm run tauri dev`) peaked near 8 GB with 8
  jobs (`-j 8`) when DuckDB was compiled in; they now need less, but the figure has not been
  measured again.
- **Release builds** optimize everything, and a 16 GB machine can run out of memory with
  cargo's default of one job per thread. On 16 GB use at most **4 jobs** (`CARGO_BUILD_JOBS=4`), and fewer
  if it still runs out of memory.

`CARGO_BUILD_JOBS` (or `-j`) caps cargo's jobs and the C compiler jobs together, because the
build script shares cargo's job slots. On Linux, cap the build's memory too, so that the kernel
stops the compiler and not your desktop:

```bash
systemd-run --user --scope -p MemoryMax=8G -p MemorySwapMax=0 cargo clippy --workspace --all-targets -- -D warnings
```

### Release build: the app and the CLI
The smoke test needs both the app and the `spelaiondb` CLI. Build them **in one command**, from
`apps/desktop`. For the Windows smoke test, build with the `e2e` feature:

```bash
CARGO_BUILD_JOBS=4 npx tauri build --no-bundle -- -p spelaion-desktop -p spelaion-cli -p spelaion-plugin-fetch --features spelaion-desktop/e2e
```

(`npm run tauri build -- --no-bundle -- -p spelaion-desktop -p spelaion-cli -p spelaion-plugin-fetch --features spelaion-desktop/e2e`
is the same through npm.)

- The `e2e` feature lets the app pass WebView2 the test's switches, among them the debugging port
  the test drives the page through (`src-tauri/src/webview_args.rs`). Without it, the Windows
  smoke test stops at its start, saying the app did not open the port.
- Never ship or install a build made with the feature. Installers and releases never use it.
- The Linux pass does not need the feature: drop `--features spelaion-desktop/e2e`.

The app ends up in `target/release/spelaion-desktop` and the CLI in `target/release/spelaiondb`.

The engines that are plugins (ADR-042) are not compiled here: a release build starts only the
builds `plugins.toml` pins, and only from the folder the app is in, where the installer puts
them. Put them there the same way, from the repository's root (it downloads each pinned
release and lets a program in only with the pinned hashes):

```bash
target/release/spelaion-fetch-plugins --into target/release
```

Without them, the smoke test fails at the first engine that is no longer compiled in.
Building the app and the CLI separately (`npx tauri build`, then
`cargo build --release -p spelaion-cli`) builds every dependency whose features differ between
the two twice: cargo turns on the features of build dependencies from the packages of the same
command only. Build both again with the same command after a change and only what changed is
rebuilt.

### The smoke test
Both drive the release build in `target/release` with `examples/demo` and a temporary personal
folder, so they never touch your configuration, AI clients, kubeconfig or keychain. The Windows
build with the `e2e` feature keeps every saved password in `e2e-keychain.json` in that folder,
named by `SPELAION_E2E_KEYCHAIN`, instead of the system keychain (SDB-538), and writes the pages it
would open in the browser to `e2e-browser.txt`, named by `SPELAION_E2E_BROWSER` (SDB-759); a
release build has no code that reads those variables. Both need
`python examples/demo/make-shop-db.py` run once (the Windows one runs it again at the start of
every run, since the run changes that database) and the Docker services up
(`docker compose -f testing/docker/compose.yaml up -d --wait`). The Windows test also needs six
servers from the `warehouse` and `documents` profiles (OrientDB, Couchbase, Harper, Firestore,
CouchDB and SurrealDB), which that command leaves out. Start them by name
(`… up -d --wait orientdb couchbase harper firestore couchdb surrealdb`); see
`testing/docker/README.md`.

**The manual Windows smoke in one command** (SDB-620): from the repository's root, in Windows
PowerShell,

```powershell
powershell -NoProfile -File scripts\full-smoke.ps1 -SkipH2WithoutJava17
```

builds the frontend and the release e2e build (`CARGO_BUILD_JOBS=4` unless `-BuildJobs` or
`CARGO_BUILD_JOBS` says otherwise), fetches the plugins, starts `testing/docker`'s default
services and the profile services the smoke reaches (OrientDB, Couchbase, Harper, Firestore,
CouchDB, SurrealDB: found from the ports `smoke.mjs` names), runs `node e2e/smoke.mjs`, and
then cleans up after itself, also after a failure or Ctrl+C. It removes only what the run
created: the containers that did not exist before it started (by service name, with
`docker compose … rm -s -f -v`; never `down`, and it refuses when a named service has a
container it did not create), the project networks it created, and the
`%TEMP%\spelaion-e2e-*` folders that appeared during the run (not those another checkout's
smoke wrote, which `e2e-checkout.txt` in each names), the screenshots it wrote in
`e2e/screenshots` (`failure.png` stays when the smoke did not pass) and all but the last 10
build and smoke logs. Containers that were there but stopped are stopped again. It ends with a
summary, also written to `target/full-smoke/last-summary.txt`: build times, steps passed, the
failing step with its error and line, the logs (`target/full-smoke/`) and what it removed.
- One run at a time: it holds a lock (the mutex `Global\spelaion-full-smoke`) until its
  cleanup ends, and a second run stops at once.
- A killed run (closed window, `Stop-Process`, an agent's time limit) never reaches its
  cleanup. What existed before it is in `target/full-smoke/run.json`, so the next run (or
  `-RemoveKeptContainers`) first finishes that cleanup, by the same rules, and says so.
- Arguments it does not know go to `smoke.mjs` as they are: `--from`, `--only`, `--skip`,
  `--list` (below), e.g. `scripts\full-smoke.ps1 -NoBuild --from "direct PostgreSQL"`. They
  are checked with `smoke.mjs --list` before the build.
- `-ManualHalf` adds `--from "direct PostgreSQL"`: only the steps the pull request's Windows
  CI smoke does not run, once that job is green. It refuses `--from` and `--only`.
- It builds into, and tests, `CARGO_TARGET_DIR\release` when `CARGO_TARGET_DIR` is set.
- `-NoBuild` reuses `target/release`. Each build records the commit and the working tree it
  built in `target/full-smoke/build.json`; `-NoBuild` refuses a build of another commit or
  tree unless `-AllowStaleBuild` (the summary then warns), and warns without that record.
- `-SkipH2WithoutJava17` adds `--skip "H2 through the JDBC bridge"` when `java -version` is
  missing or older than 17, and says so.
- `-KeepContainers` leaves the containers it created up for the next run (recorded in
  `target/full-smoke/kept.json`); the next run without it removes them too, and
  `-RemoveKeptContainers` removes them and does nothing else. `-KeepArtifacts` keeps the
  run's screenshots and every log.
- `-DryRun` prints the plan (builds, services, removal rules, the smoke's command line and, through
  `smoke.mjs --list`, the steps it would run) and changes nothing.

- **Windows**: `node e2e/smoke.mjs` (from `apps/desktop`). The whole test: Playwright over
  WebView2's debugging port. It stays out of your way, so you can keep using the computer: the
  app's window never takes the foreground and is moved left of every monitor as it opens, at its usual size
  (the test sets `SPELAION_E2E_OFFSCREEN`, which only the main window's placement reads), so your
  mouse and keyboard cannot reach it. A real pointer crossing the window used to cancel hover
  delays and clicks mid-run. The test keeps the hidden window drawing with Chromium's occlusion
  flags, and tells the page it has the focus. The port and those flags reach WebView2 through
  `SPELAION_E2E_WEBVIEW2_ARGUMENTS`. A build with the `e2e` feature passes them on itself, and
  only the switches the test uses. WebView2's own `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` is not
  used, because GitHub's Windows runners ignore it. Set `SPELAION_E2E_SHOW_WINDOW=1` to open the window
  on screen and watch a run. Like the Linux pass, it replaces your clipboard while it runs. Its
  first start meets a local store the app cannot open, and answers the startup error dialog with
  `SPELAION_E2E_STARTUP_CHOICE=start-over` instead of a click, so that dialog never appears on
  your screen either (SDB-283). A failing step prints its name (`FAILED at step "…"`) and leaves
  `e2e/screenshots/failure.png`. `SPELAION_E2E_UNTIL=<the start of a step's text>` ends the run
  as a pass after that step. CI's Windows job uses it to stop before the steps that need
  `testing/docker` (`.github/workflows/smoke-windows.yml`), so run the rest yourself.

  Runs from several checkouts at once (SDB-80): each run opens a free debugging port of its own
  (`SPELAION_E2E_PORT` picks one) and its own temporary folder. It tests
  `SPELAION_E2E_EXE`, else the release build in `CARGO_TARGET_DIR` when that is set, else in
  `target/release`, and the CLI `SPELAION_E2E_CLI`, else the one beside the app. Before the
  first step it stops, saying what to run, when the app is missing and, if the run reaches the
  steps that need `testing/docker` (from "direct PostgreSQL" on), when
  `testing/docker/keys` is missing (it is generated, not in git) or is not what the running
  bastions accept. When `testing/docker` runs from another checkout, copy that checkout's
  `testing/docker/keys` rather than running `gen-keys.sh`. Runs at the same time share the test
  servers but not what they make there (SDB-664): every table, schema, role, key, collection or
  database a run makes on them ends in that run's own suffix (`_r` and its process id), and the
  run drops what carries it when it ends, also after a failed step (`e2e/run-objects.mjs`; a
  killed run leaves its objects behind). So two whole runs from two checkouts can share one
  `testing/docker`: start its services first (or keep them from a run with `-KeepContainers`) and
  run `node e2e/smoke.mjs` in each. `scripts\full-smoke.ps1` stays one run at a time, since it
  starts and removes the containers. `e2e/completion.mjs` and `e2e/library.mjs` pick a free
  debugging port too.

  To check one step again without the whole run (40–50 minutes), select steps
  (`e2e/steps.mjs`, SDB-618). Without these flags the run is the same as before:
  - `node e2e/smoke.mjs --list` prints every step with its number and exits, without starting
    the app. With the flags below as well, it prints what would run and exits.
  - `--from "<step>"` starts at that step and runs every step after it.
  - `--only "<step>"` runs only that step. Repeat it for more steps.
  - `--skip "<step>"` leaves a step out, for example one this machine cannot run:
    `--skip "H2 through the JDBC bridge"` without Java 17. Repeat it for more steps.

  `<step>` is a case-insensitive part of a step's name, or a `/regular expression/` (from
  PowerShell or cmd: Git Bash turns a leading `/` into a path, so there put
  `MSYS_NO_PATHCONV=1` first). A name that matches no step stops the run at once and lists the
  closest names. `--from` must match exactly one step. With `--from` and `--only` together, both
  sets run. The code before the first step (starting the app, the fixtures) always runs, and so
  do the setup steps (`step("…", { setup: true })`: the start and the trust), which `--skip`
  refuses. A step that reads what an earlier one leaves declares it
  (`step("…", { needs: ["<part of its name>"] })`), and the steps it needs run with it. The run
  prints which steps were selected, added for a need or skipped, at the start and again at the
  end. It also warns about a selected step that reads a variable a left-out step sets (one
  declared with a value that costs something, or assigned anywhere outside a function, like
  `panel = await newQuery(…)`), which may need a `needs`. `node e2e/smoke.mjs --check-needs`
  runs that check on every step alone, without starting the app, and exits 1 for each read
  that no `needs` covers; `npm run build` runs it too (`scripts/smoke-steps.test.mjs`), so a
  new step that reads `panel` without saying which step opens it fails in CI. What it cannot
  see is state that is not a variable (a connection or a tab an earlier step opened): only
  running the step alone finds that, which is `node e2e/smoke.mjs --each-alone` (SDB-655):
  every step, or the ones `--from`, `--only` and `--skip` name, in a run of its own with only
  what it needs; a failure is run once more, and a step that fails twice alone is listed as
  missing a `needs`. `--shard i/n` takes every n-th of them and `--changed-since <ref>` the
  steps whose lines differ from `<ref>`; `scripts\full-smoke.ps1 -EachAlone` does it with the
  services up, and takes hours for all the steps. CI does it for the steps a pull request
  changes (in `smoke-windows.yml`, up to the cut; not on a release pull request into `main`,
  whose steps already ran alone on the way into `dev`) and weekly for all of them before the cut,
  in four shards (`smoke-windows-alone.yml`). The run executes `e2e/smoke.selected.mjs`, a copy of `smoke.mjs` without
  the left-out steps, with every line where it was, so stack traces keep `smoke.mjs`'s line
  numbers. `SPELAION_E2E_UNTIL` still works with a selection. For example:
  `node e2e/smoke.mjs --only "five million rows"` (runs the DuckDB step it needs first), or
  `node e2e/smoke.mjs --from "direct PostgreSQL" --skip "H2 through the JDBC bridge"` (the steps
  CI does not run).

  A step run alone is best effort, and the full run is the reference. `needs` cover what the code
  shows a step starts from: tabs, explorer nodes, connections, sessions and settings. Some state
  is still missed, such as a setting an earlier step switches off, rows it inserts or deletes, or
  a count it builds up. When a step fails only when run alone, run it with `--from` an earlier
  step, or run it in a full run, before you treat it as a regression. Then add the missing `needs`.
  A selected run sets `SPELAION_E2E_SELECTED=1` for the test. One step uses it: the history step
  counts the history from what it finds.

  The step "docs screenshots" takes the pictures the docs site shows (SDB-691): PNGs named
  `query-results-light` and `-dark` in `e2e/screenshots/docs-shots/`, with a `manifest.json` that
  lists each one and the window's size. Pushing a `v*` tag runs `smoke-windows.yml` (the release
  workflow never builds with the `e2e` feature, which opens a debugging port), which checks the
  window was 1400×900 and attaches them to the release as `docs-<name>.png` and
  `docs-manifest.json`; they are never committed.
  A guide page shows one with an image pointing at `../release-pictures/<name>.png`, a folder
  that is not in git: the docs site resolves it against the release's manifest, and leaves the
  image out for a release without pictures. A new picture is a new
  `page.screenshot` in that step, in the demo's Shop connection, with nothing on it that names a
  person, a host or a secret (the step already fails if the page shows the user's name or the
  machine's).
- **Linux**: `node e2e/smoke-linux.mjs` (from `apps/desktop`). WebKitGTK has no debugging port,
  so this pass speaks WebDriver to `tauri-driver` (which it starts itself), in front of
  WebKitWebDriver. It is shorter: start, repository trust, a query on SQLite, DuckDB, PostgreSQL,
  MySQL, MariaDB and SQL Server, a grid copy read back from the system clipboard, the import
  dialog taking the system clipboard's text, PostgreSQL behind the two SSH bastions, and quitting
  with a transaction open. It needs:
  - `tauri-driver` (`cargo install tauri-driver --locked`, or set `TAURI_DRIVER`) and
    WebKitWebDriver (`webkitgtk-6.0` on Arch, `webkitgtk-webdriver` on Ubuntu 26.04 and later,
    `webkit2gtk-driver` on Debian and older Ubuntu; set `WEBKIT_WEBDRIVER` if it is not on the
    `PATH`);
  - a desktop session: Wayland with `wl-clipboard`, or X11 with `xclip`;
  - a way to ask the window to close like its close button: Hyprland (`hyprctl`), Sway
    (`swaymsg`) or an X11 window manager with `wmctrl`.

  It sets the app's environment itself (`SPELAION_USER_DIR`, `SPELAION_NO_UPDATES=1`,
  `SPELAION_MCP_CLIENTS_HOME`, an empty `KUBECONFIG`, no SSH agent and no session bus, so the
  Secret Service cannot be reached). It prints each step with its time; a failing step prints its
  name and the path of a screenshot (`e2e/screenshots/linux/failure.png`, or the folder given as
  its argument). It replaces your clipboard while it runs.

## Pull requests
- Work on a branch of your own, from an up-to-date `dev`, and open the pull request against
  **`dev`**. Nobody pushes to `dev` or `main`: they are protected, and `main` only receives
  releases.
- Before starting on an issue, say on it that you are taking it, so two people do not do the
  same work.
- Rebase on `dev` if it moved while you worked (`git fetch` and `git rebase origin/dev`).
- One change per pull request, with tests that would fail without it. Changes to the security
  barriers (read-only mode, agents' writes, repository trust) need tests that try to get around
  them.
- A change that users can see updates the matching page of [`docs/guide/`](docs/guide/README.md)
  in the same pull request (the guide's README says which page covers what), or the description
  says why no page applies. Reference pages in `docs/reference/` are generated, not edited by
  hand (ADR-114). A pull request that touches those folders or `schema/` also runs the "Docs
  check", which builds the docs site with your changes: a broken link or a page without a title
  fails it. To try it, run `node scripts/sync-content.mjs <this checkout>` and `npm run build`
  in a checkout of `spelaion-dev/spelaiondb-doc`.
- Commit subjects go into the release notes as they are, so write them to be read there.
- **Sign off every commit** (`git commit -s`): the `Signed-off-by` line certifies the
  [Developer Certificate of Origin](https://developercertificate.org/), that you have the right
  to submit the change under the project's license. There is no CLA.
- CI runs on every pull request and is the code reviewer: a pull request is merged when it is
  green and agrees with the rules above. One that changes a security file (listed in
  [`.github/CODEOWNERS`](.github/CODEOWNERS)) also needs a maintainer's approval.
- Merging goes through `dev`'s merge queue: CI runs again on your change on top of the current
  `dev` and of the pull requests queued before it, and the change is merged only if that is
  green too. If it fails there, rebase on `dev`, fix it and it can be queued again. That run
  is not repeated on the push to `dev` that follows, nor on the release pull request into
  `main` (ADR-109).

## Reporting problems
- **Bugs and ideas:** [open an issue](https://github.com/spelaion-dev/spelaiondb/issues/new/choose).
- **Security problems:** never in a public issue. See [`SECURITY.md`](SECURITY.md).

By contributing you agree that your contribution is licensed under the
[Apache License 2.0](LICENSE), and to follow the [code of conduct](CODE_OF_CONDUCT.md).
