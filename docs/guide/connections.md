# Adding connections

The activity bar gives access to connections, query history, saved queries and settings.
Use the connections icon to show or hide the explorer. Drag its right edge to resize it;
double-click the edge to reset its width. The focused edge can also be moved with the arrow keys.

The **+** button at the top of the sidebar opens **Add connection**: pick a database from the
catalog (grouped as relational, analytical and NoSQL; engines without a driver yet are shown
as *coming soon*; some engines' SQL is read as standard SQL, see
[Connections read as standard SQL](#connections-read-as-standard-sql); the
[supported engines reference](../reference/engines.md) lists every engine and what each supports), fill in its form, **Test connection** and **Save**. You can also paste a
connection URL (`postgres://user:pass@host:5432/db?sslmode=require`, `mysql://…`,
`mariadb://…`, `sqlserver://…`, their `jdbc:` forms, `sqlite:path` or `duckdb:path`): it
picks the engine and fills host,
port, database, user, SSL mode and the password field (which is saved like a typed one).

- **Save in:** *Project* writes `.spelaion/connections/<folder>/<name>.toml` in the
  repository, shared through git; *Personal* keeps it in your personal directory. With several
  repositories open, each one is a choice of its own, named as in the explorer; importing
  connections asks the same. A pasted connection is always personal.
- **Password:** saved in the system keychain, asked every time, or read from an environment
  variable. It is never written to the connection file.
- **AI agents:** in the Options tab, **Expose to AI agents** lets `spelaiondb mcp` see the
  connection, and **Agents can** says what they may do there (ADR-019, ADR-071):
  - **Only read** (`[mcp] writes = "deny"`, the default, so the key is left out): agents read,
    and every write is refused.
  - **Write after I approve** (`writes = "confirm"`): each write an agent sends waits until you
    approve it in SpelaionDB; you see the statement as it will run, and deny it or let it run.
    With the app closed nobody can be asked, so agents' writes on the connection are refused at
    once. See [Approving writes](mcp.md#approving-writes).
  - **Read and write** (`writes = "allow"`): agents write without asking anyone. On a
    connection whose type confirms data changes, such as Production, the form warns that
    agents will change its data unattended and points at **Write after I approve**.

  In every case the barriers decide which statements agents may write (one at a time; never
  `DROP`, `TRUNCATE` or a change to every row), and a read-only connection never lets them
  write. A connection type can also ask for your approval (**Approve each write from AI
  agents** in Settings → Connection types): its connections then ask before each agent's write
  even when they say **Read and write**, and the form says so. The built-in Production type
  does not ask unless you or your team turn it on.

  **Functions agents may call** (`[mcp] functions`, ADR-072), under **Agents can**, lists the
  functions agents may call on the connection besides the database's own functions that only
  compute: one entry per line, such as `st_*` (every function whose name starts with `st_`),
  `reporting.order_total` or `analytics.*` (every function of one schema). The form shows the
  core's reason beside an entry it refuses, such as a bare `*`, and saves the list trimmed, each
  entry once; an empty field removes the key. On a repository's connection the list is written
  to the repository's file, and the repository's trust asks for the change to be reviewed. See
  [Functions agents may call](mcp.md#functions-agents-may-call).
- **SSH:** choose a tunnel, or create and edit one with **New tunnel…** / **Edit tunnel…**:
  the hops in order (the last one reaches the database), each with its host, user and
  authentication (SSH agent, including Pageant, a private key file, a password or
  keyboard-interactive 2FA). **Test tunnel** opens every hop. Hop passwords go to the
  keychain or are asked when connecting; key paths in project tunnels are stored relative
  to the repository or as `~/…`, so they work for the whole team. A tunnel in use by a
  connection cannot be deleted.
  An encrypted key (OpenSSH or PuTTY `.ppk`) asks for its passphrase when a tunnel opens; an
  agent (Pageant, the OpenSSH agent) is tried first. Tick **Remember in the system keychain**
  in that question to keep the passphrase in the system keychain (Credential Manager on
  Windows, Keychain on macOS, the Secret Service on Linux), under the key file's path: every
  tunnel that uses the same file then opens without asking. It is off by default and never
  written to a file. To forget it, open the tunnel and choose **Forget remembered passphrase**
  under the key file; it is also forgotten when a hop stops using that file and no other does,
  and dropped when it no longer opens the key (it is then asked again).
  A tunnel (a network profile) can also go through a **proxy**, in front of its first hop or
  alone, with no hops: `type` is `socks5` (the proxy resolves the names), `socks4` (SOCKS4 for
  an IPv4 address, SOCKS4a, where the proxy resolves the name, for a host name) or `http`
  (`CONNECT`). SOCKS4 sends `user` as its user ID and has no password: a `password` for it is
  refused, and so is an IPv6 address as the target (use a host name or SOCKS5).

  ```toml
  # .spelaion/tunnels/corp.toml
  [proxy]
  type = "socks5"            # or "socks4", "http"
  host = "proxy.corp.example"
  port = 1080
  user = "${user.proxy_user}"
  password = { secret = "keychain" } # not with socks4
  ```
- **SQLite and DuckDB:** pick an existing file with **Browse…**, or create an empty
  database with **New database…** (it never replaces an existing file).
- **H2 and HSQLDB files:** pick **H2 (through JDBC)** or **HSQLDB (through JDBC)**, then an
  existing file with **Browse…** (an H2 database is its `.mv.db` file, an HSQLDB one its
  `.script` or `.properties` file) or a new one with **New database…**. They open through
  SpelaionDB's JDBC bridge, a plugin that runs in the Java runtime on your computer: it needs
  Java 17 or later (found through `JAVA_HOME`, `PATH` or the usual install folders), and
  **Test connection** says so when there is none. A connection logs in as the file's
  administrator (`sa` on H2, `SA` on HSQLDB) with no password; a file with another user or a
  password does not open yet. A file someone sent cannot make the bridge run code: Java
  functions and triggers it defines, H2's functions written as source code and its linked
  tables do nothing, H2's file and network functions (`FILE_READ`, `FILE_WRITE`, `CSVREAD`,
  `CSVWRITE`, `LINK_SCHEMA`) are refused even when you type them, and HSQLDB's `LOAD_FILE` and
  text tables reach only the database's own folder. Their SQL is read as standard SQL, so
  read-only mode, AI agents, editing rows, importing and the rest are not offered: see
  [Connections read as standard SQL](#connections-read-as-standard-sql). Derby is not supported.
- **A folder of CSV and Parquet files:** pick **CSV / Parquet folder** and choose the folder.
  Each `.csv`, `.tsv` (also gzipped), `.parquet` and dBase or FoxPro `.dbf` file in it is
  shown as a table named after the file, read by DuckDB with its own types; you can also query
  a file of the folder by its path (`select * from 'orders.csv'` with the full path, or
  `select * from read_dbf('…/clients.dbf')`). A `.dbf` table brings its memos from the `.dbt`
  or `.fpt` file next to it, and its text is read in the code page its file names. The connection is always
  read-only: nothing outside the folder can be read, nothing is written to it, and AI agents
  never see it. The file says `engine = "duckdb"`, `database = "<folder>"` and
  `file_folder = true`. A file DuckDB cannot read gets no table; files added later appear
  when you reconnect.
- **GizmoSQL:** its DuckDB backend opens as `gizmosql` or as the generic Arrow Flight SQL
  connection. **Its SQLite backend is refused** as soon as it connects, with a message that says
  so: it runs every statement twice (one `INSERT` adds two rows), so SpelaionDB does not use it,
  not even to read.
- **A SQLite file on a server:** in the SSH tab, choose a tunnel whose last hop holds the
  file, and write its path on that server. SpelaionDB runs that server's `sqlite3` (3.37 or
  later, in its safe mode, which refuses commands that touch the server's files) through
  the tunnel: the file is never copied, and the server's own locks keep it safe while its
  application writes. The last hop must allow running commands, not only port forwarding.
  Cancelling a query ends that session (`sqlite3` stops when interrupted); reconnect to go
  on.
- **Firebird:** Firebird 3, 4 and 5, with no Firebird client installed. The
  database is its path on the server (`/var/lib/firebird/data/app.fdb`) or an alias. A running
  query **cannot be cancelled yet**: it runs until the server finishes it. Firebird has no TLS:
  use an SSH tunnel. Scripts may use `SET TERM`, and `EXECUTE BLOCK` and procedures keep the `;`s
  of their body. Read-only mode and AI agents read in a read-only transaction, which writes no
  row; a sequence (generator) can still move on through a function called from a `SELECT`,
  because sequences are outside transactions.
- **OrientDB:** OrientDB 3.x through its HTTP port (2480 by default), one database per
  connection, with a user and a password of that database (new databases have no default
  users). Write OrientDB's own SQL: `/* */` is its only comment, names may be quoted with
  backticks, and a script block (`IF`, `WHILE`, `FOREACH`) keeps the `;`s inside its braces.
  Each statement is sent in a request of its own, so a transaction cannot span statements:
  `BEGIN`, `COMMIT` and `ROLLBACK` on their own are refused, while a block runs whole, in one
  request. A running query **cannot be cancelled**: the HTTP API has no way to, so it runs until
  the server finishes it. The explorer lists the database's classes (vertices, edges and the
  others) and opens one with a bounded `SELECT`. Read-only mode and AI agents are not offered:
  SpelaionDB has no read barrier for OrientDB yet; the guard still asks before dropping a class
  or changing every record. Gremlin is not supported.
- **Couchbase:** Couchbase Server 7.6 or later through its Query Service (port 8093 by default,
  18093 with TLS), with a user of the cluster. The **Database** is optional: a bucket name shows
  only that bucket in the explorer; otherwise every bucket the user may read is listed, each
  scope as `bucket.scope` with its collections. Write SQL++ (N1QL): `--` and `/* */` are
  comments, names may be quoted with backticks, and a statement names its keyspace as
  `bucket.scope.collection`. Each statement is sent in a request of its own, so a transaction
  cannot span statements: `BEGIN WORK`, `START TRANSACTION`, `COMMIT`, `ROLLBACK` and `SAVEPOINT`
  are refused. A running query can be cancelled. A collection without an index is read by a
  sequential scan, which sees a write a moment later; create a primary index for a collection you
  write and read at once. Opening a collection runs a bounded `SELECT` with each document's key
  first, as `META().id`. Read-only mode and AI agents are not offered: SpelaionDB has no read
  barrier for Couchbase yet; the guard still asks before dropping anything or changing every
  document.
- **SurrealDB:** SurrealDB 4 through its HTTP port (8000 by default), with a root, namespace or
  database user. The database is written `namespace/database` (`main/main` on a new server);
  the tab's database picker lists the namespaces' databases the user may see and moves the tab
  to another. Write SurrealQL: `--`, `#`, `//` and `/* */` are comments, names may be quoted
  with backticks or `⟨…⟩`, and a block (`IF`, `FOR`, `{ … }`) keeps the `;`s inside its braces.
  Each statement is sent in a request of its own, so nothing lasts past it: `LET` holds for one
  statement (put it in a block to use it), and `USE` is refused (use the picker). A whole
  transaction, from `BEGIN` to `COMMIT` or `CANCEL`, is one statement and runs in one request.
  A `/` after a keyword that could start a regular expression or divide, where the two would
  run different things, is refused: put what it divides in parentheses. A running query
  **cannot be cancelled**: the HTTP API has no way to. The explorer lists the database's tables
  (relation tables apart) and opens one with a bounded `SELECT`. Read-only mode and AI agents
  are not offered: SpelaionDB has no read barrier for SurrealDB yet; the guard still asks
  before removing a table or changing every record. Record users and live queries are not
  supported.
- **Harper:** Harper 5 (formerly HarperDB) through its operations API (port 9925 by default),
  with a Harper user. The **Database** is optional: a database name shows only that database in
  the explorer; otherwise every database the user may read is listed, each with its tables.
  Write Harper's SQL: `SELECT`, `INSERT`, `UPDATE` and `DELETE`, naming each table as
  `database.table`. Names go in backticks or brackets; `'…'` and `"…"` are both strings. Harper
  reads a statement's kind from the text before its first space, so a statement must begin with
  its keyword followed by a space: SpelaionDB refuses one that begins with a comment or has a
  line break right after its first word, before sending it. Its SQL cannot create databases or
  tables: make them in Harper's Studio or its operations API. Each statement is sent in a request
  of its own, and a running query cannot be cancelled: Harper goes on with it after SpelaionDB
  stops waiting. Opening a table runs `SELECT * FROM \`database\`.\`table\` LIMIT 200`.
  Read-only mode and AI agents are not offered: SpelaionDB has no read barrier for Harper yet;
  the guard still asks before an `UPDATE` or `DELETE` without `WHERE`.
- **Other databases of the server (PostgreSQL and SQL Server):** the **Databases** choice
  says what the connection opens besides its own database: nothing (**Only** its database),
  **These databases too** (one name per line; PostgreSQL's names are case-sensitive, SQL
  Server's are not), or **Every database of the server**. Each database opens in a session of
  its own with this connection's settings (read-only mode, type, masking, route), logged into
  that database, and the explorer and a tab's database selector show them (see
  [Explorer](explorer.md) and [Running SQL](editor.md)). AI agents only ever reach the
  connection's own database. On SQL Server, **Only** its database keeps what a SQL Server
  connection always did: a tab's selector lists every database and changes with `USE`; a file
  that already listed databases shows the same ones, now also in the explorer. A SQL Server
  connection with a list never moves a session with `USE` itself, and a session setup that does
  fails the session. Babelfish keeps its own database. A statement can still name another
  database (`other.dbo.t`) or `USE` it, as the server allows: the list is what SpelaionDB opens,
  not a permission.
- **Kubernetes:** a connection can go through **Kubernetes** instead of an SSH tunnel, in
  its own tab of the form: pick a context of your kubeconfig, a namespace, the resource type
  (service, pod or deployment), its name and its port, every list read from `kubectl` as you
  go. SpelaionDB runs `kubectl port-forward` with your kubeconfig (so EKS, GKE or AKS
  authentication works as in your terminal). Connections to the same resource and port share
  one `kubectl`, stopped with the last one; if it exits, the connection shows `kubectl`'s
  message and is not restarted on its own. In the file it is a `[kubernetes]` section:

  ```toml
  [kubernetes]
  context = "prod-eks"      # default: the current context
  namespace = "shop"        # default: the context's namespace
  resource = "svc/postgres" # svc/…, pod/… or deployment/…; `port` is its port
  ```

  Several databases behind one cluster can share a **Kubernetes network profile**: in the
  Kubernetes tab, **New profile…** saves the context, namespace, kubeconfig file and `kubectl`
  program once (and the resource too, if you want), and every connection that picks the profile
  only chooses what it leaves empty, usually the resource. A setting comes from the profile or
  from the connection, never both. In the files, the profile is a tunnel file with a
  `[kubernetes]` table, and the connection names it with `tunnel = "…"`:

  ```toml
  # .spelaion/tunnels/prod-cluster.toml
  [kubernetes]
  context = "prod-eks"
  namespace = "shop"
  kubeconfig = "${user.kubeconfig}" # each person's own path

  # .spelaion/connections/orders.toml
  tunnel = "prod-cluster"
  [kubernetes]
  resource = "svc/orders"
  ```

- **AWS SSM:** a network profile can start with an **AWS SSM** Session Manager session
  instead of a bastion: in the network profile editor choose the **AWS SSM** route and give the
  managed node (`i-…` or `mi-…`), and optionally the region, the AWS profile and the AWS CLI
  program. SpelaionDB runs `aws ssm start-session` with your AWS credentials (sign in first,
  for example with `aws sso login`); it needs the AWS CLI v2 and the Session Manager plugin, and
  says which is missing. Without hops, the connection's host is reached from the managed node:
  `localhost` is a port on the node itself, and any other host (an RDS or ElastiCache endpoint)
  is reached through it. With hops, the first hop is reached through the session (SSH over SSM).
  In the file:

  ```toml
  # .spelaion/tunnels/aws-prod.toml
  [ssm]
  target = "i-0123456789abcdef0"
  region = "eu-west-1"
  profile = "${user.aws_profile}"
  ```

Testing a connection writes nothing. Saving never overwrites an existing connection.

The **⋯** menu next to each connection has **Edit…** and **Delete…**. Editing keeps the same
file: only the values you change are rewritten, so comments and settings the form does not
show (such as `mcp.max_rows`) survive. Deleting asks for confirmation, removes the file and
the password saved in the keychain, and leaves open tabs without a connection.

To share connections and tunnels through a git repository, see
[Sharing connections with a team](team.md).

## Oracle: read-only mode and AI agents

On Oracle, read-only mode and agents rest on the database, not on SpelaionDB: SpelaionDB
cannot make an Oracle session read-only by itself. It offers them only when the database
keeps the connection's user read-only and nothing in the database can write for that user.
That needs **Oracle Database 23ai or later** and a DBA.

**What the DBA sets**, for the user the connection logs in as (here `app_reader`):

```sql
-- The database keeps the user read-only (23ai and later).
ALTER USER app_reader READ ONLY;

-- The user may read the dictionary views SpelaionDB checks, either all of them at once:
GRANT SELECT_CATALOG_ROLE TO app_reader;
-- or only those five, run as SYS (SYSTEM cannot grant them):
GRANT SELECT ON SYS.DBA_DB_LINKS TO app_reader;
GRANT SELECT ON SYS.DBA_OBJECTS TO app_reader;
GRANT SELECT ON SYS.DBA_USERS TO app_reader;
GRANT SELECT ON SYS.DBA_HOST_ACES TO app_reader;
GRANT SELECT ON SYS.DBA_LIBRARIES TO app_reader;
```

`SELECT_CATALOG_ROLE` is broader: it lets the user, and so the agents, read every schema's
entries in the dictionary. The user must be a local user of its pluggable database, not a common
user (`C##…`).

**What the database must not have.** A read-only user cannot write, but code owned by a
writable user can write for it. Each of these is such a way, and the database must have none:

- **No database link**, public or private. A link opens a session of its own as the link's
  user, who is not read-only. A writable user's code reaches that user's own private link
  even when the read-only session cannot see the link, so every link counts, not only the ones
  `app_reader` can see. A database that uses links is not offered.
- **No Java outside Oracle's own schemas.** A writable user's Java can open a connection back
  into the database and commit.
- **No network access entry (`connect` host ACE) for a user outside Oracle's own schemas.**
  Without one, no code can reach a service (`UTL_HTTP`, `UTL_TCP`) that writes back.
- **No library outside Oracle's own schemas.** An external procedure needs one.

**What SpelaionDB checks.** Every time a session opens, after a reconnect too, SpelaionDB asks
the database whether the user is read-only (the dictionary's answer, and a `ROLLBACK` it must
refuse) and whether any of the above exists. Before each agent's read it asks again about
links, Java, network entries and libraries, because a writable user can create one at any
time. If an answer is not the right one, the session does not open, or the agent's read is
refused, and the message says which answer it was. **Test connection** shows the same check
and what to ask the DBA. It counts links and the rest, and never lists their names.

- A user made read-only, or writable again, while the app is connected: the session keeps
  what the user was when it connected. Reconnect to check again.
- A link (or Java, a network entry, a library) created later stops agents' reads at their next
  read.
- **Agents never write on Oracle**, whatever the connection allows.

## Connections read as standard SQL

SpelaionDB reads each engine's SQL with a dialect of its own: where a statement ends, what is a
string, a name or a comment. A few engines have none yet, and their SQL is read as standard
SQL under the engine's own name: **Arrow Flight SQL** (any server that speaks it),
**GizmoSQL**, **InfluxDB 3** (a Flight SQL connection), **H2** and **HSQLDB** (through the JDBC
bridge), and an engine of a plugin you added whose plugin names none of SpelaionDB's dialects.
**Dremio** is not one of them: SpelaionDB reads its SQL with a dialect of its own.
Their form says so under *Safety*. The standard reading is not knowledge of the server: it
says where statements end, nothing else.

- **What is read:** statements end at `;`; strings are `'…'` (a quote inside is doubled,
  `'it''s'`); names are `"…"`; comments are `--` to the end of the line and `/* … */`. A
  script, the statement under the cursor, `${name}` variables, `:name` parameters (written into
  the statement as standard literals), session setup and history work as on any engine.
- **What is not offered:** read-only mode and AI agents, whatever the server says about itself:
  SpelaionDB has no safeguard of its own for them there. Nor editing rows, importing or copying
  rows into them, searching their data, plans or transaction controls (commit and rollback):
  each needs values written or bound in a way the server is known to read, and SpelaionDB
  keeps them off whatever the engine's plugin offers.
- **What the confirmations know:** they ask what they ask everywhere (`DROP`, `TRUNCATE`, a
  `DELETE` or `UPDATE` without `WHERE`, and on a connection whose type confirms changes,
  whatever SpelaionDB cannot show to be a read), but they know less of the server than on an
  engine with a dialect of its own.
- **On a Flight SQL connection, each statement is sent once, as a query request.** SpelaionDB
  never chooses the update request instead and never sends a statement a second time, not even
  after an error or a lost connection. A server that takes changes only as update requests
  refuses them, and its error is shown as it came.

**Where servers are known to read otherwise.** Some text means something else to many servers
than to the standard:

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

## MongoDB Atlas DNS seeds

A MongoDB connection can name a DNS seed in its **Host** field, for example
`mongodb+srv://cluster.example.mongodb.net`. Keep the port at its default and put the user,
password and database in their own fields. A whole credential-bearing Atlas URL is not a host.
In a connection file:

```toml
schema_version = 1
engine = "mongodb"
host = "mongodb+srv://cluster.example.mongodb.net"
database = "shop"
user = "shop-user"
password = { secret = "keychain" }
```

The core queries `_mongodb._tcp.<host>` for SRV records and `<host>` for TXT, using this
machine's DNS configuration before opening a route. Every SRV target must be within the
seed's parent domain. One target and its DNS port are used for the session; the plugin does
not discover other members, poll DNS or retry a query. Reconnect explicitly to resolve again.
At most one TXT record is accepted; only `authSource` and `replicaSet` may come from it.
Any other option, repeated option, invalid target or failed lookup stops the connection.

SRV always requires TLS with a trusted certificate for the resolved server name, even when
the connection's TLS setting asks for less. With an SSH network profile the resolved server
and DNS port are the tunnel's target, and its real hostname is kept for TLS. The
MongoDB plugin uses its fixed-route transport to verify that name while reaching only the
socket supplied by the core. TLS is never weakened to make a route work. SRV with Kubernetes
forwarding is not supported.

MongoDB plugin 0.1.1 is pinned for this support. DNS discovery and its validation are tested
against a local DNS stand-in, and the plugin is tested against a local TLS replica set,
including through SSH. A real Atlas cluster has **not been tested**.

## Firestore

A Firestore connection names its database as Google does:
`projects/<project>/databases/<database>`, where the default database is `(default)`.

**Google's own Firestore.** Leave **Emulator address** empty. SpelaionDB connects to
`firestore.googleapis.com` with verified TLS and sends the credential to no other host. The
credential goes in **Service account key or access token**:

- **A service account key.** Paste the whole JSON file Google gives. SpelaionDB keeps four of
  its fields in the system keychain (the account's e-mail, the key's id, the private key and the
  project). It signs one-hour tokens with the key and renews them while the connection is open,
  so the plugin never sees the key.
- **Your own Google account.** In the connection file, use a reference that prints a token,
  for example `password = { secret = "cmd:gcloud auth print-access-token" }`. Such a token is
  not renewed yet: when Google refuses it after an hour, reconnect.

SpelaionDB never reads `GOOGLE_APPLICATION_CREDENTIALS`, gcloud's own files or the metadata
server.

**The emulator.** Type its address and port. It is reached over plain HTTP and takes no
credential, so the form asks for none, and a connection file with a host and a password is
refused.

```toml
schema_version = 1
engine = "firestore"
database = "projects/shop-prod/databases/(default)"
password = { secret = "keychain" }
```

**Queries** use the query builder of Firestore's own libraries. SpelaionDB reads each one and
sends Firestore the exact query it read:

```js
collection("users").where("age", ">=", 18).orderBy("age", "desc").limit(50)
collectionGroup("orders").where("status", "in", ["paid", "sent"])
doc("users/alice")
```

- **Methods:** `where`, `orderBy`, `limit`, `offset`, `select` and an optional `get()`.
- **Operators:** `==`, `!=`, `<`, `<=`, `>`, `>=`, `array-contains`, `array-contains-any`, `in`
  and `not-in`.
- **Values:** JSON, plus `timestamp("…")` and `ref("path")`.

Anything else, writes included, is refused before it is sent. Results show one row per
document:

- `_id` comes first: the document's id, or its path in a collection group.
- Then the fields of the first rows, as typed columns.
- Last comes a `…` column with whatever did not fit.

Opening a collection in the explorer shows its first 200 documents.

**Not available:**

- writes;
- read-only mode and AI agents;
- subcollections in the explorer;
- aggregations.

Google's servers themselves have **not been tested**: the tests run against Google's emulator.

## CouchDB

A CouchDB connection reaches CouchDB 3 through its HTTP API (port 5984 by default), with TLS
when the connection asks for it. The user and password log in with HTTP Basic; without a user,
the server answers as it answers anyone. JWT and proxy authentication are not supported.

**Database** is optional for a server administrator, whose explorer lists every database. Any
other user names a database there: CouchDB lets only administrators list the server's
databases, so the explorer shows just that one.

**Requests** are written as CouchDB's documentation writes them: a method, a path from `/` and
an optional JSON body on the lines below. A script holds several; each starts with a method at
the start of a line, and `#` starts a comment line:

```http
# Open orders, newest first
POST /orders/_find
{"selector": {"status": "open"}, "sort": [{"created": "desc"}], "limit": 50}

GET /orders/_design/reports/_view/by_customer?group=true
```

- The path is plain. `%` escapes, `..`, `//`, `#` and a host are refused before anything is
  sent, so a document whose id needs escaping is read with `_find` or `_all_docs` instead.
  Query parameters go after `?`, each once.
- Before anything runs, the core asks before deleting a database, a design document or an index,
  and before `_purge`. On a `prod`/`production` connection it also asks before any write, and
  before what it does not classify: the server's configuration, nodes and sessions, `_users`,
  `_replicator`, replications, a database's `_security`, and a design document's `_show`,
  `_list`, `_update` and `_rewrite` functions.
- A running request can be cancelled.

**Results:**

- A Mango query shows one row per document, `_id` and `_rev` first. When no index served the
  query, CouchDB's warning comes as a notice.
- A view, `_all_docs` and `_changes` show one row per element.
- A document or any other answer shows as one row.
- Columns are the fields of the first rows, as typed columns. Last comes a `…` column with
  whatever did not fit.

**The explorer** lists each database. In it are `_all_docs`, each design document (Mango indexes
marked as such) and each design document's views. Opening `_all_docs` runs a Mango query and
opening a view reads it, 200 rows at most; opening a design document shows it.

**Not available:**

- read-only mode and AI agents;
- results streamed as they arrive (an answer is read whole, up to 64 MiB).

Tested against CouchDB 3.5.3, the official image, directly and through SSH. TLS is tested in the
plugin's repository.

## Importing from other clients

**Import from DBeaver…** (in the same window) reads DBeaver's workspace, or a folder you
choose, and lists its connections: PostgreSQL, MySQL, MariaDB, SQL Server, SQLite and DuckDB
ones can be imported,
with their folder, environment (DBeaver's connection type) and SSH tunnel (one SpelaionDB tunnel
per bastion and user, shared by the connections that use it). The user names and passwords
DBeaver saved are read from its credentials file; the passwords go to the system keychain only
if you tick that option, and are asked when connecting otherwise. A name already taken gets
` (DBeaver)` added; nothing existing is overwritten.

Since 0.8.0 the same window also imports from DataGrip (and the other JetBrains IDEs),
TablePlus, HeidiSQL, MySQL Workbench 8.0, pgAdmin and Beekeeper Studio: see the
[0.8.0 release notes](../releases/v0.8.0.md).
