# ADR-097: An SSH hop offers what OpenSSH's client offers by default, and nothing older

- **Status:** Accepted
- **Date:** 2026-12-02
- **Builds on:** ADR-007 (SSH in process with `russh`)

## Context
A tunnel could not reach an old server that `ssh` reaches (SDB-562):

```
No common Mac algorithm - ours: ["hmac-sha2-512-etm@openssh.com", "hmac-sha2-256-etm@openssh.com",
"hmac-sha2-512", "hmac-sha2-256"], theirs: ["hmac-md5", "hmac-sha1", "umac-64@openssh.com",
"hmac-ripemd160", "hmac-sha1-96", "hmac-md5-96"]
```

Each hop offered `russh::Preferred::DEFAULT`, except for the host key types (pinned ones
first). russh's defaults are narrower than OpenSSH's client defaults. OpenSSH 10.0's client
(`ssh -G host`) offers, and russh 0.65's defaults leave out:

- **MACs:** `hmac-sha1-etm@openssh.com` and `hmac-sha1`, after the SHA-2 ones. OpenSSH keeps
  them because HMAC-SHA1 is not broken as a MAC, even though SHA-1 is weak for signatures. It
  also offers `umac-64` and `umac-128`, in both forms, which russh does not implement.
- **Key exchange:** `ecdh-sha2-nistp256`, `-nistp384` and `-nistp521`. It also offers
  `sntrup761x25519-sha512`, which russh does not implement.
- **Ciphers:** `aes128-gcm@openssh.com`.

A MAC is agreed only when the cipher is not authenticated encryption. With
`chacha20-poly1305` or AES-GCM the MAC lists do not matter. The server above had only CTR or
older ciphers, so it needed a MAC we shared, and we offered none it had.

## Decision
1. **Each hop offers russh's defaults, widened with what OpenSSH's current client offers by
   default and russh implements.** Nothing russh offers is removed. In `spelaion-ssh`'s
   `tunnel.rs`:
   - **`KEX_ORDER`:** ML-KEM768+X25519, Curve25519 (both names), then ECDH over NIST P-256,
     P-384 and P-521, then the finite-field Diffie-Hellman groups russh offers (group exchange
     with SHA-256, groups 18, 17, 16, 15, and 14 with SHA-256). Then the announcements of
     extension negotiation and of the strict key exchange that closes Terrapin. The ECDH curves
     go where OpenSSH puts them.
   - **`CIPHER_ORDER`:** ChaCha20-Poly1305, AES-256-GCM, AES-128-GCM, AES-256-CTR, AES-192-CTR,
     AES-128-CTR.
   - **`MAC_ORDER`:** the four SHA-2 MACs (`-etm` first), then `hmac-sha1-etm@openssh.com`,
     then `hmac-sha1`.
2. **SHA-1 comes after every SHA-2 MAC.** This is the one place where the order differs from
   OpenSSH, which puts `hmac-sha1-etm` before the plain SHA-2 MACs. A server with any SHA-2 MAC
   never gets SHA-1. A server with none gets what `ssh` would agree with it.
3. **Never by default:** MD5 MACs, `hmac-ripemd160`, the truncated `-96` MACs,
   `diffie-hellman-group1-sha1`, `diffie-hellman-group14-sha1`,
   `diffie-hellman-group-exchange-sha1`, CBC ciphers, 3DES, arcfour and `none`. OpenSSH's
   client no longer offers them. A server that needs one of them is a separate decision: an
   opt-in per connection with a warning, or a refusal. It is not a default.
4. **Host key types and their check do not change.** A hop still asks for the types its
   `known_hosts` pins first, and a changed fingerprint is still a blocking error. Compression
   stays as russh's.
5. **When nothing is shared, the error still names both lists**, ours and the server's, as
   russh words it, under the hop that failed.

## Consequences
- **Old servers become reachable.** A server whose newest MAC is HMAC-SHA1 and that has no
  authenticated cipher is reached, as `ssh` reaches it. So is one that offers only the NIST
  ECDH curves, or only AES-128-GCM.
- **The unit test holds the lists.** `a_hop_offers_what_openssh_offers_and_nothing_older`
  checks three things against OpenSSH 10.0's client list:
  - every russh default is still offered;
  - every added name is an OpenSSH client default that russh implements;
  - nothing from the never list is offered, and SHA-1 MACs come last.

  A russh upgrade that changes its defaults fails this test, and the lists are reviewed then.
- **`testing/docker`'s `bastion2` has two more listeners**, both with only AES-CTR ciphers:
  - `2200` offers `hmac-sha1` and `hmac-md5`. It is reached, and PostgreSQL answers through it.
  - `2201` offers only `hmac-md5`. It is refused, with both lists in the error.

  A `bastion2` started before this change lacks them, and these two tests fail until it is
  recreated.
- **Still unreachable:** a server whose only MACs are `umac-*` or `hmac-ripemd160`, or whose
  only key exchange is `sntrup761`, unless russh gains them, or one that needs the never list.
  `ssh` reaches the first kind and we do not.
- **Not shown yet:** the connection test does not show which algorithms were agreed.
  russh's `kex_done` reports them, but carrying them through the core to the dialog is its own
  card (SDB-564).

## What would make us revisit it
- OpenSSH drops HMAC-SHA1 or the NIST curves from its client defaults: we drop them too.
- OpenSSH adds a default that russh then implements (`sntrup761`, `umac`): we add it.
- Users need servers that only speak what the never list holds: that is the opt-in decision of
  point 3.
