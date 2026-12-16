# User guide

How to use SpelaionDB, one page per part of the app.

| Page | What it covers |
| --- | --- |
| [Adding connections](connections.md) | The connection form, passwords, SSH tunnels, Kubernetes, SQLite and DuckDB files, connections read as standard SQL, importing from other clients |
| [Sharing connections with a team](team.md) | Connections as files in git, repository trust, `${user.…}` variables, shared SSH host keys, `spelaiondb check` |
| [Schema explorer](explorer.md) | Objects by type, filters, generated SQL, table data tabs, searching names and data, and editing data |
| [Running SQL](editor.md) | Running statements and scripts, placeholders, confirmations, keyboard shortcuts, tabs and `.sql` files |
| [Working with results](results.md) | Selecting, copying, exporting, sorting and filtering the grid, the cell viewer |
| [Watching the server](server.md) | The process monitor: sessions, locks and who blocks whom, server settings, and table statistics |
| [Saved queries and query history](saved-queries-and-history.md) | Saving SQL under a name, searching what ran |
| [Saved tasks](tasks.md) | Exports, imports, backups and SQL file runs saved with their options, run again from the Tasks view or `spelaiondb task run`, on your own schedule |
| [For AI agents (MCP)](mcp.md) | What agents may do through `spelaiondb mcp`, and how to set it up |
| [Settings](settings.md) | Appearance, language, history, editor and automatic updates |

Every command, flag and environment variable of `spelaiondb` is in the [command-line reference](../reference/cli.md), written from the program itself.

The newest features may be described only in the [release notes](../releases/) until their
page here catches up.
