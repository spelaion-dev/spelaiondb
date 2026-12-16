# SSH tunnels, proxies, Kubernetes and AWS SSM

A connection can reach its database through an SSH tunnel, a proxy, Kubernetes or an AWS SSM
session. Tunnels are shared by the connections that use them, and a tunnel a connection uses
cannot be deleted. Project tunnels are files in `.spelaion/tunnels/` (see
[Sharing connections with a team](team.md)).

## Connect through an SSH tunnel

In the connection form's **SSH** tab, choose a tunnel, or create and edit one with
**New tunnel…** / **Edit tunnel…**. A tunnel is the hops in order; the last one reaches the
database. Each hop has a host, a user and one authentication method:

- the SSH agent, including Pageant;
- a private key file;
- a password;
- keyboard-interactive 2FA.

**Test tunnel** opens every hop. Hop passwords go to the keychain or are asked when connecting.
Key paths in project tunnels are stored relative to the repository or as `~/…`, so they work
for the whole team.

### Keys with a passphrase

An encrypted key (OpenSSH or PuTTY `.ppk`) asks for its passphrase when a tunnel opens. An agent
is tried first.

Tick **Remember in the system keychain** in that question to keep the passphrase there
(Credential Manager on Windows, Keychain on macOS, the Secret Service on Linux), under the key
file's path: every tunnel that uses the same file then opens without asking. It is off by
default and never written to a file.

To forget it, open the tunnel and choose **Forget remembered passphrase** under the key file.
It is also forgotten when no hop uses that file any more, and dropped when it no longer opens
the key (you are then asked again).

## Go through a proxy

A tunnel can also go through a **proxy**, in front of its first hop or alone, with no hops.

| `type` | Notes |
| --- | --- |
| `socks5` | The proxy resolves the names. |
| `socks4` | SOCKS4 for an IPv4 address, SOCKS4a (the proxy resolves the name) for a host name. Sends `user` as its user ID; has no password, so a `password` is refused, and so is an IPv6 address as the target (use a host name or SOCKS5). |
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

SpelaionDB runs `kubectl port-forward` with your kubeconfig, so EKS, GKE or AKS authentication
works as in your terminal. Connections to the same resource and port share one `kubectl`,
stopped with the last one. If it exits, the connection shows `kubectl`'s message and is not
restarted on its own.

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

SpelaionDB runs `aws ssm start-session` with your AWS credentials, so sign in first (for
example with `aws sso login`). It needs the AWS CLI v2 and the Session Manager plugin, and says
which is missing.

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
