// What a smoke run made on testing/docker's servers, dropped when the run ends (SDB-664).
//
// smoke.mjs names every table, schema, role, key, class or database it makes on those servers
// `<name>_<run tag>` (its `own()`), so two runs from two checkouts at the same time never touch
// each other's objects. This drops what carries the tag: on the SQL servers whatever their
// catalogs list with it, on the others the names smoke.mjs gives them. It runs from smoke.mjs's
// last `finally`, so a failed step leaves nothing behind either; a run that is killed never gets
// there. It never throws: what it cannot drop it returns as a warning, and a server that is not
// running is skipped (its profile was not started, or the run never reached it).

import { execFileSync } from "node:child_process";
import { join } from "node:path";

/** Drops the objects named with `runTag` on testing/docker's servers. Returns the warnings. */
export async function dropRunObjects(root, runTag) {
  const compose = join(root, "testing", "docker", "compose.yaml");
  const warnings = [];
  let running;
  try {
    running = new Set(
      execFileSync("docker", ["compose", "-f", compose, "ps", "--services", "--status", "running"], { encoding: "utf8", timeout: 30_000, stdio: ["ignore", "pipe", "ignore"] })
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean),
    );
  } catch (e) {
    return [`could not list testing/docker's services to drop this run's objects: ${e.message}`];
  }
  const own = (name) => `${name}_${runTag}`;
  // A LIKE pattern for every name ending in `_<tag>` (`_` escaped: it is LIKE's one character).
  const likeTag = `%\\_${runTag}`;
  const exec = (service, args) =>
    execFileSync("docker", ["compose", "-f", compose, "exec", "-T", service, ...args], { encoding: "utf8", timeout: 120_000, stdio: ["ignore", "pipe", "pipe"] }).trim();
  const http = async (url, init = {}) => {
    const response = await fetch(url, { ...init, signal: AbortSignal.timeout(20_000) });
    if (!response.ok && response.status !== 404) throw new Error(`${init.method ?? "GET"} ${url}: ${response.status} ${await response.text()}`);
    return response;
  };
  const basic = (user, password) => ({ authorization: `Basic ${Buffer.from(`${user}:${password}`).toString("base64")}`, "content-type": "application/json" });

  const servers = {
    // Schemas, tables, materialized views and roles; a role's grants go with DROP OWNED.
    postgres: () => exec("postgres", ["psql", "-U", "spelaion", "-d", "spelaion", "-X", "-q", "-v", "ON_ERROR_STOP=1", "-c", `DO $$
DECLARE r record;
BEGIN
  FOR r IN SELECT nspname FROM pg_namespace WHERE nspname LIKE '${likeTag}' LOOP
    EXECUTE format('DROP SCHEMA IF EXISTS %I CASCADE', r.nspname);
  END LOOP;
  FOR r IN SELECT n.nspname, c.relname, c.relkind FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
           WHERE c.relname LIKE '${likeTag}' AND c.relkind IN ('r', 'p', 'v', 'm') AND NOT c.relispartition LOOP
    EXECUTE format(CASE r.relkind WHEN 'm' THEN 'DROP MATERIALIZED VIEW IF EXISTS %I.%I CASCADE' WHEN 'v' THEN 'DROP VIEW IF EXISTS %I.%I CASCADE' ELSE 'DROP TABLE IF EXISTS %I.%I CASCADE' END, r.nspname, r.relname);
  END LOOP;
  FOR r IN SELECT rolname FROM pg_roles WHERE rolname LIKE '${likeTag}' LOOP
    EXECUTE format('DROP OWNED BY %I', r.rolname);
    EXECUTE format('DROP ROLE %I', r.rolname);
  END LOOP;
END $$;`]),
    // Tables, procedures and databases, listed first and then dropped, foreign keys off.
    mysql: () => dropMysql("mysql", "mysql"),
    mariadb: () => dropMysql("mariadb", "mariadb"),
    // Tables in spelaion and tempdb, and databases (their sessions ended first).
    sqlserver: () => exec("sqlserver", ["/opt/mssql-tools18/bin/sqlcmd", "-C", "-S", "localhost", "-U", "sa", "-P", "Spelaion-test-1", "-b", "-Q", `SET NOCOUNT ON;
DECLARE @sql nvarchar(max) = N'';
IF DB_ID(N'spelaion') IS NOT NULL
  EXEC sp_executesql N'SELECT @s += N''DROP TABLE spelaion.dbo.'' + QUOTENAME(name) + N''; '' FROM spelaion.sys.tables WHERE name LIKE N''%[_]${runTag}''', N'@s nvarchar(max) OUTPUT', @s = @sql OUTPUT;
SELECT @sql += N'DROP TABLE tempdb.dbo.' + QUOTENAME(name) + N'; ' FROM tempdb.sys.tables WHERE name LIKE N'%[_]${runTag}';
SELECT @sql += N'ALTER DATABASE ' + QUOTENAME(name) + N' SET SINGLE_USER WITH ROLLBACK IMMEDIATE; DROP DATABASE ' + QUOTENAME(name) + N'; ' FROM sys.databases WHERE name LIKE N'%[_]${runTag}';
EXEC sp_executesql @sql;`]),
    firebird: () => exec("firebird", ["sh", "-c", `/opt/firebird/bin/isql -q -user spelaion -password spelaion localhost:/var/lib/firebird/data/spelaion.fdb <<'SQL'
SET TERM ^ ;
EXECUTE BLOCK AS
  DECLARE name VARCHAR(63);
BEGIN
  FOR SELECT TRIM(RDB$RELATION_NAME) FROM RDB$RELATIONS WHERE RDB$RELATION_NAME LIKE '%\\_${runTag.toUpperCase()}%' ESCAPE '\\' INTO :name DO
    EXECUTE STATEMENT 'DROP TABLE "' || name || '"';
END^
SET TERM ; ^
COMMIT;
SQL`]),
    mongodb: () => exec("mongodb", ["mongosh", "--quiet", "-u", "spelaion", "-p", "spelaion", "--authenticationDatabase", "admin", "--eval",
      `const d = db.getSiblingDB("spelaion_smoke"); d.getCollectionNames().filter((n) => n.endsWith("_${runTag}")).forEach((n) => d.getCollection(n).drop());`]),
    redis: () => {
      const keys = exec("redis", ["redis-cli", "-a", "spelaion", "--no-auth-warning", "--scan", "--pattern", `*:${runTag}`]).split(/\r?\n/).filter(Boolean);
      if (keys.length) exec("redis", ["redis-cli", "-a", "spelaion", "--no-auth-warning", "DEL", ...keys]);
    },
    cassandra: () => {
      const listed = exec("cassandra", ["cqlsh", "-e", "SELECT keyspace_name FROM system_schema.keyspaces;"]);
      for (const keyspace of listed.split(/\r?\n/).map((line) => line.trim()).filter((line) => line.endsWith(`_${runTag}`))) {
        exec("cassandra", ["cqlsh", "-e", `DROP KEYSPACE IF EXISTS ${keyspace};`]);
      }
    },
    orientdb: () => http(`http://127.0.0.1:12480/command/spelaion/sql`, { method: "POST", headers: basic("admin", "spelaion"), body: `DROP CLASS ${own("SmokeNode")} IF EXISTS UNSAFE` }),
    couchbase: () => http("http://127.0.0.1:18093/query/service", {
      method: "POST",
      headers: basic("Administrator", "spelaion"),
      body: JSON.stringify({ statement: `DELETE FROM spelaion._default._default USE KEYS '${own("smoke1")}'` }),
    }),
    surrealdb: () => http("http://127.0.0.1:18010/sql", {
      method: "POST",
      headers: { ...basic("root", "spelaion"), accept: "application/json", "surreal-ns": "main", "surreal-db": "main" },
      body: `REMOVE TABLE IF EXISTS ${own("smoke_node")}; REMOVE DATABASE IF EXISTS ${own("smoke_other")};`,
    }),
    harper: async () => {
      const headers = basic("admin", "spelaion");
      const all = await (await http("http://127.0.0.1:19925/", { method: "POST", headers, body: JSON.stringify({ operation: "describe_all" }) })).json();
      for (const database of Object.keys(all).filter((name) => name.endsWith(`_${runTag}`))) {
        await http("http://127.0.0.1:19925/", { method: "POST", headers, body: JSON.stringify({ operation: "drop_database", database }) });
      }
    },
    couchdb: async () => {
      const headers = basic("spelaion", "spelaion");
      const all = await (await http("http://127.0.0.1:15984/_all_dbs", { headers })).json();
      for (const database of all.filter((name) => name.endsWith(`_${runTag}`))) await http(`http://127.0.0.1:15984/${database}`, { method: "DELETE", headers });
    },
    // The emulator's project of this run: its documents go.
    firestore: () => http(`http://127.0.0.1:18085/emulator/v1/projects/spelaion-smoke-${runTag}/databases/(default)/documents`, { method: "DELETE", headers: { authorization: "Bearer owner" } }),
  };

  function dropMysql(service, client) {
    const login = [client, "-uroot", "-pspelaion-root", "-N", "-B"];
    const statements = exec(service, [...login, "-e", `
SELECT CONCAT('DROP TABLE IF EXISTS \`', table_schema, '\`.\`', table_name, '\`;') FROM information_schema.tables WHERE table_name LIKE '${likeTag}'
UNION ALL SELECT CONCAT('DROP PROCEDURE IF EXISTS \`', routine_schema, '\`.\`', routine_name, '\`;') FROM information_schema.routines WHERE routine_name LIKE '${likeTag}'
UNION ALL SELECT CONCAT('DROP DATABASE IF EXISTS \`', schema_name, '\`;') FROM information_schema.schemata WHERE schema_name LIKE '${likeTag}';`]);
    if (statements) exec(service, [...login, "-e", `SET FOREIGN_KEY_CHECKS = 0; ${statements.split(/\r?\n/).join(" ")}`]);
  }

  for (const [service, drop] of Object.entries(servers)) {
    if (!running.has(service)) continue;
    try {
      await drop();
    } catch (e) {
      warnings.push(`could not drop this run's objects on ${service}: ${(e.stderr || e.message || String(e)).toString().trim().split(/\r?\n/).slice(-3).join(" ")}`);
    }
  }
  return warnings;
}
