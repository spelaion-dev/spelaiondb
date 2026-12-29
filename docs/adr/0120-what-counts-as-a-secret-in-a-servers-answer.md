# ADR-120: What counts as a secret in a server's answer

- **Status:** Accepted (implemented in SDB-817)
- **Date:** 2026-12-29
- **Amends:** ADR-032, point 3 (every text shown goes through the `Redactor`, which replaces the
  secrets it knows and anything shaped like a credential): no longer "every answer given to a
  dialog", since point 1 leaves one out
- **Decides:** SDB-817

## Context

A server or a proxy may repeat in its answer what it was sent, so the core hides from it every
answer given to a dialog, whatever it was, and the value after a name such as `credentials`. Both
rules also hide what is no secret, and the person loses the words that say what is wrong:

- An SSH server may ask with a menu (`Option (1-3):`). Answering `1` made every lone `1` of every
  later text of that connection a `***`: a hop's number, an error's code.
- `invalid credentials: error code: 401` was shown without `error`, and
  `getting credentials: exec: executable aws not found` without `exec:`.

## Decision

1. **An answer of one character to a server's own question is not hidden when the server lets it be
   seen as it is typed** (the question's `echo`, RFC 4256). One that the server asks to hide is
   hidden, also when it is a menu's: nothing else tells it from a password. A password, a proxy's
   password and a key's passphrase are always hidden, whatever their length.
2. **After `… credentials: `, a word with which errors go on stays** (`SAID_OF_CREDENTIALS`:
   `error`, `access`, `exec`, `expired`…), whatever follows it. The list is of words that nobody
   would call a secret, and grows only with real messages.
3. **Any other lowercase word there stays only in a sentence**, as ADR-032 says, and a field's name
   may now have two words: `credentials: hunter server address: 10.0.0.1` hides `hunter`.

A secret that the core knows is hidden before any of this, whatever it is.

## Alternatives

- **Never hide an answer of one character.** Simpler, but a password or a hidden answer of one
  character would be shown.
- **Hide no answer shorter than four characters.** It would show short codes that are secrets.
- **Tell a menu by its text.** Its words are the server's, in any language.

## Consequences

- An option of two characters or more (`push`, `10`) is still hidden as a whole word.
- A secret that the core does not know, written after `credentials: ` in lowercase and followed by a
  sentence, or by a field whose name has three words or more, is still shown.
- A login is also looked for inside a longer text in base64, where only the characters that are
  always the same can be: a `user:password` of six characters or fewer has too few of them in some
  positions, and there it is not found (`login_in_base64`). Sent on its own, it always is.

## What would change this

If a server shows as it is typed something of one character that matters, point 1 goes.
