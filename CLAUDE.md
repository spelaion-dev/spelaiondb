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
- No subagent only waits: `gh pr merge --auto` queues a pull request once its checks pass.

## Batches of pull requests
- Before testing a batch, order its pull requests and stack them: rebase each on the one
  before and resolve conflicts in the docs at once. One full smoke on the top of the stack
  tests them together; then queue them in that order.
- Changes to `docs/ui-guidelines.md` and `docs/agent-map/` go in commits apart from the code,
  so a conflict there is resolved without touching the code or testing again.
- A conflict in the docs only, resolved without changing code, needs no new smoke run.

## Flaky smoke steps
- When a step known to be flaky fails and the pull request does not change what it tests,
  re-run that step alone if the smoke allows it, not the whole smoke; at most one full re-run.
- A step that fails twice without a cause in the change becomes a Backlog item.

## Sessions
- One session per batch of three or four items. When a batch is done, start a new session
  instead of going on: a long session is compacted and loses detail.
