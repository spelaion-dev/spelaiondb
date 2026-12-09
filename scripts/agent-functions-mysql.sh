#!/usr/bin/env bash
# MySQL's and MariaDB's list of the functions agents may call (ADR-072, points 2 and 9), one
# list for the dialect, generated from the servers the tests run against (`testing/docker`'s
# `mysql` and `mariadb` services).
#
#   docker compose -f testing/docker/compose.yaml up -d --wait mysql mariadb
#   scripts/agent-functions-mysql.sh
#
# Neither server has a catalog of its built-in functions as PostgreSQL's `pg_proc` is: MariaDB's
# `information_schema.SQL_FUNCTIONS` names only about half of them, and MySQL has none. Both
# ship their manual's index in their help tables (`mysql.help_topic`), so the candidates are:
# - the names of the help topics of both servers, in their categories of functions;
# - MariaDB's `information_schema.SQL_FUNCTIONS`;
# - `MANUAL` below: names of the manuals' function indexes that the help tables leave out.
# Each candidate is then asked of each server, without running it (`EXPLAIN SELECT name(…)`,
# with zero to three arguments, and with `OVER ()`): a server that answers anything but "does
# not exist" or a syntax error for some form has the function. A name only one server has is
# marked with that server's name on its line (`name mysql`, `name mariadb`).
#
# It writes two files:
# - the candidates, each with the servers that have it (`target/agent-functions/mysql-candidates.tsv`),
#   to read while reviewing;
# - the list, `crates/spelaion-core/src/agent_functions/mysql.txt`, with the review below
#   applied. That file is a CODEOWNERS file: a person reviews every name that enters, in the
#   pull request that changes it (`git diff` after running this shows them).
#
# The review, by name (overloads share a fate, point 6): on the list goes every candidate a
# server has, unless `OFF` below takes it off or it is refused today (`classify.rs`'s MySQL
# names). Stored functions and loadable functions are never on it: they are not in the help
# tables, and `CREATE FUNCTION … SONAME` adds them by name; a connection names them in
# `[mcp] functions`. The catalog test (`tests/agents_engines.rs`) asks both servers again for
# every listed name, so a list this script did not write, or an older server, is caught there.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

compose=(docker compose -f testing/docker/compose.yaml)
list=crates/spelaion-core/src/agent_functions/mysql.txt
work=target/agent-functions
candidates=$work/mysql-candidates.tsv
mkdir -p "$work"

# The manuals' function indexes (MySQL 8.4's "Built-In Function and Operator Reference",
# MariaDB 11.4's "Function and Operator Reference" and its sequence functions) where the help
# tables have no topic of their own.
MANUAL=(
  sha
  st_geomcollfromtxt
  st_multilinestringfromtext
  st_multilinestringfromwkb
  st_multipointfromtext
  st_multipointfromwkb
  st_multipolygonfromtext
  st_multipolygonfromwkb
  st_numinteriorring
  nextval
  lastval
  setval
)

# Off the list, whatever the servers say (ADR-072, point 2). Each line: a name, or a name
# prefix ending in `*`.
OFF=(
  # Only waits or burns time.
  sleep
  benchmark
  master_pos_wait
  source_pos_wait
  master_gtid_wait
  wait_for_executed_gtid_set
  wait_until_sql_thread_after_gtids
  wsrep_sync_wait_upto_gtid
  # Changes the session: `last_insert_id(expr)` sets the value the next call returns (by name:
  # its form without an argument shares that fate). `setval` moves a sequence.
  last_insert_id
  setval
  # Locks: who holds a lock is another session's state (taking and releasing them is refused
  # today).
  is_free_lock
  is_used_lock
  # The server: its binary log, Galera's state, other connections' threads, its accounts.
  binlog_gtid_pos
  wsrep_last_seen_gtid
  wsrep_last_written_gtid
  ps_thread_id
  ps_current_thread_id
  roles_graphml
  # Reads the server's key file (`--des-key-file`).
  des_encrypt
  des_decrypt
  # The data dictionary's own functions, for information_schema's views.
  can_access_*
  get_dd_*
  internal_*
  is_visible_dd_object
  # Replication, Group Replication and Spider (which runs SQL on other servers): they change
  # the server or reach others.
  asynchronous_connection_failover_*
  group_replication_*
  spider_*
)

# Today's refused names for MySQL, read from classify.rs: the list never holds one (ADR-072,
# point 4).
refused=$(awk '
  /^fn outside_functions\(/ { kind = 1; next }
  /^fn / { kind = 0 }
  kind && /"mysql" => &\[/ { inside = 1; next }
  inside && /^[[:space:]]*\],?$/ { inside = 0; next }
  inside {
    while (match($0, /"[^"]+"/)) {
      print substr($0, RSTART + 1, RLENGTH - 2)
      $0 = substr($0, RSTART + RLENGTH)
    }
  }
' crates/spelaion-core/src/classify.rs)
if [ -z "$refused" ]; then
  echo "no refused MySQL names found in classify.rs" >&2
  exit 1
fi

# `server` runs SQL from stdin as root on one service, going on after errors.
mysql_on() {
  case "$1" in
    mysql) "${compose[@]}" exec -T mysql mysql -uroot -pspelaion-root --force -N spelaion ;;
    mariadb) "${compose[@]}" exec -T mariadb mariadb -uroot -pspelaion-root --force -N spelaion ;;
  esac
}

