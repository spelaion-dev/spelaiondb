# ADR-027: SOCKS and HTTP proxies go in tunnel files, and tunnel files are the network profiles

- **Status:** Accepted (implemented; amended by ADR-076: a network profile may also name a
  program to run before its route opens; SOCKS4 added on 2026-12-12, see "SOCKS4" below)
- **Date:** 2026-11-05
- **Builds on:** ADR-007 (in-process SSH), ADR-009 (configuration and secrets), ADR-022 (trust
  pinned to content)

## Context
DBeaver gives each connection "network handlers": an SSH tunnel, a SOCKS proxy and an HTTP
proxy, which can be chained (SSH through a proxy). Its network profiles
(`PrefPageNetworkProfiles`) are named sets of those handlers that many connections point to.

SpelaionDB already has the SSH part: a tunnel is a file in `.spelaion/tunnels/` (or the
personal directory) that any number of connections name with `tunnel = "…"`. It holds the hops
and, since this change, the keep-alive and connect timeout settings. Connections reach the
database through a local forward on 127.0.0.1 (ADR-007), so every driver works through a
tunnel without knowing about it, PostgreSQL cancel included, and TLS is still checked against
the real server name. Today the only way to use a proxy is a hop `command` such as
`ncat --proxy proxy:1080 --proxy-type socks5 %h %p`. That works, but it needs another program
and puts the proxy password in a command line.

Two questions have to be answered first:
1. Where does a proxy live: in each connection, or in the tunnel file?
2. Is a network profile a new kind of file, or is it what a tunnel file already is?

## Decision (recommended)
1. **A proxy is part of a tunnel file**, as an optional `[proxy]` table:
   ```toml
   schema_version = 1

   [proxy]
   type = "socks5"            # or "http" (CONNECT)
   host = "proxy.corp.example"
   port = 1080
   user = "${user.proxy_user}"
   password = { secret = "keychain" }

   [[hops]]                   # optional: with no hops, the proxy alone reaches the database
   host = "bastion.example.com"
   user = "ops"
   ```
   - With hops, the first hop's TCP connection goes through the proxy (SSH through a proxy,
     as DBeaver chains them). Without hops, each connection accepted on the local forward is
     carried through the proxy to the database. Both keep the local forward, so drivers,
     PostgreSQL cancel, TLS name checks, `local_port`, the port range and the tunnel pool
     work unchanged.
   - SOCKS5 resolves the target name on the proxy side (like `socks5h`), so internal names
     that only the proxy knows work. HTTP proxies use `CONNECT host:port`. SOCKS4 and TLS to
     the proxy itself (an `https://` proxy) are left out until someone needs them.
   - The proxy password is a secret reference like any other (ADR-009): `keychain` stores it
     under `…/tunnel/<name>/proxy/password`, never in the file, a log or an MCP answer.
     Changing the proxy's host forgets the stored password, as a hop's does.
   - Repository trust (ADR-022) pins the `[proxy]` table with the rest of the file: a pull
     that points the proxy elsewhere is shown and must be accepted before anything is sent.
   - The code goes in `spelaion-ssh` (it already owns the forward and the first hop's
     connection). The tunnel editor gets a "Proxy" section.
2. **Tunnel files are the network profiles.** A tunnel file already is a named, reusable set of
   network settings that many connections share, stored in the repository or the personal
   directory and pinned by trust. Instead of a second kind of file, the app shows them as
   "network profiles": the forms say so, and Settings → Network lists them with New, Edit and
   Delete, so they can be managed without opening a connection. The file name and the
   `tunnel = "…"` key stay as they are, so no existing configuration changes.

## Implementation (2026-11-05)
- `spelaion-ssh/src/proxy.rs`:
  - SOCKS5 (RFC 1928, with RFC 1929 username and password; the target is sent as a name);
  - HTTP `CONNECT` with `Proxy-Authorization: Basic`. tinyproxy answers a wrong password with
    401 instead of 407, so both are read as "rejected".
  - Both are written here instead of adding a crate: together they are under 300 lines, with
    no new dependency to vet.
- `TunnelSpec::proxy`:
  - With hops, the first hop's TCP connection goes through it.
  - Without hops, every connection accepted on the forward does. A proxy-only tunnel asks for
    a missing password once when it opens, and checks the proxy then (a SOCKS5 proxy also
    checks the username and password).
  - A `command` on the first hop and a proxy are refused together.
  - A proxy-only tunnel cannot run commands: SQLite on a server needs an SSH hop.
