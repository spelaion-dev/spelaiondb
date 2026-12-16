# Function lists by engine

The built-in functions agents may call on each engine, and what is left off. The rule, and how to
add your own functions to a connection, are in [Functions agents may call](mcp-functions.md).
Where a call needs an entry, **bold** says so: the function is refused to agents until the
connection lists it in `[mcp] functions`.

## PostgreSQL, CockroachDB and YugabyteDB

One list, for PostgreSQL and the servers that speak its protocol and get agents: about two
thousand built-ins of `pg_catalog` that only compute (text, numbers, dates, JSON, arrays,
aggregates and window functions, the catalog's own `pg_get_…` and `format_type`, sizes,
`random()`, `gen_random_uuid()`, `nextval()`…).

Left off: what reads files, reaches other servers, runs SQL given as text, changes the session or
the server, takes locks or waits (`pg_sleep`, `set_config`, `pg_advisory_xact_lock`, `lo_get`,
`pg_notify`, `setval`…).

**An extension's functions (PostGIS's `st_*`, for example), your team's own functions, and
CockroachDB's and YugabyteDB's own functions need an entry.**

## MySQL, MariaDB and OceanBase

One list for the three: about five hundred built-ins that only compute (text, numbers, dates,
JSON, spatial functions, aggregates and window functions, `now()`, `uuid()`, `rand()`,
`database()`, `version()`, MariaDB's `nextval()`…). It comes from the servers' own help tables and
is checked against MySQL 8.4 and MariaDB 11.4. A built-in only one of the two has is on the list
for both, and the other server answers that it does not exist.

Left off: what waits or burns time (`sleep`, `benchmark`, `master_pos_wait`…), changes the session
(`last_insert_id`, with or without an argument), reads other sessions' locks, the server's
threads, accounts, binary log or key file, and the data dictionary's internal functions.

**Stored functions (`mydb.order_total`) and loadable functions (`CREATE FUNCTION … SONAME`) need
an entry.**

- On MySQL a function's name matches in any letter case, quoted or not. A quoted call
  (`` `count`(x) ``) is never the built-in, since the server looks it up among the database's
  stored functions.
- A database's name is compared as written (`Reporting.f` is not allowed by `reporting.*`), since
  the server may tell them apart.

## ClickHouse

Two lists, from the server's own `system.functions` and `system.table_functions`, checked against
ClickHouse 25.8.

**Functions.** About sixteen hundred built-ins that only compute (text, numbers, dates, JSON,
arrays and lambdas, maps, geo, hashes, aggregates and window functions). Every aggregate is also
callable with the combinators' suffixes (`countIf`, `sumArrayIf`, `uniqState`) and parameters
(`quantile(0.5)(x)`). Left off:

- what only waits (`sleep`);
- dictionaries (`dictGet…`, whose source may be another server, a URL or a program) and the
  regions' dictionaries;
- what reads the server's files, disks, binary or certificate;
- `hasColumnInTable` (it can connect to another host) and `getClientHTTPHeader` (the request's
  headers may carry the connection's credentials);
- what writes to the server's log or to Keeper.

**Table functions.** Only those that read nothing outside the server, since a ClickHouse agent's
barrier is the session's `readonly` setting, which stops writes and not reads: generators
(`numbers`, `zeros`, `generateRandom`, `values`…) and the server's own tables (`merge`, `view`,
`loop`, `mergeTreeIndex`…). `dictionary`, `format` and every table function that reads files,
URLs, buckets, lakes or other servers stay off.

**A user's SQL or executable function needs an entry.**

ClickHouse's names are case-sensitive, so a call is compared as written, quoted or not: `LOWER`
and `Count` pass because the server reads those functions in any letter case, `toString` only
written so. An entry without quotes is the name in lower case (`my_udf`); quote one that has
capitals (`'"myUdf"'`).

## Trino and Presto

One list each, from each server's `SHOW FUNCTIONS`, checked against Trino 479 and Presto 0.295:
their built-ins, all of which only compute (text, numbers, dates, JSON, arrays and lambdas, maps,
geospatial, sketches, aggregates and window functions), plus the grammar's own `IF`, `TRY`,
`COALESCE`, `CURRENT_USER`…

Both servers read SQL alike, so an agent of either may call a name of either list; the other
server answers that it does not exist. Both read a function's name in any letter case, quoted or
not. A built-in is written without a catalog: `system.builtin.lower(x)` needs an entry.

**A catalog's functions and your SQL routines (`memory.default.order_total`) need an entry**,
written as the agent calls them (`default.order_total` for a call with the schema only). A
catalog's `system.query` and `raw_query`, which send their text to the database behind the
catalog, stay refused whatever the entries say.

## SQL Server

Over two hundred built-ins that only compute: text, numbers, dates, JSON, aggregates and window
functions, `getdate()`, `newid()`, `rand()`, `hashbytes()`, the metadata functions such as
`object_id()` and `object_definition()`, and the table-valued `string_split()`,
`generate_series()` and full-text `containstable()`. SQL Server lists its built-in functions in
no catalog, so the list is taken from the T-SQL reference and checked against SQL Server 2022.

The methods of its own types are allowed too: `xml`'s `value()`, `query()`, `exist()` and
`nodes()`, `hierarchyid`'s, and `geography`'s and `geometry`'s (`STAsText()`, `STDistance()`…),
with their names written as the server writes them, and the static methods of those types
(`geography::Point(…)`).

Left off: keys, certificates and password hashes (`decryptbykey`, `pwdcompare`,
`loginproperty`…), application locks, cursors, the functions only a trigger may call, and the
`sys` schema's functions (`sys.fn_…`, `sys.dm_…`), which a connection may list by their schema.
`OPENROWSET`, `OPENQUERY`, `OPENDATASOURCE` and four-part names (a linked server) stay refused for
everyone. Babelfish gets no agents.

**A user's scalar function, CLR or not, needs an entry with its schema (`dbo.order_total`). So
does a user's table-valued function, with its schema or without it, and a static method of a
user's type.**

- A built-in's name matches in any letter case, but a bracketed or quoted name without a schema
  (`[len](x)`) is never the built-in.
- A name with a schema is compared as written, brackets or not: `dbo.order_total` allows
  `[dbo].[order_total](x)` but not `dbo.Order_Total(x)`, which a case-sensitive database may hold
  as another function.

## SQLite

One list, for local files and for files on a server (read through the server's `sqlite3` shell):
about two hundred built-ins that only compute (text, dates, JSON, aggregates and window functions,
full-text search's `snippet` and `bm25`, `random()`, `changes()`, `sqlite_version()`…) and its
table-valued functions (`json_each`, `json_tree`, and the pragmas read as tables, such as
`pragma_table_info('t')`).

It comes from the SQLite the app bundles and from the test server's `sqlite3` shell. SQLite's math
functions (`sqrt`, `pow`, `ln`…) and `generate_series` are on it for files on a server, whose shell
has them, and the bundled SQLite answers that they do not exist.

Left off: the shell's own functions (`readfile`, `writefile` and `edit`, refused for everyone, and
`sha3_query`, `usleep`, `fsdir`, `shell_*`…, until each is reviewed), `load_extension`, and what
writes or logs (FTS3's `optimize()`, `pragma_optimize`, `sqlite_log`).

**Three virtual tables are refused to agents by name:**

- `sqlite_dbpage`, which reads and writes the database file's raw pages (deleted rows included;
  the bundled SQLite leaves it out, a server's `sqlite3` shell may have it);
- `pragma_optimize`, which may write;
- `dbstat`, which reads how the file's pages are used.

Each is refused as a table (`select * from dbstat`) as well as a call, with any schema
(`main.dbstat`) or quoting, in a join, a subquery or a CTE, and as the target of a write or read
inside one. No entry lifts them, nor `sha3_query`, which runs the SQL it is given as text. Any
other virtual table read without arguments (`select * from pragma_database_list`) is a table to
the list, as any relation is.

**Functions an extension adds (SpatiaLite's, a vector extension's) need an entry.** SQLite has no
functions written in SQL, so a connection's entries matter only for those. A name matches in any
letter case, quoted or not, as SQLite looks it up, and no schema names a built-in.

## DuckDB

DuckDB has no list, and will not get one: its barrier is the engine's own setting
(`enable_external_access = false`), which no function can get around, so a list would refuse
queries without stopping anything. Its agents keep only the names refused for everyone.

## Other engines

Each other engine's list comes in a release of its own. Until then its agents may call any
function except the ones refused for everyone by name, and `[mcp] functions` changes nothing.
