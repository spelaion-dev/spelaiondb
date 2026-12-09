#!/usr/bin/env bash
# SQLite's list of the functions agents may call (ADR-072, points 2 and 9), for files on this
# machine and files on a server (ADR-018), generated from `pragma function_list` of the SQLite
# the app bundles (`rusqlite`'s, through `spelaion-driver-sqlite`'s `sqlite-function-list`
# example) and compared with the `sqlite3` shell of the test server (`testing/docker`'s
# `sqlitehost` service).
#
#   docker compose -f testing/docker/compose.yaml up -d --wait sqlitehost
#   scripts/agent-functions-sqlite.sh
#
# The candidates are the bundled library's functions and its table-valued functions (the
# eponymous virtual tables whose hidden columns a call's arguments fill: `json_each('[1]')`,
# `pragma_table_info('t')`). The server's shell adds functions of its own (`readfile`,
# `writefile`, `edit`, `sha3_query`, `usleep`, the math functions of its build…): a name only
# the shell has is never a candidate, so it is refused until it is reviewed and the bundled
# library has it too. SQLite has no functions written in SQL; a connection names an
# extension's in `[mcp] functions`.
#
# It writes two files:
# - the candidates, each with whether the bundled library and the server's shell have it
#   (`target/agent-functions/sqlite-candidates.tsv`), to read while reviewing;
# - the list, `crates/spelaion-core/src/agent_functions/sqlite.txt`, with the review below
#   applied. A name the test server's shell does not have (it is older than the bundled
#   library) is followed by `local` on its line. That file is a CODEOWNERS file: a person
#   reviews every name that enters, in the pull request that changes it (`git diff` after
#   running this shows them).
#
# The review, by name (overloads share a fate, point 6): on the list goes every function of the
# bundled library, unless `OFF` below takes it off or it is refused today (`classify.rs`'s
# SQLite names); a table-valued function goes on only from `TABLES_ON`. Operators that
# `pragma function_list` names (`->`, `->>`) are syntax, not calls, and are left out. The tests
# (`tests/agents_engines.rs`) ask the bundled library and the server's shell again for every
# listed name, so a list this script did not write, or another SQLite, is caught there.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

compose=(docker compose -f testing/docker/compose.yaml)
list=crates/spelaion-core/src/agent_functions/sqlite.txt
work=target/agent-functions
candidates=$work/sqlite-candidates.tsv
mkdir -p "$work"

# Functions off the list, whatever the library says (ADR-072, point 2).
OFF=(
  # Writes to the application's error log.
  sqlite_log
  # FTS3's `optimize(t)` merges the index's b-trees: a write.
  optimize
  # FTS5's `fts5(?)` hands its C API to an extension; no query calls it.
  fts5
  # Runs SQL it builds from a table's name to check an R*Tree's shadow tables.
  rtreecheck
)

# The table-valued functions on the list: JSON's, and the pragmas that only describe the
# schema. Off: the other pragmas' tables (the file's settings and pages, `optimize`, which runs
# ANALYZE, and the integrity checks, which read the whole file), `dbstat` (the file's pages)
# and FTS's tokenizer table.
TABLES_ON=(
  json_each
  json_tree
  jsonb_each
  jsonb_tree
  pragma_foreign_key_check
  pragma_foreign_key_list
  pragma_index_info
  pragma_index_list
  pragma_index_xinfo
  pragma_table_info
  pragma_table_list
  pragma_table_xinfo
)

# Today's refused names for SQLite, read from classify.rs: the list never holds one (ADR-072,
# point 4).
refused=$(awk '
  /^fn outside_functions\(/ { kind = 1; next }
  /^fn / { kind = 0 }
  kind && /"sqlite" => &\[/ { inside = 1; next }
  inside && /^[[:space:]]*\],?$/ { inside = 0; next }
  inside {
    while (match($0, /"[^"]+"/)) {
      print substr($0, RSTART + 1, RLENGTH - 2)
      $0 = substr($0, RSTART + RLENGTH)
    }
  }
' crates/spelaion-core/src/classify.rs)
if [ -z "$refused" ]; then
  echo "no refused SQLite names found in classify.rs" >&2
  exit 1
fi

# The bundled library: `function <name>`, `table <name>`, `version <version>`.
CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-4} cargo run -q -p spelaion-driver-sqlite \
  --example sqlite-function-list | tr -d '\r' >"$work/sqlite-bundled"
bundled_version=$(sed -n 's/^version //p' "$work/sqlite-bundled")

# The server's shell, in safe mode as the app runs it.
server_sql() {
  "${compose[@]}" exec -T sqlitehost sqlite3 -safe -batch :memory: | tr -d '\r'
}
echo "select distinct name from pragma_function_list;" | server_sql >"$work/sqlite-server"
server_version=$(echo "select sqlite_version();" | server_sql)
# A table-valued function the shell has: naming it as a table works.
for table in $(sed -n 's/^table //p' "$work/sqlite-bundled"); do
  if echo "select * from \"$table\" limit 0;" | server_sql >/dev/null 2>&1; then
    echo "$table" >>"$work/sqlite-server"
  fi
done

{
  printf 'name\tkind\tbundled\tserver\n'
  awk -v server="$work/sqlite-server" '
    BEGIN { while ((getline n < server) > 0) has[n] = 1 }
    $1 == "function" || $1 == "table" {
      print $2 "\t" $1 "\tyes\t" ($2 in has ? "yes" : "no")
      seen[$2] = 1
    }
    END {
      for (n in has) if (!(n in seen)) print n "\tfunction\tno\tyes"
    }
  ' "$work/sqlite-bundled" | sort
} >"$candidates"

printf '%s\n' "$refused" "${OFF[@]}" >"$work/sqlite-off"
printf '%s\n' "${TABLES_ON[@]}" >"$work/sqlite-tables-on"

{
  echo "# The SQLite built-ins agents may call (ADR-072), one name per line; a name the test server's"
  echo "# sqlite3 does not have is followed by \`local\`. Generated by scripts/agent-functions-sqlite.sh"
  echo "# from the bundled SQLite $bundled_version and the test server's sqlite3 $server_version;"
  echo "# the review it applies is written there. Do not edit by hand: change the script and run it."
  awk -F'\t' -v off="$work/sqlite-off" -v tables="$work/sqlite-tables-on" '
    BEGIN {
      while ((getline n < off) > 0) excluded[n] = 1
      while ((getline n < tables) > 0) table_on[n] = 1
    }
    NR == 1 { next }
    {
      name = $1
      if ($3 != "yes") next
      if (name !~ /^[a-z_][a-z0-9_]*$/) next
      if (name in excluded) next
      if ($2 == "table" && !(name in table_on)) next
      if ($4 == "yes") print name
      else print name " local"
    }
  ' "$candidates"
} >"$list"
rm -f "$work/sqlite-bundled" "$work/sqlite-server" "$work/sqlite-off" "$work/sqlite-tables-on"

echo "$(grep -vc '^#' "$list") names in $list; candidates in $candidates"
