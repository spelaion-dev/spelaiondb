# Trusting a repository and keeping its passwords

## Trust a repository

A repository's connections are not used until you trust it, and trusting is not forever.

Before you trust it, the dialog lists every program its connection and tunnel files can start.
The list is read from the files as written: nothing is run or read to make it. Each entry shows
its file, its key and its text. Programs it can list include:

- a `cmd:` or `op://` password, or a hop's `command`;
- `kubectl` and a kubeconfig;
- the AWS CLI for SSM;
- `sqlite3` on the server of a remote SQLite file;
- `SqlLocalDB` for a LocalDB instance;
- Java for H2 and HSQLDB files;
- a plugin you added for an external engine.

When none starts anything, the dialog says so. A file it could not read is named instead, never
counted as starting nothing.

`spelaiondb trust` prints the same list before it trusts. `spelaiondb trust <folder>` does the
same from a terminal and lists the changes it accepts.

## Review changes after a pull

SpelaionDB remembers each connection and tunnel as you trusted it. If a pull changes one
(another server, secret, tunnel or command) or adds a new one, it is not used until you have
seen what changed, field by field, and accepted it. Changes you make through the app's forms
are yours and need no review.

## Keep a repository's passwords apart

A password kept in the system keychain belongs to the repository:

| In the file | Entry used |
| --- | --- |
| `password = { secret = "keychain" }` | the connection's own entry |
| `keychain:<name>` | an entry of that repository, kept under its folder's path |

So two repositories that both write `keychain:shared-db` each have their own, and neither reads
the one a personal connection named `shared-db`.

- A repository's file can never name another repository's, a personal connection's or an SSH
  key's entry: a name that starts with `~/`, `repo:`, `key:`, `ssh~/` or `ssh-repo:` is
  refused, in personal files too.
- The first time a repository's named entry is used, the password is asked and **Remember**
  keeps it there.
- An entry an older version saved under the bare name is not read for the repository, so its
  password is asked once more.
