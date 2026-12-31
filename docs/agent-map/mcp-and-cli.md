# Mcp and cli

- `crates/spelaion-mcp` + `apps/cli`: `spelaiondb mcp` and utilities (`connections`, `trust`,
  `audit`, `check`: the team repository's CI check, from `spelaion-config::check`, ADR-022;
  `task list|run|history`, ADR-089: `apps/cli/src/task.rs` only prints and maps Ctrl+C to the
  run's cancel, everything else is `spelaion-core::task`; it never asks: `NonInteractive`
  dialogs, `Questions::Refuse`, a yes only from `--yes`; its tests are `apps/cli/tests/task.rs`,
  with PostgreSQL). In `spelaiondb mcp`, stdout is the protocol: no `println!`. Reads and writes
  (`execute_write`, only with `[mcp] writes = "allow"` or `"confirm"`) use separate sessions. What agents may
  do on a connection is `spelaion-core::agent_access` (`write.rs`), from the connection's file
  and `AgentRules`: read and write, write after approval, or read only with its reason. The
  user's read-only mode for every agent (ADR-033, `mcp.read_only` in the store, read on every
  call, failing closed) and the other read-only reasons only take writes away, and win over an
  approval. Approval (ADR-071) is asked by `writes = "confirm"`, the type's
  `confirm_agent_writes` (`type_asks_approval`) or `mcp.approval` (`agents_ask_approval`), the
  last two failing closed. `SpelaionMcp::write` (`lib.rs`) then asks a person (SDB-481):
  `write_gate` says run, ask or refuse; `ask_person` first runs every barrier that needs no
  server (`check_write_before_approval`), so a refused statement never reaches the app, then
  (`estimate_rows`, PostgreSQL and SQL Server only) the core's estimate of the rows it would
  change on the connection's read session (`plan::estimate_write_rows`, ADR-071 point 9's note,
  SDB-638): the request's `estimated_rows`, `None` on any failure or after `ESTIMATE_WAIT` for the
  session and `ESTIMATE_PLAN_TIMEOUT` for the plan, never logged and never a reason not to ask; then
  `approval::ask_approval` over the instance channel, raced against the client's cancel
  (`RequestContext::ct`: dropping the ask withdraws it), waiting at most `mcp.approval_wait`.
  After an approval the call reads the configuration, the trust store and `agent_access` again
  (`begin`), opens the write session only then, and `Session::run_write` takes a
  `WritePermit` that only `permit_write` makes: where approval is asked, only with the
  `WriteApproval` made for that statement (`covers`, byte for byte), so no path skips the
  question. Denied, nobody to ask and no answer in time are `approval_denied`,
  `approval_unavailable` and `approval_timed_out` (`AgentFailure::from_approval`, never
  `retry`); the refusal's sentence is `ApprovalOutcome::refusal` (a denial's note is in it). The
  audit entry records `approval` (`AuditApproval`: `ApprovalOutcome::audit`, or `withdrawn`),
  `approval_asked_ms` and `approval_answered_ms` (when the wait ended); the request carries the
  connection's `engine`, which the app reads the statement's summary with. Its tests,
  `src/tests/approval.rs`, use a real `Approvals` app and a fake one (`fake_app`) that answers
  another statement's fingerprint or closes; any change there keeps the tests that try to get
  around it: a refused statement, another fingerprint, the app closing, read-only mode, hiding
  and `writes = "deny"` while pending, a cancelled call. Every tool call starts by reading the configuration and the trust
  store again (`Snapshot` in `lib.rs`). A configuration with any problem exposes nothing.
  The server compares the core's `ConnectionDefinition` and rechecks trust, including the
  parsed team pins, before retaining a connection's authorization revision. Cached sessions
  and plans belong to that revision. Observed revocation or a changed definition evicts both.
  Plan paging and publication check ownership under the same lock as eviction. A session is
  reused only while it is still live (the core's
  `Liveness`, `open.rs`: its health, its tunnel, its connection, asked by both `Cached::usable`
  and a call that fails); the call that meets a lost session fails and is never
  retried, and the next call opens a new one. Query rows go out as JSON or TOON (`format.rs`); any change there
  keeps every cell quoted so data cannot add rows or fields. The catalog tools' answers
  (`list_objects`, `search_schema`, `describe_table`) are built in `catalog.rs` (SDB-120): their
  lines stop within `format::MAX_RESPONSE` and end with an "N more" line, comments and defaults
  are cut to one line (`format::one_line`), and the structured content is `{"complete",
  "shown", "omitted", "narrow_with"}`, described in `catalog_limit!` (and so in the generated
  `docs/reference/mcp-tools.md`).
  Every refusal and failure answers its sentence unchanged (clients may match on it) and, as
  `structuredContent`, `{"code", "retry"}` (SDB-374). The code and `retry` are decided in the
  core (`agent_state.rs`, `AgentFailure`) from the core's error types, never from text; the
  code enum is `spelaion_store::FailureCode`, kept by the audit (`audit.code`, a migration
  and an insert trigger listing the codes). A new code goes in `FailureCode::WRITTEN`, the
  trigger (in a new migration), `failure_codes!` in `lib.rs` (every tool's description; a test
  checks it) and the codes table of `docs/guide/mcp-activity.md`, in the words of a person who
  reads the activity log, not an agent's author. A failed write never says `retry: true` unless its
  transaction is known to be rolled back. `not_exposed` covers a connection that does not
  exist too, so a code never reveals a hidden one. A missing or refused plugin's engine has a
  driver that only says why (its error is a `DriverError::Connection`), so `plugin_missing` is
  told from `Engines::plugin_unavailable`, not from the error. "Every agent is read-only" is
  `spelaion_core::all_agents_read_only`, asked by the server and by the app's MCP page.
  `explain_query` names the engines `structured=true` works on from the core
  (`plan::agent_plan_engines`: the plan reader's engines that agents see), filled in at start
  in place of `{engines}` in its description and its `structured` argument (SDB-103); a test
  fails if one is missing. Never write engine names there by hand.
  The prompts (ADR-073: `explain_plan`, `find_slow_query`, `table_overview`) live in
  `crates/spelaion-mcp/src/prompts.rs`, one `Kind` variant each; `list_prompts` and
  `get_prompt` in `lib.rs`'s `ServerHandler` only call it, and `get_info` declares the prompts
  capability. A prompt is text only: building one reads no configuration, opens no session and
  writes no audit entry, and it never checks or names a connection (the one in its text is the
  user's argument, so it reveals nothing about hidden ones). Arguments are optional (Cursor may
  not ask for them), go in fenced as data (`fenced_value`: a fence longer than any backtick run
  in the value), and an unknown prompt or argument is `invalid_params` without echoing it. The
  structured-plan engines come from `plan_engine_names` (the core's `agent_plan_engines`). Its
  tests are at the end of `tests.rs`, over the protocol itself (`over_the_protocol`: a duplex
  pipe, no client crate); one checks that the plan fields a prompt names are in
  `explain_query`'s structured answer, so renaming one there fails it. The clients that show
  prompts are listed in `docs/guide/mcp-prompts.md`.
  `spelaion-config::mcp_clients` finds each AI client's file and writes our entry there for the
  app's MCP page (ADR-033): only our entry changes, JSON edited as text at the spans it finds,
  Codex's TOML with `toml_edit`, a backup first, and only the change the user saw (its
  fingerprint); the new file and the backup keep the old file's mode (owner-only when new) and
  a symbolic link stays a link. Tests and the smoke test point it at
  `SPELAION_MCP_CLIENTS_HOME`, never at the user's files; `SPELAION_CLI` names the `spelaiondb` it installs. The installers ship the CLI
  next to the app (`externalBin`, only in `tauri.release.conf.json`). `find_cli` never gives one
  that goes away when the app closes (`$APPDIR`, `is_fleeting`), wherever it finds it, and an entry
  that has one is `InstallState::Fleeting`: `plan_change` replaces its command or, without one to
  give, takes the entry out (SDB-828), as text at its spans (`toml_cut`): the comments above it may
  be about something else. An AppImage's folder counts only in the temporary folder, and `$APPDIR`
  only with `$APPIMAGE`: one that a person took out of its AppImage stays (SDB-832).
  Every MCP tool call goes to the store's append-only `audit` table with its tool, its
  process's session and its connection's folder (`audit.folder`, ADR-075: the canonical root
  of the folder the server serves for a repository connection, none for a personal one or for
  entries from before 0.17; `audit_folder` takes it from the call's snapshot through
  `ConnectionKey`); the app's Activity tab reads it through `spelaion-core::audit`, which masks
  secrets (`redact_secrets`) before anything is shown or exported. Its SQL marker scanner treats
  SQL whitespace (including CRLF/LF between `IDENTIFIED` and `BY`) consistently for history and
  CSV/JSON exports. A resolver failure from a secret provider is a safe core error containing
  only the provider kind; references, commands and helper stderr never enter MCP results or
  audit details. The Activity tab filters by
  folder (`AuditFilter.folder`: `AuditFolder::Folder(root)` or `NoFolder`, a store query) and
  lists the recorded folders (`audit_folders`); both exports end with a `folder` column, then a
  `database` one. A read or write records the database it ran in (`audit.database`, SDB-32):
  `spelaion-core::statement_database` after the statement, inside the same session lock (the
  session's current one on MySQL, MariaDB, SQL Server and DuckDB, read from the driver's
  snapshot without SQL; the connection's own on PostgreSQL; none elsewhere), the same rule the
  query history uses. The tab shows each call's kind from its tool (`audit::action`: read,
  write, catalog), so a refused write reads as one, and opens a read or write's masked statement
  in a new editor tab on its own folder's connection, never run. The
  Security tab's rows come from `spelaion_core::agents_by_folder` (`agent_folders.rs`, SDB-503):
  each open repository folder's connections under it, decided with that folder's trust, types
  and override scope, then the personal ones; `set_mcp_connection_read_only` finds the
  connection's own folder by its key. The server itself never reads the open folders. Clearing (`clear_audit`) is
  the only delete and leaves a record.
  A connection's `[mcp] functions` (ADR-072, SDB-494) is shown on three surfaces, none of
  which adds an entry by itself. The connection form edits it through the draft
  (`ConnectionDraft::mcp_functions`, trimmed and once by `tidy_patterns`, written by
  `update_connection` only when it changed, removed when empty, kept while the connection is not
  exposed); `function_entry_problems` (`spelaion-config`'s `draft.rs`, behind the
  `connection_function_problems` command) gives the form each refused line with
  `FunctionEntry::parse`'s own words, and saving validates again in `validate_connection`. The
  Security tab reads it from `McpAccessItem.functions` (the file as read), read-only for every
  connection. The Activity tab filters by `AuditFilter.code` (`function_not_listed`, the UI's
  `refusal`) and counts per folder, connection and function with
  `QueryHistory::audit_refused_functions`: a store query groups the entries by detail
  (`audit_detail_counts`) and `spelaion-core`'s `refused_functions.rs` reads the function back
  from the refusal text with `AgentFunctionRefusal::NotListed`'s own wording (so a changed
  message changes the reader too; its unit test goes through the read, write and plan texts).
  The name is an agent's text: shown as text, never interpreted.
  The MCP page's header state is `spelaion_core::McpServerState` (`mcp_server_state.rs`,
  ADR-104): not set up, set up in N AI clients' files (`mcp_clients::install_state`,
  `Installed` or `Different`), or the latest recorded call (`audit_sessions(1)`, which a
  clearing's record without a session never is). It never claims the server runs: the app
  does not run it. Its tests are in the module; the smoke step is "the header says what this
  computer proves".
- MCP tools reference (SDB-685): `docs/reference/mcp-tools.md` is written from the tool router (`spelaion_mcp::reference`, names, descriptions, annotations and argument schemas), and `crates/spelaion-mcp/tests/reference.rs` fails when the page differs. After changing a tool, an argument, a doc comment on an argument struct or a description, run `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-mcp --test reference` and commit the page. The text every description ends with (`failure_codes!`, `catalog_limit!`) is printed once, in its own section, and cut out of each tool: a new shared suffix needs the same treatment in `reference.rs`.
- CLI reference (SDB-684): `docs/reference/cli.md` is written from clap's definition (`Cli` and `Command` in `apps/cli/src/lib.rs`, `TaskCommand` in `task.rs`) by `spelaion_cli::reference`; `apps/cli/tests/reference.rs` fails when the page differs. After changing a command, a flag, an environment variable or a doc comment on one, run `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-cli --test reference` and commit the page (`docs/reference/README.md`). A new flag needs a doc comment: it is the page's description.
- User guide (ADR-114): a change to a command, a flag, an environment variable, an MCP tool or what agents may do updates `docs/guide/mcp.md` (or the page that covers it, see `docs/guide/README.md`) in the same pull request; when no page applies, the pull request says why.
