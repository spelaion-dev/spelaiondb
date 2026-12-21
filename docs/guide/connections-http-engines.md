# Firebird, OrientDB, Couchbase, SurrealDB and Harper

| Engine | Port | Query language | Cancel a running query | Read-only mode and AI agents |
| --- | --- | --- | --- | --- |
| Firebird 3, 4, 5 | server's | Firebird SQL | Yes | Offered |
| OrientDB 3.x | 2480 | OrientDB SQL | No | Not offered |
| Couchbase Server 7.6+ | 8093 (18093 with TLS) | SQL++ (N1QL) | Yes | Not offered |
| SurrealDB 4 | 8000 | SurrealQL | No | Not offered |
| Harper 5 | 9925 | Harper's SQL | No | Not offered |

Where read-only mode is not offered, the confirmations still ask before dropping anything or
changing every record.

On OrientDB, Couchbase, SurrealDB and Harper, each statement is sent on its own, so a
transaction cannot span several statements.

## Firebird

No Firebird client is needed. **Database** is the file's path on the server
(`/var/lib/firebird/data/app.fdb`) or an alias.

- Firebird has no TLS: reach it through an [SSH tunnel](connections-tunnels.md).
- Scripts may use `SET TERM`; `EXECUTE BLOCK` and procedures keep the `;` inside their body.
- In read-only mode a sequence (generator) can still move on, when a `SELECT` calls a function
  that advances it.

## OrientDB

One database per connection, with a user of that database (new databases have no default users).

- `/* */` is the only comment, and names may be quoted with backticks. A script block (`IF`,
  `WHILE`, `FOREACH`) runs whole.
- `BEGIN`, `COMMIT` and `ROLLBACK` on their own are refused.
- The explorer lists the database's classes. Gremlin is not supported.

## Couchbase

A user of the cluster, through its Query Service.

- **Database** is optional: a bucket name shows only that bucket; otherwise the explorer lists
  every bucket the user may read, with its scopes and collections.
- Name a collection as `bucket.scope.collection`. Transaction statements are refused.
- A collection without an index may not show a write right away: create a primary index on a
  collection you write and read at once.

## SurrealDB

A root, namespace or database user.

- The database is written `namespace/database` (`main/main` on a new server). The tab's database
  picker moves the tab to another one; `USE` is refused.
- Each statement runs on its own: `LET` lasts for one statement (put it in a block to keep it),
  and a whole transaction, from `BEGIN` to `COMMIT`, counts as one statement.
- Record users and live queries are not supported.

## Harper

Harper 5 (formerly HarperDB), through its operations API, with a Harper user.

- **Database** is optional: a database name shows only that database; otherwise the explorer
  lists every database the user may read.
- Write `SELECT`, `INSERT`, `UPDATE` and `DELETE`, naming each table as `database.table`.
- Create databases and tables in Harper's Studio or its API: its SQL cannot.
- A query you stop waiting for keeps running in Harper.
