# Adding connections

Use the **+** button at the top of the sidebar to open **Add connection**. Pick a database from
the catalog (grouped as relational, analytical and NoSQL; engines without a driver yet are shown
as *coming soon*), fill in its form, choose **Test connection**, then **Save**. The
[supported engines reference](../reference/engines.md) lists every engine and what each supports.

Testing a connection writes nothing. Saving never overwrites an existing connection.

## Paste a connection URL

Paste a URL instead of filling the form and SpelaionDB picks the engine and fills host, port,
database, user, SSL mode and the password field. The password is saved like a typed one.

```text
postgres://user:pass@host:5432/db?sslmode=require
```

Accepted forms: `postgres://`, `mysql://`, `mariadb://`, `sqlserver://`, their `jdbc:` forms,
`sqlite:path` and `duckdb:path`.

## Choose where to save it and how to keep the password

- **Save in:** *Project* writes `.spelaion/connections/<folder>/<name>.toml` in the repository,
  shared through git (see [Sharing connections with a team](team.md)). *Personal* keeps it in
  your personal directory. With several repositories open, each one is a choice of its own,
  named as in the explorer. A pasted connection is always personal.
- **Password:** saved in the system keychain, asked every time, or read from an environment
  variable. It is never written to the connection file.

## Let AI agents use the connection

In the Options tab, **Expose to AI agents** lets `spelaiondb mcp` see the connection, and
**Agents can** says what they may do there:

| Choice | File | What happens |
| --- | --- | --- |
| **Only read** (default) | `writes = "deny"`, or no key | Agents read; every write is refused. |
| **Write after I approve** | `writes = "confirm"` | Each write waits until you approve it in SpelaionDB; you see the statement as it will run. With the app closed, writes are refused at once. |
| **Read and write** | `writes = "allow"` | Agents write without asking anyone. On a connection type that confirms changes, such as Production, the form warns about this and points at **Write after I approve**. |

In every case the safeguards decide which statements agents may write (one at a time; never
`DROP`, `TRUNCATE` or a change to every row), and a read-only connection never lets them write.

A connection type can also ask for your approval (**Approve each write from AI agents** in
Settings → Connection types): its connections then ask before each agent's write even when they
say **Read and write**, and the form says so. The built-in Production type does not ask unless
you or your team turn it on.

**Functions agents may call** (`[mcp] functions`), under **Agents can**, lists the functions
agents may call besides the database's own functions that only compute. Write one entry per
line:

```text
st_*                   every function whose name starts with st_
reporting.order_total  one function
analytics.*            every function of one schema
```

The form shows the reason beside an entry it refuses, such as a bare `*`, and saves the list
trimmed, each entry once; an empty field removes the key. On a repository's connection the list
is written to the repository's file, and trusting the repository asks for the change to be
reviewed.

See [Approving writes](mcp-approving-writes.md) and
[Functions agents may call](mcp-functions.md).

## Open a file or a folder

| Source | How |
| --- | --- |
| **SQLite** or **DuckDB** file | Pick it with **Browse…**, or create an empty database with **New database…** (it never replaces an existing file). |
| **CSV / Parquet folder** | Pick the folder. See below. |
| **SQLite file on a server** | In the SSH tab, choose a tunnel whose last hop holds the file and write its path on that server. See below. |
| **H2** or **HSQLDB** file | See [connections read as standard SQL](connections-standard-sql.md#h2-and-hsqldb-files). |

**A folder of CSV and Parquet files.** Each `.csv`, `.tsv` (also gzipped), `.parquet` and dBase
or FoxPro `.dbf` file in the folder is shown as a table named after the file, read by DuckDB
with its own types. You can also query a file by its path:

```sql
select * from 'orders.csv';                  -- with the full path
select * from read_dbf('…/clients.dbf');
```

A `.dbf` table brings its memos from the `.dbt` or `.fpt` file next to it, and its text is read
in the code page its file names. The connection is always read-only: nothing outside the folder
can be read, nothing is written to it, and AI agents never see it. A file DuckDB cannot read
gets no table; files added later appear when you reconnect. In the connection file it is
`engine = "duckdb"`, `database = "<folder>"` and `file_folder = true`.

**A SQLite file on a server.** SpelaionDB runs that server's `sqlite3` (3.37 or later, in its
safe mode, which refuses commands that touch the server's files) through the tunnel. The file
is never copied, and the server's own locks keep it safe while its application writes. The last
hop must allow running commands, not only port forwarding. Cancelling a query ends that
session: reconnect to go on.

## Open other databases of the same server

For PostgreSQL and SQL Server, the **Databases** choice says what the connection opens besides
its own database:

- **Only** its database.
- **These databases too:** one name per line (PostgreSQL's names are case-sensitive, SQL
  Server's are not).
- **Every database of the server.**

Each database opens in a session of its own with this connection's settings (read-only mode,
type, masking, route), logged into that database. The explorer and a tab's database selector
show them (see [Explorer](explorer.md#other-databases-of-the-server-postgresql-and-sql-server) and [Running SQL](editor-databases.md)). AI agents only ever reach
the connection's own database.

On SQL Server, **Only** its database keeps the tab's selector listing every database, changing
with `USE`. A SQL Server connection with a list never moves a session with `USE` itself, and a
session setup that does fails the session. Babelfish keeps its own database.

A statement can still name another database (`other.dbo.t`) or `USE` it, as the server allows:
the list is what SpelaionDB opens, not a permission.

## Edit or delete a connection

The **⋯** menu next to each connection has **Edit…** and **Delete…**.

- Editing keeps the same file: only the values you change are rewritten, so comments and
  settings the form does not show (such as `mcp.max_rows`) survive.
- Deleting asks for confirmation, removes the file and the password saved in the keychain, and
  leaves open tabs without a connection.

## More about connections

- [SSH tunnels, proxies, Kubernetes and AWS SSM](connections-tunnels.md): reach a database
  that is not directly open to you.
- [Importing from other clients](connections-import.md): bring in what DBeaver, DataGrip and
  others already have.
- [Engines that reach the server over HTTP](connections-http-engines.md): Firebird, OrientDB,
  Couchbase, SurrealDB and Harper.
- [MongoDB Atlas, Firestore and CouchDB](connections-document-stores.md).
- [Connections read as standard SQL](connections-standard-sql.md): Arrow Flight SQL, GizmoSQL,
  InfluxDB 3, H2 and HSQLDB.
- [Oracle: read-only mode and AI agents](connections-oracle.md): what a DBA must set up.
