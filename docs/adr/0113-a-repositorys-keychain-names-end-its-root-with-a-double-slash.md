# ADR-113: A repository's keychain names end its root with `//`

- **Status:** Accepted (implemented in SDB-669)
- **Date:** 2026-12-13
- **Amends:** ADR-009 (repository entry names `repo:<root>/…`) and ADR-111 (a repository's named
  reference reads `repo:<root>/<name>`)
- **Builds on:** ADR-022 (trusting a repository), ADR-023 (one keychain service, `Spelaion`, for
  the product family) and ADR-075 (a connection's identity is its folder and its id)
- **Decides:** SDB-669

## Context

A repository's keychain entries are named after its canonical root (ADR-009): its connections'
`repo:<root>/<id>/password`, its network profiles' `repo:<root>/tunnel/<name>/<n>/password` and
`…/proxy/password`, and since ADR-111 its named references `repo:<root>/<name>`. The root is there
so that one repository's files cannot reach another's entries: where a folder is cannot be
chosen by what its files say.

On Linux and macOS that did not hold for a repository nested in another's folder. With trusted
repositories at `/work/a` and `/work/a/sub`, `/work/a`'s connection at
`.spelaion/connections/sub/orders.toml` with plain `keychain`, or any of its files with
`keychain:sub/orders/password`, read `repo:/work/a/sub/orders/password`, which is `/work/a/sub`'s
connection `orders`, and sent it to the server `/work/a`'s file chose. It went the other way too:
`/work/a/sub`'s `orders` read `/work/a`'s `sub/orders`. A network profile's name did the same
(`/work/a/tunnel` as a repository and a profile `x` of `/work/a`).

On Windows the canonical root is written with `\` (`\\?\C:\work\a\sub`) and the root is followed
by `/`, so a nested repository's names never met the outer one's. A `\` typed in a named
reference, a profile's name or a connection's folder does not change that: the text that follows
the root starts with `/`, and no Windows root holds one, so no name of one root is the name of
another, nested or not.

Every place that names, reads, writes or deletes a repository's own entry was checked; all are
in `spelaion-config` (the app, the CLI and the MCP server only pass the name `Password::Prompt`
gives them to "Remember"):

- `Resolver::password` reads a connection's, a hop's and a proxy's password, through their own
  entry or a named reference.
- The connection and network profile forms write, keep and delete their own entries; a form
  shows whether one is stored; deleting a connection or a profile deletes its entries; duplicating
  and moving a connection copy or move its entry, and delete whatever was under the new name.
- The encrypted transfer (ADR-088) only carries personal connections and profiles, whose `~/`
  names do not change.

SpelaionSSH shares the `Spelaion` keychain service and names its own entries `ssh~/…` and
`ssh-repo:<root>/…`. No name starting `repo:` is ever one of SpelaionSSH's, and SpelaionDB never
reads `ssh-repo:`: this decision changes nothing there. SpelaionSSH's `ssh-repo:` names have the
same shape as `repo:` had, so the same nesting reaches between its own team folders; that is
SpelaionSSH's to change, ideally the same way.

## Decision

1. **A repository's entry is `repo:<canonical root>//<own part>`**: `repo:<root>//<id>/password`,
   `repo:<root>//tunnel/<name>/<n>/password`, `repo:<root>//tunnel/<name>/proxy/password` and a
   named reference's `repo:<root>//<name>` (`identity::keychain_prefix`). A canonical root never
   holds `//`, and ends in `/` only when it is the filesystem's root, so the first `//` after the
   root is where it ends, and no two roots give the same name, whatever text follows, nested or
   not, on every platform. Personal entries (`~/…`), a key's passphrase (`key:…`) and a personal
   named reference (`<name>`) do not change. ADR-111's rules stay: a name starting `~/`, `repo:`,
   `key:`, `ssh~/` or `ssh-repo:` is refused in every layer.
2. **An entry under its name before this decision (`repo:<root>/<own part>`) is still read**, the
   first time, when nothing is under its new name and only this repository can have written it
   (`accounts::legacy_account`): the old name holds no `//` (so it is never another root's new
   name), and none of the folders it could also be split at (each text before one of its `/`,
   other than this root, so the outer folders and the folders under the root that its own part
   spells) is a repository: it has no `.spelaion/` or `.spelunk/` now (a folder that cannot be
   looked at counts as having one), and the trust store does not name it (trusted, trusted before
   ADR-022, or pinned), so a nested repository that is not on disk at the moment still counts
   while its trust has not been revoked. On Windows no such folder exists (no root holds `/`), so
   every old entry is read.
3. **An old entry that is read is moved**: written under its new name (through `secrets::store`,
   which reads it back) and deleted under the old one. A failed write leaves it where it was, and
   it is read the same way the next time.
4. **An old entry that may be another repository's is never read, moved nor deleted.** The
   password is asked, as for an entry that does not exist, and "Remember" keeps it under the new
   name. Deleting an item, or emptying the name a copy or a move takes, deletes its new name and
   its old one only when point 2 allows reading it (`secrets::forget_own`); a form shows a
   password as stored under the same rule (`secrets::is_stored_own`).
5. **Writes only ever use the new names.**

## Consequences

- No repository's files can read another repository's entry through a connection's id, a network
  profile's name or a named reference, nested or not, on any platform
  (`tests/nested_repositories.rs`, with two nested repositories, both ways, under the new names
  and the old).
- **For the release notes:** repository passwords kept in the keychain move to new entry names
  (`repo:<root>//…`) the first time each is used; nothing is asked. On Linux and macOS, a
  repository inside another repository's folder (or one that was, while the trust store still
  names it) is asked all its saved passwords once more; a repository with another inside its
  folder is asked those whose name spells that repository's path (a connection `sub/orders` or a
  reference `keychain:sub/x` with a repository at `sub`, a network profile's with one at
  `tunnel`). **Remember** keeps them under the
  new names. A version before this one does not find an entry that moved, and asks for it.
- A Windows user with case-sensitive folders (a per-folder setting) can have two repositories
  whose roots differ only in case; Credential Manager compares names without case, so they share
  entries. That was so before this decision and is not changed by it.

## What remains uncovered

- **An old entry of a repository that is neither on disk nor named by the trust store** (deleted,
  or moved away, after its trust was revoked) is read by an outer or nested repository whose own
  old name it is, on Linux and macOS, until that repository has a password of its own under the
  new name. Nothing can tell such an entry from the repository's own.
- **A version from before this decision, still installed and used** (another build, an old CLI),
  keeps writing and reading the old names, with the old hole.
- **An entry stored by a development build of ADR-111 under an outer repository's named reference
  holding `//`** (`keychain:sub//orders`) is the nested repository's new name for `orders`.
  ADR-111 was never released, so no installed version wrote one.
- **A path that is not UTF-8** shows replacement characters in its name, so two such roots can
  share a name, as before this decision.

## Revisit if

- SpelaionSSH changes its `ssh-repo:` names: both products should name a team folder's entries
  the same way.
- Support for versions before this one ends: the old names (point 2) are no longer read and the
  guard goes away.
