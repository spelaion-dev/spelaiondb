# Shared SSH host keys

Commit the team's SSH server keys as `.spelaion/known_hosts`, in the usual `known_hosts`
format. Copy the lines from your own `~/.ssh/known_hosts` or SpelaionDB's after checking each
server once.

They are checked before anyone's own files, so a newcomer's first connection through a bastion
is already verified instead of asking them to accept a fingerprint, and a server that shows
another key is refused. A change to that file is reviewed like a change to a connection before
it is used.

## Post-quantum hybrid host keys

Post-quantum hybrid host keys (`ssh-mldsa44-ed25519`, which OpenSSH 10.6 servers offer) are read
in `.spelaion/known_hosts` and in `~/.ssh/known_hosts`.

- Once a file pins one for a server, only that key verifies it: its classical lines stay but no
  longer count, and a server that does not present the hybrid key is refused as a changed key.
- SpelaionDB never adds a hybrid line itself: pin it by copying the line `ssh` wrote.

A changed fingerprint is always a blocking error, never a warning accepted with one click.
