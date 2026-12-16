# User guide

How to use SpelaionDB, one page per part of the app.

| Page | What it covers |
| --- | --- |
| [Adding connections](connections.md) | The connection form, passwords, AI agent access, SQLite, DuckDB and CSV files, several databases of one server |
| [SSH tunnels, proxies, Kubernetes and AWS SSM](connections-tunnels.md) | Reaching a database that is not directly open to you |
| [Importing from other clients](connections-import.md) | Bringing in connections from DBeaver, DataGrip, TablePlus and others |
| [Firebird, OrientDB, Couchbase, SurrealDB and Harper](connections-http-engines.md) | Setup, query language and limits of each |
| [MongoDB Atlas, Firestore and CouchDB](connections-document-stores.md) | DNS seeds, Google credentials, the query forms |
| [Connections read as standard SQL](connections-standard-sql.md) | Flight SQL, GizmoSQL, InfluxDB 3, H2 and HSQLDB: what is read, what is not offered |
| [Oracle: read-only mode and AI agents](connections-oracle.md) | What a DBA must set up before agents can read an Oracle database |
| [Sharing connections with a team](team.md) | Connections as files in git, `${user.…}` variables, passwordless logins, several repositories |
| [Trusting a repository and keeping its passwords](team-trust.md) | The trust dialog, reviewing changes after a pull, per-repository keychain entries |
| [Rules for AI agents on team connections](team-agent-rules.md) | Functions agents may call, requiring approval of every agent write |
| [Shared SSH host keys](team-ssh-host-keys.md) | `.spelaion/known_hosts` and post-quantum host keys |
| [Checking the team repository](team-check.md) | `spelaiondb check` in CI and as a git hook |
| [Schema explorer](explorer.md) | The objects it lists, quick filter, refresh, sorting, other databases of a server |
| [Filtering what the explorer shows](explorer-filters.md) | Include and exclude patterns, Hide and Show only |
| [Opening table data and generating SQL](explorer-table-data.md) | The table data tab, generated statements, DDL |
| [Searching names and data](explorer-search.md) | Finding objects and values across connections |
| [Editing data in a table](explorer-editing.md) | Changing cells, applying changes, picking values |
| [Running SQL](editor.md) | Running statements and scripts, what happens when one fails, placeholders |
| [Keyboard shortcuts](editor-shortcuts.md) | Every shortcut of the editor, tabs and results |
| [Tabs and `.sql` files](editor-tabs-and-files.md) | Managing tabs, opening and saving files, tabs that survive a restart |
| [Variables and included files in scripts](editor-scripts.md) | `@set`, `@echo` and `@include` in a script |
| [Confirmations before risky statements](editor-confirmations.md) | What asks first, turning questions off for yourself, smart commit |
| [Choosing the database of a tab](editor-databases.md) | The database selector on MySQL, MariaDB, SQL Server and PostgreSQL |
| [Working with results](results.md) | Selecting, copying, exporting, sorting and filtering the grid, the cell viewer |
| [Watching the server](server.md) | The process monitor: sessions, locks and who blocks whom, server settings, and table statistics |
| [Saved queries and query history](saved-queries-and-history.md) | Saving SQL under a name, searching what ran |
| [Saved tasks](tasks.md) | Exports, imports, backups and SQL file runs saved with their options, run again from the Tasks view or `spelaiondb task run`, on your own schedule |
| [For AI agents (MCP)](mcp.md) | What agents may do through `spelaiondb mcp`, and how to set it up |
| [Approving agents' writes](mcp-approving-writes.md) | How a write waits for you, the approval dialog and its settings |
| [Functions agents may call](mcp-functions.md) | The rule, and how a connection adds functions |
| [Function lists by engine](mcp-function-lists.md) | What each engine's list holds and leaves off |
| [Refusals and failures](mcp-refusals.md) | The code in every refusal, and what each means |
| [Activity log of AI agents](mcp-activity.md) | Every call, run or refused, and how to read it |
| [Prompts for AI agents](mcp-prompts.md) | The three prompts and the clients that show them |
| [Settings](settings.md) | Appearance, language, history, editor and automatic updates |

Every command, flag and environment variable of `spelaiondb` is in the [command-line reference](../reference/cli.md), written from the program itself, and the [keyboard shortcuts](../reference/shortcuts.md) are in a page of their own.

The newest features may be described only in the [release notes](../releases/) until their
page here catches up.
