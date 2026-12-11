#!/usr/bin/env bash
# SQLite's list of the functions agents may call (ADR-072, points 2 and 9), for local files and
# for files on a server (ADR-018), generated from the catalogs of:
# - the SQLite the app bundles (rusqlite's, read by `examples/sqlite_functions.rs`);
# - the `sqlite3` shell of the test server (`testing/docker`'s `sqlitehost` service), which is
#   how a file on a server is read and which adds functions of its own.
#
#   docker compose -f testing/docker/compose.yaml up -d --wait sqlitehost
#   scripts/agent-functions-sqlite.sh
#
# Each catalog gives its functions (`pragma function_list`) and its table-valued functions: the
# virtual tables a statement can read without creating them (`pragma module_list`, the pragmas
# of `pragma pragma_list` as `pragma_name`, and `TABLES` below, which SQLite registers only when
# a statement names them), each tried with `select * from name` and `select * from name(1)`.
#
# It writes two files:
# - the candidates, every name with its kind and the catalogs that have it
#   (`target/agent-functions/sqlite-candidates.tsv`), to read while reviewing;
# - the list, `crates/spelaion-core/src/agent_functions/sqlite.txt`, with the review below
#   applied. That file is a CODEOWNERS file: a person reviews every name that enters, in the
#   pull request that changes it (`git diff` after running this shows them).
#
# A line of the list is a name, then `table` for a table-valued function, then where it is
# when only one catalog has it: `local` (the bundled SQLite only: the test server's older shell
# lacks it) or `shell` (the server's shell only). Agents of local files and of files on a server
# may call every name on the list; an engine without it answers that it does not exist.
#
# The review, by name (overloads share a fate, point 6):
# - on the list goes every name the bundled SQLite has, unless `OFF` below takes it off or it is
#   refused today (`classify.rs`'s SQLite names: `load_extension`, the shell's file functions);
# - a name only the server's shell has (its own `readfile`, `writefile`, `edit`, `sha3_query`,
#   `shell_*`…, and the built-ins the bundled build leaves out) is off until it is reviewed into
#   `SHELL_ON` below;
# - operators that `pragma function_list` names (`->`, `->>`) are not calls and are left out.
# The tests (`tests/agent_functions_sqlite.rs`) fail when a listed name is not in the bundled
# SQLite's catalog or, with `SPELAION_TEST_SSH`, in the server shell's, so a list this script did
# not write, or a newer SQLite, is caught there.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

compose=(docker compose -f testing/docker/compose.yaml)
list=crates/spelaion-core/src/agent_functions/sqlite.txt
work=target/agent-functions
candidates=$work/sqlite-candidates.tsv
mkdir -p "$work"

# Table-valued functions SQLite or its shell registers only when a statement names them, so
# `pragma module_list` does not show them: tried by name in both catalogs.
TABLES=(
  json_each
  json_tree
  jsonb_each
  jsonb_tree
  generate_series
  carray
  dbstat
  sqlite_dbpage
  sqlite_stmt
  bytecode
  tables_used
  fsdir
  zipfile
  completion
)

# Off the list, whatever the catalogs say (ADR-072, point 2).
OFF=(
  # Writes: FTS3's old `optimize()` merges an index's segments, and `pragma_optimize` runs
  # `PRAGMA optimize`, which may run ANALYZE.
  optimize
  pragma_optimize
  # Writes to the program's error log.
  sqlite_log
  # Hands an extension written in C the FTS5 interface: nothing to call from SQL.
  fts5
  # FTS3's tokenizers, reached by name (`fts3_tokenizer`, which registers them, is refused).
  fts3tokenize
  # The file's raw pages, with the bytes of deleted rows, and writable.
  sqlite_dbpage
  # How the file's pages are used.
  dbstat
  # The connection's other statements, with their SQL text.
  sqlite_stmt
  # Compile SQL given as text.
  bytecode
  tables_used
  # Reads memory a C caller points at.
  carray
)

