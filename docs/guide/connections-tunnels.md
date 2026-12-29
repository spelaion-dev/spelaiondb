# SSH tunnels, proxies, Kubernetes and AWS SSM

A connection can reach its database through an SSH tunnel, a proxy, Kubernetes or an AWS SSM
session. A tunnel is shared by the connections that use it, and project tunnels are shared with
your team (see [Sharing connections with a team](team.md)).

## Connect through an SSH tunnel

In the connection form's **SSH** tab, choose a network profile, which holds the tunnel, or create
and edit one with **New profile…** / **Edit profile…**. A tunnel is the hops in order; the last
one reaches the database. Each hop has a host, a user and one authentication method:

- the SSH agent, including Pageant;
- a private key file;
- a password;
- keyboard-interactive 2FA.

**Test profile** opens every hop. Hop passwords go to the keychain or are asked when connecting.

### Keys with a passphrase

An encrypted key (OpenSSH or PuTTY `.ppk`) asks for its passphrase when the tunnel opens, unless
your SSH agent has it. Tick **Remember in the system keychain** to keep it there: every tunnel
that uses the same key file then opens without asking. **Forget remembered passphrase**, under
the key file in the tunnel, forgets it.

### One key of the agent

With **SSH agent**, **Only this key from the agent** names the key file of the one to use. Its
public key is read from the `.pub` file beside it, or from the file itself. If it cannot be read,
no key of the agent is offered and the message says which file it was: put its `.pub` beside it, or
leave the field empty to offer every key the agent has.

### A command as the way to the first hop

In a tunnel's file, the first hop can have a `command`, like OpenSSH's `ProxyCommand`: the hop is
reached through what the command reads and writes, with `%h` and `%p` for its host and port. It
runs only in a trusted project.

The command is a line for the shell (`sh`, or `cmd` on Windows), so quotes, pipes and variables
work in it. With `%h`, the hop's host must be a name or an address: one that starts with `-`, or
has a space or a sign the shell reads as its own (`&`, `;`, `$`…), is refused and the command is
not run.

On Linux and macOS the command cannot ask for anything on the terminal: it waits until the
connection times out. Keep its key in an SSH agent, or have it ask through an askpass program
(`SSH_ASKPASS`, with `SSH_ASKPASS_REQUIRE=force`).

## Go through a proxy

A tunnel can also go through a **proxy**, in front of its first hop or alone, with no hops.

| `type` | Notes |
| --- | --- |
| `socks5` | The proxy resolves the names. |
| `socks4` | SOCKS4, or SOCKS4a for a host name. No password and no IPv6 target: use SOCKS5 for those. |
| `http` | `CONNECT`. |

```toml
# .spelaion/tunnels/corp.toml
[proxy]
type = "socks5"            # or "socks4", "http"
host = "proxy.corp.example"
port = 1080
user = "${user.proxy_user}"
password = { secret = "keychain" } # not with socks4
```

## Connect through Kubernetes

Instead of an SSH tunnel, a connection can go through **Kubernetes**, in its own tab of the
form. Pick a context of your kubeconfig, a namespace, the resource type (service, pod or
deployment), its name and its port; every list is read from `kubectl` as you go.

SpelaionDB runs `kubectl port-forward` with your kubeconfig, so EKS, GKE or AKS sign-in works as
in your terminal. If `kubectl` stops, the connection shows its message.

```toml
[kubernetes]
context = "prod-eks"      # default: the current context
namespace = "shop"        # default: the context's namespace
resource = "svc/postgres" # svc/…, pod/… or deployment/…; `port` is its port
```

### Share one cluster between several connections

A **Kubernetes network profile** saves the context, namespace, kubeconfig file and `kubectl`
program once (and the resource too, if you want). In the Kubernetes tab choose **New
profile…**. Every connection that picks the profile only chooses what it leaves empty, usually
the resource. A setting comes from the profile or from the connection, never both.

In the files, the profile is a tunnel file with a `[kubernetes]` table, and the connection
names it with `tunnel = "…"`:

```toml
# .spelaion/tunnels/prod-cluster.toml
[kubernetes]
context = "prod-eks"
namespace = "shop"
kubeconfig = "${user.kubeconfig}" # each person's own path

# .spelaion/connections/orders.toml
tunnel = "prod-cluster"
[kubernetes]
resource = "svc/orders"
```

## Connect through AWS SSM

A network profile can start with an **AWS SSM** Session Manager session instead of a bastion.
In the network profile editor choose the **AWS SSM** route and give the managed node (`i-…` or
`mi-…`), and optionally the region, the AWS profile and the AWS CLI program.

Sign in to AWS first (for example with `aws sso login`). It needs the AWS CLI v2 and the Session
Manager plugin, and says which is missing.

- **Without hops**, the connection's host is reached from the managed node: `localhost` is a
  port on the node itself, and any other host (an RDS or ElastiCache endpoint) is reached
  through it.
- **With hops**, the first hop is reached through the session (SSH over SSM).

```toml
# .spelaion/tunnels/aws-prod.toml
[ssm]
target = "i-0123456789abcdef0"
region = "eu-west-1"
profile = "${user.aws_profile}"
```

## When the tunnel opens but the database is not reached

The last SSH server, the proxy, AWS SSM or the Kubernetes node is the one that connects to the
database. When it cannot, SpelaionDB says so as soon as it happens, with who tried, the
database's host and port, and what it answered, word for word. **Test connection** says the same.
Some of what an SSH server answers:

| Answer | What to check |
|---|---|
| `Connection refused` | The database's port, and that it is running |
| `Name or service not known` | The database's host: it is looked up from the SSH server, not from your computer |
| `Connection timed out` | A firewall between the SSH server and the database |
| `administratively prohibited` | The SSH server does not allow forwarding to that address: ask who manages it |

Through Kubernetes the answer is long and its end is what matters. `connection refused` means that
nothing listens on that port in the pod: check the port, and that the database has started.

## Run a program before connecting

A network profile can run one program first, such as the one that brings your VPN up or signs
you in. In the network profile editor tick **Run a program before connecting**, or choose the
**Only a program** route when the connection then goes straight to its own host. Give the
program, its arguments (one per line) and a time limit: 30 seconds if you leave it empty, 600 at
most.

- The connection opens only once the program ends well. If it fails or reaches its time limit,
  you see what it wrote and nothing is opened.
- It runs each time the profile is opened, and again after a reconnection, so it must be **safe
  to run twice**. Connections that share an open profile do not run it again.
- What it leaves running, such as the VPN itself, stays. Nothing runs when you disconnect.
- **Test profile** runs it and shows what it wrote.
- Do not put a password in its arguments: they are saved in the file.

```toml
# .spelaion/tunnels/office.toml
[before]
program = "tailscale"
args = ["up", "--operator=${user.name}"]
timeout = 60
```

In a team repository the program is one each person has installed, by name or by its full path:
it cannot be a file of the repository.