- `[proxy]` in tunnel files (`type`, `host`, `port`, `user`, `password`); `hops` may be empty
  with a proxy.
  - The keychain entry is `…/tunnel/<name>/proxy/password`. The forms pass the typed passwords
    apart from the draft (`TunnelPasswords`).
  - The stored password is forgotten when the proxy's type, host, port or user changes, or
    when the proxy is removed or deleted.
  - `spelaiondb check` checks the proxy's secret reference like a hop's.
- Part 2:
  - Settings → Network lists every tunnel file as a network profile. Each shows its route
    (proxy, then hops), whether it is personal or the project's, and the connections that use
    it (`tunnel_users`, also behind the refusal to delete a profile in use).
  - New, Edit and Delete there open the same editor as the connection form.
  - The forms call them network profiles. Files and the `tunnel = "…"` key are unchanged.
  - The list reads only the files, so a repository's profiles can be listed before it is
    trusted. Nothing is resolved and no secret is read.
- DBeaver import (checked against a real `data-sources.json`):
  - The SOCKS handler is `handlers.socks_proxy` with `socks-host` and `socks-port`. Its user
    and password are read from `network/socks_proxy` in the saved credentials, as SSH's are
    from `network/ssh_tunnel`; the credentials key was not checked against a real file.
  - It becomes a network profile: the proxy alone, or in front of the SSH hop (named
    `<user>-<bastion>-via-<proxy>-<port>`, so it is never shared with the profile without the
    proxy).
  - DBeaver has no per-connection HTTP proxy, only a global preference, so nothing else is
    imported.
- Tests:
  - `testing/docker/proxy` runs Dante (SOCKS5) and tinyproxy (HTTP), both with a password, on
    the networks of the bastions and databases. `SPELAION_TEST_SOCKS=127.0.0.1:11080` and
    `SPELAION_TEST_HTTP_PROXY=127.0.0.1:13128` turn the tests on.
  - Through each proxy: alone to PostgreSQL by name, and in front of bastion2 (which the host
    cannot reach). A wrong password is reported as such, and a missing one is asked once.
  - From configuration with a `cmd:` password; trust pinning of `proxy.host`; the keychain
    entry stored and forgotten.
  - The smoke test builds a proxy-only tunnel in the editor and connects through it,
    answering the proxy password dialog.

## SOCKS4 (2026-12-12)
SOCKS4 was left out "until someone needs" it. SpelaionSSH shares the network profile format and
lets a proxy be SOCKS4, so `type = "socks4"` now loads and connects instead of making the
shared file unreadable here:
- SOCKS4 when the target is an IPv4 address, SOCKS4a (the address `0.0.0.1` and the name, which
  the proxy resolves) when it is a host name, so names only the proxy knows work as with
  SOCKS5. An IPv6 target cannot be sent in SOCKS4 and is refused with that reason.
- `user` is sent as the SOCKS4 user id. SOCKS4 has no password: a `password` in a SOCKS4
  `[proxy]` is refused when the file loads (and by `spelaion-ssh` if one reaches it), never
  silently dropped, and no password is ever asked for one.
- A proxy-only SOCKS4 tunnel can only check that the proxy answers when it opens: SOCKS4 checks
  its user id with the first `CONNECT`, which reports a rejection as such.
- Tested against a fake SOCKS4 proxy in the test process (`spelaion-ssh/tests/socks4.rs`);
  `testing/docker/proxy` has no SOCKS4 server.

## Alternatives
- **A `[proxy]` section in each connection (DBeaver's model).** Easy to explain, but the same
  proxy is repeated in every connection, and a proxy that is not part of the tunnel needs
  either its own local forward (a second copy of the forwarding code) or support in every
  driver (`mysql_async`, `tiberius` and our PostgreSQL driver would each need a custom stream).
  Changing a proxy would mean editing every connection that uses it.
- **A new `profiles/` file type** that bundles a tunnel, a proxy and other settings, with
  connections writing `profile = "…"` and maybe overriding some fields. It copies DBeaver
  closely, but it adds a second concept for what a tunnel file already does, rules for which
  value wins, another set of trust snapshots and a migration for existing tunnels.
- **Keep the `command` workaround only.** No code, but it needs `ncat` or similar on every
  machine, does not work in the MCP on a machine without it, and the password ends up in a
  command line.

## What would change this
- If people need different proxies for connections that share the same SSH hops, the proxy
  belongs to the connection, not the tunnel file.
- If a proxy needs authentication that the driver itself must do (NTLM or Negotiate on a
  corporate HTTP proxy), or proxies that change per network (PAC files), the `command` hop is
  the answer, not built-in proxies.
- If profiles should carry non-network settings shared by many connections (TLS mode,
  read-only, environment) or allow per-connection overrides, a real profile file type pays
  for itself and should replace part 2.
