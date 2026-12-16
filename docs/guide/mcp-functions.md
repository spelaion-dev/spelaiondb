# Functions agents may call

A statement an agent sends through `run_query`, `explain_query` or `execute_write` may call a
function only if the function is on a list: its engine's built-in functions that only compute,
plus the ones its connection names.

A call to anything else is refused before anything is sent, with the code `function_not_listed`,
and the refusal names the function. The check covers the statement and every statement nested in
it: a CTE, a subquery, a table function in `FROM`, the query of a `CREATE VIEW`, a column's
`DEFAULT`, an index's expression.

What each engine's built-in list holds, and what it leaves off, is in
[Function lists by engine](mcp-function-lists.md). In short, a function that computes is on it, and
these are not: your own functions, an extension's functions, and anything that reads files,
reaches other servers, runs SQL given as text, changes the session or waits.

## Adding a function to a connection

A connection adds its own functions in its file:

```toml
[mcp]
exposed = true
functions = ["st_*", "reporting.order_total", "analytics.*"]
```

The connection form writes the same list. In its Options tab, under **Agents can**,
**Functions agents may call** takes one entry per line.

- SpelaionDB checks each entry as you type and shows, under the field, the entry it refuses and
  why (a bare `*`, a name with two dots…).
- Saving checks them again, trims them and keeps each one once.
- Emptying the field removes the key. The list is kept while the connection is not exposed, for
  when it is.
- Nothing is added to it but what you type: no import or connection type adds a function.
- A repository's connection keeps its list in the repository's file, so editing it there is a
  change to that file, and its trust asks for the change to be reviewed (see
  [Adding connections](connections.md)).

The MCP page's Security tab shows each connection's list: its **Functions it adds** column counts
the entries and opens into them, read-only. To change them, edit the connection.

## How an entry is read

- An entry is a function's name (`order_total`), or a schema and a name
  (`reporting.order_total`). `*` may end a name (`st_*`: every function whose name starts with
  `st_`) or stand for every function of one schema (`analytics.*`).
- An entry without a schema allows calls written without one; an entry with a schema allows calls
  written with that schema. SpelaionDB cannot know which schema an unqualified call resolves to,
  so it never guesses.
- Names are matched by name, never by their arguments. A part written without quotes matches in
  any letter case; a part in double quotes (`'"MyFunc"'`) is compared as written, as a quoted name
  in a query is: `"LOWER"(x)` is not `lower(x)`.
- A bare `*`, which would let agents call any function, is refused when the file loads, and so is
  `*` anywhere but at the end of a name.
- A name written with the engine's system schema (`pg_catalog.lower`) is the built-in; with any
  other schema it needs an entry.
- A table is not a function: only a relation called with arguments (`FROM generate_series(1, 3)`)
  is checked. Built-in syntax such as `CAST`, `EXTRACT` and `CASE` is not a call.
- The functions refused for everyone because they reach outside the database (files, other
  servers, the session, the server) or run SQL given as text stay refused, and win: no entry
  allows them (`functions = ["dblink*"]` allows nothing).

## What the rule covers

It is the agents' rule only. Your own statements (the editor, exports, the data search, column
statistics, plans, a read-only connection) and the connection's session setup call any function
they called before.

`[mcp] functions` is part of the connection's file, so a repository's connection is pinned by its
trust like any other field: a change asks for review before the connection is used.
`spelaiondb check` warns when a Production connection, or one whose type confirms data changes,
names functions for agents.

## What a list cannot see

- A view, a row security policy, an operator or a cast that someone with rights in the database
  defined over a function, or a function created with a built-in's name in another schema.
- On ClickHouse, someone who may create functions can also give a SQL function a
  case-insensitive built-in's name in other letters (`LOWER`) or an aggregate's name with a
  combinator (`countIf`), and the server then calls theirs.
- On SQL Server, a function someone named like a method of a built-in type (`reports.value(…)`)
  reads as that method, since a column and a schema look alike in a call.

A read-only database user stays the real guarantee.
