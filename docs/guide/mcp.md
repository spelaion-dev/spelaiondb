# For AI agents (MCP)

`spelaiondb mcp` gives an agent access to the connections you mark with
`[mcp] exposed = true` ("Expose to AI agents" in the connection form). Agents only read,
unless you choose "Agents can: Write after I approve" (`[mcp] writes = "confirm"`, ADR-071:
each write waits for your approval in SpelaionDB, and is refused while the app is closed) or
"Agents can: Read and write" (`[mcp] writes = "allow"`, ADR-019: unattended). Then the
`execute_write` tool runs one statement at a time in its own transaction: data changes and
`CREATE`/`ALTER` of tables, views, indexes, schemas and sequences. `DROP`, `TRUNCATE`,
`DELETE`/`UPDATE` without `WHERE`, procedures, permissions, settings, transaction control and
anything that reaches files or other servers are always refused, and read-only connections
never let agents write. Every engine is served (PostgreSQL, MySQL, MariaDB, SQL Server,
SQLite and DuckDB), each behind its own read-only barrier (ADR-020); for DuckDB, agents never
reach files or the network. A read-only database user is still the safest choice for agents
that only read. One switch makes every agent read-only, whatever each connection allows
(ADR-033; `spelaiondb mcp --read-only` does the same for one server). Query rows come back as
JSON or as compact TOON (`output_format`, or your default). The app's **MCP server** page
(the chip icon above Settings) sets it up in Claude Desktop, Claude Code, Codex, Cursor,
Windsurf and Antigravity with one click: it shows the change to the client's file first, keeps
a backup, and touches only its own entry. The installers ship the `spelaiondb` command next to
the app. Without the app, install the binary and add it to Claude Code:

```bash
cargo install --path apps/cli
```

```bash
claude mcp add spelaiondb -- spelaiondb mcp
```

