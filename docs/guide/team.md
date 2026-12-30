# Sharing connections with a team

Project connections and tunnels are plain files in the repository's `.spelaion/` folder. Commit
them, review them in pull requests, and every colleague gets them with `git pull`. Before using
them, each person [trusts the repository](team-trust.md).

The files never hold a password, only where to find one (the keychain, an environment variable,
1Password, any command). Every key of these files is in the
[configuration files reference](../reference/configuration.md).

## Keep personal values out of the files

What differs from one person to another (their database user, their SSH user, the name of their
key) goes in `${user.…}` variables:

```toml
user = "${user.db_user}"
```

The first time a connection needs a variable you have not defined, SpelaionDB asks for every
missing value at once and keeps them in your own settings, outside the repository.

## Log in without a password

- **Client certificates** (PostgreSQL, MySQL, MariaDB): in the SSL tab, the certificate and its
  private key. The certificate may be in the repository; the key never is. Keep it in your
  personal folder (`~/…`) or name it with a `${user.…}` variable.
- **Cloud tokens** (AWS RDS IAM, Azure Database with Microsoft Entra ID, Google Cloud SQL IAM):
  choose *Cloud token* as the authentication method and the provider. SpelaionDB asks the
  provider's CLI (`aws`, `az`, `gcloud`, signed in on your computer) for a short-lived token on
  every connection.

## Rules for AI agents

A team decides in the repository what agents may do on its connections, and every change to it
is reviewed like any other:

- **Functions agents may call:** each connection's list, in its file (see
  [Functions agents may call](mcp-functions.md)). Nothing personal can add to it.
- **Approval of every agent's write:** set `confirm_agent_writes = true` on a connection type in
  `.spelaion/connection-types.toml`. Its connections then ask a person before each agent's write,
  even when they say **Read and write**, and nobody can turn it off for themselves:

```toml
[types.prod]
confirm_agent_writes = true
```

The built-in Production type does not ask by default, so a team that wants it there sets it on
`[types.prod]`. See [Approving agents' writes](mcp-approving-writes.md).

## Work with several repositories

Up to ten repositories can be open in one window. Add one with **Open… → Add folder…** (or a
recent folder, the command palette, or `spelaion-desktop <folder>` from a terminal).

- The explorer shows a group per folder, and your personal connections once.
- Each folder is trusted and checked on its own: a connection of one folder never uses another
  folder's tunnels, host keys or connection types.
- Close a folder from its group's ×. It asks first if its tabs would lose an open transaction, a
  running query or row changes, or if its tabs cannot be saved; its tabs come back when you open it
  again. If they cannot be read then, SpelaionDB tells you why: **Go on without them** leaves them as
  they are until you open the folder once more, and its new tabs are not saved until then. Before
  you quit or close that folder, SpelaionDB names the new tabs that you would lose.
- If you open a folder on a branch without its `.spelaion`, its tabs wait. Once you are on a branch
  that has it, they come back when you open the folder again, or by themselves when SpelaionDB next
  reads its connections, for example after you save one.
- A folder that you open inside a repository is the whole repository, also when its `.spelaion`
  appears later: its connections and tabs close with it.
- The open folders open again at the next start.
- If the disk of an open folder does not answer, such as a network drive that is off, SpelaionDB
  waits 10 seconds for it and goes on without that folder. The explorer says so, and the other
  folders work. Its connections and tabs come back by themselves when the disk answers, or you can
  close the folder.
- Until then, your personal connections that have a type or go through a network profile do not
  connect: that folder may ask for more care with them. Close it to use them.

To verify the team's server keys, see [Shared SSH host keys](team-ssh-host-keys.md); to check the
repository in CI, see [Checking the team repository](team-check.md).
