#!/usr/bin/env bash
# Tests compose-up.sh (SDB-647) with a fake docker that fails as many times as it is told.
# ci.yml's Linux job runs it; locally: `bash .github/workflows/compose-up.test.sh`.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script="$here/compose-up.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

failures=0
expect() {
  local name=$1 want=$2 got=$3
  if [ "$got" = "$want" ]; then
    echo "ok: $name"
  else
    echo "FAIL: $name: expected $want, got $got"
    failures=$((failures + 1))
  fi
}

# Notes how it was called; fails while the calls so far are not more than $FAILS.
cat > "$work/docker" << 'DOCKER'
#!/usr/bin/env bash
echo "$*" >> "$CALLS"
[ -z "${HANGS:-}" ] || sleep 30
[ "$(wc -l < "$CALLS")" -gt "${FAILS:-0}" ] || exit 17
DOCKER

export CALLS="$work/calls" COMPOSE_UP_DOCKER="bash $work/docker" COMPOSE_UP_PAUSE=0

# Runs the script and prints its exit code and how many times it called docker.
run() {
  : > "$CALLS"
  local code=0
  bash "$script" -d --wait one two > /dev/null 2>&1 || code=$?
  echo "$code after $(wc -l < "$CALLS" | tr -d ' ')"
}

expect "it starts at once" "0 after 1" "$(FAILS=0 run)"
expect "it starts at the third attempt" "0 after 3" "$(FAILS=2 run)"
expect "it never starts" "17 after 3" "$(FAILS=9 run)"
expect "an attempt that hangs is not repeated" "124 after 1" "$(HANGS=1 COMPOSE_UP_LIMIT=1 run)"
FAILS=0 run > /dev/null
expect "what follows up is passed on" \
  "compose -f testing/docker/compose.yaml up -d --wait one two" "$(cat "$CALLS")"

if [ "$failures" -gt 0 ]; then
  echo "$failures failure(s)"
  exit 1
fi
echo "compose-up.sh: all checks passed"
