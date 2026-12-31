# Desktop: windows, connections, folders and the editor

- Split view (SDB-30): the editor area's layout is `useApp`'s `layout`, a `SplitLayout` union
  (`src/splitView.ts`: one tab, or two in panes `first` / `second`, side by side or one above the
  other, with the first pane's share), changed only through its transitions (`split`, `show`,
  `withoutTabs`, `resized`; tested by `scripts/split-view.test.mjs`). The focused pane is
  `activeTab`, nothing else: `setActiveTab` and `addTab` show the tab in the focused pane,
  `closeTabs` ends the split when a pane's tab closes. Each pane is an ordinary `TabPanel` (all
  stay mounted, as before), placed by `data-pane` in the workspace's grid, so a pane has its own
  session, results and connection row and nothing is shared between panes. The commands are
  `view.splitRight`, `view.splitDown`, `view.closeSplit` and `view.focusOtherPane`
  (`splitTab` and friends in `tabActions.ts`); none has default keys. The layout is not kept
  across restarts or a folder switch.
- Windows (SDB-30, ADR-083): every window is built by `build_window` in `lib.rs` (never a
  `WebviewWindowBuilder` elsewhere: WebView2 refuses a second webview with other switches) and
  registered in `src-tauri/src/windows.rs` (`Windows`: what each window shows, where its closing
  stands; its unit tests pin the transitions). The page reads its kind once in `main.tsx`
  (`windowContext.ts`); a results window renders `ResultsWindow.tsx` instead of `App`. A page can
  start again in its window (SDB-791): on macOS wry reloads it when the web view's process ends,
  on Windows the window stays without its page until F5 loads it again, and the whole app's
  failure panel reloads it. `start_page`, the page's first call, takes the old page's sessions out before it
  answers (`end_page` in `lib.rs`; they close behind, since a server may not answer), closes its
  results windows and names the transactions that ends, which `App` says in a banner. Work that
  opens a session from nothing (`connect`) compares `Windows::page` again before it lands; what
  opens one from another session finds that one gone. F5 and Ctrl+R never reload an installed
  app (`reloadKeys.ts`): WebView2 takes both wherever no handler does. The smoke step "the window
  loads its page again" covers it. Each
  window reads its personal preferences once at start (`preferences.ts`, the shortcuts, the
  snippets, the display format, the update check). Every command that saves one, and the
  settings import, ends with `preferences_sync::announce` (`PreferencesChanged`: which kinds
  changed, SDB-533, SDB-535); each window reads those again from the core
  (`preferenceSync.ts`, an exhaustive switch over `PreferenceKind`), and a setting it is still
  saving keeps what it shows (`savedSetting.changedElsewhere`). A new personal preference a
  window keeps gets a `PreferenceKind` and an announce in its setter, or a window opened earlier
  shows the old value and saves it back. The side panel is left out: each window's layout.
  Session
  keys come from `store.ts` (tabs) and `explorerSession` (explorer), both with `sessionPrefix()`:
  never write `meta:…` or `tab-${n}` by hand. A PostgreSQL or SQL Server connection that opens
  several databases (ADR-074, SDB-504, ADR-094) has a database level in the explorer
  (`DatabaseNode` in `Sidebar.tsx`), from `connection_databases` (`explorer_databases.rs`: the
  core's list and each database's owner connection). What hangs under a database rather than
  the connection is `belongsToDatabase` (PostgreSQL's extensions, SQL Server's users and
  roles); the own database's take the connection's account actions (`ownObjectNodes`), another
  database's are plain rows (`DatabaseObjectFolders`), since account actions run on the
  connection's own session. Another database's nodes take `onDatabase(key, name)`
  (`connectionIdentity.ts`) as their identity, so `explorerSession` and `catalogKey` give that
  database its own session and catalog entries through `connectionTag`, while everything keyed
  by the connection (`sameConnection`, filters, commands) ignores it; a tab opened from them
  connects from that session. `connect_database` opens it through the core's
  `open_other_database`; its `DesktopSession` is marked `other_database` (a session made from
  it, after an edit, is refused rather than opened on the own database) and records its
  `explorer_parent`, so `disconnect` of the connection's explorer session closes it too.
  A tab's database (SDB-505) is `Tab.database` (null for the connection's own), set from the
  source in `connectTabFromExplorer` and kept in `open_tabs.database`; every connect of an
  editor tab goes through `openTabSession` (`connect.ts`), which opens its connection then moves
  it to its database with `change_tab_database` (the core's `change_session_database`: refused
  mid-run, then `open_other_database`), or leaves it disconnected, never on another database.
  Every move goes through `moveTabToDatabase`: `connectAgain` means that the file asks for a
  password that was not typed for it, so the tab connects as a new one does (SDB-853).
  A new query on a connection (`newQueryOnConnection`) opens on the last database chosen in a
  tab's picker (SDB-636): the picker (`SessionPickers.tsx`, an editor's or a notebook's) records
  the choice with `remember_tab_database` (its own
  forgets it) into the store's `last_databases`; `last_tab_database` gives it back only while
  the core's `file_opens_database` still says the file opens it, and otherwise forgets it and
  answers `missing` (the tab gets the `databaseMissing` note). The tab connects to its own
  database first and `moveToLastDatabase` moves it; a move that fails leaves it connected on its
  own, with a notice, never disconnected. A tab from a database's row or a restored tab is not
  affected. `last_databases` follows `move_connection_settings` and is forgotten on delete.
  The database, `USE` and schema pickers are one hook, `useSessionPickers` in
  `SessionPickers.tsx`, which `EditorTab` and `NotebookTab` share (SDB-536): its host says when a
  move must wait (`blocked`) and what a move drops (`onMoved`: the results' paging). Its
  `TabDatabases` (`asking`, `none`, `several`) is the core's answer for PostgreSQL
  and SQL Server tabs; the `USE` picker (`usePicker`) shows only on MySQL, MariaDB and a SQL
  Server connection that answers `none`, so a SQL Server connection with other databases never
  offers `USE`, and its session picker shows the database the session is in
  (`tabDatabaseShown`, after a typed `USE`). The smoke's step "explorer: a SQL Server
  connection's databases" covers it against `testing/docker`.
  Bookmarks and table filters carry the database (`BookmarkItem.database`, the filters'
  commands' `database`), empty in the store for the connection's own. What is opened from
  another database acts on it (SDB-506): `openBackup`'s `database` (the row's session, the
  dialog's name), `addDiagramTab`'s `database` (from `sourceDatabase`), the ER diagram and table
  details connect through `openTabSession`, the data search's choices are catalog tags, and
  `PrivilegesDialog` takes the connection's `databases` and reads and writes grants in the
  chosen database's explorer session (`connect_database` is a no-op when it is already open). `DesktopSession::window` is set from the
  calling window in `connect` / `connect_from_session`; `close_window_sessions` closes one
  window's sessions. An event meant for one window is sent with `emit_to` and heard with
  `events.x(getCurrentWebviewWindow()).listen` (a plain `listen` hears every target): SSH
  questions (`AppInteraction::for_window`, the only constructor: `connect` and the tests take
  the calling window, a job the window of its source session's `DesktopSession::window`, SDB-522), `QuitRequested` and
  `LaunchRequested` (main only), `WindowCloseRequested`, `ResultsWindowClosed`. A tab and its
  results window talk through `resultsWindow.ts` (`sendMirror` / `serveRequests` on the tab's
  side, `ownerClient` on the other); a new callback of `Results` is a new `ResultsRequest`
  kind, handled in `EditorTab`'s bridge, whose `switch` ends in a `never` check. Only the main
  window restores and saves tabs, changes folder and checks for updates.
- A connection crosses to and from the page as its identity (ADR-075, SDB-495): every command
  that takes a connection takes a `ConnectionKeyItem` (its folder and its id), never the id's
  text, and reads it only through `connection_in` in `lib.rs`, which refuses a pair whose
  folder is not the connection's (or that names no connection). `ConnectionItem` carries the
  folder; bookmarks carry the identity. In the page the pair is a `ConnectionKey`
  (`src/connectionIdentity.ts`, pure and unit-tested; `connectionKey.ts` adds
  `connectionKey(id)`, the lookup for what still holds a bare id). The explorer, its sessions,
  `explorerActions.ts`, the catalog (`catalogKey`), the completion cache, and the dialogs and
  pickers the explorer opens all hold it: compare two with `sameConnection` (never `===` on
  objects, never `includes` on an array of them), and key text (maps, React keys, a
  `<select>`'s values, session keys) with `connectionTag`, read back only with
  `connectionOfTag`. An effect depends on the tag, not on the object. The explorer's window
  events carry the pair: send them with `schemasRefreshed`, `refreshExplorer` and
  `explorerSessionClosed` (`connect.ts`), never by hand. A tab holds both halves
  (`connectionId` and `connectionFolder`, ADR-075 point 7, SDB-502): read its identity with
  `tabConnection`, compare with `tabOnConnection`, and after an await check it with
  `stillOnConnection`; whatever changes a tab's connection sets both. The tab's connection
  picker's values are tags. The history and saved queries carry the stored `identity`
  (`ConnectionKeyItem::stored`: the store's scope and id) and reopen on that folder's
  connection; `add_connection` returns the new identity. Only a launch and the MCP page still
  look a bare id up with `connectionKey(id)`. The metadata search (`dbSearch.ts`) gets each
  connection as its tag.
- Moving connections and their folders (SDB-717): a connection's id is its file's path, so a move
  changes it, also while it is in use. `src-tauri/src/connection_moves.rs` (`relocate`) moves the
  files, then what names the connection by its id: the store, the saved tasks
  (`task::follow_moved_connections`, SDB-718), the open sessions
  (`OpenConnection::moved_to`; ask `connection_id()` and `resolved_now()`, never `resolved.id`),
  the windows, and sessions that were still opening (`MoveLog`, `AppState.moves`). No session is
  opened, closed or run again. The window that asked applies the moves from the answer and the
  others from `ConnectionsMoved`, exactly once each (`applyMoves`, called by
  `refreshConnections(moves)` in the same step as the new list). In the page,
  `connectionMoveLog.ts` keeps the explorer's session key across a move (`explorerSession` and
  `explorerConnectionOf` go through it), and code that compares a connection after an `await`
  uses `movedSince(mark, key)`. A moved row is a new `ConnectionNode`: `takeResumed` tells it to
  read its tree from the session still open. `explorerFolders.ts` says where a drag may drop;
  the core checks every move again. Tests: `connection-moves.test.mjs`,
  `explorer-folders.test.mjs`, the smoke's "explorer folders" step. The unit test of
  `connection_moves.rs` runs on Linux CI only.
- Open folders (ADR-075, SDB-500): `AppState::folders` (`src-tauri/src/open_folders.rs`) is
  the ordered list of open folders, at most `MAX_FOLDERS` (ten), each with its own `Config`
  (that folder alone with the personal layer) and its canonical root; the same root is never
  open twice. `AppState::config()` is the folder the page shows (the last one opened, or the
  personal layer alone), `open_configs()` every open folder's: a personal connection is
  resolved with `Resolver::with_open_folders` and its definition with
  `connection_definition_open` over them, a folder's connection only ever with its own.
  `reload` loads each folder again on its own and installs it only into the same opening of
  that folder. Each `DesktopSession` records its connection's folder; `close_folder` closes
  that folder's sessions and no other (`open_folders::sessions_of`), personal ones stay.
  Commands: `add_folder` (closes nothing; returns the folder's root), `close_folder`,
  `list_folders` (each with its trust and its own problems; the personal layer's once, as `personal_problems`, split by `Config::problems_of` in
  `spelaion-config`, SDB-530: with several folders the explorer lists them in one banner above
  the groups, with one folder `WorkspaceInfo::problems` still has all), `trust_workspace(root)`
  for any open folder (as opened or its canonical root), `repository_programs(root)` (what that
  folder's files can start, the list `TrustDialog` shows before Trust and waits for; the page
  never builds or filters it, SDB-507). A folder's `root` follows the repository that is there
  when it is read again (`OpenFolders::install`) and stays while there is none, so it is always the
  one that its connections, sessions and tabs name; two folders that turn out to be in one
  repository become one (SDB-837). In the
  page (SDB-502), `folders.ts`'s `addFolder` and `closeFolder` are the only ways folders
  change: from the folder menu, a recent folder, the palette, a launch, an explorer group's
  Close. Both run inside `tabPersistence.ts`'s `whileFoldersChange`, which writes the tabs
  first and sends none until the tabs on screen match the open folders again: adding puts the
  folder's kept tabs back (`restore_tabs_for_workspace(folder)`, each at its kept
  `position`), closing takes its tabs out without letting Ctrl+Shift+T reopen them. They leave the
  screen in the same step that finds nothing written since they were last kept, right before the core
  closes the folder, and `takeTabs` puts them back if it cannot; what is written before that, while
  their sessions end, is kept or asked about again (SDB-840). The core's `WindowTabs` (SDB-827, SDB-829) knows whose kept tabs the window has:
  those `restore_tabs_for_workspace` gave it or `discard_kept_tabs` gave up. `save_tabs` writes
  nothing of any other folder, and answers which of them have new tabs, the only ones that quitting
  or closing such a folder then names (`NotKept`, SDB-830), so a new way of opening a
  folder, or a folder that becomes a repository while it is open (its branch with `.spelaion`
  comes back), loses nothing. `folders_with_unread_tabs` lists them, by root; `folders.ts` asks
  each time the folders were read again (`readTabsOfNewRepositories`) and reads them, but those
  the person left for later, which wait until the folder is opened again. At the start folders change
  only once the tabs of last time are read (`whileFoldersChange`). While none are sent, there or at
  the start, `keepTabs` waits for the tabs with SQL written since, within the limit of
  `keptInTime`; past it, the question names those only (`onlyNotSent`, SDB-838), and says of each
  whether all of it is lost or its last changes (`neverKept`). A disk that does not answer holds
  neither for more than 10 seconds (SDB-830): `add_folder` reads the folder without the lock
  (`ReadFolder::read_in_time`) and fails, and a tab whose file is there comes back with its kept text,
  as unsaved (`files_now`). Closing
  asks only about that folder's tabs (`confirmLeaving`'s `among`). `confirmLeaving` (quitting,
  installing an update,
  a folder closing, a connection window closing) also lists diagram tabs whose `diagramModified`
  is set, in their own words: diagram tabs are not restored, so their arrangement would be lost
  (SDB-521); closing the tab itself asks through `closeTabs`. The store's `openFolders`
  is refreshed with the connections (`refreshConnections`). The explorer groups by folder only
  with two or more open; a connection's folder-tree keys and drops carry its scope (its
  folder's root, `""` for personal: `scopeOf`, `data-drop-scope`), so it moves only among its
  own folder's folders. `folderNames.ts` (pure, tested) names folders and, where two share a
  name, connections in pickers (`useConnectionName`). `SaveInChoices.tsx` is the folder choice
  of the add and import forms. Adding or closing
  a folder is a switch of `AppState::folder` (SDB-377), so a connection started before lands
  nowhere. The open folders are remembered in `desktop-open-folders.json` and opened again at
  start (a launch that names a folder opens that one); `desktop-last-workspace.txt` is read
  once, to migrate. The unit tests of `open_folders.rs` pin the limit, the roots, the order,
  what is remembered and what a reload may replace. Tabs (SDB-501): the page sends the whole
  window with `save_tabs`, each tab with its connection's folder (`OpenTabItem::folder`), and
  the core keeps each under that folder or the window's key (`tab_scope`, `window_sets`);
  `restore_tabs_for_workspace` restores every open folder's and the window's, in the window's
  order. So a tab on a personal connection, or none, stays across a change of folder, and the
  page never names a folder key itself. History and saved queries list every open folder's
  (`library.rs`'s `open_scopes`), and a query is saved under its tab's connection's folder
  (`save_snippet`). Every command that takes a connection finds it with
  `AppState::connection_config` (SDB-502): the configuration of the open folder its identity
  names (the shown one for a personal connection), then `connection_in`; never
  `connection_in(&state.config())`, which only knows the shown folder. What starts from a session
  reads its own folder (`DesktopSession::folder`) with `session_config`: the explorer's other
  databases, and a session made from another one (`connect_from_session`, decided in
  `from_source`), which is refused once that folder is closed (SDB-846). What
  the local store kept (bookmarks, saved diagrams) finds its connection with `kept_connection`:
  the folder it was kept under among the open ones, never the shown one's connection of the same
  id, and nothing while that folder is closed. Folders of saved queries belong to one open
  folder or to the personal ones (`create_snippet_folder`'s `repository`, asked in the dialog).
  A question turned off in the run dialog is decided on the type of the session's connection
  (`session_type`), and refused when the dialog named another, because the connection was given one
  since (`named_as_opened`); a new connection's Kubernetes tab reads the folder chosen in "Save in" or its
  profile's (`new_kube_config`), and an agent's request has no type badge when its server's folder
  is not open here (`approvals.rs`'s `type_badge`) (SDB-851).
  Another folder may have
  a connection of the same id, so `state.config()` is only for the personal layer (waivers, port
  range, masking, personal connections) and for what the page shows. Where a new or imported
  repository connection goes is `folder_config(repository)` (`add_connection`'s and the
  import's `repository`, the shown folder when none). The add / edit form reads the same folder
  (SDB-529, ADR-075 point 4): `AddConnection.tsx`'s `formFolder` (the edited connection's, the
  one chosen in "Save in", null for a personal one) goes as
  `repository` to `list_tunnels`, `list_connection_types`, `draft_tls_warning`,
  `connection_name_check` and a new connection's `test_connection`, which find it with `form_config` (`folder_config`) and test
  with `resolve_form_draft` (`with_open_folders`, as connecting). A personal connection's
  pickers (`personal: true` to `list_tunnels` and `list_connection_types`, SDB-659) list what
  connecting would use with every open folder: `personal_connection_profiles` (`folders.rs`,
  the resolver's own lookup: personal ones, then each profile exactly one open folder has) and
  `ConnectionTypes::load_open`; never a list of its own. A profile or type the newly
  chosen folder lacks is taken off and named in the form (`DroppedChoice`, `data-dropped`),
  never kept or turned into a label; the Kubernetes trust question and `trusted` are that
  folder's. The profile editor (`TunnelEditor`, `TunnelEditorMode.repository`) and every one of
  its commands (`tunnel_draft`, `test_tunnel`, `add_tunnel`, `update_tunnel`, `delete_tunnel`,
  the key passphrase commands, `KubeEditor::Profile`) take the open folder whose profile it is
  (`TunnelItem::repository`, `NetworkProfileItem::repository`; null: the shown folder) and
  work in `folder_config(repository)`, never `state.config()`, so that folder's trust and
  paths apply (SDB-659); Settings → Network lists every open folder's profiles
  (`network_profile_items`). Tests: `several_folders.rs`'s
  `several_folders_a_new_connection_draft_reads_only_the_folder_it_goes_into` and
  `several_folders_a_personal_connection_is_offered_the_profiles_connecting_would_use`,
  `lib.rs`'s `the_connection_form_reads_the_folder_chosen_in_save_in` and
  `another_open_folders_profiles_are_edited_in_that_folder` (Linux CI only), and the smoke's
  "several folders open" step. `list_connections` lists every open
  folder's connections and the personal ones once (`listed_connections`), each with its own
  folder's types, and a connection's sessions are told apart by folder as well as id. An
  "untrusted" outcome (`ConnectOutcome`, `ConnectionTestOutcome`, `EditorAccessOutcome`) names
  the folder it is about (`root`), which the page trusts: not always the shown one.
- The add / edit form's name (ADR-116, SDB-697): `nameTyped` turns on at the first edit of the
  field (typed, deleted or pasted, never reset), and from then on the pattern
  (`suggest_connection_name`) only sets the placeholder (`nameSuggestion`), never the value, so an
  emptied name stays empty; an edited connection never asks the pattern. A name in use comes
  from the core's `connection_name_check` (debounced, answer `ConnectionNameCheckItem`), kept
  with the inputs it was asked for (`nameCheckKey`) so an answer about an older name is never
  shown; the form never compares names. It shows under the field (`.field-error`, `role="alert"`,
  `aria-invalid` and `aria-describedby` on the input, whose name comes from its label alone
  through `labelId`) and disables Save. Smoke: the "name pattern" step.
- The editor's run reads a script's variables and client commands through the core before
  anything else (ADR-078, SDB-467 and SDB-468): `EditorTab.tsx`'s `withVariables` asks
  `script_variables` which values are missing (`missing_variables`) and then `resolve_script`,
  whose text is what runs and what the guard (`script_risks`, then `check_run`) reads. Both take
  the tab's file (`tab.file.path`, `null` for a console); `script_tree` (`lib.rs`) makes its
  `ScriptTree` from the open folders (`OpenFolders::paths`), and the reading runs on a blocking
  thread because `@include` reads files. Its `@echo` lines and included files' names travel in
  the run's options (`RunOptionsItem::echoes`) and come back as `ScriptEvent::Echo`,
  `ScriptEvent::Included` and `ScriptEvent::SetHoldsSemicolon` (a notice, SDB-668) when the run
  reaches each (`start_script`, through
  `spelaion_core::with_echoes`); the files it read travel as `RunOptionsItem::files`, and
  `start_script` refuses the run with `check_included_files` when one changed after the guard's
  question. The statements' origins stay in the page for the run: the risk dialog and a failed
  statement's message name an included statement's file and line. The page never resolves a
  command, and a command line it sent unresolved is refused by the session (SDB-466). Only the
  editor's runs do this: table data, notebook cells, plans and every other run send no echoes and
  resolve nothing.
- SQL notebooks (ADR-087, SDB-36): a notebook tab is a file tab (`tab.file`, `tab.sql`) with
  `tab.notebook` (`store.ts`): `sql` is the notebook's text as the core writes it from the cells
  (`notebook_text`, `notebook.ts`'s `syncNotebookText`, after each change and before every save),
  so saving, the changed-on-disk check, the unsaved mark, closing's question and kept tabs are
  `sqlFiles.ts`'s and ADR-036's; an opened or restored notebook reads its cells from its text
  (`parse_notebook`) and is not written again until a cell changes. `.md` paths open as notebooks
  (`openFilePath`). `NotebookTab.tsx` runs a cell as the editor runs a script: `expand_notebook_cell`
  (the core's `notebook::values::prepare_cell` with the session's dialect: it answers
  `needsVariables` or `needsParams`, which the page asks in the editor's dialogs and sends back,
  or `ready` with the values written in and the references as CTEs), `script_risks` and the
  confirmation, then `run_notebook_cell` (`notebook.rs`), which is `start_script` with the cell's
  results key (`cell_results_key`) and the editor's first query page (`first_query_page`, ADR-054),
  so `check_run`, the history, the run options and paging are the editor's; never run a cell's
  text any other way. The values live in the tab (`tab.variables`, `tab.params`) and never in
  the file or a kept tab (SDB-536). Load more, Count, Go to row and Load all are
  `queryPaging.ts`, shared with `EditorTab`; a page size or sort change runs the cell's
  prepared SQL again (`paging.sql`) without asking its values again. The database and schema
  pickers are `SessionPickers.tsx`'s (above), shown only for a connected engine that has them.
  Each cell's results are freed with the tab (`close_editor` frees its cells' keys too) or
  when the cell goes (`release_notebook_cell`). Markdown is drawn from `notebook_markdown`'s
  blocks as React text; links and images are never followed or fetched. The HTML export
  (`export_notebook_html`) sends result ids and a shown chart's SVG, never rows. A
  command that acts on an editor tab excludes notebooks (`editorTab` in `commands.ts` and the
  other kind checks); `fileTab` is the editor's or a notebook's.
- The SQL editor's find and replace (SDB-716) is `EditorFind.tsx`: CodeMirror keeps the query, the
  highlights and the commands (`@codemirror/search`), and React draws the panel through a portal
  into one element (`EditorFindPanel.dom`) that is drawn before the panel first opens, because
  CodeMirror reads its `[main-field]` at once and makes its panels again when the language
  changes. "N of M" is counted in `editorFind.ts` (`editor-find.test.mjs`), up to 10,000.
  Typing scrolls to the first match but never selects it: the selection is what Run sends.
- "Go to line" and the error list (SDB-719) are still CodeMirror's own panels, styled in
  `styles.css` (`.cm-goto-line`, `.cm-panel-lint`): only their colors, sizes and place are ours.
  The box floats at the top right, under the find panel when both are open (`--find-space`).
  In the smoke, press `Control+Shift+M` with a capital M: with `m`, CodeMirror reads Ctrl+M.