# Names only the server's shell has, reviewed: SQLite's own math functions (its built-ins
# behind SQLITE_ENABLE_MATH_FUNCTIONS, which the shell turns on and the bundled build does not),
# and the shell's `generate_series`. All only compute.
SHELL_ON=(
  acos
  acosh
  asin
  asinh
  atan
  atan2
  atanh
  ceil
  ceiling
  cos
  cosh
  degrees
  exp
  floor
  ln
  log
  log10
  log2
  mod
  pi
  pow
  power
  radians
  sin
  sinh
  sqrt
  tan
  tanh
  trunc
  generate_series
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

# The bundled SQLite: `version`, `function` and `table` lines.
cargo run -q -p spelaion-core --example sqlite_functions -- "${TABLES[@]}" | tr -d '\r' \
  >"$work/sqlite-bundled"
awk -F'\t' '$1 == "function" { print $2 }' "$work/sqlite-bundled" | sort -u >"$work/sqlite-local-functions"
awk -F'\t' '$1 == "table" { print $2 }' "$work/sqlite-bundled" | sort -u >"$work/sqlite-local-tables"
bundled_version=$(awk -F'\t' '$1 == "version" { print $2 }' "$work/sqlite-bundled")

# The server's shell, run as the driver runs it (`-safe`), on an empty database in memory.
shell() {
  "${compose[@]}" exec -T sqlitehost sqlite3 -safe -batch :memory: "$@" | tr -d '\r'
}
shell_version=$(echo "select sqlite_version();" | shell)
echo "select distinct name from pragma_function_list;" | shell | sort -u >"$work/sqlite-shell-functions"
{
  echo "select name from pragma_module_list;"
  echo "select 'pragma_' || name from pragma_pragma_list;"
} | shell >"$work/sqlite-shell-names"
printf '%s\n' "${TABLES[@]}" >>"$work/sqlite-shell-names"
sort -u -o "$work/sqlite-shell-names" "$work/sqlite-shell-names"
# Two probes per name, one per line, so an error's line number names its probe.
awk '{ q = "\"" $0 "\""; print "select * from " q " limit 0;"; print "select * from " q "(1) limit 0;" }' \
  "$work/sqlite-shell-names" >"$work/sqlite-probes.sql"
# `Parse error near line 12: no such table: x`: the probes that failed.
shell <"$work/sqlite-probes.sql" 2>&1 >/dev/null |
  sed -nE 's/^(Parse|Runtime) error near line ([0-9]+):.*/\2/p' >"$work/sqlite-probe-errors" || true
awk 'NR == FNR { failed[$1] = 1; next }
     !(((2 * FNR - 1) in failed) && ((2 * FNR) in failed)) { print }' \
  "$work/sqlite-probe-errors" "$work/sqlite-shell-names" | sort -u >"$work/sqlite-shell-tables"

{
  printf 'name\tkind\tlocal\tshell\n'
  awk -v lf="$work/sqlite-local-functions" -v lt="$work/sqlite-local-tables" \
    -v sf="$work/sqlite-shell-functions" -v st="$work/sqlite-shell-tables" '
    BEGIN {
      while ((getline n < lf) > 0) { lfun[n] = 1; all[n] = 1 }
      while ((getline n < lt) > 0) { ltab[n] = 1; all[n] = 1 }
      while ((getline n < sf) > 0) { sfun[n] = 1; all[n] = 1 }
      while ((getline n < st) > 0) { stab[n] = 1; all[n] = 1 }
      for (n in all) {
        kind = (n in ltab || n in stab) ? "table" : "function"
        here = (n in lfun || n in ltab) ? "yes" : "no"
        there = (n in sfun || n in stab) ? "yes" : "no"
        print n "\t" kind "\t" here "\t" there
      }
    }' | sort
} >"$candidates"

printf '%s\n' "$refused" >"$work/sqlite-refused"
printf '%s\n' "${OFF[@]}" >"$work/sqlite-off"
printf '%s\n' "${SHELL_ON[@]}" >"$work/sqlite-shell-on"

{
  echo "# The SQLite built-ins agents may call (ADR-072), local files and files on a server: one"
  echo "# name per line, then \`table\` for a table-valued function, then \`local\` or \`shell\` for a"
  echo "# name only the bundled SQLite or only the server's sqlite3 shell has. Generated by"
  echo "# scripts/agent-functions-sqlite.sh from the bundled SQLite $bundled_version and the shell of"
  echo "# SQLite $shell_version; the review it applies is written there. Do not edit by hand: change"
  echo "# the script and run it."
  awk -F'\t' -v refused="$work/sqlite-refused" -v off="$work/sqlite-off" \
    -v shell_on="$work/sqlite-shell-on" '
    BEGIN {
      while ((getline n < refused) > 0) excluded[n] = 1
      while ((getline n < off) > 0) excluded[n] = 1
      while ((getline n < shell_on) > 0) reviewed[n] = 1
    }
    NR == 1 { next }
    {
      name = $1
      if (name !~ /^[a-z_][a-z0-9_]*$/) next
      if (name in excluded) next
      if ($3 == "no" && !(name in reviewed)) next
      line = name
      if ($2 == "table") line = line " table"
      if ($3 == "yes" && $4 == "no") line = line " local"
      if ($3 == "no") line = line " shell"
      print line
    }
  ' "$candidates"
} >"$list"
rm -f "$work"/sqlite-bundled "$work"/sqlite-local-* "$work"/sqlite-shell-* "$work"/sqlite-probe* \
  "$work/sqlite-refused" "$work/sqlite-off"

echo "$(grep -vc '^#' "$list") names in $list; candidates in $candidates"
