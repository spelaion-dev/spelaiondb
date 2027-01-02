# For AI agents (MCP)

`spelaiondb mcp` lets an AI agent, such as Claude, Codex or Cursor, use the connections you
choose. SpelaionDB has no assistant of its own: you bring your agent, and you decide what it may
do on each connection.

## What agents may do

- **Only the connections you expose.** Tick **Expose to AI agents** in the connection form.
- **Read, by default.** Each read goes through its engine's read-only barrier. A read-only
  database user is still the safest choice for an agent that only reads.
- **Write, only if you choose.** **Agents can** in the connection form has three choices:

| Choice | What happens |
| --- | --- |
| **Only read** (default) | Every write is refused. |
| **Write after I approve** | Each write waits until you approve it in SpelaionDB. With the app closed, writes are refused. See [Approving agents' writes](mcp-approving-writes.md). |
| **Read and write** | Writes run without asking. |

- **One statement at a time.** A write is one statement in its own transaction: a data change,
  or creating or altering a table, view, index, schema or sequence.
- **Never allowed:** `DROP`, `TRUNCATE`, `DELETE` or `UPDATE` without `WHERE`, procedures,
  permissions, settings, transaction control, and anything that reaches files or other servers.
  A read-only connection never lets agents write.
- **Only listed functions.** See [Functions agents may call](mcp-functions.md).
- **One switch for everything.** **Every agent is read-only**, in the MCP server page's Security
  tab, wins over every connection; `spelaiondb mcp --read-only` does the same for one server.
- **Every call is recorded** on your computer: see [Activity log of AI agents](mcp-activity.md).

Agents work on the main SQL engines, such as PostgreSQL, MySQL, SQL Server, SQLite, DuckDB and
ClickHouse. [Supported engines](../reference/engines.md) says on which ones they can work
(*Read-only and agents*) and on which they can also write (*Agent writes*). On Oracle they work
only when a DBA has set it up, and never write: see
[Oracle: read-only mode and AI agents](connections-oracle.md).

## Set up an agent

The **MCP server** page (the plug icon above Settings) sets up Claude Desktop, Claude Code,
Codex, Cursor, Windsurf and Antigravity with one click. It shows the change to the client's file
first, keeps a backup and touches only its own entry.

The installers put the `spelaiondb` command next to the app. An app that runs from an AppImage has
none to give, because its folder is gone when it closes: install the `.deb` or `.rpm` package, or
download `spelaiondb` on its own (the `.tar.gz` of the same release) and put it in a folder of your
`PATH`. On macOS, move the app to Applications first. A client that shows **Does not work** was given a command
of that kind: press **Update configuration** or, if there is no other command, **Remove
configuration**.

For another client, give it `spelaiondb mcp` as an MCP server; in Claude Code, for example:

```bash
claude mcp add spelaiondb -- spelaiondb mcp
```

Clients that support prompts also show [three prompts](mcp-prompts.md) as commands.

An agent sees the project folder it is started in (or the one given with
`spelaiondb mcp --workspace <folder>`) and your personal connections, never the other folders
open in the app.

## No assistant inside

The app has no chat, calls no model and holds no provider's key. Your agent can explore the
schema, run queries and read a query's plan, with the same findings as the app's plan viewer,
which the app computes itself. What your agent reads goes wherever your agent sends it.

Results reach the agent as JSON or as TOON, a compact form that costs fewer tokens: choose the
default in the Security tab's **Tool output**.

Every tool an agent can call is in the [MCP tools reference](../reference/mcp-tools.md).

