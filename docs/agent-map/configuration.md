# Configuration

- `crates/spelaion-config`: TOML files from `.spelaion/` and the personal directory,
  variables, secret references and repository trust (ADR-009; `trust.rs` pins each repository
  connection and tunnel as trusted, and the resolver refuses one that changed, ADR-022: any
  change there needs tests that try to get around it). Every change to the trust store goes
  through `TrustStore::update`, one at a time, so none saves over another it did not see
  (`tests/trust_updates.rs`); `TrustStore::load` is for reading. `programs.rs` lists what a
  repository's connection and tunnel files can start, for the first trust question (ADR-076
  point 7, SDB-507): from the loaded files as written, never resolved (no variable, secret,
  program or path), texts through `load::shown_text`, and files that did not load in `unread`
  so the list is never read as empty. A new key that starts or names a program is added there and to `tests/repository_programs.rs`. If you change `model.rs`,
  regenerate the schema: `SPELAION_UPDATE_SCHEMA=1 cargo test -p spelaion-config`.
  The schemas also write `docs/reference/configuration.md` (SDB-688, `spelaion_config::reference`;
  `tests/configuration_page.rs` fails when it differs): after changing a key or its doc comment, run
  `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-config configuration_page` and commit the page. A
  key's doc comment is its description there, so write it for the person editing the file.
  A connection's identity is `identity.rs`'s `ConnectionKey` (ADR-075, SDB-495): its folder
  (the canonical root, none for a personal connection; `new` refuses a mismatch) and its
  `ConnectionId`, whose text form is `ConnectionId::parse` / `Display` and never holds a folder.
  The store's keys (`store_scope`, `folder_scope`, `repository_scope`) and the connection's
  keychain name (`keychain_account`, behind `accounts::connection_account`) come from it: never
  build one from `workspace_root` by hand. Never put a database in it (ADR-074).
  A named reference `keychain:<name>` reads `accounts::named_account` (ADR-111, SDB-569): the
  raw name in a personal file, `repo:<canonical root>//<name>` in a repository's (a profile's by
  the folder it comes from), and a name starting with `~/`, `repo:`, `key:`, `ssh~/` or
  `ssh-repo:` (`accounts::app_named_prefix`, which the encrypted transfer's
  `names_another_entry` also uses) refused in every layer. `Resolver::password` is the one
  reader and its `Prompt::save_to` is the scoped name, so "Remember" writes what the next read
  finds; never read a named entry anywhere else. A change there needs tests in `tests/config.rs`
  that try to read another repository's, a personal and a key's entry.
  Every repository entry name is `repo:<canonical root>//<own part>` (`identity::keychain_prefix`,
  ADR-113, SDB-669): the `//` keeps a repository nested in another's folder from sharing names
  with it. The old `repo:<root>/…` name is read only through `accounts::legacy_account`, which
  refuses one that another folder (on disk with `.spelaion/`/`.spelunk/`, or in the trust store)
  could have written; so an item's own entry is read with `secrets::read_own` (which moves an
  old one to its name), deleted with `forget_own` and checked with `is_stored_own`, never with
  `keychain_get`, `forget` or `is_stored` on its name alone. A change there needs tests in
  `tests/nested_repositories.rs` (two nested repositories, both ways, new and old names).
  A connection of an engine served by someone else's plugin (ADR-055, point 5) is `engine =
  "external"` with `external_engine`, the engine's name and never the plugin's (no file, address
  or hash): `check_external_engine` is its one rule (never one of ours, nothing starting with
  `spelaion`), shared with the plugin's manifest, and `read_only` is refused on it
  (`tests/external_engines.rs`, which also tries files that name a plugin or an address).
  `draft.rs` turns the add/edit connection form into a validated file (secrets go to the
  keychain, never to the file); editing touches only the changed keys with `toml_edit`.
  Whether a name is taken is `connection_name_taken` (ADR-116), one rule for the form's check
  as it is typed (`connection_name_check`), `add_connection`, an `update_connection` that
  changes the name, and paste's next free name: in the layer and folder it is saved in,
  another connection's file stem or another connection's name with the same `slug`, or a file
  there that did not load; the edited connection never collides with itself. An edit's check
  is `edited_connection_name_taken`: a name the edit keeps (`keeps_name`, the comparison
  `update_connection` makes) is free, so the form never disables Save on connections whose
  names already clash and the user did not rename. Saving's refusal says
  "already exists", which the import's next-name loop relies on (`connection_import.rs`).
  Tests: `tests/connection_names.rs`.
  Every password written to the keychain goes through `secrets::store`, which reads it back
  (a store that answers `Ok` and keeps nothing is an error); never call `keychain_set` directly.
  `SecretBackend::keychain_state` says what the keychain does with a saved password
  (`KeychainState`: missing, only in memory, kept). On Linux it is only in memory when the Secret
  Service's `default` alias is gnome-keyring's `session` collection (SDB-228), read without
  unlocking anything; the page's `KeychainNote` says so wherever saving is offered. Its test,
  `tests/linux_keyring.rs`, starts a gnome-keyring in a D-Bus session of its own, `#[ignore]`d
  and run by name in `ci.yml`'s Linux job. The smoke's keychain says it while a file with its name
  plus `.in-memory` exists.
  An entry of the service before ADR-023 (`migrate.rs`) is copied when it is read and stays there,
  so a delete takes both (SDB-844): whatever `keychain_get` reads, `keychain_delete` deletes.
  The old one goes first, and if it stays so does today's, or the next read would give an older password.
  What is saved under the name of an item with no file was another's: a connection, a hop or a proxy
  that starts using the keychain with no password typed forgets it (SDB-847).
  Saving a network profile can fail at any use of the keychain (SDB-858, `tunnel_draft.rs`): it
  forgets everything that is not of the same server first, saves what was typed afterwards, and on
  an error takes that back before the file goes back. If it cannot, the file keeps the new servers
  and the error says so, so whoever calls `update_tunnel` reads the configuration again also after
  an error. A new step goes through the test that fails at each use of the keychain in turn.
  `test_keychain.rs` is a keychain in a plain JSON file for the Windows smoke (SDB-538), installed
  as `keyring-core`'s default store through `secrets::choose_store`, so `SystemBackend` runs as in
  a release. `use_test_keychain` and `choose_store` exist only with the `test-keychain` feature,
  which only `spelaion-desktop`'s `e2e` turns on (its `e2e_keychain.rs` reads
  `SPELAION_E2E_KEYCHAIN`); `apps/desktop/scripts/e2e-feature.test.mjs` checks the gates, the
  manifests and the workflows. Keep it that way: nothing a release reads may choose it.
  The real keychain is tested by the two `#[ignore]`d `system_keychain_…` tests of
  `tests/config.rs`, which `ci.yml`'s Windows job runs by name in a step of its own (SDB-715) that
  fails unless both passed: rename or add one there too. A test that writes it takes its entry
  through `SystemEntry` (a name no other run has, refused if the keychain already holds it,
  deleted on drop, so also when an assertion fails).
  A secret's command (`cmd:`, so the cloud token presets too, and `op read` for `op://`) has
  a time limit, `secrets::SECRET_COMMAND_LIMIT`, 30 seconds (SDB-510): past it, the program and
  every process it started are killed (its process group on Unix, a job object on Windows,
  through spelaion-ssh's `ProcessTree::spawn_sync` and `stop_sync`, `OnDrop::Leave`: a command
  that finishes leaves what it started; no copy of its own, SDB-660; it is not reaped until both
  outputs were read, so its id is still its own when it is stopped, SDB-814) and
  resolving fails with `ResolveError::SecretProviderTimedOut`, which like `SecretProvider` names
  only the kind of provider, and says that it was stopped only when it was (SDB-818). Standard output is the secret: never in an error, also when it ran
  out of time, and the outputs are read on threads of their own so a process that holds a pipe
  open cannot stretch the wait. `SystemBackendWithLimit` takes another limit: only tests set one
  (the MCP server's `ServerOptions::secret_command_limit`); a test never waits 30 seconds.
  A Google access token from an `env:`, `op://` or `cmd:` reference is read again while its
  session is open (ADR-095, point 4): the resolver puts a `PasswordRenewal` (`renewal.rs`) in
  `ResolvedConnection::password_renewal`, only for Google's own Firestore and only when the
  backend can be kept (`SecretBackend::for_renewal`: the system's backends can, test fakes
  default to `None`). Each `resolve_again` re-reads the connection's file and, for a
  repository's, the trust store from disk first: a changed file (any field but `name`), a
  revoked trust or a change waiting for review is `RenewalError::Stopped`, and the command is
  never run again for that session; a failed provider is `Failed`, tried again. Keychain and
  `prompt` passwords get no renewal. Its errors and `Debug` never hold the reference's text or
  output (`tests/password_renewal.rs`).
  A connection's `description` is the user's free text (the explorer's tooltip, and what
  `list_connections` tells agents a database is for) and its `tags` are short labels the
  explorer filters connections by (`normalize_tags` in `draft.rs`): both bounded and without
  hidden characters (`load.rs`), and like every key part of what a trusted repository pins.
  `definition.rs` (SDB-426) is what a connection's session is opened from, without secrets
  (its file, its network profile, `user.toml`, the connection types, the repository and its
  trust, and for a connection through a network profile that is not Kubernetes, the team's
  `known_hosts` its tunnel is checked against, SDB-527), compared before a session is made from another one; nothing secret is read for it.
  With several folders open, `Config::connection_definition_open` (each open folder's `Config`
  and whether it is trusted) makes a personal connection's definition cover what it reads of
  every folder (its trust, its types, its `known_hosts`, and the profile it names wherever it
  comes from), so a change in any of them stops its sessions being reused (SDB-526); a folder's
  connection's, and every one with one folder open, is `connection_definition`'s. It and the
  resolver find the folders and the profile in one place, `folders.rs`: never look them up
  twice.
  Poolers and bastions (SDB-396): a PostgreSQL connection's `pooler` (`session` or
  `transaction`), MySQL's and MariaDB's `cleartext_password` and the `databases` a MySQL,
  MariaDB or SQL Server connection shows load only on those engines (`load.rs`); a pooler in
  transaction mode refuses `[session]` and `read_only`, which would hold for one transaction.
  The first two reach the driver only as `ConnectParams::options` (`engine_options.rs`), so an
  older plugin that speaks protocol 1.0 refuses the connection instead of ignoring them.
  On PostgreSQL `databases` means something else (ADR-074, SDB-491): the other databases of
  its server the connection opens, its own `database` always included; `all_databases = true`
  (PostgreSQL only) opens every database the server lists. Without either it is its own
  database alone, as before, and neither key is written. `load.rs` refuses both together,
  `all_databases` on another engine, and either behind a `pooler`. The resolved connection
  carries the choice as `OtherDatabases` (`None`, `Named`, `All`; always `None` off
  PostgreSQL), which is what the core reads; `databases` keeps feeding `shown.rs`. On
  PostgreSQL the form's names are case-sensitive, changing the engine keeps `databases` only
  between engines where it means the same, a paste or a copy leaves both keys out (they widen
  what opens), and an import never turns `all_databases` on (DBeaver's "Show all databases"
  is listed as not imported). Trust pins both like every field (`tests/postgres_databases.rs`).
  SQL Server opens other databases too (ADR-094, SDB-554): `Engine::opens_other_databases`
  is PostgreSQL and SQL Server, and SQL Server also `chooses_databases`, so its `databases` is
  both what opens and what the picker shows (the same names an existing file showed), matched
  without regard to case (`Engine::database_names_ignore_case`). Without either key a SQL
  Server connection is as before (`OtherDatabases::None`, the picker's `USE`). Because its
  list also narrows the picker, a copy or a paste keeps SQL Server's `databases`
  (`Engine::databases_only_widen` is PostgreSQL's alone) and leaves `all_databases` out; an
  engine change keeps `databases` only between engines with the same pair of answers and never
  keeps `all_databases`; DBeaver's SQL Server connections, which list every database unless
  `show-all-databases-azure` is false, get the "Show all databases" line
  (`dbeaver::sqlserver_databases`). Tests: `tests/sqlserver_databases.rs`.
  `tunnel_draft.rs` does the same for SSH tunnels (hops matched by position; a stored hop
  password is forgotten when that hop points to another server).
  Every file the configuration writes goes through `atomic_file` (temporary file + rename, the
  old mode kept, a symbolic link stays a link; new files owner-only in the personal folder and
  the umask's in the repository, `edit::new_file_mode`); never `std::fs::write` over a user's file.
  The core's exports (audit, history, plans, data files) stream through its `AtomicWriter`
  (a uniquely named temporary file, the same guarantees).
  The settings file's share of the personal configuration (SDB-31) is `settings_files.rs`:
  `user.toml` and the personal `connection-types.toml` travel as their text, are read with the
  same checks as when they load, and an import only adds (variables set, the port range, masked
  columns added, a connection type added only when none of that id is defined here), so it never
  loosens a safeguard; it writes through the Settings writers and puts the files back when a
  later step of the import fails.
  Moving personal connections between computers (ADR-088) is two files, both in CODEOWNERS:
  `connections_file.rs` seals and opens the format (Argon2id and AES-256-GCM, the header as
  associated data, the cost bounded before anything is derived; a wrong password and a changed
  file are one error) and `connection_transfer.rs` gathers the export (personal connections, the
  personal profiles they name, the keychain values their files name) and writes the import: every
  item checked as a file on disk first, nothing that runs a program (`cmd:`, `sqlite3`, a hop
  `command`, an `aws` or `kubectl` path), never a password this computer already keeps (a
  `keychain:<name>` only with its value in the file and no other value here; an item's own entry
  the file does not carry is cleared), each item's secrets through `secrets::store` and then
  its file, the keychain put back when a step fails. A connection is written, answered and its
  entry named by the id it loads under here (`id_on_disk`, SDB-722): where the disk ignores case,
  the folder and file that are here keep their names; new ones keep the file's, never slugs.
  Any change there needs tests that try to get
  around it (`tests/connection_transfer.rs` and the format's own tests). Argon2 and blake2 build
  optimized in dev (the workspace's `Cargo.toml`): unoptimized, one key takes minutes.
  Importing connections from other clients (ADR-039): `import.rs` is the flow every client
  shares (the `ImportedConnection` model, drafts, duplicates found by name or by the database
  they reach, replace in place, target folder, what was not mapped, passwords read from another
  app's keychain only on import); a client is a reader that returns `ImportedConnection`s.
  A client's startup SQL goes into `ImportedConnection::session` (SDB-104, ADR-037; TablePlus's
  bootstrap commands first, a shell script never): the desktop's scan and import pass every
  imported connection through the core's `vet_imported_setup` before it is shown or saved
  (where the read-only barrier applies, what could write is taken out and listed in
  `unmapped`), and the saved file goes through the form's own setup check. DBeaver's bootstrap
  (SDB-99, `dbeaver.rs`'s `session_of`): its queries and "ignore errors", its default schema
  (its default catalog only on MySQL and MariaDB, where it is the database `USE` picks) and its
  JDBC isolation level where `IsolationLevel::available_on` allows it; the rest is listed. The
  import's report marks the connections that brought setup statements.
  On Linux a reader's default search also looks in the client's Flatpak and Snap folders
  (`linux_dirs.rs`; native first, each package path citing the manifest it was checked against);
  HeidiSQL's registry only exists on Windows (`heidisql_has_registry`), elsewhere its import
  starts by choosing an exported file. `import_sources.rs` (SDB-446) decides where each client
  is read from (`ImportPlaces::this_system`: the `SPELAION_<CLIENT>_DIR` overrides the smoke test
  sets, `SPELAION_HEIDISQL_REGISTRY=off`, else the client's own place), reads it
  (`read_import`, which the desktop's scan and import call) and gives the import's list its
  state per client (`import_source`: found with a count, not found, needs a file, encrypted,
  failed). The list reads no saved password (`SavedSecrets::Skip`: DBeaver's credentials,
  HeidiSQL's passwords and Beekeeper's key are not opened; `tests/import_sources.rs`); a new
  reader that reads saved secrets takes `SavedSecrets` too. `tests/reader_properties.rs` (SDB-156) changes each
  client's real files at random (and Beekeeper's database values) and checks that no reader,
  nor `paste_connection`, panics; a new reader gets a property there.
  `dbeaver.rs` reads DBeaver's connections and saved credentials (passwords only as `Secret`,
  to the keychain; its connection types map to the closest built-in type). Its shell commands
  (`configuration.events`, `shell_commands`) are only listed in `unmapped`: each enabled one with
  its event and its text (bounded, hidden characters escaped), "a command (it seems to hold a
  password)" where `check::password_in_command` says so, a malformed entry as such; never run,
  never kept (ADR-039 point 4, ADR-076 point 2). Tested against a hand-written
  `tests/fixtures/dbeaver` (`tests/dbeaver.rs`; its README says where the keys come from) and
  the smoke's DBeaver import step. `datagrip.rs` reads
  DataGrip's (and other JetBrains IDEs') XML data sources and SSH configurations, tested against
  files a real DataGrip wrote (`tests/fixtures/datagrip`); `tableplus.rs` reads TablePlus's own
  `Connections.plist` (never its encrypted `.tpmaster` store) and its exported file, encrypted in
  RNCryptor's format with the password the user typed (the export's passwords only as `Secret`;
  the SSH key it carries is never kept), tested against files a real TablePlus wrote
  (`tests/fixtures/tableplus`).
  `workbench.rs` reads MySQL Workbench 8.0's `connections.xml` (groups from `Group/Name`, SSH
  as a one-hop tunnel; passwords only from the macOS keychain on import, never its Windows DPAPI
  vault: the workspace forbids `unsafe`), tested against a file a real Workbench wrote
  (`tests/fixtures/workbench`).
  `pgadmin.rs` reads pgAdmin 4's exported servers JSON (no passwords in it: the preview says they
  are asked) or its own `pgadmin4.db`, opened read-only and never selecting its encrypted password
  columns; a database row is turned into the export's shape so one mapping serves both. Tested
  against files a real pgAdmin wrote (`tests/fixtures/pgadmin`).
  `beekeeper.rs` reads Beekeeper Studio's `app.db` read-only (connections, nested folders);
  its database and SSH passwords are decrypted the way Beekeeper does, with the install's
  `.key` (opened with the key built into Beekeeper), and only ever held as `Secret`s; other
  saved secrets are listed, never decrypted. Tested against tables a real Beekeeper wrote
  (`tests/fixtures/beekeeper`).
  `heidisql.rs` reads HeidiSQL's exported settings file and, on Windows, its registry
  sessions, with one reader for both: the format is untrusted (bounded inputs, malformed
  settings fail closed) and no password reaches an error or the preview.
  ADR-030: `copy.rs` duplicates a connection next to the original (its keychain password copied
  inside the core, a team copy only from a trusted original) and reads pasted clipboard text as
  untrusted input (a personal connection through the form's checks, password always asked, no
  `${env:…}`, nothing that runs a program); `engine_change.rs` maps a connection to another
  engine (kept, changed, dropped, to fill in); `name_pattern.rs` renders the name of new
  connections from the personal pattern. Any change to `copy.rs` needs tests that try to get
  around it.
  `relocate.rs` moves a connection to another folder (its file, its keychain password, and the
  trust pin as it was, so a move never makes a changed or new repository connection usable);
  any change there needs tests that try to get around it (`tests/moves.rs`). It also moves a
  whole folder in one rename, undone if the trust or a password cannot follow, and creates and
  deletes empty folders (SDB-717). A move leaves the folder it empties; deleting a folder refuses
  one that holds any file.
  A folder's move answers, and carries the password, pin and store rows of, every `.toml` in it,
  loaded or not (`folder_connections`, with the loader's own `toml_files`/`id_from_path`). A
  destination that exists keeps its name on disk (`Prod`, `EU West`) and only new parts are made
  slugs (`destination_parts`): never `folder_parts` alone there. A new connection, typed or
  imported, and the check of a name in use find their folder the same way
  (`ConnectionDraft::id`, `connection_name_taken`, SDB-720), so the file, the keychain entry and
  the answer agree. Every identifier a move, a save or an import answers must be one the
  configuration loads afterwards.
  `types.rs` resolves a connection's type (ADR-029): `env` names one by id (built-in `dev`,
  `test`, `prod`/`production`, or one in `.spelaion/connection-types.toml`, honoured only as
  trusted, or in the user's `connection-types.toml`); looks come from the user first, and
  safeguards only add up across layers, so nothing can loosen Production. Any change there
  needs tests that try to get around it (`tests/connection_types.rs`); `types_edit.rs` writes
  the user's types. ADR-098's one exception: the personal file's `waive_confirm_data_changes`
  and `waive_confirm_execution` (a team file with either does not load, `load.rs`'s
  `refuse_team_waivers`) turn those questions off for this user on a type no team defines
  (`ConnectionType::waivers`, `waivable`). The safeguards stay as they were:
  `Resolved::safeguards` is what session setup, tasks, imports, plans and agents read, and only
  the editor's run and table edits read `Resolved::editor_safeguards(config)`, which takes the
  personal file as it is now (`set_personal_waiver` writes one key). ADR-101 adds
  `waive_smart_commit` with the same rules: `Safeguards::without` clears `smart_commit`, and
  the desktop's editor sessions take `editor_safeguards` when they start following their
  transaction (`follow_transactions`, in `lib.rs` and `explorer_databases.rs`), so it applies
  to tabs connected after it changes; a built-in description that says writes wait for Commit
  (`description_without_smart_commit`) changes with it. `check.rs`'s
  `personal_waiver_notes` is what `spelaiondb check` prints after its findings, never failing
  it. Tests: `tests/type_waivers.rs`, and `tests/transactions.rs` in the core.
  ADR-071's `confirm_agent_writes` safeguard asks for a person's approval of agents' writes: it
  adds up like the others, no built-in type has it, and the trust snapshot of team types writes
  it only when on. The decision is not made here: see `agent_access` in
  `mcp-and-cli.md`. The user's own `mcp.approval` and `mcp.approval_wait` are in the store
  (`spelaion-store`, with triggers that refuse other values); a settings import never turns
  `mcp.approval` off. The connection form's "Agents can" is `ConnectionDraft::mcp_writes`, the
  file's `WritePolicy` (`AgentWritesItem` in the app): `deny` takes the key out, `confirm` and
  `allow` write it, and an unchanged choice keeps its line (`draft.rs`; tests:
  `tests/config.rs`'s `the_form_lets_agents_read_write_after_approval_or_write`). The type
  editor ticks and locks `confirm_agent_writes` from `inherited`, as every safeguard
  (`tests/connection_types.rs`'s `a_team_agent_approval_is_shown_on_and_locked_in_the_personal_form`).
  Several folders open (ADR-075, SDB-497): each folder is one `Config`, loaded alone with the
  personal layer; never build a `Config` or a resolver over two repositories. A folder's
  connection sees its own folder and the personal layer: its folder's types, its folder's
  `known_hosts`, its folder's network profiles and then the personal ones, whatever else is
  open. A personal connection sees every open folder, only to tighten, through
  `Resolver::with_open_folders` (the open folders' `Config`s, in the order they were opened):
  its type's safeguards and masked columns add up across every open, trusted folder
  (`ConnectionTypes::load_open`; looks from the user, then the first folder that defines the
  type, then the built-in one), any folder whose types file does not load or changed since it
  was trusted refuses the typed personal connections it touches, every trusted folder's
  `known_hosts` goes with its tunnel as a parsed file (`ResolvedTunnel::known_hosts`). Trust
  review compares the same entries that SSH uses. A removed file needs review when previously
  pinned, even when it held no entries. Unreadable or invalid team files block resolution and
  approval. Trusting the repository with such a file still works and pins nothing of it
  (`pinnable_known_hosts`), so the fixed file is reviewed as new. A network profile it names is a personal one first, else the one open
  folder's that has it (`Resolver::network_profile`), refused, naming the folders, when
  several have it. A tunnel carries the folder whose profile it is (`ResolvedTunnel::folder`).
  Without `with_open_folders`, or with one folder, it is today's resolver. Whoever resolves a saved
  connection to open it gives them: `connect`, `from_source`, a task's run, the form's test and
  `Configuration::resolver` (SDB-876). Those that do not are right: the MCP server serves one folder,
  and trust checks, `remember_password` and a network profile's draft read no connection type. Any change there
  needs tests that try to get around it (`tests/several_folders.rs`).
- User guide (ADR-114): a change to a configuration key, a schema in `schema/` or how repository files are read updates `docs/guide/connections.md` (or its `connections-*.md` pages) or `docs/guide/team.md` in the same pull request; when no page applies, the pull request says why.
