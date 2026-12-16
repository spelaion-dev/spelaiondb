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
| [Approving agents' writes](mcp-approving-writes.md) | How a write waits for you, the approval dialog and its settings |
| [Functions agents may call](mcp-functions.md) | The rule, and how a connection adds functions |
| [Function lists by engine](mcp-function-lists.md) | What each engine's list holds and leaves off |
| [Refusals and failures](mcp-refusals.md) | The code in every refusal, and what each means |
| [Activity log of AI agents](mcp-activity.md) | Every call, run or refused, and how to read it |
| [Prompts for AI agents](mcp-prompts.md) | The three prompts and the clients that show them |
| [Settings](settings.md) | Appearance, language, history, editor and automatic updates |

Every command, flag and environment variable of `spelaiondb` is in the [command-line reference](../reference/cli.md), written from the program itself.

The newest features may be described only in the [release notes](../releases/) until their
page here catches up.
