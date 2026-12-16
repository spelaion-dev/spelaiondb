# Refusals and failures

When a tool call is refused or fails, the agent gets a sentence saying why and, in the result's
`structuredContent`, a stable code and whether running the same call again makes sense:

```json
{ "code": "session_lost", "retry": true }
```

The code carries no data: no secret, no SQL, no path. The server never runs anything again on its
own; `retry` only tells the agent whether it may. The activity log records the same code. A
failed write says `retry: true` only when its transaction is known to be rolled back.

## The codes

| Code | What happened | `retry` |
| --- | --- | --- |
| `session_lost` | The session was lost during the call (the server ended it, the network or a tunnel went down). The next call opens a new one. | `true` for reads; `false` for a write, which may have been committed |
| `connection_unavailable` | The connection could not be opened. | `true` when it may answer next time (the network, a tunnel, a timeout); `false` when only you can fix it (a password asked interactively, SSH authentication, a secret, the session setup) |
| `not_exposed` | The connection does not exist or is not exposed to agents, or the configuration has a problem and exposes nothing. The same code in every case, so it never tells an agent that a hidden connection exists. | `false` |
| `not_trusted` | An SSH host key you have not accepted, one that changed, or a repository change you have not reviewed. | `false` |
| `read_only` | A write on a connection agents may only read (your switch, its local restriction, the connection, its `[mcp] writes`, its engine). | `false` |
| `refused_by_guard` | A barrier refused the statement before it was sent: a write through `run_query`, a statement `execute_write` never runs, a plan limit. | `false` |
| `function_not_listed` | The statement calls a function that is not on the list agents may call on this connection (see [Functions agents may call](mcp-functions.md)). Nothing was sent. | `false` |
| `engine_without_barrier` | The engine or server has no read-only barrier agents can rely on. | `false` |
| `plugin_missing` | The engine's plugin is not installed. | `false` |
| `cancelled` | The statement was cancelled; or the AI client cancelled a write while it waited for your approval (the request is withdrawn); or the connection started asking for your approval while the write was on its way. | `true` (a write is only cancelled before its commit, and rolled back; nothing ran in the other cases) |
| `timed_out` | The statement exceeded the time limit; it has to be narrowed first. | `false` |
| `statement_failed` | The database refused or failed the statement. | `false` |
| `invalid_arguments` | The call's arguments do not go together (a plan page without a plan, `sql` and `plan_id` together). | `false` |
| `internal` | Something went wrong inside SpelaionDB. | `false` |
| `approval_denied` | You denied the write in SpelaionDB (see [Approving agents' writes](mcp-approving-writes.md)). Nothing ran; your note, if you wrote one, is in the refusal. | `false` |
| `approval_unavailable` | The write needs your approval and nobody could be asked: SpelaionDB is not open (or is a version that cannot ask), too many writes already wait, it closed while the write waited, or its answer was not for this statement. Nothing ran. | `false` |
| `approval_timed_out` | Nobody answered in time. The request was withdrawn and nothing ran. | `false` |

## What `list_connections` tells an agent

`list_connections` also gives each visible connection's state as structured content:

```json
{
  "all_agents_read_only": false,
  "repository_not_trusted": false,
  "connections": [
    { "id": "~/shop", "engine": "postgres", "access": "read_write" },
    { "id": "~/prod", "engine": "postgres", "access": "read_only", "read_only_because": "writes_denied" }
  ]
}
```

- `access` is `read_write`, `write_after_approval` or `read_only`.
- `read_only_because`, given only with `read_only`, is one of `all_agents`,
  `connection_override`, `connection`, `writes_denied` and `engine_without_writes`.
- Hidden connections are never listed.

## Long catalog answers

`list_objects`, `search_schema` and `describe_table` stop listing before an answer passes about
60,000 characters, the limit a query's rows already respect. The last line says how many entries
were left out and how to narrow, and their structured content says the same
(`complete`, `shown`, `omitted`, `narrow_with`). Comments and column defaults are cut to one line
of at most 200 characters. The details are in the
[MCP tools reference](../reference/mcp-tools.md#catalog-answers).
