# SpelaionDB architecture

A summary of how the pieces fit together. The reasons behind each decision are in `docs/adr/`.

```
            ┌──────────────────────┐        ┌─────────────────────┐
            │  Desktop app         │        │  `spelaiondb` CLI   │
            │  Tauri 2 + React     │        │  `spelaiondb mcp`   │◄── agent (stdio)
            └──────────┬───────────┘        └──────────┬──────────┘
                       │ thin adapter                  │ thin adapter
                       ▼                               ▼
            ┌─────────────────────────────────────────────────────┐
            │ spelaion-core  (no Tauri)                           │
            │  sessions · execution · results (Arrow) ·           │
            │  statement classification · permissions · audit     │
            ├──────────────┬───────────────┬──────────────────────┤
            │ spelaion-ssh │ driver-api    │ spelaion-config      │
            │ (russh)      │ + drivers     │ (TOML + secrets)     │
            ├──────────────┴───────────────┴──────────────────────┤
            │ spelaion-store (local SQLite: history, cache,       │
            │ audit, snippets)                                    │
            └─────────────────────────────────────────────────────┘
```

## Key flows

**What identifies a connection (ADR-075)**
A connection is its folder and its id: `spelaion_config::ConnectionKey`, the repository's
canonical root (none for a personal connection) and the `ConnectionId` as it always was
(`prod/orders`, or `~/local`). The id's text never holds a folder, and no folder is parsed out of
it. The local store's keys (`store_scope`: the root's text, or empty) and the keychain's names
(`repo:<root>/<id>/password`, `~/<id>/password`) come from it, unchanged from before it existed,
and every new audit entry records the folder beside the id. A PostgreSQL connection's database
sits beside this identity, never inside it (ADR-074). Every desktop command that takes a
connection takes the pair (`ConnectionKeyItem`) and checks it against the open folders
(`connection_config`, `connection_in`). In the page, the explorer, its sessions (`meta:` and the
pair's tag), the catalog and completion caches, the tabs (`connectionId` and
`connectionFolder`), the history and saved queries (their stored `identity`), and the dialogs
and pickers hold the pair (`connectionIdentity.ts`).

**What a connection sees with several folders open (ADR-075)**
Each folder is one `Config`, loaded alone with the personal layer: no configuration or resolver
ever holds two repositories. A folder's connection sees its own folder and the personal layer.
A personal connection sees every open folder, and only to tighten (`Resolver::with_open_folders`):
its type's safeguards add up across every trusted folder, every folder's `known_hosts` checks
its tunnel (a key any of them pins differently blocks), and a network profile it names is a
personal one, else the one folder's that has it (two refuse it). The tunnel pool never shares a
chain between two folders' profiles, nor between different folders' host keys. With one folder
open this is what it always was.

**Several folders in one window (ADR-075, SDB-500 to SDB-502)**
The desktop holds up to ten open folders (`open_folders.rs`), remembered and opened again at the
next start, each trusted or not as it was. Opening a folder (the folder menu's Add folder…, a
recent folder, the palette or a launch) adds it and closes nothing, so it asks nothing; its kept
tabs come back among the ones on screen (`restore_tabs_for_workspace` with that folder). Closing
one asks what would be lost in its tabs (ADR-031) and closes only its sessions; its tabs are
written under it first and come back when it opens again, while personal connections' sessions
and tabs stay. The page (`folders.ts`) holds tab sending while folders change
(`whileFoldersChange`), so a folder's kept tabs are never written as none. With several open,
the explorer has a group per folder (named after it, with its parent when two names collide),
each with its own "not trusted" banner and configuration problems, and the personal group once;
pickers add the folder to a connection's name where another has the same name
(`folderNames.ts`). Adding or importing a connection asks which open repository folder, or
personal (`add_connection`'s and `ImportTarget`'s `repository`); a pasted one is personal.

**Opening a connection**
1. `spelaion-config` loads `.spelaion/` and the personal directory, and resolves the
   connection (variables, paths, secrets). Repository connections require trusting it.
2. If the password is `prompt` (or the keychain does not have it yet), the UI asks for it.
3. `spelaion-core::open_connection` opens the SSH tunnel if there is one (`spelaion-ssh`), and
   the driver connects to its local end with `connect_addr`, keeping the real host name to
   verify TLS.
4. The tunnel lives as long as the session; closing the connection closes it.

