# Sharing connections with a team

Project connections and tunnels are plain files in `.spelaion/`. Commit them, review them in
pull requests, and every colleague gets them with `git pull`.

They never hold a password, only where to find one (the keychain, an environment variable,
1Password, any command). Personal values such as each person's database user go in `${user.…}`
variables. Every key of these files, with its type and default, is in the
[configuration files reference](../reference/configuration.md), written from the schemas that
your editor can validate them with.

## Keep personal values out of the files

What differs from one administrator to another (their database user, their SSH user, the name
of their key) goes in `${user.…}` variables:

```toml
user = "${user.db_user}"
```

The first time a connection needs a variable you have not defined, SpelaionDB asks for every
missing value at once and saves it in the `[vars]` section of your `user.toml`, outside the
repository. `spelaiondb mcp` says which ones to add instead.

## Log in without a password

- **Client certificates** (PostgreSQL, MySQL, MariaDB): in the SSL tab, the certificate and its
  private key. The certificate may live in the repository; the key never does (SpelaionDB
  refuses a key inside the repository). Keep it in your personal folder (`~/…`) or name it with
  a `${user.…}` variable, so each administrator uses their own.
- **Cloud tokens** (AWS RDS IAM, Azure Database with Microsoft Entra ID, Google Cloud SQL IAM):
  choose *Cloud token* as the authentication method and the provider. SpelaionDB writes the
  command that asks the provider's CLI (`aws`, `az`, `gcloud`, signed in on your computer) for a
  short-lived token, and runs it on every connection.

## Work with several repositories

Several repositories can be open in one window, up to ten. Add one with **Open… → Add folder…**
(or a recent folder, the command palette, or `spelaion-desktop <folder>` from a terminal): it
sits beside the ones open and closes nothing.

- The explorer shows a group per folder, named after it (with its parent's name when two have
  the same name), and your personal connections once.
- Each folder is trusted, reviewed and checked on its own: trusting one trusts nothing in
  another, and a connection of one folder never uses another folder's tunnels, host keys or
  connection types.
- Two folders may have a connection of the same name; pickers then add the folder to its name.
- Close a folder from its group's ×, or from **Open…**. It asks first if its tabs would lose an
  open transaction, a running query or row changes. Its tabs come back when you open it again.
- The open folders are opened again at the next start.

## More about teams

- [Trusting a repository and keeping its passwords](team-trust.md)
- [Rules for AI agents on team connections](team-agent-rules.md)
- [Shared SSH host keys](team-ssh-host-keys.md)
- [Checking the team repository with `spelaiondb check`](team-check.md)
