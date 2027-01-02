# User guide

How to use SpelaionDB, one page per part of the app.

| Page | What it covers |
| --- | --- |
| [Tutorial: a database behind SSH bastions](tutorial-bastions.md) | From installing SpelaionDB to a connection your team shares through git, step by step |
| [Adding connections](connections.md) | The connection form, passwords, AI agent access, SQLite, DuckDB and CSV files, several databases of one server |
| [SSH tunnels, proxies, Kubernetes and AWS SSM](connections-tunnels.md) | Reaching a database that is not directly open to you |
| [Importing from other clients](connections-import.md) | Bringing in connections from DBeaver, DataGrip, TablePlus and others |
| [Firebird, OrientDB, Couchbase, SurrealDB and Harper](connections-http-engines.md) | Setup, query language and limits of each |
| [MongoDB Atlas, Firestore and CouchDB](connections-document-stores.md) | DNS seeds, Google credentials, the query forms |
| [Connections read as standard SQL](connections-standard-sql.md) | Flight SQL, GizmoSQL, InfluxDB 3, H2 and HSQLDB: what is read, what is not offered |
| [Oracle: read-only mode and AI agents](connections-oracle.md) | What a DBA must set up before agents can read an Oracle database |
| [Sharing connections with a team](team.md) | Connections as files in git, `${user.…}` variables, passwordless logins, rules for AI agents, several repositories |
| [Trusting a repository and keeping its passwords](team-trust.md) | The trust dialog, reviewing changes after a pull, per-repository keychain entries |
| [Shared SSH host keys](team-ssh-host-keys.md) | `.spelaion/known_hosts` and post-quantum host keys |
| [Checking the team repository](team-check.md) | `spelaiondb check` in CI and as a git hook |
| [Schema explorer](explorer.md) | The objects it lists, quick filter, refresh, sorting, other databases of a server |
| [Filtering what the explorer shows](explorer-filters.md) | Include and exclude patterns, Hide and Show only |
| [Opening table data and generating SQL](explorer-table-data.md) | The table data tab, generated statements, DDL |
| [Searching names and data](explorer-search.md) | Finding objects and values across connections |
| [ER diagrams](explorer-diagrams.md) | Drawing tables and their relations, arranging and saving a diagram, exporting it, its keys |
| [Editing data in a table](explorer-editing.md) | Changing cells, applying changes, picking values |
| [Running SQL](editor.md) | Running statements and scripts, what happens when one fails, placeholders, shortcuts |
| [Tabs and `.sql` files](editor-tabs-and-files.md) | Managing tabs, opening and saving files, tabs that survive a restart |
| [Variables and included files in scripts](editor-scripts.md) | `@set`, `@echo` and `@include` in a script |
| [Confirmations before risky statements](editor-confirmations.md) | What asks first, turning questions off for yourself, smart commit |
| [Choosing the database of a tab](editor-databases.md) | The database selector on MySQL, MariaDB, SQL Server and PostgreSQL |
| [SQL notebooks](editor-notebooks.md) | Markdown and SQL cells, cells that use each other, the database and schema, variables and parameters, large results |
| [Working with results](results.md) | Selecting, copying, exporting, sorting and filtering the grid, the side panel |
| [Watching the server](server.md) | The process monitor: sessions, locks and who blocks whom, server settings, and table statistics |
| [Saved queries and query history](saved-queries-and-history.md) | Saving SQL under a name, searching what ran |
| [Saved tasks](tasks.md) | Exports, imports, backups and SQL file runs saved with their options, run again from the Tasks view or `spelaiondb task run`, on your own schedule |
| [For AI agents (MCP)](mcp.md) | What agents may do, and how to set one up |
| [Approving agents' writes](mcp-approving-writes.md) | How a write waits for you, the approval dialog and its settings |
| [Functions agents may call](mcp-functions.md) | What each engine allows, and how a connection adds functions |
| [Activity log of AI agents](mcp-activity.md) | Every call, run or refused, and why one was refused |
| [Prompts for AI agents](mcp-prompts.md) | The three prompts and the clients that show them |
| [Settings](settings.md) | Every category of Settings, and automatic updates |

Every command, flag and environment variable of `spelaiondb` is in the [command-line reference](../reference/cli.md), written from the program itself, and the [keyboard shortcuts](../reference/shortcuts.md) are in a page of their own.

The newest features may be described only in the [release notes](../releases/) until their
page here catches up.
