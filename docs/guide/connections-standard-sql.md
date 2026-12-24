# Connections read as standard SQL

SpelaionDB knows each engine's SQL: where a statement ends, what is a string, a name or a
comment. A few engines have no such knowledge yet, and their SQL is read as standard SQL:

- **Arrow Flight SQL** (any server that speaks it) and **GizmoSQL**;
- **InfluxDB 3** (a Flight SQL connection);
- **H2** and **HSQLDB** files;
- an engine of a plugin you added, when the plugin names no dialect.

The connection form says so under *Safety*.

## What works and what is not offered

A script, the statement under the cursor, `${name}` variables, `:name` parameters, session setup
and history work as on any engine. Statements end at `;`, strings are `'…'`, names `"…"`, and
comments `--` and `/* … */`. H2 is also read with `//` comments, `/* … */` inside `/* … */`, and
names in backquotes, as it reads them. A script that H2 would cut elsewhere if the database reads
`[…]` names (its SQL Server mode) asks before running.

**Not offered:** read-only mode and AI agents, editing rows, importing or copying rows into them,
searching their data, plans, and commit and rollback. SpelaionDB cannot make them safe without
knowing the server's SQL.

**Confirmations** still ask before `DROP`, `TRUNCATE`, a `DELETE` or `UPDATE` without `WHERE`,
and on a connection whose type confirms changes, before anything that is not clearly a read.

**Text servers read differently.** A backslash before a quote (`'a\'b'`) or a dollar quote
(`$$…$$`) means something else to many servers than to standard SQL. A script that holds one asks
before running and shows the statements as SpelaionDB split them, so you can check them first.
On Arrow Flight SQL, InfluxDB 3 and an added plugin's engine, so does a `--` comment with an old
Mac line end (a carriage return alone) in it: some servers end the comment there and others go on
to the next line.

**On Flight SQL, each statement is sent once, as a query.** A server that takes changes only as
updates refuses them, and its error is shown as it came.

## H2 and HSQLDB files

Pick **H2 (through JDBC)** or **HSQLDB (through JDBC)**, then an existing file with **Browse…**
or a new one with **New database…**: an H2 database is its `.mv.db` file, an HSQLDB one its
`.script` or `.properties` file.

- They need **Java 17 or later** on your computer (found through `JAVA_HOME`, `PATH` or the
  usual install folders). **Test connection** says when there is none.
- Most files have only their administrator (`sa` on H2, `SA` on HSQLDB), with no password:
  leave **User** empty and **Method** on *No password*, and the connection logs in as that
  administrator.
- A file whose owner gave the administrator a password, or added other users, opens with that
  user and password: choose *User and password* under **Method**, type the user (empty is the
  administrator) and the password. As with a server, **Save password** keeps it in your system
  keychain, never in the connection file; unticked, SpelaionDB asks for it each time it opens.
  A connection file may say the same by hand:

  ```toml
  engine = "h2"
  database = "~/data/shop.mv.db"
  user = "OWNER"
  password = { secret = "keychain" }
  ```

  SQLite and DuckDB files have no users: a connection of theirs with `user` or `password` is
  refused when it loads.
- A file someone sent cannot run code on your computer: its Java functions, triggers and linked
  tables do nothing, and H2's file and network functions (`FILE_READ`, `CSVREAD`…) are refused.
- Derby is not supported.

## GizmoSQL

Its DuckDB backend opens as `gizmosql` or as a generic Flight SQL connection. Its **SQLite
backend is refused**, with a message that says so: it runs every statement twice.
