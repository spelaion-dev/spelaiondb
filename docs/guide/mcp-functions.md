# Functions agents may call

A statement from an agent may call a function only if it is on a list: its engine's built-in
functions that only compute (text, numbers, dates, JSON, aggregates…), plus the ones you add to
the connection. A call to anything else is refused before anything is sent, with the code
`function_not_listed`, and the refusal names the function.

Never on the list, and never addable: functions that read files, reach other servers, run SQL
given as text, change the session or the server, or wait (`pg_sleep`, `dblink`, `sleep`…).

## What needs an entry on each engine

| Engine | Needs an entry |
| --- | --- |
| PostgreSQL, CockroachDB, YugabyteDB | An extension's functions (PostGIS's `st_*`), your own functions, and CockroachDB's and YugabyteDB's own functions |
| MySQL, MariaDB, OceanBase | Stored functions (`mydb.order_total`) and loadable functions |
| ClickHouse | Your SQL and executable functions. Dictionaries and table functions that read files, URLs or other servers stay refused. |
| Trino, Presto | A catalog's functions and your SQL routines, written as the agent calls them (`default.order_total`) |
| SQL Server | Your functions and your types' static methods, with their schema (`dbo.order_total`) |
| SQLite | Functions an extension adds (SpatiaLite's, a vector extension's) |
| DuckDB | Nothing: DuckDB itself keeps agents away from files and the network, so it has no list |
| Other engines | Nothing yet: their agents may call any function except the ones never allowed |

## Add a function to a connection

In the connection form's Options tab, under **Agents can**, write one entry per line in
**Functions agents may call**:

```text
st_*                   every function whose name starts with st_
reporting.order_total  one function
analytics.*            every function of one schema
```

- An entry with a schema allows calls written with that schema; one without allows calls written
  without it.
- Names match in any letter case. Put a name in double quotes (`"MyFunc"`) to match it exactly.
- A bare `*` is refused: it would allow everything. The form shows why beside each entry it
  refuses.

In the connection file it is `[mcp] functions = ["st_*", "reporting.order_total"]`. On a
repository's connection the list is in the repository's file, so a change to it is reviewed when
you [trust the repository](team-trust.md) again.

To see which functions agents keep asking for before you add any, filter the
[activity log](mcp-activity.md) by **Refused: function not on the list**. The Security tab of the
MCP server page shows each connection's list.

## What the list does not cover

The list is for agents only: your own statements in the app call any function.

It cannot see a function hidden behind a view, a row security policy, an operator or a cast that
someone with rights in the database created. A read-only database user stays the real guarantee.
