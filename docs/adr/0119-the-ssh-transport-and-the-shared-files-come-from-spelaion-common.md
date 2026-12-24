# ADR-119: The SSH transport and the shared files' code come from `spelaion-common`, by tag, in two steps

- **Status:** Accepted (not implemented)
- **Date:** 2026-12-23
- **Amends:** ADR-007 (where the transport's code lives; a hop's command runs with no shell;
  host certificates are read), ADR-097 (more post-quantum key exchanges) and ADR-012 (one
  git source is allowed, by tag)
- **Builds on:** ADR-001 of SpelaionAPI
  ([what the three products share](https://github.com/spelaion-dev/spelaionapi/blob/dev/docs/adr/0001-shared-code.md)),
  ADR-043 of SpelaionSSH
  ([the same move, done](https://github.com/spelaion-dev/spelaionssh/blob/dev/docs/adr/0043-shared-code-from-spelaion-common.md)),
  ADR-009, ADR-111 and ADR-113 (keychain names), ADR-018, ADR-022, ADR-023, ADR-050 and ADR-076
- **Decides:** SDB-560

## Context
[`spelaion-common`](https://github.com/spelaion-dev/spelaion-common) holds one copy of what the
three products need: `spelaion-transport` (proxies, SSH hops, authentication, host keys) and
`spelaion-files` (the files a team shares in `.spelaion/`). SpelaionAPI started with them.
SpelaionSSH moved to `v0.2.0` on 2026-12-23, in two pull requests
([439](https://github.com/spelaion-dev/spelaionssh/pull/439) and
[441](https://github.com/spelaion-dev/spelaionssh/pull/441)). SpelaionDB is the only one left with
its own code: `crates/spelaion-ssh` and part of `crates/spelaion-config`.

What follows was read on 2026-12-23, with `dev` here at `6b8088d5` and `v0.2.0` there. **Nothing was
compiled or run.** `v0.3.0`, of 2026-12-24, changes only the files' crate: it reads `[before]`. What
is said of the transport is the same in it.

### The copies come apart
- **The transport.** SpelaionSSH's started as a copy of ours on 2026-12-02 (`8b0c3d42`). Since then
  ours has had 9 commits and theirs 58. Several did the same work twice: SOCKS4 proxies, stopping
  everything a hop's command started, post-quantum host keys, and saying what each hop agreed.
- **The files.** ADR-001 of SpelaionAPI found two breaks between products that mirrored each other
  by hand. **Then there was a third:** `[before]` in a network profile (ADR-076) reached our `dev` on
  2026-12-22 (`73dc4d56`), the morning after the commit the shared crate was checked against
  (`1057086c`). `v0.2.0` does not know the key and refuses the whole profile; so does SpelaionSSH
  0.11.1. It was closed on 2026-12-24, before our 0.24.0, the first release of ours with the key:
  `v0.3.0` reads it, and SpelaionSSH 0.12.0 came out with `v0.3.0` that day.

### Whether the transport fits
Ours opens the hops and also serves the local port that drivers connect to. The shared one stops
at the byte stream: `Route::stream(target)`. That is the cut SpelaionAPI's ADR-001 made, and our
tunnel can stand on it: each connection accepted on the local port asks for one stream.

| What SpelaionDB does | On the shared transport |
|---|---|
| Local port, fixed port or range, several targets over one route | Ours, over `Route::stream` |
| A proxy alone, hops, hops behind a proxy, a command as the first hop | There |
| Questions (unknown host, password, passphrase, codes) and remembered passphrases | There: the same trait, with more methods that have defaults |
| Each open folder's reviewed host keys (ADR-022, ADR-075) | There: it takes each folder's text with what is not trusted left out |
| **AWS SSM to the first hop** (ADR-050) | **Missing.** The hop is reached at a port of `127.0.0.1` and its key is checked under its own name. A hop there has one address for both |
| AWS SSM alone, Kubernetes | Ours, untouched: no SSH in them |
| **Interrupting the remote `sqlite3`** (ADR-018) | **Missing.** A command can be run, but no signal sent to it |
| What each hop agreed, shown while it logs in (SDB-564) | In part: told by a `Connection`'s log, not by a `Route`; it names one MAC, and we show one in each direction |
| "A hop command cannot ask on the terminal", after a timeout | Ours: we know which hop has a command |

So the answer to the question ADR-001 left open is: **yes, with two additions that are needed and
one that is convenient.** None changes what the other two products do.

### Whether the files fit
The fields, limits and checks of `connection-types.toml` and `user.toml` are the same, and since
`v0.3.0` those of `tunnels/*.toml` too, `[before]` included. The names of keychain entries follow the same rules
(ADR-111 and ADR-113 were the model), older names included.

What is not the same is what a product decides, and stays here: the snapshots and file of trust,
what a setting means, how layers add up, and the walk that finds files.

## The options

| | What it gives | What it costs |
|---|---|---|
| **A. Both crates, by tag.** We keep our tunnel, AWS SSM and Kubernetes. | One copy of the code where a mistake costs a password. A fix is written and tested once. A new key in a shared file has one place. | A version there first. Rebuilding our tunnel on the shared route, the delicate part. A change of shared code takes two pull requests. |
| **B. Only the files, by tag.** | Ends the breaks between products, for little work. | Leaves apart the transport, which changes most: 58 commits against 9 in three weeks. The shared one gets the tests and the fixes, and ours gets them by hand. |
| **C. The copies stay apart**, with a rule for carrying fixes. | Nothing to rebuild, no release at risk, no change for anyone. | Every fix is judged and written twice, by an agent that knows one side. The rule has existed since 2026-12-21 (ADR-001, point 6), and `[before]` got past it the next day. |

## Decision
**A, in two steps and two releases: the transport (SDB-711), then the files (SDB-712).** Two
releases, so that a problem points at one of them.

A and not B, because the transport is the part that changes most and the one where two copies cost
most. A and not C, because C is what we have.

### 1. What stays in SpelaionDB
- **The tunnel:** the local port, fixed ports and ranges, sharing one route among targets,
  `TunnelState`, and that nothing is opened again on its own.
- **AWS SSM, Kubernetes** and stopping a program with all it started (`ProcessTree`), which they,
  `[before]` and password commands use.
- **Running the program of `[before]`**, and the rule that a repository's is never one of its files.
- **Running `sqlite3` on the last hop**, on a session channel of the shared connection.
- **Trust:** what an item is, its snapshot, `trusted-workspaces.toml`, and the pins of a team's
  `known_hosts`. The shared crate leaves them to each product, and keeping ours as they are is what
  keeps a trusted folder trusted.
- **The keychain's own cases:** entries from before ADR-023, a Linux keyring that is only in memory
  (SDB-228), what an import reads on macOS, the smoke builds' keychain. Ours goes on behind the
  shared trait.
- **Finding files** under `.spelaion/`. The shared walk skips folders that start with `.` and links
  to folders; ours reads them. Each file found is given to the shared reader.
- **`Secret` of `spelaion-driver-api`.** Plugins compile against it, by tag. It is converted where
  the core calls the transport, so no plugin has to take `spelaion-common`.
- **Our words** in errors, the pages of `docs/reference` and the schemas' address (ADR-023).

### 2. What the shared crates must gain first

| For | What | Needed? |
|---|---|---|
| SDB-712 | `[before]`: the key, its checks, a profile that has nothing else, and its program among the ones `programs()` lists | **Done** in `v0.3.0` |
| SDB-711 | A first hop reached at another address than the one its key is checked under | Yes |
| SDB-711 | A signal to a command that is running on a session channel | Yes |
| SDB-711 | What each hop agreed, told by a `Route` too, with the MAC of each direction | Convenient: without it the connection test shows one MAC |
| SDB-712 | Descriptions of the keys that a person can use. Ours say defaults and limits, and become `docs/reference/configuration.md` | Yes, or ours are put over them |

**`[before]` did not wait for this decision.** ADR-001, point 4, says a new key is read by a
release of all three products before any of them writes it. SpelaionSSH 0.12.0 reads it, and came
out before our 0.24.0. SpelaionAPI has no release yet: it takes `v0.3.0` before its first one
(API-60).

### 3. What people would notice

| | After the move |
|---|---|
| **Files** | The same formats. By what was read, every file that loads today loads, except one that uses a `${user.…}` name our own editor refuses, such as one with a space. Point 5 has the test |
| **Published schemas** | The same keys, types and limits, at the same address. Titles, the names of some inner types and descriptions may change |
| **Folders already trusted** | Stay trusted, with nothing to review |
| **Known hosts** | The same files, read in the same order, and a changed key still blocks |
| **Saved passwords** | The same entries, found under the same names. Nothing is asked again |
| **A new host** | Is confirmed and saved by its post-quantum key when it has one. Today it is saved by its classical key |
| **Host certificates** | An `@cert-authority` line of `known_hosts` is used. Today it is not |
| **A hop's `command`** | **Runs with no shell.** `ssh -W %h:%p bastion` and `cloudflared …` go on as they are. One with a pipe, `~` or `$VAR` has to name its shell: `sh -c "…"`. SpelaionSSH already reads the same profiles so |
| **Old and new servers** | `sntrup761` and the two ML-KEM exchanges over NIST curves are offered too, so a server that only has one of them is reached. The old algorithms ADR-097 leaves out are still never offered |
| **Failed logins** | The error says which keys were tried and why each one did not serve |

The hop's `command` is the only one that can stop something that works. On Windows it is also
wider: with no shell, a program that is a `.cmd` file, as `gcloud` is, may have to be written with
its ending. So SDB-711 makes the error and `spelaiondb check` say how to write it, and the release
notes say it first.

### 4. How a version is taken
As SpelaionSSH does: one tag for both crates, in the root `Cargo.toml` only; `required-git-spec =
"tag"` and `allow-git` with that one address in `deny.toml`; and its check in CI
(`check-spelaion-common.py`), because `cargo deny` alone passes a `rev`, or a tag with another
commit in `Cargo.lock`.

SDB-711 and SDB-712 change files of `.github/CODEOWNERS`, so an owner approves each. **Later
versions are ordinary pull requests** that say what changed between the two tags: in
`spelaion-common` the whole transport already needs an owner who is not its author.

### 5. What each step has to show
**SDB-711:**
- it starts by comparing the two crates file by file, and names every difference that is not here;
- our tests of the tunnel, AWS SSM and SOCKS4, the connection test and SQLite over SSH pass. One is
  changed only for a difference named here or in its pull request;
- opening two hops and reading a million rows through them takes what it takes today (ADR-007 has
  the figures).

**SDB-712:**
- a fixture with folders and a trust file **written by the release before it** asks nothing, and
  trusting them again writes the same text;
- every fixture is read before and after, and gives the same;
- the one file that stops loading (point 3) has its own test: a `${user.…}` name with a space, which
  `[vars]` defines, is read before and refused after, and the error shows the name;
- the four schemas accept the same: a test compares them without titles, descriptions and names of
  inner types;
- the keychain names, today's and the older ones, are compared one by one.

### 6. Until both steps are released
1. Shared code changes in `spelaion-common`. `crates/spelaion-ssh` and the shared part of
   `crates/spelaion-config` get only fixes and what a release needs.
2. **A pull request that touches shared code, in any of the four repositories, says what happens
   with the other copy:** not affected and why, or the item opened for it.
3. Before each release of ours, someone reads what changed in `spelaion-common` since the last one,
   and opens the items that are missing.
4. A new key in a shared file goes to `spelaion-common` first.
5. A security fix follows ADR-001, point 6: in private, and merged wherever the code is before it
   is made public.

Points 2 to 4 are new.

## Consequences
- About 2,400 lines go from `crates/spelaion-ssh` whole (`auth.rs`, `hostkeys.rs`, `proxy.rs`), and
  the half of `tunnel.rs` that opens the hops. From `crates/spelaion-config` go some 1,300 of its
  47,500: the gain there is that the formats agree, not the size.
- A new key in a shared file takes a version there and a release of the other two before we write
  it. We are who adds most of them, so we are who waits.
- What our transport needs is approved in another repository. If it cannot wait, there is no way
  round it here, on purpose.
- When shared code has a security fix, it is public there for a while before our installers have it.
  SpelaionSSH's ADR-043, point 5, measures it for that product and says how to shorten it.
- Moving `russh` to a new version is done and tested once.

## Not verified
- That any of this compiles or passes: SDB-711 and SDB-712 find out.
- `cargo deny` here with the two crates. SpelaionSSH needed no new exception. `Cargo.lock` would
  gain `gethostname`, and `toml` and `toml_edit` have newer versions there.
- A hop's command with no shell, on Windows, with `.cmd` programs.
- The 1,300 lines are an estimate made by reading.
- How long a security fix would be public before our installers.

## Alternatives considered
- **Only the transport.** It leaves the files mirrored by hand, which is what has broken three
  times.
- **Both in one release.** One wait less, and twice as much to look at if something fails.
- **The files first.** Less risk, but the transport is what comes apart faster, and SDB-712 needs a
  new version there as well.
- **By commit, a submodule or crates.io.** SpelaionSSH's ADR-043 compares them. Nothing here
  changes its answer.

## What would change this decision
- **To B:** `spelaion-common` does not take the first hop's address or the signal, or our tunnel's
  tests cannot pass on the shared route without giving up something ADR-007 or ADR-050 promises.
- **To B, or to an option there:** people depend on a hop's `command` being a line of shell.
- **To C:** most versions of `spelaion-common` turn out to be terminal features of SpelaionSSH that
  we have to take and test for nothing. ADR-001 has the same reason to look again.

## What the owners decided
@petilolz and @frglez, on 2026-12-24:

1. **Which option?** A, both crates by tag, in two steps, with the rule of point 6 until then.
2. **May a hop's `command` stop running in a shell?** Yes, with a clear error and a line in the
   release notes.
3. **When?** After 0.24.0, one step in each of the two releases that follow.
4. **Who approves later versions?** They are ordinary pull requests, with the check of point 4.

## Work items
- **Done:** `spelaion-common` reads `[before]` (`v0.3.0`), and SpelaionSSH released with it (0.12.0)
  before SpelaionDB released ADR-076 (0.24.0).
- **New, first:** `spelaion-common` gets the rest of point 2 for the transport, in a version.
- **SDB-711:** the transport. Needs the one above.
- **SDB-712:** the shared files. After SDB-711.
