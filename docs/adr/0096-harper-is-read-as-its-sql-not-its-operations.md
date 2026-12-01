# ADR-096: Harper is read as its SQL, with the lexical rules of the parser Harper runs; its operations API is the plugin's wire and explorer, never the editor's language

- **Status:** Accepted
- **Date:** 2026-12-01 (recommended option, under Pablo's standing yes for v0.20)
- **Builds on:** ADR-041 (engines as plugins), ADR-056 (engines whose language is not SQL: the
  core reads each language, read-only mode and agents wait for a barrier), ADR-065 (each
  dialect's lexical scanner)
- **Decides:** SDB-335 (Harper)

## Context
Harper (formerly HarperDB, `harperfast/harper`, Apache-2.0) is a document database reached
through its **operations API**: JSON operations posted to one HTTP endpoint (port 9925), about a
hundred of them. Some read and write data (`search_by_value`, `search_by_conditions`, `insert`,
`upsert`, `delete`), some describe it (`describe_all`, `describe_table`), and many administer the
server (`drop_database`, `add_user`, `restart`, `deploy_component`, `set_configuration`…). One of
them, `sql`, runs a **SQL subset**: `SELECT` (joins and aggregates included), `INSERT`, `UPDATE`
and `DELETE`. ADR-056 says the core reads every language it sends; a Harper editor can read
either a closed list of operations as requests, or SQL as a dialect shaped like SQL.

What was found against Harper 5.4.3 (the official image, by digest), before choosing:
- **The SQL is parsed by AlaSQL 4.22.0**, which Harper pins. Harper 5 is moving to a new SQL
  engine (`sql.engine`, default `auto`: the new engine plans what it can and falls back to the
  old one), but both receive the statement AlaSQL parsed, so the lexical rules are AlaSQL's:
  - `'…'` and `"…"` are both **strings** (a backslash escapes the next character; a doubled
    quote is two strings side by side, which AlaSQL joins);
  - names are in backticks (no backtick and no `'` inside) or in brackets (no `]` and no `'`
    inside);
  - comments are `-- …` and `/* … */`, which do not nest and which AlaSQL strips *before* it
    reads the statement, minding `'`, `"` and brackets but not backticks (a `--` inside a
    backtick name starts a comment to the server); `#` and `//` are errors.
- **Harper names a statement by the text before its first space** (`sql.split(' ')[0]`): a
  statement that begins with a comment, or whose first word is followed by a line break or a
  tab, is refused (`unsupported SQL type select\nname`). `SELECT name\nFROM t` works; only the
  first separator must be a space.
- **One statement per request, and the rest are dropped without a word**: `SELECT 1; INSERT …`
  answers `SELECT 1` and never runs the `INSERT`.
- **Only the four statements**: `CREATE TABLE`, `DROP TABLE`, `WITH` and a statement in
  parentheses are refused by the server.
- **No cancel**: closing the connection does not stop a running query, and no operation stops
  one. A large join kept running after its client had gone and ended Harper's process when
  Node's heap ran out (exit 134).
- Table names may hold `'`, spaces, `-` and `.`, never a backtick or `/`. A name with `'` cannot
  be written in AlaSQL's SQL at all.
- Harper 5's catalog says `primary_key` (4's said `hash_attribute`); a table without a schema
  takes any attribute, and `describe_table` lists the attributes seen.
- The container idles at about 290 MB.

## Decision

### 1. The editor reads Harper's SQL, as the dialect `harper`
The core reads SQL shaped like SQL, through its own scanner (ADR-065) with **AlaSQL's lexical
rules as Harper 5.4 runs them** (above), checked against the pinned image and kept by the
dialect's tests. Statements end at a `;` outside strings, names and comments, and each is sent
alone, as written, in Harper's `sql` operation.

### 2. What Harper would misread is refused before it is sent
`Dialect::refuse_statement` refuses, with the reason:
- a statement whose **first word is not followed by a space**: one that begins with a comment,
  or with a line break or a tab after its first word, or with `(`. The message says to write the
  first word, then a space. The core never rewrites the text it checked;
- a statement with **`--` or `/*` inside a backtick name**, which the server would read as a
  comment.

### 3. The guard
Through `Dialect::statement_class`: `SELECT` reads; `INSERT` writes; an `UPDATE` or `DELETE`
with its own `WHERE` writes, and without one changes or deletes every record of its table;
anything else is unknown (the server refuses it anyway). A subquery is read as what it runs.

### 4. The operations API is the plugin's wire, not a language
The plugin speaks the operations API: `sql` for statements, `describe_all` and
`describe_table` for the explorer, and nothing else. No operation is typed by the user: the
administrative ones (users, roles, configuration, components, replication, restart, dropping a
database) are not offered at all. A closed list of data operations as requests (ADR-056's
other shape: `search_by_conditions`, `upsert`…) is left for its own decision, if users need what
SQL cannot say.

### 5. Connections and the explorer
- `Engine::Harper`, port 9925, `user` required (HTTP Basic), no client certificate. `database`,
  when set, is the one database the explorer shows; otherwise every database the user may see.
- The explorer shows Harper's databases as schemas and their tables as objects, with each
  table's attributes (its primary key first) as columns. Opening a table runs
  `SELECT * FROM `db`.`table` LIMIT 200`; a table whose name cannot be written in AlaSQL's SQL
  (a `'`, or `--` or `/*`) has no bounded statement, and is listed only.
- `Capabilities::cancel` is false: a running statement cannot be stopped, by Harper's design.

### 6. Read-only mode and agents are not offered
`has_read_barrier` is false. Harper has roles with per-table permissions, but nothing in the
core proves that a connection's user holds only read permissions, and a super user reads the
`system` tables (users' password hashes included) with a plain `SELECT`. As ADR-056 asks, a
barrier needs its own item.

## Consequences
- Harper connects, browses and runs SQL with every guard the core gives a SQL-shaped language,
  and with no administrative operation within reach of the editor.
- A user who writes `SELECT` and a line break, or starts with a comment, is told why before
  anything is sent, instead of the server's `unsupported SQL type`.
- A heavy query can still exhaust Harper's memory and stop the server: the core cannot stop it
  once sent, and the guard does not judge cost.
- When Harper's new SQL engine replaces AlaSQL's parser, the lexical rules may change: the
  dialect's tests and the pinned image say when.

## Alternatives
- **A closed list of operations as requests** (as Elasticsearch's console): Harper's primary
  API and the whole of its data operations, but JSON to type for what SQL says in a line, about
  a hundred operations for the guard to sort, administrative ones to exclude one by one, and the
  `sql` operation inside it would bring SQL back anyway. Recommended against for the first
  editor; it stays open for the data operations (point 4).
- **Both at once**: twice the surface to read and test before anything ships.
- **Normalize the first separator in the core** (send `SELECT name` for `SELECT\nname`): it
  would make multi-line statements work, but the core would send text other than what it
  checked and the history keeps, for a server quirk the user can see and work around.
- **Read Harper's SQL as standard SQL** (`sqlparser`): its strings, names and comments are
  not standard (`"…"` is a string, brackets name things, comments go before parsing), so the
  guard would read other statements than the server runs.

## Revisit if
- Harper's new SQL engine parses statements itself, or the first-word rule goes: the scanner and
  point 2 follow the pinned version.
- Users need Harper's data operations that SQL cannot express (`search_by_conditions` with its
  operators, upserts by key): a closed list of requests, in its own ADR.
- Harper documents SQL as unsupported or removes it: the operations would become the language.
