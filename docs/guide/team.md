# Sharing connections with a team

Project connections and tunnels are plain files in `.spelaion/`: commit them, review them in
pull requests, and every colleague gets them with `git pull`. They never hold a password,
only where to find one (the keychain, an environment variable, 1Password, any command), and
personal values such as each person's database user go in `${user.…}` variables. Every key
of these files, with its type and default, is in the
[configuration files reference](../reference/configuration.md), written from the schemas that
your editor can validate them with.

A repository's connections are not used until you trust it, and trusting is not forever
(ADR-022). Before you trust it, the dialog lists every program its connection and tunnel files
can start, read from the files as written (nothing is run or read to list them): each with its
file, its key and its text, such as a `cmd:` or `op://` password, a hop's `command`,
`kubectl` and a kubeconfig, the AWS CLI for SSM, `sqlite3` on the server of a remote SQLite
file, `SqlLocalDB` for a LocalDB instance, Java for H2 and HSQLDB files, and a plugin you added
for an external engine. When none does it says so, and a file it could not read is named
instead, never counted as starting nothing. `spelaiondb trust` prints the same list before it
trusts. SpelaionDB then remembers each connection and tunnel as you trusted it. If a pull
changes one (another server, secret, tunnel or command) or adds a new one, it is not used
until you have seen what changed, field by field, and accepted it. Changes you make through
the app's forms are yours and need no review. `spelaiondb trust <folder>` does the same from a
terminal and lists the changes it accepts.

Several repositories can be open in one window, up to ten. **Open… → Add folder…** (or a recent
folder, the command palette, or `spelaion-desktop <folder>` from a terminal) adds a folder
beside the ones open and closes nothing. The explorer then shows a group per folder, named
after it (with its parent's name when two have the same name), and your personal connections
once. Each folder is trusted, reviewed and checked on its own: trusting one trusts nothing in
another, and a connection of one folder never uses another folder's tunnels, host keys or
connection types. Two folders may have a connection of the same name; pickers then add the
folder to its name. Close a folder from its group's ×, or from **Open…**: it asks first if its
tabs would lose an open transaction, a running query or row changes, and its tabs come back
when you open it again. The open folders are opened again at the next start.

What differs from one administrator to another (their database user, their SSH user, the
name of their key) goes in `${user.…}` variables, such as `user = "${user.db_user}"`. The
first time a connection needs one you have not defined, SpelaionDB asks for every missing
value at once and saves it in the `[vars]` section of your `user.toml`, outside the
repository; `spelaiondb mcp` says which ones to add instead.

A password kept in the system keychain belongs to the repository (ADR-111). `password = { secret
= "keychain" }` is the connection's own entry; `keychain:<name>` in a repository's file is an entry
of that repository, kept under its folder's path, so two repositories that both write
`keychain:shared-db` each have their own, and neither reads the one a personal connection named
`shared-db`. A repository's file can never name another repository's, a personal connection's or
an SSH key's entry: a name that starts with `~/`, `repo:`, `key:`, `ssh~/` or `ssh-repo:` is
refused, in personal files too. The first time a repository's named entry is used, the password is
asked and **Remember** keeps it there. Earlier versions read the bare name for a repository too:
an entry saved that way is not read for the repository, so its password is asked once more.

A connection lets agents call only its engine's harmless built-in functions plus the ones its
file names in `[mcp] functions` (ADR-072; see [Functions agents may call](mcp.md#functions-agents-may-call)).
That list is how a team extends what agents may call without loosening Production: it lives in
the connection's file, so it is reviewed in pull requests and pinned by trust like any other
field. Nothing personal can add to a repository's connection, and no connection type can add
names.

A team can also require a person's approval of every agent's write on its connections
(ADR-071): `confirm_agent_writes = true` on a type in `.spelaion/connection-types.toml`
(**Approve each write from AI agents** in Settings → Connection types). Like the type's other
safeguards it only adds up: in each person's Settings it shows ticked and cannot be unticked,
and no personal file switches it off. Its connections then ask before each agent's write even
when they say `writes = "allow"`, and with SpelaionDB closed those writes are refused. The
built-in Production type does not ask by default, so a team that wants it on Production sets it
on `[types.prod]`. A change to the setting in the team's file is reviewed, like any change to a
type, before it applies. Each connection can also ask on its own with `[mcp] writes =
"confirm"` (**Agents can: Write after I approve** in the form).

Commit the team's SSH server keys as `.spelaion/known_hosts` (the usual `known_hosts`
format; copy the lines from your own `~/.ssh/known_hosts` or SpelaionDB's after checking each
server once). They are checked before anyone's own files, so a newcomer's first connection
through a bastion is already verified instead of asking them to accept a fingerprint, and a
server that shows another key is refused. A change to that file is reviewed like a change to
a connection before it is used.

Post-quantum hybrid host keys (`ssh-mldsa44-ed25519`, which OpenSSH 10.6 servers offer) are read
there and in `~/.ssh/known_hosts`. Once a file pins one for a server, only that key verifies it:
its classical lines stay but no longer count, and a server that does not present the hybrid key
is refused as a changed key. SpelaionDB never adds a hybrid line itself; pin it by copying the
line `ssh` wrote.

To log in without any password:

- **Client certificates** (PostgreSQL, MySQL, MariaDB): in the SSL tab, the certificate and
  its private key. The certificate may live in the repository; the key never does (SpelaionDB
  refuses a key inside the repository): keep it in your personal folder (`~/…`) or name it
  with a `${user.…}` variable, so each administrator uses their own.
- **Cloud tokens** (AWS RDS IAM, Azure Database with Microsoft Entra ID, Google Cloud SQL
  IAM): choose *Cloud token* as the authentication method and the provider. SpelaionDB writes
  the command that asks the provider's CLI (`aws`, `az`, `gcloud`, signed in on your
  computer) for a short-lived token, and runs it on every connection.

Check the team repository before a change is merged with `spelaiondb check` (it reads only the
repository, nothing personal, so it runs in CI). It fails on files that do not load,
references to tunnels that do not exist, malformed `${…}` variables, passwords written
inside a `cmd:` (`--password`, `PGPASSWORD=`, `user:pass@` in a URL…) and private keys in
the repository; it warns about production connections that let agents write, name functions
agents may call (`[mcp] functions`) or do not verify the server's certificate, SSH keys inside
the repository and broken `.spelaion/known_hosts` lines (`--strict` fails on warnings too). In GitHub Actions, with the
`spelaiondb` binary from a release archive on the `PATH`:

```yaml
- run: spelaiondb check --strict
```

And as a git hook, in `.git/hooks/pre-commit`:

```sh
#!/bin/sh
exec spelaiondb check
```
