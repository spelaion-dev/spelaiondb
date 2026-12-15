# ADR-109: The merge queue's run of CI is not repeated, and test services are started again

- **Status:** Accepted
- **Date:** 2026-12-11 (SDB-647)
- **Amends:** ADR-012, "When it runs"

## Context
A change ran the same CI up to three times: on its pull request (against the `dev` it was opened
on), in `dev`'s merge queue (on the current `dev`), and again on the push to `dev` once it
landed. The queue fast-forwards `dev` to the commit it tested, so that third run tested a commit
that had just passed. A release added more: the `dev` → `main` pull request tested `dev` again,
and so did the push to `dev` that fast-forwards it to `main`.

Measured on the runs of 2026-12-09 to 2026-12-11: the Linux job takes 28 to 31 minutes and the
Windows one 11 to 18, so a whole run is about half an hour; the queue's takes 30 to 40.

Several re-runs those days were not the change's fault: the `oracle-tls` test container did not
start on GitHub's runner ("unable to apply cgroup configuration"), and an image pull from Docker
Hub failed.

## Decision
1. **A push does not run the Rust jobs on a commit the merge queue tested.** The two jobs start,
   find a successful `merge_group` run of CI for that commit (or, for a merge commit with the
   same files as the commit it merges, for that one) and pass at once. They run whole when
   GitHub does not say so (a push that bypassed the queue, or no answer), and when the push
   changes what the Rust cache is made from (`Cargo.lock`, a `Cargo.toml`, the toolchain,
   `.cargo/`, the workflows): only pushes save that cache, and without it every pull request
   builds from scratch. A push is no longer cancelled by the next one, so the one that saves
   the cache finishes.
2. **A pull request still runs everything.** Moving the heavy jobs to the queue alone would
   take about half an hour off the way to a merge, but about a quarter of the pull request runs
   of those days failed (8 of some 30), against 2 of the queue's. Each of those failures would
   reach the queue, drop out of it and make the entries behind it start again. Revisit if pull
   request runs fail rarely.
3. **A release pull request reuses the queue's run.** A pull request into `main` whose merge has
   the same files as its head, a commit the queue tested, passes its Rust jobs at once.
4. **The test services are started up to three times** (`.github/workflows/compose-up.sh`) when
   `docker compose up` fails. An attempt that runs out of its fifteen minutes is not repeated.

The jobs that do not compile Rust (frontend, licenses) take under a minute and run always. The
two smoke workflows are unchanged: they do not run in the merge queue, so their push to `dev` is
their only run on the commit that landed.

## Consequences
- Nothing that lands on `dev` skips a job: it passed them in the queue, on the `dev` it landed on.
- A change that does not touch what the cache is made from costs two CI runs instead of three:
  about an hour of runner time instead of an hour and a half. A release saves the pull request's
  run and the fast-forward's, about an hour; its push to `main` changes the version in
  `Cargo.toml` and still runs. These are expected from the times above, not yet measured with
  the change in place.
- The time from opening a pull request to merging it does not change.
- `needs-rust.sh` asks GitHub about runs, so CI's token also reads Actions (`actions: read`).
- A flaky test can no longer turn `dev` red after a merge; it shows up on pull requests and in
  the queue.
