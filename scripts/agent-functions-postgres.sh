#!/usr/bin/env bash
# PostgreSQL's list of the functions agents may call (ADR-072, points 2 and 9), generated from
# the catalog of the server the tests run against (`testing/docker`'s `postgres` service, its
# plain `spelaion` database).
#
#   docker compose -f testing/docker/compose.yaml up -d --wait postgres
#   scripts/agent-functions-postgres.sh
#
# It writes two files:
# - the candidates, every function name of `pg_catalog` with its volatilities and languages
#   (`target/agent-functions/postgres-candidates.tsv`), to read while reviewing;
# - the list, `crates/spelaion-core/src/agent_functions/postgres.txt`, with the review below
#   applied. That file is a CODEOWNERS file: a person reviews every name that enters, in the
#   pull request that changes it (`git diff` after running this shows them).
#
# The review, by name (overloads share a fate, point 6):
# - on the list goes a name none of whose forms is VOLATILE, unless it runs SQL given as text,
#   is refused today (`classify.rs`'s PostgreSQL names and prefixes), reads the server's files
#   (`OFF` below) or cannot be called from SQL (every form takes or returns `internal`, a
#   handler or a trigger);
# - a name with a VOLATILE form goes on only from `VOLATILE_ON` below, which the core's
#   `REVIEWED_VOLATILE` repeats and the catalog test (`tests/agents_engines.rs`) checks.
# The catalog test fails when a listed name is not in `pg_catalog`, is VOLATILE and not
# reviewed, or is refused today, so a list this script did not write, or a newer server, is
# caught there.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
cd "$root"

compose=(docker compose -f testing/docker/compose.yaml)
list=crates/spelaion-core/src/agent_functions/postgres.txt
candidates=target/agent-functions/postgres-candidates.tsv
mkdir -p "$(dirname "$candidates")"

# VOLATILE, and only compute: random values, the clock, the database's own sizes and its
# partitions; and a sequence's next and current values, which a write's DEFAULT and INSERT use
# and a read-only transaction refuses. Nothing else that is VOLATILE goes on (setting a
# sequence, locks, sleeps, files, notifications, the session's settings and the server stay
# off).
VOLATILE_ON=(
  array_sample
  array_shuffle
  clock_timestamp
  currval
  gen_random_uuid
  lastval
  nextval
  pg_database_size
  pg_indexes_size
  pg_partition_ancestors
  pg_partition_tree
  pg_relation_size
  pg_table_size
  pg_total_relation_size
  random
  random_normal
  timeofday
)

# Not VOLATILE, and still off: they read the server's files (the extensions' control files,
# a tablespace's directory and link).
OFF=(
  pg_available_extension_versions
  pg_available_extensions
  pg_extension_update_paths
  pg_tablespace_databases
  pg_tablespace_location
)

# Today's refused names and prefixes for PostgreSQL, read from classify.rs: the list never
# holds one (ADR-072, point 4).
refused=$(awk '
  /^fn (outside_functions|sql_text_functions)\(/ { kind = "name" }
  /^fn (outside_prefixes|sql_text_prefixes)\(/ { kind = "prefix" }
  /^fn / && !/^fn (outside_functions|sql_text_functions|outside_prefixes|sql_text_prefixes)\(/ { kind = "" }
  kind != "" && /"postgres" => &\[/ { inside = 1; next }
  inside && /^[[:space:]]*\],?$/ { inside = 0; next }
  inside {
    while (match($0, /"[^"]+"/)) {
      print kind "\t" substr($0, RSTART + 1, RLENGTH - 2)
      $0 = substr($0, RSTART + RLENGTH)
    }
  }
' crates/spelaion-core/src/classify.rs)
if [ -z "$refused" ]; then
  echo "no refused PostgreSQL names found in classify.rs" >&2
  exit 1
fi

# name, volatilities, kinds, languages, and whether some form can be called from SQL.
"${compose[@]}" exec -T postgres psql -U spelaion -d spelaion -X -AtF $'\t' -c "
  select p.proname,
         string_agg(distinct p.provolatile::text, '' order by p.provolatile::text),
         string_agg(distinct p.prokind::text, '' order by p.prokind::text),
         string_agg(distinct l.lanname, ',' order by l.lanname),
         bool_or(not exists (
           select 1
           from unnest(array_append(p.proargtypes::oid[], p.prorettype)) as t(oid)
           where t.oid in ('internal'::regtype, 'language_handler'::regtype,
                           'fdw_handler'::regtype, 'index_am_handler'::regtype,
                           'table_am_handler'::regtype, 'tsm_handler'::regtype,
                           'trigger'::regtype, 'event_trigger'::regtype)
         ))
  from pg_proc p
  join pg_namespace n on n.oid = p.pronamespace
  join pg_language l on l.oid = p.prolang
  where n.nspname = 'pg_catalog'
  group by p.proname
  order by p.proname collate \"C\"
" | tr -d '\r' >"$candidates.tmp"

{
  printf 'name\tvolatility\tkind\tlanguage\tcallable\n'
  cat "$candidates.tmp"
} >"$candidates"

printf '%s\n' "$refused" >"$candidates.refused"
version=$("${compose[@]}" exec -T postgres psql -U spelaion -d spelaion -X -Atc 'show server_version' | tr -d '\r')

{
  echo "# The PostgreSQL built-ins agents may call (ADR-072), one name per line."
  echo "# Generated by scripts/agent-functions-postgres.sh from PostgreSQL $version's pg_catalog;"
  echo "# the review it applies is written there. Do not edit by hand: change the script and run it."
  awk -F'\t' \
    -v volatile_on="${VOLATILE_ON[*]}" \
    -v off="${OFF[*]}" \
    -v refused="$candidates.refused" '
    BEGIN {
      split(volatile_on, v, " "); for (i in v) reviewed[v[i]] = 1
      split(off, o, " "); for (i in o) excluded[o[i]] = 1
      while ((getline line < refused) > 0) {
        split(line, f, "\t")
        if (f[1] == "name") refused_name[f[2]] = 1; else prefixes[++np] = f[2]
      }
    }
    {
      name = $1; volatility = $2; callable = $5
      if (callable != "t") next
      if (name in refused_name || name in excluded) next
      for (i = 1; i <= np; i++) if (index(name, prefixes[i]) == 1) next
      if (index(volatility, "v") && !(name in reviewed)) next
      print name
    }
  ' "$candidates.tmp"
} >"$list"
rm -f "$candidates.tmp" "$candidates.refused"

echo "$(grep -vc '^#' "$list") names in $list; candidates in $candidates"
