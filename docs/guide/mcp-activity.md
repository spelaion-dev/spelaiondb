# Activity log of AI agents

Every tool call an agent makes, run or refused, is recorded on your computer. Secrets are masked.

The MCP page's **Activity** tab shows, filters, exports and clears the log. `spelaiondb audit`
does the same from the command line.

## What each call shows

- The kind of call (Read, Write or Catalog), beside how it ended, so a refused write is easy to
  spot.
- The code of a refusal or failure. See [Refusals and failures](mcp-refusals.md).
- For a write that waited for you, how the approval ended ("Approved by you", "Denied by you",
  "Not answered in time"…).
- The database the statement ran in, where the engine has one apart from the connection: for
  MySQL, MariaDB, SQL Server and DuckDB, the database the session was in; for PostgreSQL, the
  connection's database. The exports carry it in a `database` column.
- The folder the call ran for, which the tab filters by. The CSV and JSON exports carry it in a
  `folder` column. Calls on personal connections have no folder.

**Open in editor** puts a call's statement, with its secrets masked, in a new editor tab on its
connection. Nothing runs until you run it.

## Filters

The **Status** filter has **Refused: function not on the list**. It keeps the calls refused
because a function is not on the list, and above them counts, per connection, how many calls of
each function were refused. You can see which functions agents keep asking for before you add
any. The counts follow the other filters (tool, folder, search, session). A function's name is
shown as the agent wrote it. See [Functions agents may call](mcp-functions.md).

## Folders

An agent's server serves one folder and your personal connections. With several folders open,
the page's **Security** tab lists each folder's connections under it, each with what agents can
do there as that folder decides (its trust, its types and its local restriction, kept per
folder), then your personal connections.
