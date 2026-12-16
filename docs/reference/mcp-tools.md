<!-- Generated from the tool router of spelaion-mcp by `spelaion_mcp::reference`. Do not edit by hand: see docs/reference/README.md. -->

# MCP tools reference

What an agent can call on `spelaiondb mcp`. Which connections it can reach, and whether it may write on them, is decided by you; see [For AI agents (MCP)](../guide/mcp.md).

## Failures

Every tool's description ends with:

> On a refusal or failure the result is an error whose structuredContent is {"code", "retry"}: code is one of session_lost, connection_unavailable, not_exposed, not_trusted, read_only, refused_by_guard, function_not_listed, engine_without_barrier, plugin_missing, cancelled, timed_out, statement_failed, invalid_arguments, internal, approval_denied, approval_unavailable, approval_timed_out; retry says whether running the same call again, unchanged, may work. The server never retries.

## Catalog answers

The tools marked *catalog* below end their description with:

> Answers stop within about 60,000 characters and comments are cut to one line. A successful answer's structuredContent is {"complete", "shown", "omitted", "narrow_with"}: when complete is false, the last line says how many entries were left out, and narrow_with (when present) names the argument that asks for the rest.

## Tools

### `describe_table`

Describes a table: columns with types, primary key, indexes and foreign keys.

Kind: read-only; *catalog*.

| Argument | Type | Required | Description |
| --- | --- | --- | --- |
| `connection` | string | yes | The connection's id, as `list_connections` gives it. |
| `schema` | string | yes | The table's schema. |
| `table` | string | yes | The table's name. |

### `execute_write`

Runs ONE write statement (INSERT, UPDATE or DELETE with WHERE, CREATE, ALTER…) in a transaction of its own, on a connection whose user allowed writes (see list_connections). DROP, TRUNCATE, DELETE/UPDATE without WHERE, transaction control and statements that reach other files are refused. On a connection whose access is write_after_approval the call waits, up to a few minutes, for the user to approve this exact statement in SpelaionDB; a denial is final for that statement (its note, if any, is in the refusal), and a corrected statement asks again. Returns the rows affected. A failed write says retry true only when it is known to be rolled back; after session_lost or connection_unavailable it may have been committed: check before writing again.

Kind: can change data.

| Argument | Type | Required | Description |
| --- | --- | --- | --- |
| `connection` | string | yes | The connection's id, as `list_connections` gives it. |
| `sql` | string | yes | A single write statement (INSERT, UPDATE or DELETE with WHERE, CREATE, ALTER…). |

### `explain_query`

Shows an estimated read-query plan, never ANALYZE. Set structured=true on PostgreSQL, SQLite, MySQL, MariaDB, DuckDB, SQL Server or ClickHouse for the same normalized core tree, metrics and findings as the desktop. Responses are complete JSON pages within 60 KB: continue with connection, plan_id=summary.id and offset=page.nextOffset, omitting sql (no re-execution). Release with release=true. By default, preserve the user's JSON/TOON output_format on every engine.

Kind: read-only.

| Argument | Type | Required | Description |
| --- | --- | --- | --- |
| `connection` | string | yes | The connection's id, as `list_connections` gives it. |
| `limit` | integer | no | At most 100 nodes, automatically reduced to fit the complete JSON response budget. |
| `offset` | integer | no | Node offset; use the returned page.nextOffset without re-executing the query. |
| `output_format` | `json` or `toon` | no | Legacy output only; omitted keeps the user's configured JSON/TOON format. |
| `plan_id` | integer | no | Returned summary.id, valid only in this server process and for this connection. |
| `release` | boolean | no | Release a cached plan instead of reading it. |
| `sql` | string | no | One read query for a new plan; omit when paging a cached plan_id. |
| `structured` | boolean | no | Opt in to the normalized plan tree on PostgreSQL, SQLite, MySQL, MariaDB, DuckDB, SQL Server or ClickHouse; omitted keeps the user's JSON/TOON output. |

### `list_connections`

Lists the available database connections (only those exposed to the MCP). Its structuredContent gives each one's state: {"all_agents_read_only", "repository_not_trusted", "connections": [{"id", "engine", "access": "read_write", "write_after_approval" (each execute_write waits for the user to approve it in SpelaionDB) or "read_only", "read_only_because"}]}.

Kind: read-only.

No arguments.

### `list_objects`

Lists schemas, or the tables and views of a schema (with estimated rows).

Kind: read-only; *catalog*.

| Argument | Type | Required | Description |
| --- | --- | --- | --- |
| `connection` | string | yes | The connection's id, as `list_connections` gives it. |
| `filter` | string | no | Filters by name (contains, case-insensitive). |
| `schema` | string | no | Schema. If omitted, the available schemas are listed. |

### `run_query`

Runs a READ-ONLY query (SELECT, WITH … SELECT, VALUES, SHOW) and returns a table. Rows are limited; use WHERE and LIMIT. Any write is rejected.

Kind: read-only.

| Argument | Type | Required | Description |
| --- | --- | --- | --- |
| `connection` | string | yes | The connection's id, as `list_connections` gives it. |
| `sql` | string | yes | A single read statement (SELECT, WITH … SELECT, VALUES, SHOW). |
| `output_format` | `json` or `toon` | no | How the rows come back: `json` (columns and rows as arrays) or `toon` (one header, then one compact line per row). If omitted, the user's default. |

### `search_schema`

Searches tables and views by name or comment across all schemas of a connection.

Kind: read-only; *catalog*.

| Argument | Type | Required | Description |
| --- | --- | --- | --- |
| `connection` | string | yes | The connection's id, as `list_connections` gives it. |
| `query` | string | yes | Text to search for in names and comments of tables and views. |

