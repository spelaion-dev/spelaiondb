@AGENTS.md

# Working with Claude Code

These notes are for Claude Code sessions only; AGENTS.md still rules everything it covers.

## Models and subagents
- Opus only designs or writes new code, or looks for the cause of a failure nobody has found
  yet. A mechanical fix whose cause is already known (an assert, a selector, a conflict in the
  docs, under about 20 lines) is done by the main session or a Sonnet subagent.
- Tests, builds, smoke runs, rebases, Plane updates and cleanup run on Sonnet, never Opus.
- One tester subagent per batch of pull requests, not one per pull request: each subagent
  starts cold and loads about 60k tokens of context before doing anything.
- A tester's prompt says which pull requests to test and which smoke steps to skip; the
  procedure itself lives in the repository (`CONTRIBUTING.md` and its scripts), not in the
  prompt. The manual Windows smoke is one command, `scripts/full-smoke.ps1` (pass the steps to
  skip as `--skip "…"`); it cleans up after itself, so the prompt needs no cleanup steps for it.
- Run `scripts/full-smoke.ps1` in the background (`run_in_background`), never in the
  foreground: a full run with builds takes about 13 minutes, longer than a foreground command
  may run, and a run that is killed skips its cleanup. Read its summary block, not the whole
  log.
- No subagent only waits: `gh pr merge --auto` queues a pull request once its checks pass.

## Batches of pull requests
- Every pull request stays on its own branch from an up-to-date `dev` (AGENTS.md). Never stack
  one on another: the merge queue rebases each one on `dev`, so a pull request stacked on
  another carries its commits and lands them even if the other fails or is dropped.
- To test a batch together, merge its branches into a throwaway local branch and run one full
  smoke there, then delete it:
  `git switch -c tmp/batch origin/dev`, `git merge --no-edit <branch>…`, the smoke, then
  `git switch dev` and `git branch -D tmp/batch`. Never push it. Then queue the pull requests;
  rebase one on `dev` only when it conflicts.
- Changes to `docs/ui-guidelines.md`, `docs/ui/` and `docs/agent-map/` go in commits apart from the code,
  so a conflict there is resolved without touching the code or testing again.
- A conflict in the docs only, resolved without changing code, needs no new smoke run.

## Flaky smoke steps
- When a step known to be flaky fails and the pull request does not change what it tests,
  re-run only that step: `scripts/full-smoke.ps1 -NoBuild -KeepContainers --only "<step>"`
  (then `-RemoveKeptContainers` when done). At most one full re-run.
- A step that passes in a full run but fails when run alone is not flaky: it is missing a
  `needs` (see "The smoke test" in `CONTRIBUTING.md`). Add the `needs`.
- A step that fails twice without a cause in the change becomes a Backlog item.

## Sessions
- One session per batch of three or four items. When a batch is done, start a new session
  instead of going on: a long session is compacted and loses detail.