**Running a query from the app**
1. The UI sends `Execute { tab, sql }` to the core.
2. The core splits the SQL according to the dialect and runs it on that tab's connection
   (which goes through the shared SSH tunnel if there is one). With auto-commit off, or when
   smart commit meets the first write, the core opens a transaction first; after every
   statement it asks the driver whether one is open, and tells the tab (ADR-031).
3. Rows arrive streamed, are converted to Arrow batches and stored in the core's result
   store (in memory up to a budget; then on disk).
4. The UI requests windows of rows while scrolling and receives them as binary Arrow IPC.
   Sorting by one or several columns keeps a row permutation in the core, so windows, copies
   and exports all see the same order. A table data tab and a paged query (ADR-054) are
   sorted on the server instead: the core writes the `ORDER BY` and the page is read again.

**Column masking (ADR-051)**
A connection's masking rules (its `[masking]`, the user's `user.toml`, its connection type)
are compiled into the session. Every result the session stores is masked as its batches
arrive: masked columns become `••••••` in the stored batches and their originals are kept
aside, read only to reveal one cell. Windows, sorting, filters, Ctrl+F, the calc panel,
copies and exports never see a value; streaming exports, column statistics, the data search
and agents' reads apply the same rules. Drivers report the table column each result column
reads where the engine can (ADR-052), so an alias stays masked; an expression gets past it,
so masking is not access control.

**Execution plans**
The core's `plan` module owns the normalized tree, metrics, generic findings, bounded document
store and raw/CSV file behavior. The desktop executes a core-prepared request on the selected
session, using the underlying statement for safeguards and transaction intent. CLI file
reads and MCP normalized pages use the same model; adapters never parse an engine's plan.
See [execution plans](execution-plans.md) for metric semantics, capabilities and limits.

**A query from an agent (v0.1)**
1. The agent launches `spelaiondb mcp --profile <profile>`.
2. `spelaiondb mcp` loads the same config and keychain, and only sees the connections with
   `mcp.exposed = true`. It reads the configuration and the trust store again at the start of
   every tool call, so the user's changes apply to a server that is already running.
3. Every `run_query` goes through the classifier, runs in a read-only transaction with
   limits, and is recorded in the audit log.
4. On connections whose user lets agents write, `execute_write` runs one checked write in its
   own transaction, in a session separate from the reads, also audited (ADR-019). Where a
   person approves each write (ADR-071), the barriers run first, then the app is asked over
   its local channel; after an approval every check runs again and the write session opens.
5. A refused or failed call answers its sentence and, as structured content, the core's code
   for it and whether running it again makes sense (`spelaion-core::agent_state`, SDB-374);
   the audit log records the same code.

