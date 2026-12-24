# Test environment

PostgreSQL 17, MySQL 8.4, MariaDB 11.4 and SQL Server 2022 behind two chained SSH bastions:

```
host ──127.0.0.1:2221──► bastion1 ──(mid network)──► bastion2 ──(data network)──► postgres:5432
                                                                                  mysql:3306
                                                                                  mariadb:3306
                                                                                  sqlserver:1433
```

- The bastions only allow port forwarding (`direct-tcpip`): they give no shell.
- `proxy` (ADR-027): SOCKS5 (Dante) on `127.0.0.1:11080` and HTTP `CONNECT` (tinyproxy) on
  `127.0.0.1:13128`, user `proxyuser`, password `proxy-pass`. It is on the bastions' and the
  databases' networks, so it reaches `bastion2` and `postgres` by name. Tests:
  `SPELAION_TEST_SOCKS=127.0.0.1:11080 SPELAION_TEST_HTTP_PROXY=127.0.0.1:13128`.
- `bastion2` and `postgres` only resolve from inside the chain.
- `bastion2` also listens like an old server (SDB-562, ADR-097), with only AES-CTR ciphers, so a
  MAC must be agreed: `bastion2:2200` offers only `hmac-sha1` and `hmac-md5`, `bastion2:2201`
  only `hmac-md5` (`spelaion-ssh`'s `a_server_that_offers_only_sha1_macs_is_reached` and
  `a_server_with_no_mac_in_common_names_both_sides`). An older `bastion2` lacks them: `… up -d
  --wait bastion2` recreates it.
