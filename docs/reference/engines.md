<!-- Generated from the engine catalog of spelaion-core by `spelaion_core::reference`. Do not edit by hand: see docs/reference/README.md. -->

# Supported engines

The databases SpelaionDB can connect to, in the order the *Add connection* picker lists them. How to add each one is in [Adding connections](../guide/connections.md).

| Column | Meaning |
| --- | --- |
| Status | *Available* has a driver and can be used in a connection. *Planned* is listed in the picker but cannot be picked yet. |
| Reached by | *network* (host and port), *file* (a database file on this computer) or *folder* (a folder of files read as tables). |
| Language | *Standard SQL* means the core has no dialect of its own for the engine and reads its SQL by the standard's rules (statements end at `;`, strings are `'…'`, names are `"…"`). *Own dialect* is a SQL dialect the core reads itself. *Not SQL* is queried in the engine's own language. |
| Read-only and agents | A read-only connection, and AI agents on the connection, are possible: the core has a barrier that keeps reads from writing on this engine. |
| Agent writes | An agent's write can run on this engine, in a transaction of its own, when the connection allows it. |
| Agent plans | An agent can ask for a normalized query plan (`explain_query` with `structured`). |

## Relational

| Engine | Id | Status | Reached by | Port | Language | Read-only and agents | Agent writes | Agent plans |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| PostgreSQL | `postgres` | Available | network | 5432 | Own dialect | yes | yes | yes |
| SQLite | `sqlite` | Available | file |  | Own dialect | yes | yes | yes |
| MySQL | `mysql` | Available | network | 3306 | Own dialect | yes | yes | yes |
| MariaDB | `mariadb` | Available | network | 3306 | Own dialect | yes | yes | yes |
| TiDB | `tidb` (connection of MySQL) | Available | network | 4000 | Own dialect | yes | yes | yes |
| OceanBase | `oceanbase` (connection of MySQL) | Available | network | 2881 | Own dialect | yes | yes | yes |
| SQL Server | `sqlserver` | Available | network | 1433 | Own dialect | yes | yes | yes |
| SQL Server LocalDB | `localdb` (connection of SQL Server) | Available on Windows only | network |  | Own dialect | yes | yes | yes |
| Oracle | `oracle` | Available | network | 1521 | Own dialect | yes | no | no |
| Firebird | `firebird` | Available | network | 3050 | Own dialect | yes | no | no |
| libSQL / Turso | `libsql` | Available | network | 8080 | Own dialect | no | no | no |
| H2 (through JDBC) | `h2` | Available | file |  | Standard SQL | no | no | no |
| HSQLDB (through JDBC) | `hsqldb` | Available | file |  | Standard SQL | no | no | no |
| CockroachDB | `cockroachdb` (connection of PostgreSQL) | Available | network | 26257 | Own dialect | yes | yes | yes |
| YugabyteDB | `yugabytedb` (connection of PostgreSQL) | Available | network | 5433 | Own dialect | yes | yes | yes |
| Google Cloud Spanner | `spanner` | Available | network | 9020 | Own dialect | no | no | no |

## Analytical

| Engine | Id | Status | Reached by | Port | Language | Read-only and agents | Agent writes | Agent plans |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| SingleStore | `singlestore` (connection of MySQL) | Available | network | 3306 | Own dialect | yes | yes | yes |
| GreptimeDB | `greptimedb` (connection of MySQL) | Available | network | 4002 | Own dialect | yes | yes | yes |
| StarRocks | `starrocks` (connection of MySQL) | Available | network | 9030 | Own dialect | yes | yes | yes |
| TimescaleDB | `timescaledb` (connection of PostgreSQL) | Available | network | 5432 | Own dialect | yes | yes | yes |
| RisingWave | `risingwave` (connection of PostgreSQL) | Available | network | 4566 | Own dialect | yes | yes | yes |
| Materialize | `materialize` (connection of PostgreSQL) | Available | network | 6875 | Own dialect | yes | yes | yes |
| CrateDB | `cratedb` (connection of PostgreSQL) | Available | network | 5432 | Own dialect | yes | yes | yes |
| DuckDB | `duckdb` | Available | file |  | Own dialect | yes | yes | yes |
| CSV / Parquet folder | `file-folder` (connection of DuckDB) | Available | folder |  | Own dialect | yes | yes | yes |
| ClickHouse | `clickhouse` | Available | network | 8123 | Own dialect | yes | no | yes |
| Trino | `trino` | Available | network | 8080 | Own dialect | yes | no | no |
| Presto | `presto` | Available | network | 8080 | Own dialect | yes | no | no |
| Databend | `databend` | Available | network | 8000 | Own dialect | no | no | no |
| Arrow Flight SQL | `flightsql` | Available | network |  | Standard SQL | no | no | no |
| Dremio | `dremio` | Available | network | 32010 | Own dialect | no | no | no |
| GizmoSQL | `gizmosql` | Available | network | 31337 | Standard SQL | no | no | no |
| InfluxDB 3 | `influxdb` (connection of Arrow Flight SQL) | Available | network | 8181 | Standard SQL | no | no | no |
| Apache Hive | `hive` | Available | network | 10000 | Own dialect | no | no | no |
| Spark SQL (Thrift server) | `spark` | Available | network | 10000 | Own dialect | no | no | no |
| Apache Kyuubi | `kyuubi` | Available | network | 10009 | Own dialect | no | no | no |
| Apache Impala | `impala` | Available | network | 21050 | Own dialect | no | no | no |
| Snowflake | `snowflake` | Planned | network |  |  |  |  |  |
| BigQuery | `bigquery` | Planned | network |  |  |  |  |  |
| TDengine | `tdengine` | Available | network | 6041 | Not SQL | no | no | no |

## NoSQL

| Engine | Id | Status | Reached by | Port | Language | Read-only and agents | Agent writes | Agent plans |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| MongoDB | `mongodb` | Available | network | 27017 | Not SQL | no | no | no |
| Redis | `redis` | Available | network | 6379 | Not SQL | no | no | no |
| Valkey | `valkey` (connection of Redis) | Available | network | 6379 | Not SQL | no | no | no |
| Cassandra | `cassandra` | Available | network | 9042 | Not SQL | no | no | no |
| ScyllaDB | `scylladb` (connection of Cassandra) | Available | network | 9042 | Not SQL | no | no | no |
| Neo4j | `neo4j` | Available | network | 7474 | Not SQL | no | no | no |
| OrientDB | `orientdb` | Available | network | 2480 | Not SQL | no | no | no |
| SurrealDB | `surrealdb` | Available | network | 8000 | Not SQL | no | no | no |
| Couchbase | `couchbase` | Available | network | 8093 | Not SQL | no | no | no |
| Harper | `harper` | Available | network | 9925 | Not SQL | no | no | no |
| Elasticsearch | `elasticsearch` | Available | network | 9200 | Not SQL | no | no | no |
| OpenSearch | `opensearch` | Available | network | 9200 | Not SQL | no | no | no |
| Solr | `solr` | Available | network | 8983 | Not SQL | no | no | no |
| Meilisearch | `meilisearch` | Available | network | 7700 | Not SQL | no | no | no |
| Firestore | `firestore` | Available | network | 8080 | Not SQL | no | no | no |
| CouchDB | `couchdb` | Available | network | 5984 | Not SQL | no | no | no |