**The window's Content Security Policy (SDB-127)**
The window shows a lot of text it does not control (cell values, names, comments, server
messages, agents' statements), and any script that ran in it could call every command of the
app. All of it is rendered as text today; the policy is the layer that keeps one future
mistake, or a compromised dependency, from running script there. It is
`apps/desktop/src-tauri/tauri.conf.json`'s `app.security.csp`, which the release build keeps
(`tauri.release.conf.json` is merged over it and does not name it). Tauri adds the nonces and
hashes of its own scripts. Everything starts from `default-src 'self'` (the app's own files),
with `object-src`, `frame-src`, `base-uri` and `form-action` set to `'none'`; only these are
relaxed, each for one thing:

- `script-src 'self'`: no `'unsafe-inline'` and no `'unsafe-eval'`; nothing in the app needs either.
- `style-src 'unsafe-inline'`: CodeMirror writes its themes into `<style>` elements it creates
  (`style-mod`), and components set `style` attributes. CSS cannot run script; it is the one
  inline relaxation.
- `img-src data:`: the cell viewer shows images as `data:` URLs of the types the core recognised
  by their bytes (never SVG), the chart and ER diagram exports draw their SVG through an
  `Image` with a `data:image/svg+xml` URL, and the map's tiles arrive as `data:` images from
  the core, which fetches them (ADR-085). No image comes from the network to the page.
- `connect-src ipc: http://ipc.localhost`: Tauri's commands, `fetch_window`'s binary windows
  included (the custom `ipc:` scheme, or `http://ipc.localhost` on Windows). The app reaches no
  other address from the page: updates, plugins and every database go through the Rust side.

`devCsp` is the same for `tauri dev`, plus what Vite's dev server needs: its inline React
refresh preamble (`script-src 'unsafe-inline'`, development only) and its hot-reload socket
(`connect-src ws://localhost:1420`). Tauri adds a policy only to the files it serves itself, and
in development the window loads Vite's server directly, so `vite.config.ts` reads `devCsp` and
sends it as that server's header. The Windows smoke test fails on any refusal the policy
reports, and checks first that an injected inline script does not run.

**Saved tasks (ADR-089, SDB-33)**
An export, import, dump, restore or `.sql` file run is saved from its dialog as a task: a
checked, versioned document of the core's request types in the personal `state.db`, never a
secret. It runs only when Run is clicked in the Tasks view or `spelaiondb task run NAME` is
started (the user's own scheduler may do that; there is no schedule in SpelaionDB). Both call
`spelaion-core::task::run_task`: it resolves the connection the same way (a personal one with the
folders the task recorded), stops for a yes exactly where the run by hand would ask (the app's
confirmation, or `--yes`), runs it in a session of its own through the same job functions, and
records the run (where it ran, its ending, its redacted log) in the store, so the history shows
runs from both.

**Opening from outside the app (SDB-397)**
`spelaion-desktop [FOLDER] [FILE.sql …] [--connection ID] [--plan FILE]`: the core reads the
words (`spelaion-core`'s `launch.rs`). A folder must exist. A file must be an existing `.sql`
file no bigger than the editor opens, then read like a picked one (ADR-036). A connection is
only selected in the explorer. What is not accepted is said in a banner. Nothing is
connected or run: the files open as tabs without a connection, and a folder is added beside the
open ones, asking nothing since nothing closes, then goes through repository trust (ADR-022,
ADR-075). A connection is looked up in the launched folder, then among the personal ones.

One app runs per personal folder (`instance.rs`). The first listens on a local port and writes
the port and a random token, owner-only, to `desktop-instance.json`. A later launch with the
same personal folder sends its arguments and its folder there with the token, and ends. The
running window opens them as above (a folder is added, as from the folder menu).
Keyed by the personal folder, so a second profile or the smoke test's folder never sends
anything to the user's app. No dependency was added for it. The installers register `.sql`
files (`tauri.conf.json`'s `fileAssociations`); macOS's Finder sends them as an event, read
the same way.

The same port carries a second kind of message (ADR-071, `approval.rs`): `spelaiondb mcp`
asking a person to approve an agent's write. It names its kind (`"approval"`) and a protocol
version, where a handover names neither, and carries what the dialog shows: the statement, the
connection's id, name and type, the workspace, the client's name, the server's audit session
and a deadline. The app answers on that connection, at once `pending` or `busy` (beyond a cap
of five), then approved or denied with the fingerprint of the statement it showed and, on a
denial, a short note; never SQL. Anything else (no file, nobody listening, a wrong token, an
app that does not know the version and answers `no`, a dropped connection) is "nobody to ask",
never a yes; the deadline is "no answer in time". Closing the connection withdraws the request.
The app keeps pending requests in memory only (`Approvals`), and serves each connection on a
thread of its own, so a later launch is never held up behind a request waiting for a person.

**Several windows over one core (SDB-30, ADR-083)**
The app may show more than one window, all in one process over one `AppState`: the main window,
a connection's own window, and a tab's results in a window of their own. The desktop adapter's
registry (`src-tauri/src/windows.rs`) says what each window shows and where its closing stands;
each page asks it (`start_page`) before rendering. Each session records the window whose
page opened it, and a window other than the main one prefixes its session keys with its label,
so keys never collide. A page that starts again in its window (the web view's process ended)
numbers its tabs from the first again, so the same call first closes what the page before left
open (SDB-791). Closing a window closes its own sessions after its own question; closing
the main window quits, after asking each connection window. A results window reads the same
stored results by id; the tab's page sends it what it knows of the run (never a row) and carries
out its requests, so a result is never run or fetched twice.

## Phases
- **Phase 0** (done, 2026-11-02): risk experiments for the conditional decisions; ADR-003,
  ADR-007 and ADR-010 record what they measured.
- **v0.1:** PostgreSQL + SQLite, multi-hop SSH with agent, editor, read-only grid,
  explorer, history, read-only `spelaiondb mcp`.
- **v0.2:** MySQL/MariaDB (in the MCP since ADR-020), result editing,
  export, automatic reconnection, 2FA and certificates, `~/.ssh/config` import.
- **v0.3:** layered config and secret managers, the app serves MCP with confirmed writes,
  automatic updates (prepared and signed, ADR-021; on once releases are public), and
  installer signing.
- **v0.4+:** ERD, plan visualizer, more engines, external drivers and a JDBC bridge.
