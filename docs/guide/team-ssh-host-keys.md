# Shared SSH host keys

Commit the team's SSH server keys as `.spelaion/known_hosts`, in the usual `known_hosts`
format. Copy the lines from your own `~/.ssh/known_hosts` or SpelaionDB's after checking each
server once.

They are checked before anyone's own files, so a newcomer's first connection through a bastion
is already verified instead of asking them to accept a fingerprint, and a server that shows
another key is refused. A change to that file is reviewed like a change to a connection before
it is used.

## Keys that must not be used again

Put `@revoked` in front of a server's line to refuse that key from then on, and write the line of
the server's new key in the same file:

```text
@revoked bastion.example.com ssh-ed25519 AAAA…old
bastion.example.com ssh-ed25519 AAAA…new
```

- With the `@revoked` line alone the connection is refused: SpelaionDB does not ask whether to
  trust the new key. The error says "no supported host key is pinned", with the file and the line.
- To get the new line, ask whoever runs the server. Or connect once with `ssh`, check the
  fingerprint it shows and copy the line it adds to your `~/.ssh/known_hosts`.
- In your own files the `@revoked` line is enough when the team's file has the new key.

A `@revoked` line counts in any of the files (the team's, your `~/.ssh/known_hosts` and
SpelaionDB's own), even when another of them still has the key as good. So all of them are read:
if one exists and cannot be read, the connection is refused and the message names the file.

## Post-quantum hybrid host keys

Post-quantum hybrid host keys (`ssh-mldsa44-ed25519`, which OpenSSH 10.6 servers offer) are read
in `.spelaion/known_hosts` and in `~/.ssh/known_hosts`.

- Once a file pins one for a server, only that key verifies it: its classical lines stay but no
  longer count, and a server that does not present the hybrid key is refused as a changed key.
- SpelaionDB never adds a hybrid line itself: pin it by copying the line `ssh` wrote.

A changed fingerprint is always a blocking error, never a warning accepted with one click.
