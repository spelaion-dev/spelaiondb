# Firebird, OrientDB, Couchbase, SurrealDB and Harper

These engines have steps or limits of their own. For what each supports, see the
[supported engines reference](../reference/engines.md).

In short:

| Engine | Port | Query language | Cancel a running query | Read-only mode and AI agents |
| --- | --- | --- | --- | --- |
| Firebird 3, 4, 5 | server's | Firebird SQL | No | Offered |
| OrientDB 3.x | 2480 | OrientDB SQL | No | Not offered |
| Couchbase Server 7.6+ | 8093 (18093 with TLS) | SQL++ (N1QL) | Yes | Not offered |
| SurrealDB 4 | 8000 | SurrealQL | No | Not offered |
| Harper 5 | 9925 | Harper's SQL | No | Not offered |

Where read-only mode and AI agents are not offered, SpelaionDB has no safeguard of its own to
make a session read-only. The confirmations still ask before dropping anything or changing
every record.

For OrientDB, Couchbase, SurrealDB and Harper each statement is sent in a request of its own,
so a transaction cannot span statements.

## Firebird

Firebird 3, 4 and 5, with no Firebird client installed. The **Database** is its path on the
server (`/var/lib/firebird/data/app.fdb`) or an alias.

- A running query **cannot be cancelled**: it runs until the server finishes it.
- Firebird has no TLS: use an [SSH tunnel](connections-tunnels.md).
- Scripts may use `SET TERM`, and `EXECUTE BLOCK` and procedures keep the `;`s of their body.
- Read-only mode and AI agents read in a read-only transaction, which writes no row. A
  sequence (generator) can still move on through a function called from a `SELECT`, because
  sequences are outside transactions.

## OrientDB

OrientDB 3.x through its HTTP port, one database per connection, with a user and a password of
that database (new databases have no default users).

- Write OrientDB's own SQL: `/* */` is its only comment, names may be quoted with backticks, and
  a script block (`IF`, `WHILE`, `FOREACH`) keeps the `;`s inside its braces.
- `BEGIN`, `COMMIT` and `ROLLBACK` on their own are refused, while a block runs whole, in one
  request.
- A running query **cannot be cancelled**: the HTTP API has no way to.
- The explorer lists the database's classes (vertices, edges and the others) and opens one with
  a bounded `SELECT`.
- Gremlin is not supported.

## Couchbase

Couchbase Server 7.6 or later through its Query Service, with a user of the cluster.

- **Database** is optional: a bucket name shows only that bucket in the explorer; otherwise
  every bucket the user may read is listed, each scope as `bucket.scope` with its collections.
- Write SQL++ (N1QL): `--` and `/* */` are comments, names may be quoted with backticks, and a
  statement names its keyspace as `bucket.scope.collection`.
- `BEGIN WORK`, `START TRANSACTION`, `COMMIT`, `ROLLBACK` and `SAVEPOINT` are refused.
- A collection without an index is read by a sequential scan, which sees a write a moment
  later; create a primary index for a collection you write and read at once.
- Opening a collection runs a bounded `SELECT` with each document's key first, as `META().id`.

## SurrealDB

SurrealDB 4 through its HTTP port, with a root, namespace or database user.

- The database is written `namespace/database` (`main/main` on a new server). The tab's
  database picker lists the databases the user may see and moves the tab to another.
- Write SurrealQL: `--`, `#`, `//` and `/* */` are comments, names may be quoted with backticks
  or `⟨…⟩`, and a block (`IF`, `FOR`, `{ … }`) keeps the `;`s inside its braces.
- Nothing lasts past a statement: `LET` holds for one statement (put it in a block to use it),
  and `USE` is refused (use the picker). A whole transaction, from `BEGIN` to `COMMIT` or
  `CANCEL`, is one statement and runs in one request.
- A `/` after a keyword that could start a regular expression or divide, where the two would
  run different things, is refused: put what it divides in parentheses.
- The explorer lists the database's tables (relation tables apart) and opens one with a
  bounded `SELECT`.
- Record users and live queries are not supported.

## Harper

Harper 5 (formerly HarperDB) through its operations API, with a Harper user.

- **Database** is optional: a database name shows only that database in the explorer;
  otherwise every database the user may read is listed, each with its tables.
- Write Harper's SQL: `SELECT`, `INSERT`, `UPDATE` and `DELETE`, naming each table as
  `database.table`. Names go in backticks or brackets; `'…'` and `"…"` are both strings.
- A statement must begin with its keyword followed by a space. SpelaionDB refuses, before
  sending, one that begins with a comment or has a line break right after its first word.
- Harper's SQL cannot create databases or tables: make them in Harper's Studio or its
  operations API.
- Harper goes on with a running query after SpelaionDB stops waiting for it.
- Opening a table runs ``SELECT * FROM `database`.`table` LIMIT 200``.
