# For AI agents (MCP)

`spelaiondb mcp` lets an AI agent use the connections you choose. SpelaionDB has no assistant of
its own: you bring your agent, and these pages say what it may do.

## What agents may do

- **Only exposed connections.** A connection is visible to agents when it has
  `[mcp] exposed = true` ("Expose to AI agents" in the connection form).
- **Reads by default.** Every read goes through its engine's own read-only barrier. A read-only
  database user is still the safest choice for agents that only read.
- **Writes, only if you choose.** In the connection form, "Agents can" has two settings beyond
  reading:
  - **Write after I approve** (`[mcp] writes = "confirm"`): each write waits for your approval in
    SpelaionDB, and is refused while the app is closed. See
    [Approving agents' writes](mcp-approving-writes.md).
  - **Read and write** (`[mcp] writes = "allow"`): writes run unattended.
- **What a write can be.** `execute_write` runs one statement at a time, in its own transaction:
  data changes, and `CREATE` or `ALTER` of tables, views, indexes, schemas and sequences.
- **Never allowed.** `DROP`, `TRUNCATE`, `DELETE` or `UPDATE` without `WHERE`, procedures,
  permissions, settings, transaction control, and anything that reaches files or other servers.
  A read-only connection never lets agents write.
- **Functions.** A statement may call only the functions on a list. See
  [Functions agents may call](mcp-functions.md).
- **One switch for everything.** Making every agent read-only, whatever each connection allows,
  is a setting in the app; `spelaiondb mcp --read-only` does the same for one server.
- **Engines.** PostgreSQL, MySQL, MariaDB, SQL Server, SQLite and DuckDB, each behind its own
  barrier. For DuckDB, agents never reach files or the network. Oracle has extra conditions,
  below.

Rows come back as JSON or as compact TOON (the `output_format` argument, or your default).
Every tool, its arguments and its answers are in the
[MCP tools reference](../reference/mcp-tools.md), written from the server itself.

## Set up an agent

The app's **MCP server** page (the chip icon above Settings) sets up Claude Desktop, Claude Code,
Codex, Cursor, Windsurf and Antigravity with one click. It shows the change to the client's file
first, keeps a backup, and touches only its own entry.

The installers put the `spelaiondb` command next to the app. Without the app, install the binary
and add it to Claude Code:

```bash
cargo install --path apps/cli
```

```bash
claude mcp add spelaiondb -- spelaiondb mcp
```

An agent's server serves one folder: the one it is started in, or the one given with
`spelaiondb mcp --workspace <folder>`, plus your personal connections. It never serves the other
folders the app has open.

## Oracle

Oracle is served only where the database itself keeps agents from writing:

- Oracle Database 23ai or later;
- a connection user the database keeps read-only (`ALTER USER … READ ONLY`);
- the grants that let that user read the dictionary;
- no database link, and no Java, network access entry or library outside Oracle's own schemas.

A DBA sets these. The statements, and why each matters, are in
[Oracle: read-only mode and AI agents](connections.md#oracle-read-only-mode-and-ai-agents).

SpelaionDB checks them when each session opens, and asks again about links, Java, network
entries and libraries before every agent's read. A session that does not pass is refused, and
the refusal says which answer was wrong. A link created while agents are connected stops their
next read; a user changed while connected needs a reconnect. Agents never write on Oracle,
whatever the connection allows.

## No assistant inside

The app has no chat, makes no call to a model, sends nothing to a model provider and holds no
provider's key. Through the tools your agent can explore the schema, query behind the read-only
barriers and read a query's estimated plan with `explain_query`. With `structured: true`
(PostgreSQL, MySQL, MariaDB, SQL Server, SQLite and DuckDB) it gets the same tree, metrics and
findings as the app's plan viewer. Those findings, such as a large sequential scan or a sort that
spills to disk, are rules the app computes itself, with no model. What your agent reads through
the tools goes wherever your agent sends it.

The reasons are in [the decision record](../adr/0073-no-built-in-ai-assistant.md).

## In this section

| Page | What it covers |
| --- | --- |
| [Approving agents' writes](mcp-approving-writes.md) | How a write waits for you, the approval dialog and its settings |
| [Functions agents may call](mcp-functions.md) | The rule, and how a connection adds functions |
| [Function lists by engine](mcp-function-lists.md) | What each engine's list holds and leaves off |
| [Refusals and failures](mcp-refusals.md) | The code in every refusal, and what each means |
| [Activity log](mcp-activity.md) | Every call, run or refused, and how to read it |
| [Prompts](mcp-prompts.md) | The three prompts and the clients that show them |
