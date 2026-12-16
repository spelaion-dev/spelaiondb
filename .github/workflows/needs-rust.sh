#!/usr/bin/env bash
# Says whether the Rust checks must run: `ci.yml` uses it to let its two Rust jobs pass at once
# when there is nothing for them to find. It prints `false` in two cases, `true` otherwise:
#   - a pull request, or a merge queue entry, that only changes paths the Rust checks do not
#     read (documentation or the frontend);
#   - a commit the merge queue already tested (SDB-647, ADR-109): the push that follows the
#     merge, and a release pull request into `main` whose tree is that commit's.
#
#   needs-rust.sh                      reads the paths, one per line
#                                      (`git diff --no-renames --name-only`), on standard input.
#   needs-rust.sh --event NAME [BASE]  lists them itself for the GitHub event NAME, in the
#                                      checkout of that event:
#       pull_request  what the merge commit GitHub made changes from `dev` (HEAD^1..HEAD);
#                     When the pull request goes into `main` (`BASE_REF`) and merging it
#                     changes nothing from its head, `false` if the queue tested that head;
#       merge_group   what the merge queue entry changes from BASE, the queue's base commit
#                     (`github.event.merge_group.base_sha`): this pull request and the ones
#                     queued before it, on top of `dev`. BASE is fetched when the shallow
#                     checkout lacks it;
#       push          `false` if the queue tested the pushed commit (or, for a merge commit
#                     with the same tree as the commit it merges, that one) and nothing from
#                     BASE (`github.event.before`) changes what the Rust cache is made from:
#                     only a push saves that cache, so one that changes it still runs.
#     Whether the queue tested a commit is asked of GitHub (`gh`, with `GH_TOKEN` and
#     `GITHUB_REPOSITORY`). Any other event, a missing BASE, a diff that cannot be made or a
#     question GitHub does not answer prints `true`: what this script cannot tell runs the
#     checks.
#
# It lives next to the workflows so that `.github/CODEOWNERS` covers it: it decides whether
# the tests run. `needs-rust.test.sh` tests it, and ci.yml's Linux job runs that test. The list
# of what is *not* Rust input is short on purpose, and anything it does not name counts as Rust
# input:
#   - `docs/`, except `docs/reference/` (pages the Rust tests compare with what the code
#     generates, SDB-684), `LICENSE`, the issue templates and the Markdown files at the repository root
#     (a Markdown file inside a crate may be a test fixture);
#   - the frontend, `apps/desktop/`, except `src-tauri/` (the Rust side of the app) and
#     `src/bindings.ts` (generated from Rust, and compared with it by the Linux job).
# Rust reads nothing else from there: its tests use their own fixtures, `schema/` and
# `testing/`. If that changes, change this list in the same pull request.
set -euo pipefail

# Reads paths on standard input and prints the answer.
classify() {
  local any=false path
  while IFS= read -r path || [ -n "$path" ]; do
    path=${path%$'\r'}
    [ -n "$path" ] || continue
    any=true
    case "$path" in
      *..*) ;;
      apps/desktop/src-tauri/* | apps/desktop/src/bindings.ts) ;;
      docs/reference/*) ;;
      docs/* | LICENSE | .github/ISSUE_TEMPLATE/* | apps/desktop/*) continue ;;
      */*) ;;
      *.md) continue ;;
      *) ;;
    esac
    echo true
    return 0
  done
  # No path at all is not a change this script understands: run the checks.
  if [ "$any" = true ]; then echo false; else echo true; fi
}

# The paths that differ between commit `$1`, fetched when the shallow checkout lacks it, and
# the checkout.
paths_since() {
  local base=${1:-}
  [ -n "$base" ] || return 1
  if ! git cat-file -e "$base^{commit}" 2> /dev/null; then
    git fetch --quiet --no-tags --depth=1 origin "$base" > /dev/null 2>&1 || return 1
  fi
  git diff --no-renames --name-only "$base" HEAD
}

# The paths the change of event `$1` (base `$2`) makes, or nothing and a failure when they
# cannot be told.
changed_paths() {
  local event=$1 base=${2:-}
  case "$event" in
    pull_request)
      git diff --no-renames --name-only HEAD^1 HEAD
      ;;
    merge_group)
      paths_since "$base"
      ;;
    *)
      return 1
      ;;
  esac
}

# Whether the merge queue's run of CI passed on commit `$1`.
tested_by_queue() {
  local count
  count=$(gh api "repos/${GITHUB_REPOSITORY:?}/actions/workflows/ci.yml/runs?head_sha=$1&event=merge_group&status=success&per_page=1" --jq .total_count) || return 1
  [[ "$count" =~ ^[1-9][0-9]*$ ]]
}

# Whether merge commit HEAD has the same files as the commit it merges (its second parent).
same_tree_as_merged() {
  local merged checkout
  merged=$(git rev-parse --verify --quiet 'HEAD^2^{tree}') || return 1
  checkout=$(git rev-parse --verify --quiet 'HEAD^{tree}') || return 1
  [ "$merged" = "$checkout" ]
}

# Whether the pushed paths (standard input) change what the Rust cache is made from.
changes_the_cache() {
  local path
  while IFS= read -r path || [ -n "$path" ]; do
    path=${path%$'\r'}
    case "$path" in
      Cargo.lock | Cargo.toml | */Cargo.toml | rust-toolchain* | .cargo/* | .github/workflows/*) return 0 ;;
    esac
  done
  return 1
}

# Whether event `$1` (base `$2`) is on files the merge queue already tested, so that the checks
# have nothing left to do.
already_tested() {
  local event=$1 base=${2:-} commit paths
  case "$event" in
    pull_request)
      [ "${BASE_REF:-}" = main ] || return 1
      same_tree_as_merged || return 1
      commit=$(git rev-parse 'HEAD^2') || return 1
      tested_by_queue "$commit"
      ;;
    push)
      paths=$(paths_since "$base") || return 1
      if printf '%s\n' "$paths" | changes_the_cache; then return 1; fi
      commit=$(git rev-parse HEAD) || return 1
      if same_tree_as_merged; then commit=$(git rev-parse 'HEAD^2') || return 1; fi
      tested_by_queue "$commit"
      ;;
    *)
      return 1
      ;;
  esac
}

if [ "${1:-}" = --event ]; then
  if already_tested "${2:-}" "${3:-}" 2> /dev/null; then
    echo false
  elif paths=$(changed_paths "${2:-}" "${3:-}" 2> /dev/null); then
    printf '%s\n' "$paths" | classify
  else
    echo true
  fi
else
  classify
fi
