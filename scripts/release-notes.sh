#!/usr/bin/env bash
# Release notes for a tag: the hand-written highlights (`docs/releases/<tag>.md`), then every
# commit since the previous tag, each linked to GitHub, and the compare link. The release
# workflow publishes this; run it locally to preview:
#
#   scripts/release-notes.sh v0.2.0
#
# Needs the full history and the tags (in CI: `fetch-depth: 0`).
set -euo pipefail

tag=${1:?usage: scripts/release-notes.sh vX.Y.Z}
root=$(git rev-parse --show-toplevel)
notes="$root/docs/releases/$tag.md"
test -f "$notes" || { echo "missing docs/releases/$tag.md" >&2; exit 1; }

# https://github.com/owner/repo, from CI or from the origin remote.
if [ -n "${GITHUB_REPOSITORY:-}" ]; then
  repo="${GITHUB_SERVER_URL:-https://github.com}/$GITHUB_REPOSITORY"
else
  repo=$(git remote get-url origin | sed -E 's#^git@github.com:#https://github.com/#; s#\.git$##')
fi

# The previous release tag reachable from this one; none for the first release. Only `v…`
# tags: `plugins-catalogue` (the catalogue's release, ADR-055) is a tag on `dev` too.
previous=$(git describe --tags --abbrev=0 --match 'v[0-9]*' "$tag^" 2>/dev/null || true)
range=${previous:+$previous..}$tag

cat "$notes"
echo
echo "## Everything in this release"
echo
# Oldest first; merge commits, the version bump, fixups left in a branch and commits that only
# touch the agents' own notes (`docs/agent-map/`, `docs/ui-guidelines.md`, `docs/ui/`) say
# nothing new to a user (SDB-625). A commit that also touches anything else stays.
git log --no-merges --reverse --format="- %s ([%h]($repo/commit/%H))" "$range" \
  -- . ':(exclude)docs/agent-map' ':(exclude)docs/ui-guidelines.md' ':(exclude)docs/ui' |
  grep -v -e '^- Release [0-9]' -e '^- \(fixup\|squash\)! ' || true
if [ -n "$previous" ]; then
  echo
  echo "**Full changelog:** [$previous...$tag]($repo/compare/$previous...$tag)"
fi
# SignPath Foundation asks for the policy on every download page (ADR-063).
echo
echo "**Code signing policy:** [what is signed, by whom, and what the app contacts]($repo/blob/main/docs/code-signing-policy.md)"
