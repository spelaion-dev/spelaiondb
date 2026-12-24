# Checking the team repository with `spelaiondb check`

Check the team repository before a change is merged with `spelaiondb check`. It reads only the
repository, nothing personal, so it runs in CI.

## What it reports

| Result | Cases |
| --- | --- |
| **Fails** | files that do not load; references to tunnels that do not exist; malformed `${…}` variables; passwords written inside a `cmd:` (`--password`, `PGPASSWORD=`, `user:pass@` in a URL…); private keys in the repository; a [program run before connecting](connections-tunnels.md#run-a-program-before-connecting) that is a file of the repository or has a password in its arguments |
| **Warns** | production connections that let agents write, name functions agents may call (`[mcp] functions`) or do not verify the server's certificate; SSH keys inside the repository; a program run before connecting that is a shell or an interpreter; broken `.spelaion/known_hosts` lines |

`--strict` fails on warnings too. Every flag is in the [command-line reference](../reference/cli.md).

## Run it in GitHub Actions

With the `spelaiondb` binary from a release archive on the `PATH`:

```yaml
- run: spelaiondb check --strict
```

## Run it as a git hook

In `.git/hooks/pre-commit`:

```sh
#!/bin/sh
exec spelaiondb check
```