**Oracle** is served only where the database itself keeps agents from writing: Oracle Database
23ai or later, a connection user the database keeps read-only (`ALTER USER … READ ONLY`), the
grants that let that user read the dictionary, and a database with no database link and no
Java, network access entry or library outside Oracle's own schemas. A DBA sets these; the
statements, and why each matters, are in [Oracle: read-only mode and AI agents](connections.md#oracle-read-only-mode-and-ai-agents).
SpelaionDB checks them when each session opens and asks again about links, Java, network
entries and libraries before every agent's read. A session that does not pass is refused, and
the refusal says which answer was wrong. A link created while agents are connected stops their
next read; a user changed while connected needs a reconnect. Agents never write on Oracle,
whatever the connection allows.

Every tool, its arguments and its answers are in the [MCP tools reference](../reference/mcp-tools.md), written from the server itself.

Every tool call, run or refused, is recorded on your computer: the MCP page's Activity tab
shows, filters, exports and clears it (secrets masked), and so does `spelaiondb audit`.

An agent's server serves one folder, the one it is started in or given with
`spelaiondb mcp --workspace <folder>`, and your personal connections; it never serves the other
folders the app has open (ADR-075). With several folders open, the page's Security tab lists
each folder's connections under it, each with what agents can do there as that folder decides
(its trust, its types and its local restriction, kept per folder), then your personal
connections. The Activity tab shows each call's folder and filters by it; the CSV and JSON
exports carry it in a `folder` column. Calls on personal connections, and calls recorded
before 0.17, have no folder.

Each call shows what kind it was (Read, Write or Catalog) beside how it ended, so a refused
write is easy to spot, and the database its statement ran in where the engine has one apart
from the connection (MySQL, MariaDB, SQL Server and DuckDB: the database the session was in;
PostgreSQL: the connection's database); the exports carry it in a `database` column. **Open in
editor** puts a call's statement, with its secrets masked, in a new editor tab on its
connection. Nothing runs until you run it.

## No assistant inside, by design

There is no AI assistant inside SpelaionDB, by design: the app has no chat, makes no call to a
model, sends nothing to a model provider and holds no provider's key. You bring your own agent,
and the app's **MCP server** page sets it up in one click.

Through the MCP tools your agent can explore the schema, query behind the read-only barriers
and read a query's estimated plan with `explain_query`; with `structured: true` (PostgreSQL,
MySQL, MariaDB, SQL Server, SQLite and DuckDB) it gets the same tree, metrics and findings as the
app's plan viewer. Those findings, such as a large sequential scan or a sort that spills to disk,
are rules the app computes itself, so the viewer explains what stands out in a plan with no model.
What your agent reads through the tools goes wherever your agent sends it.

The reasons, and what would reopen the decision, are in
[ADR-073](../adr/0073-no-built-in-ai-assistant.md).

## Prompts

`spelaiondb mcp` also offers three prompts, which a client that supports them shows as commands
of its own. Every argument is optional; a prompt without one tells the agent to ask you for it.

| Prompt | Arguments | What it asks the agent to do |
|---|---|---|
| `explain_plan` | `connection`, `statement` | Call `explain_query` with `structured: true`, read the findings first, then explain the plan step by step. |
| `find_slow_query` | `connection`, `statement` | The same, then `describe_table` on the plan's tables to look at their columns and indexes, and say what to check before changing anything. It changes nothing: no `execute_write`. |
| `table_overview` | `connection`, `table` | Call `describe_table`, then give a short account of what the table holds and how it relates to other tables. |

A prompt is text only: getting one reads no configuration, opens no connection, runs nothing
and is not recorded in the activity log. It gives the agent nothing the tools would not, and the
connection in its text is only what you typed: whether it exists or is exposed is answered by
the tools the agent then calls, behind the same barriers. What you type goes into the text
between fences that it cannot close, marked as data. The engines it names for structured plans
are the ones `explain_query` names.

Which clients show them (checked in December 2026):

- **Claude Code** shows them as slash commands: `/mcp__spelaiondb__explain_plan` and so on
  ([its documentation](https://code.claude.com/docs/en/slash-commands)). It splits the
  arguments at every space, and quoting does not help (tried with 2.1.178), so only the first
  word of a statement arrives as `statement`. The prompt then tells the agent to use the whole
  statement you typed, or to ask for it.
- **Cursor** lists prompts as supported in its documentation; reports on its forum say it may
  not ask for their arguments, so a prompt then asks the agent to get them from you.
- **Codex** does not show a server's prompts (openai/codex issues 5059 and 8342).
- **Claude Desktop, Windsurf and Antigravity**: not checked by us.

## Why a call was refused or failed

When a tool call is refused or fails, the agent gets the same sentence as before and, in the
result's `structuredContent`, a stable code and whether running the same call again makes
sense (ADR-060, SDB-374):

```json
{ "code": "session_lost", "retry": true }
```

The code carries no data: no secret, no SQL, no path. The server never runs anything again on
its own; `retry` only tells the agent whether it may. The audit log records the same code.

| Code | What happened | `retry` |
|---|---|---|
| `session_lost` | The session was lost during the call (the server ended it, the network or a tunnel went down). The next call opens a new one. | `true` for reads; `false` for a write, which may have been committed |
| `connection_unavailable` | The connection could not be opened. | `true` when it may answer next time (the network, a tunnel, a timeout); `false` when only you can fix it (a password asked interactively, SSH authentication, a secret, the session setup) |
| `not_exposed` | The connection does not exist or is not exposed to agents, or the configuration has a problem and exposes nothing. The same code in every case, so it never tells an agent that a hidden connection exists. | `false` |
| `not_trusted` | An SSH host key you have not accepted, one that changed, or a repository change you have not reviewed. | `false` |
| `read_only` | A write on a connection agents may only read (your switch, its local restriction, the connection, its `[mcp] writes`, its engine). | `false` |
| `refused_by_guard` | A barrier refused the statement before it was sent: a write through `run_query`, a statement `execute_write` never runs, a plan limit. | `false` |
| `function_not_listed` | The statement calls a function that is not on the list agents may call on this connection (see [Functions agents may call](#functions-agents-may-call)). Nothing was sent. | `false` |
| `engine_without_barrier` | The engine or server has no read-only barrier agents can rely on (SDB-169). | `false` |
| `plugin_missing` | The engine's plugin is not installed. | `false` |
| `cancelled` | The statement was cancelled; or the AI client cancelled a write while it waited for your approval (the request is withdrawn); or the connection started asking for your approval while the write was on its way. | `true` (a write is only cancelled before its commit, and rolled back; nothing ran in the other cases) |
| `timed_out` | The statement exceeded the time limit; it has to be narrowed first. | `false` |
| `statement_failed` | The database refused or failed the statement. | `false` |
| `invalid_arguments` | The call's arguments do not go together (a plan page without a plan, `sql` and `plan_id` together). | `false` |
| `internal` | Something went wrong inside SpelaionDB. | `false` |
| `approval_denied` | You denied the write in SpelaionDB (see [Approving writes](#approving-writes)). Nothing ran; your note, if you wrote one, is in the refusal. | `false` |
| `approval_unavailable` | The write needs your approval and nobody could be asked: SpelaionDB is not open (or is a version that cannot ask), too many writes already wait, it closed while the write waited, or its answer was not for this statement. Nothing ran. | `false` |
| `approval_timed_out` | Nobody answered in time. The request was withdrawn and nothing ran. | `false` |

A failed write says `retry: true` only when its transaction is known to be rolled back.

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

`access` is `read_write`, `write_after_approval` or `read_only`. `read_only_because`, given
only with `read_only`, is one of `all_agents`, `connection_override`, `connection`,
`writes_denied` and `engine_without_writes`. Hidden connections are never listed.

## Approving writes

A connection can ask for a person's approval of each agent's write (ADR-071): with
`[mcp] writes = "confirm"`, or with `writes = "allow"` when its connection type has
`confirm_agent_writes = true` or you asked for it for every connection. In the app, the first is
"Agents can: Write after I approve" in the connection form, and the second is "Approve each
write from AI agents" in Settings → Connection types. A type's setting only adds up, as its
other safeguards do: your own file cannot switch off a team's, and the form shows a team's
setting ticked and locked. The built-in Production type does not turn it on. Every read-only reason wins over an approval, and reads
are never asked about.

On such a connection `execute_write` goes like this:

1. The statement goes through every barrier that needs no server first. A statement a barrier
   refuses (a `DROP`, a `DELETE` without `WHERE`, two statements…) is refused at once, and you
   are never asked about it: an approval never lets through what the barriers refuse.
2. `spelaiondb mcp` asks SpelaionDB, the app you have open for the same personal folder, over
   its local channel, and waits for your answer: at most the wait you chose (120 seconds by
   default, from 10 seconds to 10 minutes). Without the app open nothing waits: the write is
   refused at once with `approval_unavailable`. The server never starts the app.
3. You approve or deny the statement as the agent sent it; it cannot be edited. A denial may
   carry a short note, which the agent gets in the refusal (`approval_denied`). A denial is
   final for that statement: the agent sends a corrected one, which is asked about again.
4. After an approval, everything is checked again before anything runs: the configuration,
   the trust store and what agents may do there. If you made every agent read-only, hid the
   connection or set `writes = "deny"` while the request waited, that wins. Only then is the
   write session opened, so no transaction waits on you, and the statement runs, byte for byte
   what was approved, through the barriers once more.
5. No answer in time is `approval_timed_out`, and the request is withdrawn. If the AI client
   cancels the call, the request is withdrawn too. Nothing is queued and nothing is retried.

The audit log records each such call with how the approval ended (`approved`, `denied`,
`no_app`, `refused`, `too_many_waiting`, `lost`, `unreadable_answer`, `no_answer` or
`withdrawn`), when it was asked and when the wait ended.

### The approval dialog

When a write waits for you, SpelaionDB shows a dialog in its main window, one request at a
time, oldest first, above anything else that is open. It shows:

- the whole statement, exactly as it will run. It is drawn as text and scrolls rather than
  being cut. A character that would hide or reorder what you read (a control character, a
  right-to-left override or another bidirectional control, a zero-width space) is shown as its
  code, such as `U+202E`, and the dialog says how many there are;
- the connection, with its type's badge, and the folder the agent's server runs for;
- the kind of statement and what it changes (`INSERT` into `product`), as SpelaionDB's own
  parser reads the statement, never from its comments;
- the AI client's name, marked as what the client says about itself;
- the time left before the agent stops waiting.

Its buttons are **Deny**, **Approve** and **Deny and make every agent read-only**, which also
turns on read-only mode for every agent (Security). A denial may carry a short note, sent to
the agent in the refusal. The focus starts on Deny, and Approve is never the default button and
has no key of its own: an Enter or a space meant for another window denies, it never approves.
No keyboard shortcut answers the dialog. Closing it (Escape or its close button) only puts the
request aside: it keeps waiting on the MCP page's Activity tab, at the top, with the same
Approve and Deny, until its time runs out. When the agent stops waiting (no answer in time, or
the AI client cancelled the call), the dialog says so: nothing ran.

When a request arrives, SpelaionDB asks for attention in the taskbar or dock and, if the window
is not in front, shows a system notification that names the client and the connection, never
the statement. Each event of the Activity tab shows how its approval ended ("Approved by you",
"Denied by you", "Not answered in time"…).

### Settings

The Security tab's **Approval of agents' writes** holds:

- **Ask me to approve every agent's write** (`mcp.approval`, off by default): every connection
  that lets agents write asks. A connection or its type can ask on their own; this switch only
  adds to them.
- **Wait for an answer**: from 10 to 600 seconds (120 by default).
- **Show a notification when a write waits** (on by default) and **Bring the window to the
  front when a write waits** (off by default). These only change how the app tells you: none of
  them changes what is approved.

Its list of connections shows "Write after approval" where agents write only after you approve.

## Functions agents may call

What an agent sends through `run_query`, `explain_query` and `execute_write` may call a
function only if the function is on a list (ADR-072): its engine's built-in functions that only
compute, plus the ones its connection names. A call to anything else is refused before anything
is sent, with the code `function_not_listed`, and the refusal names the function. It is checked
in the statement and in every statement nested in it: a CTE, a subquery, a table function in
`FROM`, the query of a `CREATE VIEW`, a column's `DEFAULT`, an index's expression.

**PostgreSQL has its list**, and so do the servers that speak its protocol and get agents
(CockroachDB, YugabyteDB): about two thousand built-ins of `pg_catalog` that only compute
(text, numbers, dates, JSON, arrays, aggregates and window functions, the catalog's own
`pg_get_…` and `format_type`, sizes, `random()`, `gen_random_uuid()`, `nextval()`…). Left off:
what reads files, reaches other servers, runs SQL given as text, changes the session or the
server, takes locks or waits (`pg_sleep`, `set_config`, `pg_advisory_xact_lock`, `lo_get`,
`pg_notify`, `setval`…). **An extension's functions (PostGIS's `st_*`, for example), your
team's own functions, and CockroachDB's and YugabyteDB's own functions are refused to agents
until the connection lists them in `[mcp] functions`.**

**MySQL and MariaDB have their list**, one for both, and so does OceanBase, which speaks MySQL's
protocol and gets agents: about five hundred built-ins that only compute (text, numbers, dates,
JSON, spatial functions, aggregates and window functions, `now()`, `uuid()`, `rand()`,
`database()`, `version()`, MariaDB's `nextval()`…), from the servers' own help tables and
checked against MySQL 8.4 and MariaDB 11.4. A built-in only one of the two has is on the list for
both, and the other server answers that it does not exist. Left off: what waits or burns time
(`sleep`, `benchmark`, `master_pos_wait`…), changes the session (`last_insert_id`, with or
without an argument), reads other sessions' locks, the server's threads, accounts, binary log or
key file, and the data dictionary's internal functions. **Stored functions (`mydb.order_total`)
and loadable functions (`CREATE FUNCTION … SONAME`) are refused to agents until the connection
lists them in `[mcp] functions`.** On MySQL a function's name matches in any letter case, quoted
or not, but a quoted call (`` `count`(x) ``) is never the built-in, since the server looks it up
among the database's stored functions; and a database's name is compared as written
(`Reporting.f` is not allowed by `reporting.*`), since the server may tell them apart.

**ClickHouse has two lists**, from the server's own `system.functions` and
`system.table_functions`, checked against ClickHouse 25.8. Its functions: about sixteen hundred
built-ins that only compute (text, numbers, dates, JSON, arrays and lambdas, maps, geo, hashes,
aggregates and window functions), with every aggregate also callable with the combinators'
suffixes (`countIf`, `sumArrayIf`, `uniqState`) and parameters (`quantile(0.5)(x)`). Left off:
what only waits (`sleep`), dictionaries (`dictGet…`, whose source may be another server, a URL
or a program) and the regions' dictionaries, what reads the server's files, disks, binary or
certificate, `hasColumnInTable` (it can connect to another host), `getClientHTTPHeader` (the
request's headers may carry the connection's credentials), and what writes to the server's log or
to Keeper. Its table functions: only those that read nothing outside the server,
since a ClickHouse agent's barrier is the session's `readonly` setting, which stops writes and
not reads: generators (`numbers`, `zeros`, `generateRandom`, `values`…) and the server's own
tables (`merge`, `view`, `loop`, `mergeTreeIndex`…). `dictionary`, `format` and every table
function that reads files, URLs, buckets, lakes or other servers stay off. **A user's SQL or
executable function is refused to agents until the connection lists it in `[mcp] functions`.**
ClickHouse's names are case-sensitive, so a call is compared as written, quoted or not: `LOWER`
and `Count` pass because the server reads those functions in any letter case, `toString` only
written so. An entry without quotes is the name in lower case (`my_udf`); quote one that has
capitals (`'"myUdf"'`).

**Trino and Presto have a list each**, from each server's `SHOW FUNCTIONS`, checked against
Trino 479 and Presto 0.295: their built-ins, all of which only compute (text, numbers, dates,
JSON, arrays and lambdas, maps, geospatial, sketches, aggregates and window functions), plus the
grammar's own `IF`, `TRY`, `COALESCE`, `CURRENT_USER`… Both servers read SQL alike, so an agent
of either may call a name of either list; the other server answers that it does not exist. Both
read a function's name in any letter case, quoted or not. A built-in is written without a
catalog: `system.builtin.lower(x)` needs an entry. **A catalog's functions and your SQL routines
(`memory.default.order_total`) are refused to agents until the connection lists them**, written
as the agent calls them (`default.order_total` for a call with the schema only). A catalog's
`system.query` and `raw_query`, which send their text to the database behind the catalog, stay
refused whatever the entries say.

**SQL Server has its list**: over two hundred built-ins that only compute (text, numbers,
dates, JSON, aggregates and window functions, `getdate()`, `newid()`, `rand()`, `hashbytes()`,
the metadata functions such as `object_id()` and `object_definition()`, and the table-valued
`string_split()`, `generate_series()` and full-text `containstable()`), taken from the T-SQL
reference, since SQL Server lists its built-in functions in no catalog, and checked against
SQL Server 2022. The methods of its own types are allowed too: `xml`'s `value()`, `query()`,
`exist()` and `nodes()`, `hierarchyid`'s, and `geography`'s and `geometry`'s (`STAsText()`,
`STDistance()`…), with their names written as the server writes them, and the static methods
of those types (`geography::Point(…)`). Left off: keys, certificates and password hashes
(`decryptbykey`, `pwdcompare`, `loginproperty`…), application locks, cursors, the functions
only a trigger may call, and the `sys` schema's functions (`sys.fn_…`, `sys.dm_…`), which a
connection may list by their schema. `OPENROWSET`, `OPENQUERY`, `OPENDATASOURCE` and four-part
names (a linked server) stay refused for everyone. **A user's scalar function, CLR or not, is
written with its schema (`dbo.order_total`), and is refused to agents until the connection lists
it in `[mcp] functions` with that schema; so is a user's table-valued function, with its schema
or without it, and a static method of a user's type.** On SQL Server a built-in's name matches
in any letter case, but a bracketed or quoted name without a schema (`[len](x)`) is never the
built-in. A name with a schema is compared as written, brackets or not: `dbo.order_total` allows
`[dbo].[order_total](x)` but not `dbo.Order_Total(x)`, which a case-sensitive database may hold
as another function. Babelfish gets no agents and does not change.

**SQLite has its list**, for local files and for files on a server (read through the server's
`sqlite3` shell, ADR-018): about two hundred built-ins that only compute (text, dates, JSON,
aggregates and window functions, full-text search's `snippet` and `bm25`, `random()`,
`changes()`, `sqlite_version()`…) and its table-valued functions (`json_each`, `json_tree`, and
the pragmas read as tables, such as `pragma_table_info('t')`). It comes from the SQLite the app
bundles and from the test server's `sqlite3` shell; SQLite's math functions (`sqrt`, `pow`,
`ln`…) and `generate_series` are on it for files on a server, whose shell has them, and the
bundled SQLite answers that they do not exist. Left off: the shell's own functions
(`readfile`, `writefile` and `edit`, refused for everyone, and `sha3_query`, `usleep`, `fsdir`,
`shell_*`…, until each is reviewed), `load_extension`, and what writes or logs (FTS3's
`optimize()`, `pragma_optimize`, `sqlite_log`).
**Three virtual tables are refused to agents by name**: `sqlite_dbpage`, which reads and writes
the database file's raw pages (deleted rows included; the bundled SQLite leaves it out, a
server's `sqlite3` shell may have it), `pragma_optimize`, which may write, and `dbstat`, which
reads how the file's pages are used. Each is refused as a table (`select * from dbstat`) as well
as a call, with any schema (`main.dbstat`) or quoting, in a join, a subquery or a CTE, and as the
target of a write or read inside one. No entry in `[mcp] functions` lifts them, nor
`sha3_query`, which runs the SQL it is given as text.
**Functions an extension adds (SpatiaLite's, a vector extension's) are refused to agents until
the connection lists them in `[mcp] functions`.** SQLite has no functions written in SQL, so a
connection's entries matter only for those. On SQLite a name matches in any letter case, quoted
or not, as SQLite looks it up, and no schema names a built-in. A virtual table read without
arguments (`select * from pragma_database_list`) is a table to the list, as any relation is;
the three above are the exceptions.

**DuckDB has no list**, and will not get one: its barrier is the engine's own setting
(`enable_external_access = false`), which no function can get around, so a list would refuse
queries without stopping anything. Its agents keep the names refused below.

Each other engine's list comes in a release of its own; until then its agents keep today's
check: any function may be called except the ones refused by name below, and `[mcp] functions`
changes nothing.

A connection adds its own functions in its file:

```toml
[mcp]
exposed = true
functions = ["st_*", "reporting.order_total", "analytics.*"]
```

The connection form writes the same list: in its Options tab, under **Agents can**, **Functions
agents may call** takes one entry per line. SpelaionDB checks each entry as you type and shows,
under the field, the entry it refuses and why (a bare `*`, a name with two dots…); saving checks
them again, trims them and keeps each one once. Emptying the field removes the key. The list is
kept while the connection is not exposed, for when it is. Nothing is added to it but what you
type: no import or connection type adds a function. A repository's connection keeps its list in
the repository's file, so editing it there is a change to that file, and its trust asks for the
change to be reviewed (see [Connections](connections.md)).

The MCP page's Security tab shows each connection's list: its **Functions it adds** column counts
the entries and opens into them, read-only. To change them, edit the connection; a repository's
connection is changed in the repository's file, never from this page.

The Activity tab's **Status** filter has **Refused: function not on the list**: it keeps the
calls refused for a function that is not on the list (code `function_not_listed`), and above
them counts, per connection, how many calls of each function were refused, so you can see which
functions agents keep asking for before you add any. The counts follow the other filters (tool,
folder, search, session). A function's name is shown as the agent wrote it.

- An entry is a function's name (`order_total`), or a schema and a name
  (`reporting.order_total`). `*` may end a name (`st_*`: every function whose name starts with
  `st_`) or stand for every function of one schema (`analytics.*`).
- An entry without a schema allows calls written without one; an entry with a schema allows
  calls written with that schema. SpelaionDB cannot know which schema an unqualified call
  resolves to, so it never guesses.
- Names are matched by name, never by their arguments. A part written without quotes matches in
  any letter case; a part in double quotes (`'"MyFunc"'`) is compared as written, as a quoted
  name in a query is: `"LOWER"(x)` is not `lower(x)`.
- A bare `*`, which would let agents call any function, is refused when the file loads, and so
  is `*` anywhere but at the end of a name.
- A name written with the engine's system schema (`pg_catalog.lower`) is the built-in; with any
  other schema it needs an entry. A table is not a function: only a relation called with
  arguments (`FROM generate_series(1, 3)`) is checked. Built-in syntax such as `CAST`,
  `EXTRACT` and `CASE` is not a call.
- The functions refused for everyone because they reach outside the database (files, other
  servers, the session, the server) or run SQL given as text stay refused, and win: no entry
  allows them (`functions = ["dblink*"]` allows nothing).

It is the agents' rule only: your own statements (the editor, exports, the data search, column
statistics, plans, a read-only connection) and the connection's session setup call any function
they called before. `[mcp] functions` is part of the connection's file, so a repository's
connection is pinned by its trust like any other field: a change asks for review before the
connection is used. `spelaiondb check` warns when a Production connection, or one whose type
confirms data changes, names functions for agents.

What a list cannot see: a view, a row security policy, an operator or a cast that someone with
rights in the database defined over a function, or a function created with a built-in's name in
another schema. On ClickHouse, someone who may create functions can also give a SQL function a
case-insensitive built-in's name in other letters (`LOWER`) or an aggregate's name with a
combinator (`countIf`), and the server then calls theirs. On SQL Server, a function someone
named like a method of a built-in type (`reports.value(…)`) reads as that method, since a
column and a schema look alike in a call. A read-only database user stays the real guarantee.

## Long catalog answers

`list_objects`, `search_schema` and `describe_table` stop listing before an answer passes about
60,000 characters, the limit a query's rows already respect (SDB-120). The last line then says
how many entries were left out and how to narrow. Comments and column defaults are cut to one
line of at most 200 characters. Their structured content says the same in a stable shape:

```json
{ "complete": false, "shown": 1190, "omitted": 1812, "narrow_with": "filter" }
```

`narrow_with` names the argument that asks for the rest: `filter` for `list_objects`, `query`
for `search_schema` (a longer text). It is absent when the answer is complete, and for
`describe_table`, whose columns cannot be narrowed.
