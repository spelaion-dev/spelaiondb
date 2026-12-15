# ADR-111: A repository's named keychain reference is its own

- **Status:** Accepted (implemented in SDB-569; amended by ADR-113: a repository's reference
  reads `repo:<canonical root>//<name>`, with `//` after the root)
- **Date:** 2026-12-13
- **Amends:** ADR-009 (`keychain:<name>` reads the entry named exactly `<name>`, in every layer)
- **Builds on:** ADR-009 (entry names: `repo:<root>/…` and `~/…`), ADR-022 (trusting a
  repository), ADR-023 (one keychain service, `Spelaion`, for the product family), ADR-075 (a
  connection's identity is its folder and its id), ADR-088 (an import never names another
  entry) and ADR-090 (`key:<path>` entries)
- **Decides:** SDB-569

## Context

A password reference `keychain:<name>` read the keychain entry named exactly `<name>`, whatever
layer the file was in. The entries the app names itself carry who they belong to: a repository
connection's is `repo:<canonical root>/<id>/password`, a personal one's `~/<id>/password`, a
key's remembered passphrase `key:<canonical path>` (ADR-090), and SpelaionSSH, which shares the
`Spelaion` keychain service (ADR-023), names its own `ssh~/…` and `ssh-repo:…`. The repository's
own entries carry its canonical path so that one repository's files cannot reach another's: the
path comes from where the folder is, not from text its files write.

A named reference went around that. A connection or network profile in a repository's
`.spelaion/` could name `keychain:repo:/work/other-repo/orders/password`, `keychain:~/orders/password`
or `keychain:key:/home/ana/.ssh/id_ed25519`, and the value was sent to the server the same
file chooses. Trust (ADR-022) shows such a change in review, but a reference is easy to miss among
other fields, and nothing in it says it reaches outside the repository.

SpelaionSSH already decided this: a personal file's `keychain:<name>` is `<name>` itself (the
same entry as SpelaionDB's, shared on purpose); a team folder's is scoped by the folder's
canonical path; a name that starts as the app's own names do is refused in every layer.

Every place that writes, reads, deletes, renames or lists a named entry was checked:

- **Reading** happens in one place, `Resolver::password`, for a connection's password, each hop's
  and a proxy's. The app, the CLI and the MCP server all resolve through it. A missing entry is
  asked for, and the name it offers to remember it under (`Password::Prompt::save_to`) is the
  one it read, so the app's "Remember" stores what the next read finds.
- **Writing, deleting and renaming** (the connection and tunnel forms, duplicating, moving a
  connection, editing a tunnel, imports from other clients) only ever touch an item's own entry
  (`keychain` without a name). A named reference is kept as the file writes it: duplicating a
  repository connection keeps it in the same repository, where it reads the same entry.
- **The encrypted transfer of personal connections** (ADR-088) refuses names of the app's form
  (`repo:`, `~/`, `key:`), except, until now, an item's own entry written out by name.
- Nothing lists keychain entries, and neither `spelaiondb trust`, the trust dialog nor the
  connection form reads one: they show the reference as written.

No workflow writes a repository's named reference in the raw form, so matching SpelaionSSH
breaks none.

## Decision

1. **A personal file's `keychain:<name>` reads the entry `<name>`**, as before: shared on
   purpose between the user's connections and with SpelaionSSH's personal files.
2. **A repository file's `keychain:<name>` reads `repo:<canonical root>/<name>`**, the
   repository's own scope (`accounts::named_account`), for a connection's password, a hop's and
   a proxy's alike. A network profile's name is scoped by the folder the profile comes from,
   whichever connection uses it. A name with `..` or `/` in it stays under that prefix: an entry's
   name is text, never a path. A name may coincide with one of the same repository's own entries
   (`keychain:prod/orders/password`); it is still the repository's.
3. **A name that starts with `~/`, `repo:`, `key:`, `ssh~/` or `ssh-repo:` is refused in every
   layer**, the item's own entry written out by name included: it is a configuration error on the
   file, read before the keychain is, that says to write `keychain` for the item's own entry or
   to choose another name; `spelaiondb check` reports it as an error too. The encrypted transfer (ADR-088) refuses the same five prefixes, with
   no exception for the item's own entry, so an import never brings a file no layer can read.
4. **An entry already stored under the raw name for a repository reference is not read and not
   moved.** Copying it under the scoped name is what this decision forbids: the raw entry may be
   a personal connection's, and the repository's file chose the name. The first connection after
   the upgrade asks for the password, as for an entry that does not exist, and offers to remember
   it under the repository's name; from then on it is read from there. The raw entry is left as
   it was, since a personal file may still name it. The release notes say so, so the question is
   expected. A refused name (point 3) is an error that names what to write, never a silent change.

## Consequences

- A repository's files can only read entries under the repository's own canonical path. Moving or
  cloning the repository elsewhere means its named passwords are asked again, as its own entries
  already were (ADR-009).
- Two repositories that name the same `keychain:shared-db` each have their own entry; a team that
  wants one secret for several repositories uses `env:`, `op://` or `cmd:`, or each person's
  personal connection.
- A personal file that wrote its own default entry by name (`keychain:~/orders/password`) now gets
  an error asking for `keychain`, which reads the same entry.
- Tests (`spelaion-config`'s `config` module): a repository's named reference is its own, is asked
  for and remembered there, and leaves the personal entry of that name alone; a repository file,
  through a connection or a network profile's hop, cannot read another repository's, a personal
  connection's, a key's or SpelaionSSH's entry; a personal file reads the raw name and refuses the
  app's names too.

## Revisit if

- Teams need one keychain secret shared by several repositories on purpose: that would be a
  personal setting naming which repositories may read which entry, never a repository's file.
