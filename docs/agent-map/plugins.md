# Plugins

- The plugin protocol (ADR-041, `docs/plugin-protocol.md`: the specification, which the code
  must match; experimental until 1.0). An engine plugin is a program the core starts and
  talks to over its standard input and output: JSON-RPC 2.0 messages for control, Arrow IPC
  for rows (never JSON), in frames. Three crates:
  - `crates/spelaion-plugin-protocol`: the wire only. `frame.rs` (frames, at most 64 MiB,
    refused before anything is allocated), `message.rs` (every method's parameters and the
    driver's error) and `ipc.rs` (`BatchDecoder` reads one IPC message at a time because Arrow's
    own `StreamDecoder` does not see a schema until a batch follows it). A change that breaks
    is a new major `VERSION`; within one, changes only add.
  - `crates/spelaion-plugin-sdk`: the plugin's side. A Rust plugin implements `Driver` and
    `Connection` and calls `run`. It sends a batch only with credit from the core, reports a
    connection known to be closed, answers even when a driver panics and ends the program when
    its input closes: first its requests stop, its sessions are dropped and each driver's
    `Driver::shutdown` closes what it keeps open (DuckDB's shared files write what they hold),
    so a file is never left half written by a plugin that was only asked to end (SDB-360).
    Each request runs in a task of its own, but a session's `execute` and `cancel` take turns
    in the order they were read (`Turn` in `serve.rs`, SDB-428): an execute's driver future is
    polled once (where the MySQL and PostgreSQL plugins number their statement) before a cancel
    read after it reaches the driver, and a cancel is delivered before the next execute starts.
    An execute that has not answered is let go of (its driver's future is dropped) when the
    session closes, never at `stream.drop`: an agent's time limit drops first and cancels after,
    and the cancel must find the statement in the driver (SDB-867).
    Standard output is the protocol: a plugin never prints to it.
  - `crates/spelaion-plugin-host`: the core's side. `Plugin` is one process per program,
    started on the first connection and shared by every session of its engines. Its pipes are
    read and written on threads of their own with blocking calls, as the SDK's are (never
    `tokio::spawn` or tokio's own pipes there: the runtime that connected first may end before
    the others, and each read would be a trip through the runtime's blocking pool); `PluginDriver`
    and its connection are the `Driver` and `Connection` the core already uses. Its process has
    one state, `Plugin::state()` (`ProcessState`: not started, starting, running, stopping, dead
    with why), changed only by `Plugin::process` and `Plugin::stop`; a process that dies on its
    own reads as dead at once (`tests/process_state.rs`). Inside, the process's own `Life`
    (starting, alive, stopped, died) changes only in `Shared::started`, `stop` and `die`: a
    start that fails and a death while alive are told to `Plugin::with_events`
    (`PluginEvent::StartFailed`, `Died`; a stop asked for is neither), which the core writes to
    the app log by the program's name (`plugins::log_plugin_events`, SDB-537). A plugin that
    stops loses its sessions (`is_closed`, ADR-028) and nothing is re-run. Stopping one
    (`Plugin::stop`, or the last of it dropped) closes its input and kills it only if it has
    not ended after `STOP_GRACE` (5 s): a plugin killed at once could leave a file half written. The password goes
    only in `connect`, and every error, notice and log line of a plugin has the secrets it was
    given taken out. What a running plugin's process uses (`Plugin::usage`, SDB-399: memory,
    processor time, sessions) is read for that one process with safe calls only (`usage.rs`: a
    job object through `win32job` on Windows, `/proc` on Linux, `ps` elsewhere), never by
    starting it. On Windows it counts every process of the plugin's job (SDB-546): the JDBC
    bridge's launcher starts the Java runtime as a child there instead of becoming it, so the
    job's processor time and the working sets of its processes (the others' from `tasklist`:
    neither `std` nor `win32job` opens a process by its id) are read. A `tasklist` run takes about a
    second (SDB-710): the plugins read in a row share one, `usage` runs on a blocking thread, and
    the Plugins page asks again only once it has its answer; elsewhere a plugin that starts
    another program must become it (`exec`), or only its own process is counted. The test plugin's
    `child MIB` starts such a child. The core lists them (`plugins::running`) and Settings › Plugins' Restart is
    `plugins::stop`. The app's exit is `plugins::stop_all` (SDB-830): a plugin busy with a
    statement does not end because its input closes. `conformance.rs` is the set a plugin runs against itself in its own CI
    (ADR-042).
  `crates/spelaion-test-plugin` is a made-up engine served as a plugin, never shipped; its
  `tests/protocol.rs` runs the protocol end to end (results, credit, cancel, a plugin that
  dies, another version, the password in errors, logs, arguments and environment): any change
  to the three crates needs its test there. In the core, `plugins.rs` decides which program is
  started: one `Plugin` per file for the whole program (`plugin_at`), and
  `SPELAION_DEV_PLUGIN_<ENGINE>` points a development build at a plugin built on this machine;
  a release build ignores it (`dev_plugin`), and nothing in a setting or a repository file can
  name a plugin.
  `plugins/pins.rs` holds the pins (ADR-042): `plugins.toml` at the root, compiled into the
  core, names the builds of our plugins this repository tests and ships. Only a pinned program
  next to the app is ever a plugin (`Engines::with_pinned_plugins`), and its SHA-256 is checked
  every time its process is about to start (`check_file`, through the host's `with_check`): the
  one check, which the catalogue's plugins and a user's own will use with their own hash
  (ADR-055). Like `trust.rs`, any change there needs tests that try to get around it
  (`crates/spelaion-test-plugin/tests/pins.rs`).
  The catalogue of ADR-055 is three more files there, with no page, download or publishing
  workflow yet. `plugins/catalogue.rs`: a file shaped like `plugins.toml` (every version ever
  pinned, a serial, the withdrawn builds), read only after its minisign signature by the key
  compiled in (`SHIPPED_KEY`, whose secret half is only in the `plugins-catalogue` environment,
  usable only from `dev`; never the update key), and
  it carries no address: an archive's is written from the checked name and repository
  (`PinnedPlugin::archive_address`). `plugins/installed.rs`: the user's store
  (`<personal folder>/plugins`), which is not trusted: the kept catalogue is checked again at
  every read and never replaced by one with a lower serial, and an archive (`.tar.gz` on every
  platform) is installed only as the entry whose hashes it has, only its program unpacked.
  `plugins/choice.rs`: for each plugin, the newest build on this machine (next to the app or
  installed) that the pins or the accepted catalogue name, that speaks the core's protocol, that
  this app is not too old for and that was not withdrawn; when builds are here and none may be
  started, its engines say why and do not fall back; when the pinned build's program is not
  next to the app, an engine served only by its plugin says which file is missing (one whose
  driver is compiled in is still served by it). `PluginState::availability` is the one answer
  of what its engines get (in use, refused, missing, not installed: a build in use wins, then
  the newest refused, then the missing pin), and `message` is written from it. The app and
  `spelaiondb mcp` take their
  engines from `Engines::builtin_with(store)`; neither downloads. The installers carry the
  pinned builds as their release archives, never the programs (ADR-057: a signed macOS app and
  an AppImage change the programs inside): `builtin_with` first installs into the store each
  pinned archive found in the installer's resources (`plugins::bundled_folder`,
  `PluginStore::install_bundled`), with the store's checks. Any change to the three needs
  tests that try to get around it (`crates/spelaion-test-plugin/tests/catalogue.rs`, which signs
  its own catalogues with a key of the test).
  The catalogue is written, never edited: `Catalogue::next` gives the text that follows the
  published one from the pins, and **only adds** (a published version never changes, a
  withdrawn build stays withdrawn and is never pinned again, the serial is the next one).
  `plugins.toml` withdraws a build with a `[[withdrawn]]` entry and its reason; it cannot be the
  pinned build. `spelaion-write-catalogue` (in `crates/spelaion-plugin-fetch`, never shipped) is
  that function as a program for the publishing workflow: it must be told which catalogue is
  published (its one signed file, checked with the key compiled in) or `--first`, writes
  nothing when nothing is new, and signs nothing. `--check` is the last step before publishing:
  the signed file must be accepted with the key compiled in and hold the text written.
  `.github/workflows/plugins-catalogue.yml` runs it on `dev` when `plugins.toml` changes (or by
  hand), signs with minisign in the `plugins-catalogue` environment and publishes the release
  `plugins-catalogue`'s one asset (never the latest release, which the updater reads).
  `plugins/fetch.rs` brings the catalogue and an archive, and the core still has no HTTP
  client: the adapter gives a `Transport` that only moves bytes. No function there takes an
  address: the catalogue's is a constant and an archive's is the one the core writes for its
  entry. HTTPS where it starts and where it ends, a catalogue bounded and an archive of exactly
  its entry's size, a stalled download given up on, the file removed whatever happens, and what
  arrives goes through the same checks as a file the user picked. The catalogue is read only
  when `updates_allowed` (the user's setting; `SPELAION_NO_UPDATES` can only switch it off); an
  archive only on the user's click. Tests with a made-up network in the same `catalogue.rs`.
  `crates/spelaion-plugin-fetch` (`spelaion-fetch-plugins`, never shipped) is how the pinned
  builds get here, for CI, the release and a developer: it downloads each pinned release from
  its plugin's repository and lets a program into the folder it is given only if the archive
  has the pinned size and SHA-256, holds the program at its top and that program has the
  pinned SHA-256; then it prints the `SPELAION_DEV_PLUGIN_<ENGINE>` lines that send the tests
  through them. No secret, and no new dependency (`curl` and `tar`). Any change there needs
  tests that try to get around it (`tests/fetch.rs`).
  On Windows a plugin's program carries the Visual C++ runtime inside (SDB-803): its repository's
  `.cargo/config.toml` builds it with `+crt-static`, which also reaches C and C++ code (DuckDB),
  and its `tests/windows_runtime.rs` checks the program. Here `tests/windows_runtime.rs` of
  `spelaion-plugin-fetch` checks every pinned program in CI's Windows job: a pin that moves to a
  build that needs the Redistributable fails. Its `BEFORE` list holds the builds released earlier;
  moving a pin takes its line out, and nothing is added.
  Until an engine's driver moves to its own repository, its crate here also builds its plugin
  program (`src/bin/spelaion-plugin-<engine>.rs`; MySQL's serves MariaDB too), and
  `scripts/measure-plugins.sh` measures ADR-041's gate (a million-row result and a million-row
  import, in process and through each plugin: at most 15 % longer), and
  `scripts/test-through-plugins.sh` runs any `cargo test` with every engine through those
  programs: a change to the protocol's three crates or to a driver is tested both ways. A
  database on another machine (SQLite over SSH, ADR-018) never goes through a plugin: the core
  keeps the driver compiled in for it (`ThroughPlugin` in `open.rs`).
- **Other people's plugins** (ADR-041 point 5, ADR-055 point 5, SDB-154; the authors' guide is
  `docs/plugin-authors.md`, its example `examples/plugins/acme-memo`, in C#). Every rule is in
  `crates/spelaion-core/src/plugins/external.rs` (`TheirPlugins`, the store's `theirs/` folder,
  apart from `ours/` and never named by a catalogue):
  - **Added only on the user's yes to a dialog.** `inspect_file` / `inspect_address` bring the
    archive to `theirs/.pending/<sha256>.tar.gz` and read it without unpacking or running
    anything (the manifest in memory, every member hashed); what they return (`Pending`) is the
    dialog. `add` is given back the archive's SHA-256 the dialog showed and reads the archive
    again: a different file is `Swapped` and nothing is added. Only then is the program
    unpacked, and its SHA-256 written to `pin.toml`.
  - **The address**: `inspect_address` is the only function that takes one, and the app's only
    caller is `plugins_inspect_address`, from the Plugins page's field (`TheirPlugins.tsx`;
    `scripts/plugin-commands.test.mjs` checks both). HTTPS only (`check_address`: no user or
    password, an ASCII host), every redirect too (`fetch::download` returns where the bytes
    came from), bounded by `MAX_ARCHIVE_BYTES`; it is the archive, or that plugin's release
    manifest naming an archive per platform with its size and SHA-256 (one step). The address
    is kept in `pin.toml` to be shown and nothing reads it back to fetch.
  - **The manifest** (`spelaion-plugin.toml`, `Manifest::parse`, unknown fields refused): its
    name and engine never pass for ours (`spelaion_config::check_external_engine`, one rule for
    the manifest and the connection file), its dialect is one of the core's or none, and it is
    read through `spelaion_dialect::ExternalDialect`: that dialect's splitter under the name
    `external`, which no barrier, server family or SQL of the core answers to. One plugin per
    engine; the same name replaces the old one after the dialog.
  - **Pinned**: `Engines::with_their_plugins` starts each with `plugins::their_plugin` (the
    host's `with_check` against the pin, every start) and `Plugin::with_attribution`, which puts
    the plugin's name, version and author and "not part of SpelaionDB" before every error the
    host gives for it (`spelaion_plugin_host::attribute`). A changed program is
    `ExternalState::Changed`: its engine only says so until `trust_again` is given the hash the
    dialog showed.
  - **Connections** name the engine, never the plugin: `engine = "external"` with
    `external_engine` (`Engine::External`: no read barrier, so no read-only mode and
    `AgentView::EngineWithoutBarrier`). `Engines::driver_for` and `dialect_for` are how a
    connection's driver and dialect are found; one whose engine no added plugin serves is
    `OpenError::ExternalEngineMissing` and stops there. `spelaiondb mcp` uses
    `Engines::builtin_for_agents`, which never has them. The connection test's diagnostics say
    whose plugin it is (`Engines::engine_note`).
  - Tests that try to get around each rule: `crates/spelaion-test-plugin/tests/theirs.rs` (the
    C# example too, with `SPELAION_TEST_ACME_MEMO` set to the archive its `build.ps1` packs),
    `crates/spelaion-config/tests/external_engines.rs`, the MCP's
    `an_engine_of_someone_elses_plugin_gets_nothing_from_agents`, and `tests/protocol.rs`'s
    attribution test. Any change to `external.rs` needs its test there.