- `bastion-pq` (SDB-639) is the same bastion on OpenSSH 10.6, built from
  `bastion/Dockerfile.openssh-10.6`: `alpine:edge` (no Alpine release has 10.6 yet) with
  `openssh-server~10.6` pinned, so the build fails rather than move to another OpenSSH, and the
  same `sshd_config`. Its `ssh-keygen -A` makes a post-quantum hybrid host key
  (`ssh-mldsa44-ed25519`) beside the classical ones, at each start. `127.0.0.1:2231` offers them
  all; `127.0.0.1:2232` is the same server with only its classical keys, a server that does not
  present a pinned hybrid key. It reaches nothing behind it. Tests:
  `SPELAION_TEST_SSH_PQ=127.0.0.1:2231` (`spelaion-ssh`'s `tests/tunnel.rs`, the hybrid tests).
  An environment started before it lacks it: `… up -d --build --wait bastion-pq` adds it.
- Postgres is also published on `127.0.0.1:15432`, MySQL on `127.0.0.1:13306`, MariaDB
  on `127.0.0.1:13307`, SQL Server on `127.0.0.1:11433`, ClickHouse (HTTP) on `127.0.0.1:18123`,
  Trino on `127.0.0.1:18080`, Presto on `127.0.0.1:18081` and GizmoSQL (Flight SQL) on
  `127.0.0.1:31337`, for tests without SSH
  (`SPELAION_TEST_CLICKHOUSE`, `SPELAION_TEST_TRINO`, `SPELAION_TEST_PRESTO`,
  `SPELAION_TEST_GIZMOSQL`; behind the
  bastions they are `clickhouse:8123`, `trino:8080`, `presto:8080` and `gizmosql:31337`).
- GizmoSQL with its SQLite backend is on `127.0.0.1:31338` (`SPELAION_TEST_GIZMOSQL_SQLITE`, no
  tunnel): that backend runs every statement twice, so SpelaionDB refuses it as it connects, and
  `spelaion-core`'s `tests/flightsql.rs` shows why (SDB-473).
- PgBouncer in transaction mode, in front of `postgres`, is on `127.0.0.1:16432`
  (`SPELAION_TEST_PGBOUNCER`, SDB-396): user and password `spelaion`, database `spelaion`. It
  keeps no prepared statements for its clients and hands each transaction to the server
  connection used least recently (`pgbouncer/pgbouncer.ini`), so a driver that relies on its
  session fails there.
- Oracle Database Free (Oracle's lite image, about 2 GB; a minute or two to start the first
  time) is on `127.0.0.1:11521` (`SPELAION_TEST_ORACLE`; behind the bastions `oracle:1521`):
  user and password `spelaion`, service `FREEPDB1`, made by `oracle/startup` on every start.
  A second, local user, `spelaion_ro` (password `spelaion`), is kept read-only by the database
  itself (`ALTER USER spelaion_ro READ ONLY`, 23ai and later; ADR-080): every write its
  sessions try fails with ORA-28194, and so do their `COMMIT`, `ROLLBACK` and `SAVEPOINT`. It
  may read `spelaion.spelaion_ro_reads` (one row); tests grant it more on their own objects. It
  also holds `SELECT_CATALOG_ROLE`, which the read barrier (ADR-092) needs to read the data
  dictionary (links, Java, network ACEs, libraries) — a DBA grants it, as the guide says.
  `oracle/startup/02-spelaion-ro.sql` makes it, grants the role, and sets it read-only again, on every start.
  The tests that need an administrator (to change a user, make a public database link or read
  `v$session`, or grant a Java permission) connect as `system` with `ORACLE_PWD`. The lite image
  runs Java stored procedures, but not `UTL_HTTP` or `UTL_TCP` (every network access check fails
  with ORA-29332: `SYS.DBMS_NETWORK_ACL_ADMIN` is missing from the root), nor external procedures
  (ORA-28575: no `libagtsh.so`, no `$ORACLE_HOME/hs`), nor XDB's HTTP gateway
  (`DBMS_XDB_CONFIG`'s body is invalid). Its TCPS is a TLS proxy in front of it (the lite image has no `orapki`), on
  `127.0.0.1:12484` and `oracle-tls:2484`, with a certificate for `localhost` and
  `oracle-tls` signed by `keys/ca.crt` (`gen-keys.sh`).
- Oracle Database Free's **full** image (the same 23.26.3 release, about 7 GB) is the optional
  service `oracle-full`, in the Compose profile `oracle-full`. A plain `up` never starts it, and
  CI never runs it. It exists for the channel tests the lite image cannot run (`UTL_HTTP`,
  `UTL_TCP`, external procedures; ADR-092's note of 2026-11-28), which read
  `SPELAION_TEST_ORACLE_FULL=127.0.0.1:11522` and are skipped without it. The same
  `oracle/startup` scripts make `spelaion` and `spelaion_ro`; the tests grant what each channel
  needs as `system` and take it back. Its 3 GiB limit comes on top of the default phase's
  11.5 GiB, so on a 16 GB machine stop `oracle` and `oracle-tls` while it runs. Start it with
  `docker compose -f testing/docker/compose.yaml --profile oracle-full up -d --wait oracle-full`
  and stop it with `docker compose -f testing/docker/compose.yaml --profile oracle-full stop
  oracle-full`.
- Apache Hive 4.0.1's HiveServer2 (with its embedded metastore; about 3 GB, half a minute to
  start) is on `127.0.0.1:11010` without authentication (`SPELAION_TEST_HIVE`; behind the
  bastions `hive:10000`). Its JVM is bounded (`mem_limit`), like every new JVM service here.
  Spark's Thrift server, Kyuubi and Impala are tested in the HiveServer2 plugin's repository.
- OrientDB 3.2.58 (by digest) is on `127.0.0.1:12480`, its HTTP API, database `spelaion`, user
  `admin`, password `spelaion` (`SPELAION_TEST_ORIENTDB`; behind the bastions `orientdb:2480`).
  The image creates no database: the health check creates it. In the `warehouse` profile, with
  CI's second phase, and the Windows smoke's OrientDB step needs it started too. TLS is tested in
  the plugin's repository.
- Couchbase Server Community Edition 8.0.2 (by digest) is on `127.0.0.1:18093`, its Query
  Service, bucket `spelaion`, user `Administrator`, password `spelaion` (`SPELAION_TEST_COUCHBASE`;
  behind the bastions `couchbase:8093`). The image sets nothing up: the health check
  (`couchbase/init.sh`) makes a one-node cluster and the bucket. In the `warehouse` profile, with
  CI's second phase, and the Windows smoke's Couchbase step needs it started too. TLS and
  cancelling are tested in the plugin's repository.
- Harper 5.4.3 (by digest) is on `127.0.0.1:19925`, its operations API, user `admin`, password
  `spelaion` (`SPELAION_TEST_HARPER`; behind the bastions `harper:9925`). The image creates the
  super user from the environment; the tests make their databases and tables. In the
  `warehouse` profile, with CI's second phase, and the Windows smoke's Harper step needs it
  started too. TLS is tested in the plugin's repository.
- libSQL's server (`sqld` 0.24.33) is on `127.0.0.1:18095` without authentication
  (`SPELAION_TEST_LIBSQL`; behind the bastions and the proxies `libsql:8080`). Tokens and TLS
  are tested in its plugin's repository.
- Neo4j 5.26 (community) is on `127.0.0.1:17474`, its HTTP Query API, user `neo4j`, password
  `spelaion-test` (`SPELAION_TEST_NEO4J`; behind the bastions and the proxies `neo4j:7474`).
  TLS is tested in its plugin's repository.
- Databend 1.2.881 is on `127.0.0.1:18320`, its HTTP query API, user `spelaion`, password
  `spelaion-test` (`SPELAION_TEST_DATABEND`; behind the bastions and the proxies
  `databend:8000`). TLS is tested in its plugin's repository.
- Google's Spanner emulator 1.5.28 is on `127.0.0.1:19021`, its REST API, without a login
  (`SPELAION_TEST_SPANNER`; behind the bastions and the proxies `spanner:9020`). The tests
  create its instance and database; TLS is tested in its plugin's repository.
- Google's Firestore emulator (the Google Cloud CLI 594.0.1 `emulators` image, about 1.7 GB)
  is on `127.0.0.1:18085`, its REST API, without a login (`SPELAION_TEST_FIRESTORE`; behind
  the bastions and the proxies `firestore:8080`). It is in the `documents` profile and runs
  with the search engines, in CI's last phase: start it by name. Each test empties and fills
  a project of its own; Google's mode (TLS and a token) is tested in its plugin's repository.
- Apache CouchDB 3.5.3 (the official image, one node) is on `127.0.0.1:15984`, its HTTP API,
  administrator `spelaion`, password `spelaion` (`SPELAION_TEST_COUCHDB`; behind the bastions
  `couchdb:5984`). It is in the `documents` profile and runs with the search engines and the
  Firestore emulator, in CI's last phase, which starts the bastions too for its tunnel test: start
  them by name; the Windows smoke's CouchDB step needs it started too. Each test creates and
  deletes databases of its own. CouchDB locks a user out after
  a few failed logins, so no test logs the administrator in with a wrong password. TLS is tested in
  the plugin's repository.
- SurrealDB 4.0.1 (by digest) is on `127.0.0.1:18010`, its HTTP API, root user `root`, password
  `spelaion`, its data in memory (`SPELAION_TEST_SURREALDB`; behind the bastions
  `surrealdb:8000`). The tests use the server's default namespace and database, `main/main`.
  It is in the `documents` profile and runs with the search engines, in CI's last phase, with
  the two bastions: start it by name; the Windows smoke's SurrealDB step needs it started too.
  TLS and namespace and database users are tested in the plugin's repository.
- SQL Server (Developer edition, Microsoft's image `mcr.microsoft.com/mssql/server:2022-latest`,
  about 1.5 GB): user `sa`, password `Spelaion-test-1`; the tests create the `spelaion`
  database. It encrypts with its own self-signed certificate.
- SSH user: `spelaion`. Every database: user `spelaion`, password `spelaion`, database
  `spelaion`.
- `sqlitehost` (reached through bastion1) holds `/home/spelaion/shop.db` and `other.db`, and
  lets the client run commands (its `sqlite3`), for SQLite on a server (ADR-018).
- MySQL and MariaDB accept TLS with `keys/mysql.crt` (valid for `localhost`, `mysql` and
  `mariadb`).
- The `big` table has 1 M rows with varied types.
- PostgreSQL is the PostGIS image (`postgis/postgis:17-3.5-alpine`), but only the
  `spelaion_gis` database has the extension (`postgres-init/02-postgis.sql`), for the map
  view's tests (ADR-045); `spelaion` stays plain. An older container made from
  `postgres:17-alpine` has no `spelaion_gis`: recreate it with
  `docker compose -f testing/docker/compose.yaml up -d --force-recreate --renew-anon-volumes --wait postgres`
  (the image keeps its data in an anonymous volume, so without `--renew-anon-volumes` the init
  scripts do not run again).
- PostgreSQL accepts TLS (without requiring it) with a certificate signed by `keys/ca.crt`,
  valid for `localhost` and `postgres` (not for `127.0.0.1`): that way `verify-full` and
  `verify-ca` are tested, also through the bastions.
- The user `spelaion_cert` logs in with the client certificate `keys/client.crt` and no
  password (ADR-022): PostgreSQL through `postgres/pg_hba.conf`, MySQL and MariaDB through
  `REQUIRE SUBJECT` (the driver tests create the user).

## Usage

```bash
bash testing/docker/gen-keys.sh
docker compose -f testing/docker/compose.yaml up -d --build --wait
```

Run `gen-keys.sh` first, and again after pulling a change that adds a key (it keeps the ones you
have). Started without a key, Docker puts an empty directory in its place; `oracle-tls` then
exits saying which file is missing, and the next run of `gen-keys.sh` removes the directory.

Generated keys (test values, outside git):
- `keys/id_ed25519`: no passphrase.
- `keys/id_ed25519_pass`: passphrase `spelaion-test`.
- `keys/ca.crt`, `keys/server.crt`, `keys/server.key`: PostgreSQL TLS.
- `keys/client.crt`, `keys/client.key`: client certificate for `spelaion_cert`.

Manual check with OpenSSH:

```bash
ssh -i testing/docker/keys/id_ed25519 -J spelaion@127.0.0.1:2221 -p 22 spelaion@bastion2 -N -L 15432:postgres:5432
```

## ClickHouse's memory on a development machine

The test ClickHouse keeps its data in an anonymous volume, which a plain `docker compose up
--force-recreate` keeps. Before SDB-357 it wrote its own log tables there (`trace_log`,
`text_log`…), which grew for as long as the volume lived and were loaded into memory at every
start: after a few days every query was refused with `MEMORY_LIMIT_EXCEEDED`. Its configuration
(`clickhouse/memory.xml`) no longer writes them and keeps its thread pools small whatever the
number of cores. A volume made before that still holds the old tables: recreate it once with

```bash
docker compose -f testing/docker/compose.yaml up -d --force-recreate --renew-anon-volumes --wait clickhouse
```

## CI memory budget

The main Compose project has a hard limit on every container. CI uses three phases: the default
twenty-four services total **11,760 MiB (11.48 GiB)**; after they stop, Hive, Trino, Presto, InfluxDB, GreptimeDB,
OrientDB, Couchbase, Harper and the two bastions total **9,344 MiB (9.125 GiB)**; after those stop,
Elasticsearch, OpenSearch, Solr, Meilisearch, Firestore, CouchDB, SurrealDB and the two bastions
total **4,480 MiB (4.375 GiB)**. The smoke job starts only the servers its app tests
use, for **9,952 MiB (9.719 GiB)**. Running all thirty-nine at once would total 25,328 MiB
and leave too little room for compilation. Public GitHub `ubuntu-latest` runners have
[16 GB of RAM](https://docs.github.com/en/actions/reference/runners/github-hosted-runners#standard-github-hosted-runners-for-public-repositories).
Before starting either CI job's services, `check-memory.py` checks the resolved Compose JSON:
no unbounded service (even inactive profiles), at most 11.5 GiB per active phase, and **at
least 4 GB (3,815 MiB) of the Docker
host's actual RAM left** for the operating system, the kind cluster and Rust compilation/tests.
This uses the daemon's reported RAM: a real runner reported 15,700 MiB after kernel reservations,
which leaves 3,940 MiB after the default phase or 5,748 MiB during smoke, rather than assuming
it has 16 GiB available.
The smaller protocol-family projects below are separate, opt-in projects; CI does not add
them to this budget.

| Container | Limit (MiB) | Engine allocation below that limit |
|---|---:|---|
| Trino, Presto (each) | 1536 | 1024 MiB heap, 128 MiB direct buffers, 64 MiB code cache |
| Cassandra | 1024 | 256 MiB heap, 128 MiB direct buffers |
| Neo4j | 768 | 384 MiB heap, 64 MiB direct buffers, 128 MiB page cache |
| Oracle | 2048 | Native database: 768 MiB SGA, 256 MiB PGA target; container cap includes native work |
| SQL Server | 2048 | 1280 MiB memory manager limit |
| MongoDB | 512 | 256 MiB WiredTiger cache |
| ClickHouse | 512 | 384 MiB server memory limit; 64 MiB mark / 16 MiB uncompressed caches |
| PostgreSQL | 256 | 64 MiB shared buffers, 1 MiB work memory, 16 MiB maintenance memory; no parallel query workers |
| MySQL | 1024 | 64 MiB InnoDB buffer pool; smaller performance schema tables; room for million-row imports |
| MariaDB | 256 | 64 MiB InnoDB buffer pool |
| GizmoSQL | 256 | Container limit |
| libSQL, proxy, bastion1, bastion2, sqlitehost (each) | 64 | Container limit |
| Redis | 32 | Container limit |
| oracle-tls | 32 | Container limit |
| PgBouncer | 16 | Container limit |
| TDengine | 256 | Container limit |
| Firebird | 128 | 32 MiB of sorts in memory (`TempCacheLimit`) |
| Databend, Spanner emulator, InfluxDB (each) | 1024 | Container limit |
| Firestore emulator (search and document phase) | 512 | 256 MiB heap (`JAVA_TOOL_OPTIONS`) |
| CouchDB (search and document phase) | 384 | Container limit; about 140 MiB in use, at most 100 open databases (`max_dbs_open`) |
| SurrealDB (search and document phase) | 384 | Container limit; its data in memory |
| Hive (separate phase) | 1536 | 768 MiB heap, 128 MiB direct buffers, 64 MiB code cache |
| GreptimeDB (separate phase) | 1024 | Container limit |
| OrientDB (separate phase) | 768 | 384 MiB heap, 128 MiB direct buffers, 128 MiB disk cache |
| Couchbase (separate phase) | 1024 | 256 MiB data and 256 MiB index quotas (the smallest) |
| Harper (separate phase) | 768 | Two worker threads; Node's heap within the container |

Hive, Trino, Presto, InfluxDB, GreptimeDB, OrientDB, Couchbase and Harper have the opt-in
Compose profile `warehouse`. The required Linux job runs the workspace with `SPELAION_TEST_HIVE`,
`SPELAION_TEST_TRINO`, `SPELAION_TEST_PRESTO`, `SPELAION_TEST_INFLUXDB`,
`SPELAION_TEST_GREPTIME_MYSQL`, `SPELAION_TEST_GREPTIME_PG`, `SPELAION_TEST_ORIENTDB`,
`SPELAION_TEST_COUCHBASE` and `SPELAION_TEST_HARPER` unset, then stops its default services,
starts `hive trino presto influxdb greptime orientdb couchbase harper bastion1 bastion2` and
runs the complete `spelaion-core --test hive --test trino --test influxdb --test mysql_family
--test postgres_family --test orientdb --test couchbase --test harper` suites with real servers and SSH variables (the family suites' other servers are skipped there).
This is part of the same required check; a failure fails that check. Linux smoke explicitly
selects the servers named by its app connection fixtures, including Trino and Databend. The
budget checker reads `config --profile '*'` so every service must have a limit, and takes the
exact service names for warehouse and smoke.

For local testing on a machine with the same memory, finish the default workspace tests first.
On a Compose project used only by your test run, stop that phase and run the warehouse suites:

```bash
docker compose -f testing/docker/compose.yaml stop
docker compose -f testing/docker/compose.yaml up -d --build --wait hive trino presto influxdb greptime orientdb couchbase harper bastion1 bastion2
SPELAION_TEST_HIVE=127.0.0.1:11010 SPELAION_TEST_TRINO=127.0.0.1:18080 \
  SPELAION_TEST_PRESTO=127.0.0.1:18081 SPELAION_TEST_INFLUXDB=127.0.0.1:18181 SPELAION_TEST_SSH=127.0.0.1:2221 \
  SPELAION_TEST_GREPTIME_MYSQL=127.0.0.1:18402 SPELAION_TEST_GREPTIME_PG=127.0.0.1:18403 \
  SPELAION_TEST_ORIENTDB=127.0.0.1:12480 SPELAION_TEST_COUCHBASE=127.0.0.1:18093 SPELAION_TEST_HARPER=127.0.0.1:19925 \
  cargo test -p spelaion-core --test hive --test trino --test influxdb --test mysql_family --test postgres_family --test orientdb --test couchbase --test harper
```

The search engines (Compose profile `search`) and Firestore, CouchDB and SurrealDB (profile
`documents`) are CI's last phase, in the same required check. Stop the warehouses and run their
suites the same way; the bastions are for the tunnel tests of CouchDB and SurrealDB:

```bash
docker compose -f testing/docker/compose.yaml stop
docker compose -f testing/docker/compose.yaml up -d --build --wait elasticsearch opensearch solr meilisearch firestore couchdb surrealdb bastion1 bastion2
SPELAION_TEST_ELASTICSEARCH=127.0.0.1:19200 SPELAION_TEST_OPENSEARCH=127.0.0.1:19201 \
  SPELAION_TEST_SOLR=127.0.0.1:18983 SPELAION_TEST_MEILISEARCH=127.0.0.1:17700 \
  SPELAION_TEST_FIRESTORE=127.0.0.1:18085 SPELAION_TEST_COUCHDB=127.0.0.1:15984 \
  SPELAION_TEST_SURREALDB=127.0.0.1:18010 SPELAION_TEST_SSH=127.0.0.1:2221 \
  cargo test -p spelaion-core --test search --test firestore --test couchdb --test surrealdb
```

The JVMs see two processors so thread pools do not grow with a developer machine's CPU count.
Trino and Presto use their pinned images' launch flags in the mounted `jvm.config` files,
with heap/direct limits and a smaller code cache; changing an image means checking its flags
again. Their task concurrency is two, with four worker threads, and query history targets ten
plans once they are 30 seconds old. Readiness alone is insufficient when tuning them: run
the parallel `trino.rs` integration tests, including the sorted export and cancellation workload. Keep space for
native allocations, health checks and query execution when changing a limit.
HAProxy also has two threads and 128 connections, so neither CPUs nor a high file-descriptor
limit sizes its TLS pools.

Databend's vendor bootstrap sleeps one second after starting Meta, then starts Query once.
On a busy runner Meta can still be upgrading its store and Query exits with a refused RPC
connection. `databend/databend-query` is a PATH shim: it waits up to 120 seconds for Meta's
9191 listener, then executes the original Query binary. The vendor still configures users,
storage and process handling. The image is pinned by digest because the shim relies on its
PATH and binary location; recheck those when updating it. Validate a clean startup with
Meta deliberately delayed beyond one second as well as the real Databend integration suite.

Oracle's lite image carries a pre-built database; its startup does not apply `INIT_SGA_SIZE`
or `INIT_PGA_SIZE`. `oracle/start-ci.sh` uses the image's `START_FILE` hook, after extraction
and before its first startup, to convert the vendor spfile through SQL*Plus, replace only
memory settings (including saved automatic component sizes), and delegate to the vendor's
normal startup. The image is pinned by digest because that hook depends on its layout.
The SGA is 768 MiB and the PGA target is 256 MiB; Oracle's
[minimum PGA hard limit](https://docs.oracle.com/en/database/oracle/oracle-database/26/refrn/PGA_AGGREGATE_LIMIT.html) is 2 GiB,
and the container cap bounds the complete process group. A cap alone can make its default
working set thrash without being killed, so validate clean boots and effective parameters.

CI bounds Compose's whole startup, including image pulls/builds, at 15 minutes (then 30
seconds to force termination). The readiness step is bounded at 12 minutes, with a 10-minute
wait for its status file; diagnostics after failure are bounded at two minutes.

On startup failure both CI jobs capture `docker stats --no-stream --all`, container limits
and state (including `OOMKilled`), and the tail of each service's log immediately in
`services.log`. The wait step prints it and captures fresh diagnostics if it fails or times
out. Both jobs also capture diagnostics if a later test fails, so a server that dies after
readiness is visible. To inspect a local failure, run `bash testing/docker/diagnostics.sh`.

## Servers that speak PostgreSQL's protocol

`pg-family/compose.yaml` is a project of its own (`spelaion-test-pg-family`) with CockroachDB,
YugabyteDB, TimescaleDB, RisingWave, Materialize and CrateDB, each as its image starts and
without a password, for `crates/spelaion-core/tests/postgres_family.rs` (SDB-169). Its images
are large (RisingWave's is about 11 GB), so nothing starts them unless asked, and CI does not.
The ports and variables are at the top of the file. It also starts Redpanda, a Kafka broker that
only Materialize reaches (as `redpanda:9092`), so the PostgreSQL plugin's Materialize test can
create a sink (ADR-082): run it with `SPELAION_TEST_MATERIALIZE_KAFKA=redpanda:9092`.

```bash
docker compose -f testing/docker/pg-family/compose.yaml up -d --wait
```

## Servers that speak MySQL's protocol

`mysql-family/compose.yaml` (`spelaion-test-mysql-family`) has TiDB, OceanBase, SingleStore,
StarRocks and Databend for `crates/spelaion-core/tests/mysql_family.rs` (SDB-170), apart from the main
environment and CI for the same reason (StarRocks' image is about 8 GB). The ports and
variables are at the top of the file.

```bash
docker compose -f testing/docker/mysql-family/compose.yaml up -d --wait
```

## Babelfish (SQL Server's protocol in front of PostgreSQL)

`babelfish/compose.yaml` (`spelaion-test-babelfish`) builds Babelfish for PostgreSQL 5.6.0
(PostgreSQL 17.10) from its two open-source repositories, pinned by commit, since it has no
official image, for `crates/spelaion-core/tests/babelfish.rs` and the SQL Server plugin's
`tests/babelfish.rs` (SDB-313). The first build takes tens of minutes, so nothing starts it unless
asked, and CI does not. It listens on 127.0.0.1:11434 (TDS); the login is `babelfish_user` with
the SQL Server container's password, over TLS (a certificate of its own, made when the
container first starts). Its TDS login checks passwords with md5, so that login's password is
stored that way.

```bash
docker compose -f testing/docker/babelfish/compose.yaml up -d --wait
SPELAION_TEST_BABELFISH=127.0.0.1:11434 cargo test -p spelaion-core babelfish
```

## GreptimeDB

GreptimeDB 1.3.1 is the main project's `greptime` service, in the `warehouse` profile (see the
memory budget above). It is a MySQL connection through the MySQL plugin (SDB-344):
`mysql_family.rs` browses it, checks that a table's rows are keyed by their primary key and time
index (an append-only table has none), deletes one row by that key and cancels a long query.
Both of its protocols accept a read-only transaction and still commit an `INSERT`, so
`mysql_family.rs` and `postgres_family.rs` also check that the core refuses read-only
connections, agents' reads and streaming reads on it (SDB-343). The data search does run there,
over base tables only (ADR-091): `mysql_family.rs` tries to get around that with a view over
`flush_table`, an `information_schema` table, names that hold the placeholder and a cancel. Its PostgreSQL port is only for
that check: GreptimeDB is offered as a MySQL connection.

```bash
docker compose -f testing/docker/compose.yaml up -d --wait greptime
SPELAION_TEST_GREPTIME_MYSQL=127.0.0.1:18402 SPELAION_TEST_GREPTIME_PG=127.0.0.1:18403 \
  cargo test -p spelaion-core --test mysql_family --test postgres_family
```

Use the pinned plugins, or set `SPELAION_DEV_PLUGIN_MYSQL` and `SPELAION_DEV_PLUGIN_POSTGRES`
to the programs downloaded by `spelaion-plugin-fetch`.

## Clearing test leftovers

Tests that create objects on these servers give them a per-run name (`<prefix>_<process id>`,
sometimes `_<n>` after it) and drop them even when they fail. Runs from before that guard
(SDB-247, SDB-254), or a run that was killed, can leave some behind. `clean-leftovers.sh`
lists them, and drops them with `--drop`:

```bash
bash testing/docker/clean-leftovers.sh
bash testing/docker/clean-leftovers.sh --drop
```

- It only reaches the containers of this folder's `compose.yaml`, through `docker compose exec`
  (never a host and port), and only drops names made of a prefix in its `PREFIXES` list and a
  numeric suffix: databases, schemas, tables, views, sequences, functions and procedures, roles,
  users and logins. A test that adds a per-run name adds its prefix there.
- It prints every statement before running it. What it finds that is neither a leftover, a
  fixture of the compose file nor an object a test keeps under a fixed name is listed as "not a
  known test object" and left alone.
- Run it while no tests use these servers: a test running meanwhile would lose its objects.