# The help topics in the categories of functions, and MariaDB's SQL_FUNCTIONS.
help="select t.name from mysql.help_topic t join mysql.help_category c using (help_category_id)
      where c.name regexp 'function|geometry|propert|relation|wkb|wkt|geojson|mbr|comparison|control flow|group by|xml|gtid|sequences|json|galera|spider|cast'"
{
  echo "$help" | mysql_on mysql 2>/dev/null
  echo "$help" | mysql_on mariadb 2>/dev/null
  echo "select function from information_schema.sql_functions" | mysql_on mariadb 2>/dev/null
  printf '%s\n' "${MANUAL[@]}"
} | tr -d '\r' | sed -E 's/ (FUNCTION|Function)$//; s/\(\)$//' | tr 'A-Z' 'a-z' |
  grep -E '^[a-z_][a-z0-9_]*$' | sort -u >"$work/mysql-names"

# Each name, asked without running it: zero to four arguments, as a window function, with the
# grammar's own arguments (an interval, a unit, a type, a column). One statement per line, so an
# error's line number names its probe.
probes=(
  "()"
  "(1)"
  "(1, 1)"
  "(1, 1, 1)"
  "(1, 1, 1, 1)"
  "() over ()"
  "(1) over ()"
  "(1, 1) over ()"
  "(1, interval 1 day)"
  "(day, 1, 1)"
  "(date, 'iso')"
  "(a) from (select 1 as a) as t"
)
for name in $(cat "$work/mysql-names"); do
  for probe in "${probes[@]}"; do
    echo "explain select $name$probe;"
  done
done >"$work/mysql-probes.sql"

for server in mysql mariadb; do
  # `ERROR 1305 (42000) at line 12: …`: the probes that failed, and why.
  mysql_on "$server" <"$work/mysql-probes.sql" 2>&1 >/dev/null | tr -d '\r' |
    sed -nE 's/^ERROR ([0-9]+) \([^)]*\) at line ([0-9]+):.*/\2\t\1/p' >"$work/mysql-errors-$server"
  # A name the server has: some probe ran, or failed for another reason than "does not exist"
  # (1305, 1630), a syntax error (1064) or an unknown column (1054: a unit read as a column).
  awk -F'\t' -v probes="${#probes[@]}" '
    NR == FNR { error[$1] = $2; next }
    {
      has = 0
      for (i = 1; i <= probes; i++) {
        line = (FNR - 1) * probes + i
        code = error[line]
        if (code == "" || (code != 1305 && code != 1630 && code != 1064 && code != 1054)) has = 1
      }
      if (has) print $1
    }
  ' "$work/mysql-errors-$server" "$work/mysql-names" >"$work/mysql-has-$server"
done

{
  printf 'name\tmysql\tmariadb\n'
  awk -v a="$work/mysql-has-mysql" -v b="$work/mysql-has-mariadb" '
    BEGIN {
      while ((getline n < a) > 0) my[n] = 1
      while ((getline n < b) > 0) maria[n] = 1
    }
    { print $1 "\t" ($1 in my ? "yes" : "no") "\t" ($1 in maria ? "yes" : "no") }
  ' "$work/mysql-names"
} >"$candidates"

printf '%s\n' "$refused" >"$work/mysql-refused"
printf '%s\n' "${OFF[@]}" >"$work/mysql-off"
mysql_version=$(echo "select version()" | mysql_on mysql 2>/dev/null | tr -d '\r')
mariadb_version=$(echo "select version()" | mysql_on mariadb 2>/dev/null | tr -d '\r')

{
  echo "# The MySQL and MariaDB built-ins agents may call (ADR-072), one name per line; a name only"
  echo "# one server has is followed by that server's name. Generated by"
  echo "# scripts/agent-functions-mysql.sh from MySQL $mysql_version and MariaDB $mariadb_version;"
  echo "# the review it applies is written there. Do not edit by hand: change the script and run it."
  awk -F'\t' -v refused="$work/mysql-refused" -v off="$work/mysql-off" '
    BEGIN {
      while ((getline n < refused) > 0) excluded[n] = 1
      while ((getline n < off) > 0) {
        if (n ~ /\*$/) prefixes[++np] = substr(n, 1, length(n) - 1); else excluded[n] = 1
      }
    }
    NR == 1 { next }
    {
      name = $1
      if ($2 == "no" && $3 == "no") next
      if (name in excluded) next
      for (i = 1; i <= np; i++) if (index(name, prefixes[i]) == 1) next
      if ($2 == "yes" && $3 == "yes") print name
      else if ($2 == "yes") print name " mysql"
      else print name " mariadb"
    }
  ' "$candidates"
} >"$list"
rm -f "$work"/mysql-names "$work"/mysql-probes.sql "$work"/mysql-errors-* "$work"/mysql-has-* \
  "$work/mysql-refused" "$work/mysql-off"

echo "$(grep -vc '^#' "$list") names in $list; candidates in $candidates"
