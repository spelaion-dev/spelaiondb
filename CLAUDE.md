@AGENTS.md

# Working with Claude Code

These notes are for Claude Code sessions only; AGENTS.md still rules everything it covers.

## Models and subagents
- The main session does its batch itself: code, fixes, builds, tests, git, pull requests, Plane
  and cleanup. It already has the context; a subagent starts cold and loads about 60k tokens
  before doing anything.
- Choose the session's model when it starts: Opus for design or new code, Sonnet for
  documentation and mechanical fixes. Changing it midway reads the whole context again.
- Use a subagent only for work that reads a lot and hands back a little (a wide search, a long
  log), on Sonnet, or for a second look at a delicate change. Its prompt points to the
  repository for any procedure instead of repeating it.
- The manual Windows smoke is one command, `scripts/full-smoke.ps1` (pass the steps to skip as
  `--skip "…"`), and it cleans up after itself. Run it in the background (`run_in_background`),
  where waiting costs nothing, never in the foreground: a full run with builds takes about 17
  minutes, longer than a foreground command may run, and a run that is killed skips its cleanup.
  Read its summary block, not the whole log.
- Nothing only waits for a merge: `gh pr merge --auto` queues a pull request once its checks pass.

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
- Keep one session for several batches and compact it between them, not in the middle of one.
  Only a person can type `/compact`: when a batch is finished, say that it is a good moment.
- Start a new session for an unrelated subject, or when the context has become confused.
- Compacting loses detail, so keep nothing only in the chat: progress goes in the Plane item and
  the pull request, decisions in an ADR or the file they rule.

## Worktrees
- A worktree is for a batch that runs beside another one and does not touch the same files, in a
  session of its own. Its first build starts from nothing, so a batch that runs alone is quicker
  in the main checkout.
- Create it from an up-to-date `dev`: `git worktree add .claude/worktrees/<name> -b <branch>
  origin/dev`. Then run `npm ci` in its `apps/desktop` and copy the main checkout's
  `testing/docker/keys` into it: they are not in git, and new keys would not match the running
  bastions.
- Every checkout shares one `testing/docker` (the same Compose project and ports), so only one
  uses it at a time: the smoke, or tests with servers. Before stopping its containers, check that
  no other session is using them.
- When `gh pr view <N> --json state,headRefOid` says that its pull request is `MERGED` and gives
  the branch's last commit (if not, some commits were never pushed: keep it and say so), remove it
  from the main checkout: `scripts/clean-target.sh --now .claude/worktrees/<name>/target`, then
  `git worktree remove .claude/worktrees/<name>` and `git branch -D <branch>` (`-d` refuses,
  because the merge queue rebased its commits). Never pass `--force` to `git worktree remove`: it
  refuses when there is uncommitted work, and that work would be lost.
