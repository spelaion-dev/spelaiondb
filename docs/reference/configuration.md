# Configuration files

The keys of every configuration file, written from the JSON schemas the program validates them with. Each file starts with a `#:schema` line that names its schema, so an editor with TOML support completes and checks the keys as you type; the files the program writes already have it.

## Connection files

A connection: `.spelaion/connections/<folders>/<id>.toml`.

Schema: `https://spelaion.dev/schema/db/connection.schema.json`

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `engine` | `Engine` | yes |  |  |
| `schema_version` | integer | yes |  | Format version of this file. |
| `all_databases` | true or false | no |  | PostgreSQL only: the connection opens every database its server lists (ADR-074), instead of naming them in `databases`; never both, and never behind a `pooler`. |
| `cleartext_password` | true or false | no |  | MySQL and MariaDB only: allow the `mysql_clear_password` authentication plugin, which bastions such as Warpgate ask for (SDB-396). The password then travels as it is: the core refuses to connect unless TLS is verified (`verify-ca` or `verify-full`) or the connection goes through an SSH tunnel. |
| `connect_timeout` | integer | no |  | Seconds the database may take to answer when connecting: the TCP connection, TLS and the login (ADR-032). 15 when absent; database servers only. A tunnel's hops have their own `connect_timeout` in the tunnel file. |
| `database` | text | no |  | Database; for SQLite and DuckDB, the file path (relative to the repository root). |
| `databases` | list of text | no |  | MySQL, MariaDB and SQL Server: the databases the explorer and the database picker show (SDB-396), by name; all when absent. PostgreSQL: the other databases of its server the connection opens (ADR-074), its own `database` always included; only its own when absent. At most 500 names, of up to 128 characters each. |
| `description` | text | no |  | What the database is for, in the user's words: shown as the connection's tooltip and to agents in `list_connections`. It may span lines; at most 2000 characters. |
| `engine_kind` | text | no |  | A named protocol-compatible server chosen in the picker. For display only. |
| `env` | text | no |  | Connection type (ADR-029): `dev`, `test`, `prod` (or `production`) or the id of a type in `connection-types.toml`; its badge and safeguards apply. Any other text is a plain label with no behaviour. |
| `external_engine` | text | no |  | With `engine = "external"` only, and always there: the engine, by the name its plugin's manifest gives it (`foodb`), served by a plugin the user added themselves that is not part of SpelaionDB (ADR-041, ADR-055). It names an engine, never a plugin: no file, address or hash, so nothing here can install one or point to one. A connection whose engine no added plugin serves says so and does not open. |
| `file_folder` | true or false | no |  | DuckDB only: `database` is a folder of CSV, TSV and Parquet files, opened as an in-memory database with one view per file, always read-only (SDB-316). Nothing outside the folder can be read and nothing is written to it; agents never see it. |
| `host` | text | no |  |  |
| `keepalive` | integer | no |  | Seconds of idleness after which the app sends the server a keep-alive (ADR-028), so a firewall or the server's own idle timeout does not end an idle session. None while a transaction is open. Off when absent or 0; database servers only. |
| `kubernetes` | `KubernetesConfig` | no |  | Reach the database with `kubectl port-forward` to a resource of a cluster (ADR-015): `port` is then the resource's port and `host` is only the name TLS checks. With a Kubernetes network profile in `tunnel` (ADR-050), only what the profile leaves out. |
| `local_port` | integer, 0 to 65535 | no |  | A fixed port on 127.0.0.1 for this connection's end of its SSH tunnel, so other tools can use it too. A free port when absent (from the personal `[tunnels]` range, if set). |
| `masking` | `MaskingConfig` | no |  | Columns whose values the app shows as `••••••` (ADR-051): in the grid, copies, exports, statistics and agents' answers. |
| `mcp` | `McpConfig` | no |  |  |
| `name` | text | no |  | Display name. If missing, the identifier (the file path) is used. |
| `password` | `SecretSpec` | no |  | Reference to the secret, never the value: `{ secret = "keychain" }`. As `user`: a server's, or an H2 or HSQLDB file's; never SQLite's or DuckDB's. |
| `pooler` | `PoolerMode` | no |  | PostgreSQL only: a connection pooler such as PgBouncer stands between the app and the server (SDB-396). `transaction` (its transaction mode): each transaction may run on another server connection, so no prepared statement and no session state is relied on; what is session state cannot be kept and is refused (`[session]`, `read_only`) or says so (the editor's schema). `session`: as a direct connection. Direct when absent. |
| `port` | integer, 0 to 65535 | no |  |  |
| `read_only` | true or false | no |  | Read-only (ADR-053): only reads, session settings and transaction control run, and the engine's own read-only mode is set where it has one (the file opened read-only on SQLite and DuckDB, read-only transactions on PostgreSQL, MySQL and MariaDB). |
| `session` | `SessionConfig` | no |  | How every new session starts (ADR-037): setup statements, the default schema and the isolation level, applied each time a session opens (reconnecting included). |
| `sqlite3` | text | no |  | SQLite with a tunnel: the file is on the tunnel's last hop, opened by its `sqlite3` (ADR-018); this names that program when it is not `sqlite3` on the PATH. |
| `statement_timeout` | integer | no |  | Seconds a statement run from the editor may take before it is cancelled and fails as timed out (ADR-035); none when absent or 0. A run can set its own. Unlike `connect_timeout`, it counts once connected, for every engine. |
| `tags` | list of text | no |  | Short labels to find and group connections (`billing`, `eu`, `reporting`…): at most 20, of up to 32 characters each, without commas, and unique ignoring case. |
| `tls` | `TlsConfig` | no |  |  |
| `tunnel` | text | no |  | Name of a tunnel (a network profile) in `.spelaion/tunnels/`. With a Kubernetes profile (ADR-050), `[kubernetes]` may set what the profile leaves out, such as the resource. |
| `user` | text | no |  | The user it logs in as: a server's, or one of an H2 or HSQLDB file's own users (without one, the file's administrator: `sa` on H2, `SA` on HSQLDB). SQLite and DuckDB files have no users and take none (SDB-544). |

### `Engine`

One of:

- `postgres`
- `sqlite`
- `mysql`
- `mariadb`
- `duckdb`
- `sqlserver`
- `clickhouse`
- `trino`
- `presto`
- `flightsql`
- `dremio`
- `gizmosql`
- `hive`
- `spark`
- `kyuubi`
- `impala`
- `elasticsearch`
- `opensearch`
- `solr`
- `meilisearch`
- `mongodb`: MongoDB, and the servers that speak its protocol (FerretDB). Its language is not SQL: the core reads it and sends requests (ADR-056).
- `redis`: Redis, and the servers that speak its protocol (Valkey). Its language is not SQL: the core reads each command line and sends its arguments (ADR-056).
- `oracle`: Oracle Database, served only by its plugin, on Oracle's thin driver (ADR-059).
- `libsql`: libSQL (`sqld`, Turso): SQLite's SQL behind Hrana over HTTP, served only by its plugin (ADR-058).
- `cassandra`: Apache Cassandra, and the servers that speak its protocol (ScyllaDB). Its language, CQL, is shaped like SQL but is not SQL: sent as text, read by the core's own lists (ADR-056).
- `tdengine`: TDengine, through taosAdapter's REST API. Its SQL is shaped like SQL but its own (super tables, tags): sent as text, read by the core's own lists (ADR-056).
- `neo4j`: Neo4j, a graph database served only by its plugin over its HTTP Query API. Its language, Cypher, is not SQL: the core reads each statement and sends it as a request (ADR-056).
- `databend`: Databend, served only by its plugin over its HTTP query API. It enforces no read-only mode (SDB-350): no read-only connection and no agents.
- `spanner`: Google Cloud Spanner (GoogleSQL), served only by its plugin over its REST API. The access token is the password. No read-only mode and no agents yet.
- `h2`: H2's database files, opened through SpelaionDB's JDBC bridge, a plugin that runs the user's Java (ADR-059). No read-only mode and no agents.
- `hsqldb`: HSQLDB's database files, through the same JDBC bridge as H2 (ADR-059).
- `external`: An engine served by a plugin the user added themselves, which is not part of SpelaionDB (ADR-041, point 5; ADR-055, point 5): the connection's `external_engine` names which. It has no read-only mode and agents never see it.
- `firebird`: Firebird 3 to 5, served by its plugin over Firebird's wire protocol (SDB-319). Its read barrier is a read-only transaction, read back from `MON$TRANSACTIONS`. A running statement can be cancelled (SDB-547).
- `firestore`: Google Cloud Firestore, served only by its plugin over its REST API (SDB-336). Its language is the query builder of Firestore's libraries, read by the core (ADR-056); its credentials are a service account key the core signs with, or an access token (ADR-095). A connection with a host is the emulator, without credentials. No read-only mode and no agents.
- `orientdb`: OrientDB 3.2, a multi-model (document and graph) database served only by its plugin over the server's HTTP API, one database per connection. Its SQL is shaped like SQL but its own: sent as text, one statement per request, read by the core's own lists (ADR-056). No read-only mode and no agents.
- `couchdb`: Apache CouchDB 3, a document database served only by its plugin over its HTTP API. Its language is the core's HTTP requests (a method, a plain path, a JSON body), the same the search engines use; the explorer shows its databases as schemas. No read-only mode and no agents.
- `surrealdb`: SurrealDB 4, a multi-model database served only by its plugin over the server's HTTP API. A connection's database is a namespace and a database, `namespace/database`, which the tab's picker changes. SurrealQL is shaped like SQL but its own: sent as text, one statement (or one whole transaction) per request, read by the core's own lists (ADR-056). No read-only mode and no agents.
- `couchbase`: Couchbase Server 7.6 and later, served only by its plugin over the cluster's Query Service. Its SQL++ (N1QL) is shaped like SQL but its own: sent as text, one statement per request, read by the core's own lists (ADR-056). `database`, when set, is the one bucket the explorer shows. No read-only mode and no agents.
- `harper`: Harper 5 (formerly HarperDB), served only by its plugin over its operations API. Its SQL subset is shaped like SQL but read by AlaSQL, not standard SQL: sent as text, one statement per request, read by the core's own lists (ADR-056, ADR-096). `database`, when set, is the one database the explorer shows. No read-only mode and no agents.

### `IsolationLevel`

A transaction isolation level (ADR-037), as SQL names it.

One of:

- `read-uncommitted`
- `read-committed`
- `repeatable-read`
- `serializable`
- `snapshot`: SQL Server only, where the database allows snapshot isolation.

### `KubernetesConfig`

The cluster resource a connection reaches through `kubectl port-forward` (ADR-015).

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `context` | text | no |  | Context of the kubeconfig; its current context when absent. |
| `kubeconfig` | text | no |  | A kubeconfig file instead of the default one (`KUBECONFIG` or `~/.kube/config`). |
| `kubectl` | text | no |  | The `kubectl` executable; `kubectl` on the PATH when absent. |
| `namespace` | text | no |  | The context's namespace when absent. |
| `resource` | text | no |  | `svc/<name>`, `pod/<name>` or `deployment/<name>`. Left out only when the connection's Kubernetes network profile names it (ADR-050). |

### `MaskingConfig`

A connection's column masking (ADR-051). Patterns match result column names, ignoring case: `*` is any characters, `?` one character, and a pattern without them is a name. Masking keeps values off the screen, the clipboard, files and agents' answers in normal work; it is not access control (an alias such as `SELECT email AS e` gets past it).

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `always` | list of text | no |  | Columns to mask (`*password*`, `email`, `card_number`). |
| `never` | list of text | no |  | Columns to leave visible although a pattern of `always`, or one of the user's own patterns, matches them (`email_verified`). Never a connection type's `mask_columns`. |

### `McpConfig`

What an agent can do with this connection (ADR-008).

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `exposed` | true or false | no | `false` | Visible to agents. Off by default. |
| `functions` | list of text | no |  | Functions agents may call on this connection besides the engine's own harmless built-ins (ADR-072, point 3): a name (`order_total`), a schema and a name (`reporting.order_total`), a name prefix (`st_*`) or every function of one schema (`analytics.*`). An entry without a schema allows calls written without one; one with a schema allows calls written with it. A bare `*` is refused. It never allows a function that reaches outside the database. |
| `max_rows` | integer | no |  | Maximum rows per response. |
| `writes` | `WritePolicy` | no | `"deny"` | What agents may do (ADR-019, ADR-071): `deny` (read only, the default), `confirm` (writes through `execute_write` once a person approves each one in the app; refused while the app is closed) or `allow` (writes through `execute_write` unattended). |

### `PoolerMode`

How a PostgreSQL pooler hands out server connections (SDB-396).

One of:

- `session`: A server connection for the whole session: as a direct connection.
- `transaction`: A server connection for each transaction (PgBouncer's transaction mode).

### `SecretSpec`

Reference to a secret. Accepted forms: `keychain`, `keychain:<name>`, `env:<VARIABLE>`, `op://<vault>/<item>/<field>`, `cmd:<command>` and `prompt` (asked when connecting).

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `secret` | text | yes |  |  |

### `SessionConfig`

How every new session of a connection starts (ADR-037). Applied in this order when a session opens: the isolation level, the default schema, then the setup statements.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `ignore_setup_errors` | true or false | no |  | A setup statement the database rejects is skipped instead of failing the session. A statement refused because it writes on a read-only connection still refuses it. |
| `isolation` | `IsolationLevel` | no |  | The isolation level of the session's transactions; the server's default when absent. PostgreSQL, MySQL, MariaDB and SQL Server (`snapshot` only there). |
| `schema` | text | no |  | Where unqualified names are found when a session opens: `search_path` on PostgreSQL (this schema, then `public`), the database on MySQL and MariaDB, `SET schema` on DuckDB. SQL Server and SQLite have no per-session schema. |
| `setup` | text | no |  | SQL run on every new session, split into statements like the editor does (`SET search_path TO app, public;`, `SET TIME ZONE 'UTC';`…). Sent as written: `${…}` variables are not expanded here. On a read-only connection, on Production and in agents' sessions it may only read or change session settings; a statement that writes refuses the session. At most 20000 characters. |

### `TlsConfig`

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `ca` | text | no |  | Certificate (PEM) of the authority, relative to the repository root or with `~/`. |
| `cert` | text | no |  | Client certificate (PEM) to log in without a password (ADR-022): PostgreSQL, MySQL and MariaDB. Relative to the repository root or with `~/`. |
| `key` | text | no |  | Private key (PEM) of the client certificate. Never inside the repository: `~/…`, an absolute path or a `${user.…}` variable. |
| `mode` | `TlsModeConfig` | no | `"prefer"` |  |

### `TlsModeConfig`

Same names as libpq's `sslmode`.

One of:

- `disable`
- `prefer`
- `require`
- `verify-ca`
- `verify-full`

### `WritePolicy`

One of:

- `deny`
- `confirm`
- `allow`

## Network profile files

A network profile (ADR-027): `.spelaion/tunnels/<name>.toml`. SSH hops, after a proxy or an AWS SSM session, or one of those alone; or a Kubernetes cluster (ADR-050).

Schema: `https://spelaion.dev/schema/db/tunnel.schema.json`

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `schema_version` | integer | yes |  |  |
| `before` | `BeforeConfig` | no |  | A program run before the route opens, and waited for (ADR-076). It may stand alone: a profile that only prepares a direct route. |
| `connect_timeout` | integer | no |  | Seconds each hop may take to answer and finish the SSH handshake (authentication, which may wait for the person, is not counted). 15 when absent. |
| `hops` | list of `HopConfig` | no |  | Hops in order; the last one is the one that reaches the database. None with a proxy that reaches the database alone, with Kubernetes, or with only a `[before]`. |
| `keepalive_count` | integer | no |  | Unanswered keep-alives before the tunnel is closed as down (`ServerAliveCountMax`). 3 when absent; 0 never gives up. |
| `keepalive_interval` | integer | no |  | Seconds without hearing from a server before sending it an SSH keep-alive (OpenSSH's `ServerAliveInterval`), so a NAT or firewall does not drop an idle tunnel. 15 when absent; 0 sends none. |
| `kubernetes` | `KubernetesProfileConfig` | no |  | `kubectl port-forward` through a cluster, shared by every connection that names this profile (ADR-050). It has no hops or proxy. |
| `proxy` | `ProxyConfig` | no |  | A SOCKS5, SOCKS4 or HTTP proxy (ADR-027): the first hop is reached through it or, with no hops, it reaches the database itself. |
| `ssm` | `SsmConfig` | no |  | AWS SSM Session Manager port forwarding through a managed node (ADR-050): the first hop is reached through it or, with no hops, it reaches the database itself. |

### `BeforeConfig`

The program a network profile runs before its route opens (ADR-076): an argument list, never a line of shell. The route opens once it exits with 0. It must be safe to run twice.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `program` | text | yes |  | A program's name (found on the PATH), an absolute path or one under the home folder (`~/…`). A repository profile's cannot be a file inside the repository. |
| `args` | list of text | no |  | Its arguments, each its own text. Only `${user.…}` variables are expanded. |
| `timeout` | integer | no |  | Seconds it may take before it is stopped and the opening fails, at most 600. 30 when absent. |

### `HopConfig`

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `host` | text | yes |  |  |
| `user` | text | yes |  |  |
| `auth` | list of `SshAuth` | no | `["agent"]` | Methods to try, in order. Defaults to `["agent"]`. |
| `command` | text | no |  | External command used as the transport, like `ProxyCommand` (`%h` and `%p`). Requires trusting the repository. |
| `identity_file` | text | no |  | A specific private key (it also filters the agent's keys). |
| `password` | `SecretSpec` | no |  |  |
| `port` | integer, 0 to 65535 | no |  |  |

### `KubernetesProfileConfig`

A Kubernetes network profile (ADR-050): the settings of `[kubernetes]` in a connection (ADR-015), shared. Each one is set here or in the connection that uses the profile, never in both; the resource may be left to each connection.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `context` | text | no |  | Context of the kubeconfig; its current context when absent here and in the connection. |
| `kubeconfig` | text | no |  | A kubeconfig file instead of the default one (`KUBECONFIG` or `~/.kube/config`). |
| `kubectl` | text | no |  | The `kubectl` executable; `kubectl` on the PATH when absent. |
| `namespace` | text | no |  | The context's namespace when absent here and in the connection. |
| `resource` | text | no |  | `svc/<name>`, `pod/<name>` or `deployment/<name>`; when absent, each connection names its own. |

### `ProxyConfig`

A tunnel's proxy (ADR-027).

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `host` | text | yes |  |  |
| `port` | integer, 0 to 65535 | yes |  |  |
| `type` | `ProxyType` | yes |  | `socks5` (the proxy resolves the target's name), `socks4` (SOCKS4 for an IPv4 target, SOCKS4a for a name; no password, no IPv6 target) or `http` (`CONNECT`). |
| `password` | `SecretSpec` | no |  | Reference to the secret, never the value, as for hops. Only with `user`, and never for `socks4`, which sends the user as its user id and has no password. |
| `user` | text | no |  |  |

### `ProxyType`

One of:

- `socks5`
- `socks4`
- `http`

### `SecretSpec`

Reference to a secret. Accepted forms: `keychain`, `keychain:<name>`, `env:<VARIABLE>`, `op://<vault>/<item>/<field>`, `cmd:<command>` and `prompt` (asked when connecting).

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `secret` | text | yes |  |  |

### `SshAuth`

One of:

- `agent`
- `key`
- `password`
- `keyboard-interactive`

### `SsmConfig`

AWS SSM in a network profile (ADR-050). It holds no secret: the AWS CLI uses the user's own credentials.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `target` | text | yes |  | The managed node: an instance (`i-…`), on-premises (`mi-…`) or ECS target. |
| `aws` | text | no |  | The AWS CLI executable; `aws` on the PATH (or in its installer's folder) when absent. |
| `profile` | text | no |  | The AWS CLI profile; its default when absent. |
| `region` | text | no |  | The AWS region; the AWS CLI's default when absent. |

## Connection types files

Connection types (ADR-029): `.spelaion/connection-types.toml` (the team's, shared in git) and `connection-types.toml` in the personal directory, with the same format.

Schema: `https://spelaion.dev/schema/db/connection-types.schema.json`

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `schema_version` | integer | no | `1` |  |
| `types` | table of `ConnectionTypeConfig` | no | `{}` | One table per type, by id (lowercase letters, digits, `-` and `_`). `dev`, `test` and `prod` are the built-in ones: defining them changes their looks or adds safeguards. |

### `ConnectionTypeConfig`

One connection type. Safeguards only add up: a layer can turn one on, never off.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `close_idle_after` | integer | no |  | Close a session after this many seconds without use. Never while a transaction is open; nothing reconnects by itself. Off when absent or 0. |
| `close_idle_transaction_after` | integer | no |  | Roll back an editor tab's transaction left open this many seconds without use, after a warning in the tab (ADR-081). A session in use is never touched, and nothing is committed. Off when absent or 0; otherwise 60 to 86400. |
| `confirm_agent_writes` | true or false | no |  | A person approves each agent's write in the app before it runs (ADR-071). |
| `confirm_data_changes` | true or false | no |  | The editor asks before any statement that is not a read, and table edits are confirmed (what Production does). |
| `confirm_execution` | true or false | no |  | The editor asks before running any script. |
| `description` | text | no |  |  |
| `manual_commit` | true or false | no |  | Editor tabs start with auto-commit off: changes wait for Commit (ADR-031). |
| `mask_columns` | list of text | no |  | Columns every connection of this type masks (ADR-051), as `[masking] always` patterns. They add up across layers, and no connection's `never` unmasks them. |
| `name` | text | no |  |  |
| `smart_commit` | true or false | no |  | The first statement that is not a read switches an auto-commit tab to manual commit, until that transaction is committed or rolled back (ADR-031). On for Production. |
| `tone` | `Tone` | no |  | The tone of its badge, from the app's palette (it looks right in both themes). |
| `waive_confirm_data_changes` | true or false | no |  | The personal file only (ADR-098): this user is not asked before data changes in the editor on this type, unless a team defines it. Dropping, truncating and changing every row still ask. An error in a team's file. |
| `waive_confirm_execution` | true or false | no |  | The personal file only (ADR-098): this user is not asked before every run in the editor on this type, unless a team defines it. An error in a team's file. |
| `waive_smart_commit` | true or false | no |  | The personal file only (ADR-101): this user's writes in the editor on this type commit as they run instead of switching the tab to manual commit, unless a team defines it. `manual_commit`, idle rollback and the questions stay. An error in a team's file. |

### `Tone`

The tones a connection type's badge can have: a fixed palette the app draws for the light and the dark theme (ADR-029).

One of:

- `neutral`
- `green`
- `blue`
- `amber`
- `red`

## Personal configuration file

Personal configuration: `<user config>/spelaiondb/user.toml`. Never goes to git.

Schema: `https://spelaion.dev/schema/db/user.schema.json`

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `masking` | `UserMasking` | no |  | Columns masked on every connection on this computer (ADR-051). |
| `schema_version` | integer | no | `1` |  |
| `tunnels` | `TunnelPreferences` | no |  |  |
| `vars` | table of text | no | `{}` | Values for `${user.<name>}` in the repository's connections. |

### `TunnelPreferences`

Personal settings of every SSH tunnel on this computer.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `port_max` | integer, 0 to 65535 | no |  |  |
| `port_min` | integer, 0 to 65535 | no |  | Local ports for tunnels are taken from `port_min` to `port_max` (both included), for a firewall that only allows some; any free port when absent. Both or neither. |

### `UserMasking`

The user's own masking patterns, for every connection (ADR-051).

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `always` | list of text | no |  | Columns to mask, as a connection's `[masking] always` patterns. A personal connection's `never` may leave one of them visible; a repository connection's cannot. |
