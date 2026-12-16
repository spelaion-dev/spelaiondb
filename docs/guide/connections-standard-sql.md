# Connections read as standard SQL

SpelaionDB reads each engine's SQL with a dialect of its own: where a statement ends, what is a
string, a name or a comment. A few engines have none yet, and their SQL is read as standard SQL:

- **Arrow Flight SQL** (any server that speaks it);
- **GizmoSQL**;
- **InfluxDB 3** (a Flight SQL connection);
- **H2** and **HSQLDB** (through the JDBC bridge);
- an engine of a plugin you added whose plugin names none of SpelaionDB's dialects.

**Dremio** is not one of them: its SQL has a dialect of its own. The form says so under
*Safety*. The standard reading says where statements end, nothing else about the server.

## What works and what is not offered

| Reading | Rule |
| --- | --- |
| Statements | End at `;`. |
| Strings | `'…'`; a quote inside is doubled (`'it''s'`). |
| Names | `"…"`. |
| Comments | `--` to the end of the line, and `/* … */`. |

A script, the statement under the cursor, `${name}` variables, `:name` parameters (written into
the statement as standard literals), session setup and history work as on any engine.

**Not offered:** read-only mode and AI agents, editing rows, importing or copying rows into
them, searching their data, plans, and transaction controls (commit and rollback). Each needs
values written or bound in a way the server is known to read, and SpelaionDB has no safeguard
of its own for them there.

**Confirmations** ask what they ask everywhere (`DROP`, `TRUNCATE`, a `DELETE` or `UPDATE`
without `WHERE`, and on a connection whose type confirms changes, whatever SpelaionDB cannot
show to be a read), but they know less of the server than on an engine with its own dialect.

**On a Flight SQL connection, each statement is sent once, as a query request.** SpelaionDB
never chooses the update request instead and never sends a statement a second time, not even
after an error or a lost connection. A server that takes changes only as update requests
refuses them, and its error is shown as it came.

## Where servers read the text differently

Some text means something else to many servers than to the standard:

- **A backslash right before a quote** (`\'`, `\"`): MySQL's family, ClickHouse, Hive, Spark
  and BigQuery read it as an escaped quote; the standard does not, so `'a\'b'` ends at its
  second quote for SpelaionDB and at its third for them.
- **A dollar quote** (`$$` or `$tag$`): PostgreSQL's family, DuckDB and H2 read it as a string
  or a body; the standard reads it as code, so a `;` inside it ends the statement.

A statement that holds either one asks before the script runs, on every connection type, and
shows the statements as SpelaionDB split them: the server may split them differently, and
nothing has run yet. Either one inside a string or a comment asks too, as does a `:name` value
that ends in a backslash.

SpelaionDB does not ask about these, which ordinary text does not hold:

- a `;` or a quote inside a name in backquotes (`` `a;b` ``) or brackets (`[a;b]`), which the
  standard reading takes for code;
- `#` comments (MySQL's family, Hive), which it takes for code;
- nested block comments (`/* /* */ */`, PostgreSQL's family and DuckDB), which it ends at the
  first `*/`.

## H2 and HSQLDB files

Pick **H2 (through JDBC)** or **HSQLDB (through JDBC)**, then an existing file with
**Browse…** or a new one with **New database…**:

- an H2 database is its `.mv.db` file;
- an HSQLDB one is its `.script` or `.properties` file.

They open through SpelaionDB's JDBC bridge, a plugin that runs in the Java runtime on your
computer. It needs Java 17 or later (found through `JAVA_HOME`, `PATH` or the usual install
folders), and **Test connection** says so when there is none.

A connection logs in as the file's administrator (`sa` on H2, `SA` on HSQLDB) with no password;
a file with another user or a password does not open. Derby is not supported.

A file someone sent cannot make the bridge run code:

- Java functions and triggers it defines, H2's functions written as source code and its linked
  tables do nothing;
- H2's file and network functions (`FILE_READ`, `FILE_WRITE`, `CSVREAD`, `CSVWRITE`,
  `LINK_SCHEMA`) are refused even when you type them;
- HSQLDB's `LOAD_FILE` and text tables reach only the database's own folder.

## GizmoSQL

Its DuckDB backend opens as `gizmosql` or as the generic Arrow Flight SQL connection. **Its
SQLite backend is refused** as soon as it connects, with a message that says so: it runs every
statement twice (one `INSERT` adds two rows), so SpelaionDB does not use it, not even to read.
