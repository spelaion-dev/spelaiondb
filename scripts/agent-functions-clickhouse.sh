#!/usr/bin/env bash
# ClickHouse's two lists of the functions agents may call (ADR-072, points 2 and 9), generated
# from the server the tests run against (`testing/docker`'s `clickhouse` service).
#
#   docker compose -f testing/docker/compose.yaml up -d --wait clickhouse
#   scripts/agent-functions-clickhouse.sh
#
# ClickHouse lists its own functions in `system.functions` and its table functions in
# `system.table_functions`. Only the server's own functions are candidates (`origin = 'System'`):
# a user's SQL function (`CREATE FUNCTION … AS`) or executable function is never on a list, and
# a connection names it in `[mcp] functions`.
#
# It writes two files, each a CODEOWNERS file: a person reviews every name that enters, in the
# pull request that changes it (`git diff` after running this shows them).
# - `crates/spelaion-core/src/agent_functions/clickhouse.txt`: the functions, with the review
#   below applied. A name is followed by `aggregate` when it is an aggregate function (the
#   combinators' suffixes may follow it: `countIf`, `sumArrayIf`) and by `case-insensitive` when
#   the server also finds it in any letter case (`LOWER`, `Count`); every other name is called
#   exactly as written. The combinators themselves are lines of their own, `If combinator`.
# - `crates/spelaion-core/src/agent_functions/clickhouse-tables.txt`: the table functions in
#   `TABLES_ON` below that the server has. The session's `readonly` setting stops writes, not
#   reads that reach outside the server, so a table function is on the list only when it reads
#   nothing outside the server: generators and the server's own tables. Every other one, and one
#   a newer server adds, is off until reviewed here.
#
# The review of the functions, by name (overloads share a fate, point 6): on the list goes
# every function of the server, unless `OFF` below takes it off or it is refused today
# (`classify.rs`'s ClickHouse names and prefixes). The catalog test
# (`tests/clickhouse.rs`) asks the server again for every listed name.
set -euo pipefail
export LC_ALL=C

root=$(git rev-parse --show-toplevel)
cd "$root"

compose=(docker compose -f testing/docker/compose.yaml)
dir=crates/spelaion-core/src/agent_functions
list=$dir/clickhouse.txt
tables=$dir/clickhouse-tables.txt
work=target/agent-functions
mkdir -p "$work"

# Off the list, whatever the server says (ADR-072, point 2). Each line: a name, or a name
# prefix ending in `*`. Matched as written: ClickHouse's names are case-sensitive.
OFF=(
  # Only waits.
  sleep
  sleepEachRow
  # Dictionaries: a dictionary's source may be another server, a URL, a file or a program.
  'dict*'
  # The embedded dictionaries (the regions' geobase), read from the server's files.
  'region*'
  # The server's binary, its disks, its kernel and its certificate.
  addressToLine
  addressToLineWithInlines
  addressToSymbol
  demangle
  filesystemAvailable
  filesystemCapacity
  filesystemUnreserved
  getOSKernelVersion
  showCertificate
  # The headers of the client's own request: they may carry the connection's credentials (older
  # servers filter `authorization` only in some letter cases), and secrets never reach an agent.
  getClientHTTPHeader
  # Models and word lists read from the server's files.
  catboostEvaluate
  lemmatize
  synonyms
  # Its form with a host name connects to another server.
  hasColumnInTable
  # Writes outside the statement: to the server's log, to a counter in Keeper.
  logTrace
  generateSerialID
  # The server's internal functions, for its own query plans.
  '__*'
)

# The table functions on the list (ADR-072, point 2): each reads nothing outside the server.
TABLES_ON=(
  # Rows made up from the arguments.
  fuzzJSON
  fuzzQuery
  generateRandom
  generateSeries
  generate_series
  null
  numbers
  numbers_mt
  values
  zeros
  zeros_mt
  # The server's own tables, read as a query of them reads them.
  loop
  merge
  mergeTreeIndex
  mergeTreeProjection
  timeSeriesData
  timeSeriesMetrics
  timeSeriesSelector
  timeSeriesTags
  view
  viewIfPermitted
)
# Off, and why, for the reviewer: `dictionary` (a dictionary's source may be another server);
# `format` (it may read a format's schema from the server's files); `viewExplain` (its
# arguments are text an EXPLAIN reads); every other one reads files, URLs, buckets, lakes or
# other servers, or runs a program, and most are refused today by name.

