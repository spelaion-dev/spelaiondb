# Tutorial: a database behind SSH bastions, shared with your team

Your database does not accept connections from outside. To reach it you go through one SSH server,
or several, each reached from the one before. At the end of this tutorial:

- you have a connection that goes through those servers by itself;
- your colleagues get it with `git pull`, and no password is in the repository.

It starts from nothing: you do not need to have SpelaionDB installed.

## What you need

- The address of each SSH server, in order, and your user on it.
- Your SSH key loaded in an agent: the OpenSSH agent, or Pageant on Windows. `ssh-add -l` lists the
  keys the OpenSSH agent has.
- The database's host and port **as the last SSH server sees them**, its name, and your user and
  password.
- The git repository you share with your team, cloned on your computer.

The example is a PostgreSQL database behind two servers. Put your own values in place of these:

| | In the text | In the pictures |
| --- | --- | --- |
| First SSH server | `bastion.example.com` | `127.0.0.1`, port `2221` |
| Second SSH server | `inner.example.com` | `bastion2` |
| Database host | `db.internal` | `postgres` |
| Repository | `orders-api` | `orders-api` |

The pictures come from a test network that runs on one computer, so their addresses are short.

## 1. Install SpelaionDB

Download the installer for your system from the
[releases](https://github.com/spelaion-dev/spelaiondb/releases/latest) and run it. The installers
are not signed yet, so Windows and macOS warn you: the [README](../../README.md#install) says what
to press on each.

## 2. Open your repository

1. In your repository, create an empty folder named `.spelaion`. The team's connections are saved in
   it, and SpelaionDB cannot save there until it exists.
2. In SpelaionDB choose **Open… → Add folder…** and pick the repository.

Its name takes the place of *No folder open*. If it does not, check the folder's name: it starts with
a dot.

## 3. Describe the database

1. Press **Add connection** and choose **PostgreSQL**.
2. In **Name**, write `Orders`.
3. In **Host**, write `db.internal`: the address that works from the last SSH server, even if your
   computer cannot resolve it.
4. Fill in **Database**, **User** and **Password**. The password goes to your system's keychain, not
   to the repository.
5. In the **Options** tab, check that **Save in** says **Project**.

Do not test it yet: it has no way to the database.

## 4. Describe the way there

1. In the **SSH** tab, press **New profile…**.
2. In **Profile name**, write `Company bastions`.
3. In **Hop 1**, write the first server's host and your user on it. Leave **Authentication** on **SSH
   agent**.
4. Press **+ Add hop** and do the same for the second server. With a single server, skip this step.
5. Press **Test profile**.

The first time, SpelaionDB asks whether you trust the repository, because its files decide where you
connect. It is yours: press **Trust**.

Then it shows the fingerprint of each server you have never connected to:

![The question about an SSH server seen for the first time, with its fingerprint](../images/tutorial-bastions-fingerprint.png)

Compare it with the one that whoever runs the server gives you, and only then press **Trust and
remember**. If they differ, press **Cancel** and ask.

When every hop opens, you see *Tunnel OK · 2 hops*:

![The network profile with its test: both hops opened](../images/tutorial-bastions-profile.png)

Press **Save** to go back to the connection.

## 5. Connect

1. Press **Test connection**. It goes through both servers and logs in to the database. *Connected*,
   with the server's version, means that everything works.
2. Press **Save**.

If the tunnel opens but the database does not answer, look up the message in
[When the tunnel opens but the database is not reached](connections-tunnels.md#when-the-tunnel-opens-but-the-database-is-not-reached).

A yellow notice says that the server's certificate is not checked. The SSH tunnel protects the data
only as far as the last server. To protect the rest of the way, choose **verify-full** in the **SSL**
tab, with your company's CA certificate if it has its own.

## 6. Take your own names out

The connection has your users written in it, and your colleagues have others. Replace them with
variables that each person fills in:

1. Right-click **Orders** in the list and choose **Edit…**.
2. In **User**, write `${user.db_user}`.
3. In the **SSH** tab, press **Edit profile…**. In the **User** of every hop, write
   `${user.ssh_user}`, and press **Save changes**.
4. Press **Save changes** in the connection too.
5. Double-click **Orders**. SpelaionDB asks for both values once and keeps them on your computer.

![The dialog that asks for the personal values of a connection](../images/tutorial-bastions-values.png)

If everybody uses the same user on a server, leave that one as it is.

## 7. Share the servers' keys

So that your colleagues do not have to compare fingerprints, give them the ones you have checked:

1. Open the `known_hosts` file where SpelaionDB wrote them:

   | System | File |
   | --- | --- |
   | Windows | `%APPDATA%\spelaion\known_hosts` |
   | macOS | `~/Library/Application Support/spelaion/known_hosts` |
   | Linux | `~/.config/spelaion/known_hosts` |

2. Copy the lines of these servers to a new file, `.spelaion/known_hosts`, in your repository.

If SpelaionDB did not ask you about a server, you had already accepted it with `ssh`: its line is in
`~/.ssh/known_hosts`.

## 8. Commit it

Your repository has three new files:

| File | What it says |
| --- | --- |
| `.spelaion/connections/orders.toml` | the database |
| `.spelaion/tunnels/company-bastions.toml` | the way there |
| `.spelaion/known_hosts` | the servers' keys |

Open the first one. This is all it says about the password, where to find it:

```toml
[password]
secret = "keychain"
```

Commit the folder:

```sh
git add .spelaion
git commit -m "Connection to the orders database"
git push
```

## 9. What your colleague does

They need SpelaionDB, their SSH key in an agent, and their own database user.

1. They pull the repository and open it with **Open… → Add folder…**. **Orders** is in the list.
2. They double-click it, and SpelaionDB asks three things:
   - whether they trust the repository;
   - their values for `db_user` and `ssh_user`;
   - their database password, which they can keep in their keychain.

It does not ask about fingerprints: the servers' keys came with the repository. Now they can run a
query:

![A query run by a colleague through the shared connection](../images/tutorial-bastions-query.png)

From then on, double-clicking **Orders** is enough. If somebody changes the connection or the way
there, each person sees what changed before using it.

## Where to go next

- [SSH tunnels, proxies, Kubernetes and AWS SSM](connections-tunnels.md): keys in a file, 2FA codes,
  proxies.
- [Sharing connections with a team](team.md): several repositories, logging in without a password.
- [Trusting a repository and keeping its passwords](team-trust.md): what you accept when you trust.
- [Shared SSH host keys](team-ssh-host-keys.md): what to do when a server's key changes.
- [Checking the team repository](team-check.md): finding mistakes before they are merged.
