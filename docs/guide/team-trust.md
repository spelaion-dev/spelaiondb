# Trusting a repository and keeping its passwords

## Trust a repository

A repository's connections are not used until you trust it, and trusting is not forever.

Before you trust it, the dialog lists every program its connection and tunnel files can start
on your computer, without running any of them, such as:

- a `cmd:` or `op://` password, or a hop's `command`;
- the program a network profile runs before connecting;
- `kubectl` and a kubeconfig;
- the AWS CLI for SSM;
- `sqlite3` on the server of a remote SQLite file;
- `SqlLocalDB` for a LocalDB instance;
- Java for H2 and HSQLDB files;
- a plugin you added for an external engine.

`spelaiondb trust <folder>` does the same from a terminal.

## Review changes after a pull

If a pull changes a connection or tunnel (another server, secret, tunnel or command) or adds a new
one, it is not used until you have seen what changed, field by field, and accepted it. Changes
you make in the app's forms need no review.

## Keep a repository's passwords apart

A password kept in the system keychain belongs to the repository:

| In the file | Entry used |
| --- | --- |
| `password = { secret = "keychain" }` | the connection's own entry |
| `keychain:<name>` | an entry of that repository, kept under its folder's path |

So two repositories that both write `keychain:shared-db` each have their own, and neither reads
the one a personal connection named `shared-db`.

The first time a repository's named entry is used, the password is asked, and **Remember** keeps
it. A repository's file can never read another repository's or your personal passwords.