# Today's refused ClickHouse names and prefixes, read from classify.rs: the list never holds one
# (ADR-072, point 4). In lower case, as `reaches_outside` compares them.
refused_from() {
  awk -v fn="$1" '
    $0 ~ "^fn " fn "\\(" { kind = 1; next }
    /^fn / { kind = 0 }
    kind && /"clickhouse" => &\[/ { inside = 1; next }
    inside && /^[[:space:]]*\],?$/ { inside = 0; next }
    inside {
      while (match($0, /"[^"]+"/)) {
        print substr($0, RSTART + 1, RLENGTH - 2)
        $0 = substr($0, RSTART + RLENGTH)
      }
    }
  ' crates/spelaion-core/src/classify.rs
}
refused_from outside_functions >"$work/clickhouse-refused"
refused_from outside_prefixes >"$work/clickhouse-refused-prefixes"
if [ ! -s "$work/clickhouse-refused" ] || [ ! -s "$work/clickhouse-refused-prefixes" ]; then
  echo "no refused ClickHouse names found in classify.rs" >&2
  exit 1
fi

clickhouse() {
  "${compose[@]}" exec -T clickhouse clickhouse-client --user spelaion --password spelaion \
    --format TSV --query "$1" | tr -d '\r'
}

version=$(clickhouse "select version()")
clickhouse "select name, is_aggregate, case_insensitive from system.functions
            where origin = 'System' order by name" >"$work/clickhouse-functions.tsv"
clickhouse "select name from system.aggregate_function_combinators
            where not is_internal order by name" >"$work/clickhouse-combinators"
clickhouse "select name from system.table_functions order by name" >"$work/clickhouse-table-functions"
printf '%s\n' "${OFF[@]}" >"$work/clickhouse-off"

{
  echo "# The ClickHouse functions agents may call (ADR-072), one name per line, as the server"
  echo "# writes it; \`aggregate\` marks an aggregate function, \`case-insensitive\` a name the"
  echo "# server finds in any letter case, and \`combinator\` an aggregate combinator's suffix."
  echo "# Generated by scripts/agent-functions-clickhouse.sh from ClickHouse $version;"
  echo "# the review it applies is written there. Do not edit by hand: change the script and run it."
  awk -F'\t' -v refused="$work/clickhouse-refused" -v prefixes="$work/clickhouse-refused-prefixes" \
    -v off="$work/clickhouse-off" '
    BEGIN {
      while ((getline n < refused) > 0) refused_names[n] = 1
      while ((getline n < prefixes) > 0) refused_prefixes[++nr] = n
      while ((getline n < off) > 0) {
        if (n ~ /\*$/) off_prefixes[++no] = substr(n, 1, length(n) - 1); else off_names[n] = 1
      }
    }
    {
      name = $1
      if (name in off_names) next
      for (i = 1; i <= no; i++) if (index(name, off_prefixes[i]) == 1) next
      lower = tolower(name)
      if (lower in refused_names) next
      for (i = 1; i <= nr; i++) if (index(lower, refused_prefixes[i]) == 1) next
      line = name
      if ($2 == 1) line = line " aggregate"
      if ($3 == 1) line = line " case-insensitive"
      print line
    }
  ' "$work/clickhouse-functions.tsv"
  awk '{ print $1 " combinator" }' "$work/clickhouse-combinators"
} >"$list"

{
  echo "# The ClickHouse table functions agents may call (ADR-072), one name per line, as the"
  echo "# server writes it: only those that read nothing outside the server."
  echo "# Generated by scripts/agent-functions-clickhouse.sh from ClickHouse $version;"
  echo "# the review it applies is written there. Do not edit by hand: change the script and run it."
  printf '%s\n' "${TABLES_ON[@]}" | sort | comm -12 - <(sort "$work/clickhouse-table-functions")
} >"$tables"

missing=$(printf '%s\n' "${TABLES_ON[@]}" | sort | comm -23 - <(sort "$work/clickhouse-table-functions"))
if [ -n "$missing" ]; then
  echo "table functions in TABLES_ON the server does not have: $missing" >&2
fi
new=$(sort "$work/clickhouse-table-functions" | comm -23 - <(printf '%s\n' "${TABLES_ON[@]}" | sort) |
  tr '\n' ' ')
echo "table functions left off (review any new one): $new"

rm -f "$work"/clickhouse-functions.tsv "$work"/clickhouse-combinators \
  "$work"/clickhouse-table-functions "$work"/clickhouse-off "$work"/clickhouse-refused \
  "$work"/clickhouse-refused-prefixes

echo "$(grep -vc '^#' "$list") lines in $list, $(grep -vc '^#' "$tables") in $tables"
