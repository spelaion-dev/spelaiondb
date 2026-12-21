# ADR-095: Google credentials are secrets the core holds: a service account key is signed with in the core and the plugin only ever gets short-lived tokens, renewed by the core; an emulator gets no credential at all

- **Status:** Accepted (partly implemented: see "Implementation")
- **Date:** 2026-12-01 (recommended option, under Pablo's standing yes for v0.20)
- **Builds on:** ADR-009 (secrets by reference, keychain entry names), ADR-041 (engines as
  plugins: a plugin gets only what `connect` says), ADR-042 (protocol versions), ADR-055 (our
  plugins and other people's), ADR-056 (engines whose language is not SQL), ADR-088 (personal
  connections in an encrypted file), ADR-090 (what only the desktop reads from the keychain)
- **Decides:** SDB-336 (Firestore); Bigtable (SDB-182) and Spanner follow it when their items
  come

## Context
Firestore (SDB-336) and Bigtable (SDB-182) are reached with a Google account, and Spanner
already is (SDB-352). Google's APIs take an OAuth access token in `Authorization: Bearer`,
which lasts an hour. Where it comes from is the question:

- **A service account key**: a JSON file Google lets a project's owner download, holding an RSA
  private key and the account's e-mail. Google's own libraries read it from the path in
  `GOOGLE_APPLICATION_CREDENTIALS` and exchange a signed assertion for a token, or sign a token
  themselves ("self-signed JWT", which Google's APIs, Firestore among them, accept without the
  exchange).
- **A user's login**: the person's Google account, through `gcloud auth login` (gcloud keeps
  the refresh token in its own store and prints a fresh access token with
  `gcloud auth print-access-token`) or through an OAuth client of an application, which then
  keeps a refresh token of its own.
- **An emulator**: Firestore's, Bigtable's and Spanner's run locally and take no credential.

What exists today: Spanner's plugin takes its connection's password as an access token and
sends it as `Bearer` to the host the connection names. A `cmd:` secret (ADR-009) may run
`gcloud auth print-access-token`, so a token is resolved by the core like any password, but
nothing renews it: after an hour the server refuses it and the user reconnects.

The rules that frame the answer: secrets are resolved by the core, live in memory and never go
to logs, configuration files, history or the MCP (ADR-009); a plugin reads nothing but what
`connect` says, never a configuration file, the keychain or the store, and gets the password in
`connect` only (ADR-041, `docs/plugin-protocol.md`); the core takes every secret it gave a
plugin out of whatever comes back. A Google library inside a plugin would break all three: it
reads `GOOGLE_APPLICATION_CREDENTIALS`, gcloud's directory and the metadata server on its own.

## Decision
**A Google credential is a secret like a password: a reference in the connection, its value
resolved by the core. A service account key never leaves the core: the core signs one-hour
tokens with it and gives the plugin only those, renewing each before it expires. An access
token (a user's login through gcloud) is handed over as it is, and renewed only by resolving
its reference again. A connection that names a host is an emulator, gets no credential, and a
credential is never sent anywhere but Google's own host for that engine.**

### 1. What is stored, and where
The connection's `password` (a secret reference, ADR-009: `keychain`, `keychain:<name>`,
`env:`, `op://`, `cmd:` or `prompt`) resolves to one of two values, told apart by the core from
the value itself:

- **A service account key**: text that starts with `{`, read as JSON whose `type` is
  `service_account`. The core keeps four of its fields, `client_email`, `private_key_id`,
  `private_key` (PKCS#8 PEM) and `project_id`, and refuses a key without the first three or one
  whose private key it cannot read. When the app stores a key in the keychain (the form's
  "Use a key file…", or pasting it), it stores only those four fields as compact JSON: the file
  Google gives is near Windows Credential Manager's 2,560-byte limit for one entry, the four
  fields are well under it, and nothing else in the file is used (its `token_uri` in
  particular is never followed, point 3).
- **An access token**: anything else, used as it is. It must be one line of the characters an
  OAuth token has (letters, digits, `-._~+/=`); a value that looks like a path (a `\`, a `:` or
  a space) is refused with "the key's contents are the secret, not its path", so a reference to
  `GOOGLE_APPLICATION_CREDENTIALS` fails at once instead of being sent as a token.

Any other JSON credential is refused by name: `authorized_user` (it needs a refresh at Google's
token endpoint, which the core does not call, point 3), `external_account` and
`impersonated_service_account` (they run commands or fetch URLs the file chooses).

The key is stored in the system keychain under the connection's own entry (ADR-009's names:
`repo:<root>/<id>/password` or `~/…`), never in a file the app writes, never in the
repository. A user's login is the reference `cmd:gcloud auth print-access-token`: gcloud keeps
the login in its own store, which the app never reads. A login through an OAuth client of
SpelaionDB's own, with a refresh token in the keychain, is not offered: it needs an OAuth client
registered with Google and verified for the scopes it asks, which is a person's task and an
item of its own (point 9).

### 2. The core signs; the plugin gets tokens
For a service account key the core makes the token itself, as a self-signed JWT: RS256 over
`{"alg":"RS256","typ":"JWT","kid":<private_key_id>}` and
`{"iss":<client_email>,"sub":<client_email>,"aud":"https://<engine host>/","iat":now,"exp":now+3600}`
(Firestore's host is `firestore.googleapis.com`). The private key is parsed once when the
session opens, kept in the session's renewal task (point 4) in memory only, and dropped with
it. The signature uses `ring`, which the build already has through rustls; no Google library
is added to the core or to any plugin.

The plugin receives a token in `connect`'s `password` and sends it as `Authorization: Bearer`.
It never receives the key, and never learns whether its token was signed by the core or
resolved from a reference.

### 3. No call to Google's token endpoint
Self-signed tokens need no network call: the core never contacts `oauth2.googleapis.com`, so
nothing about proxies, tunnels or the key's `token_uri` (which a forged file could point
anywhere) has to be decided for it. What this gives up is a token exchange, which only
`authorized_user` credentials and scopes that self-signed tokens cannot carry need; neither is
needed by Firestore, Bigtable or Spanner.

### 4. Renewal belongs to the core
Each session with a Google credential has a renewal task in the core, started when the session
opens and ended when it closes:

- **A key:** a new token is signed 50 minutes after the last one and sent to the plugin.
- **An access token from `cmd:`, `env:` or `op://`:** the reference is resolved again 50
  minutes after the last time, and a different value is sent. A `cmd:` reference runs again
  without asking: it is the command the user wrote, already trusted (ADR-009), and gcloud
  answers with its cached token until a new one is due.
- **An access token from the keychain or `prompt`:** not renewed (it would be the same token, or
  ask the user from nowhere). When Google refuses it the session ends with the server's error,
  and the message says that the token expired and that reconnecting resolves it again.

A token reaches the plugin through a new request, `renew_password` (`{"session":1,"password":
"…"}`, answered `{}`), in **protocol 1.5** (additive, ADR-042). The plugin uses the new token
for every request it starts from then on; a request already running keeps the one it started
with. The core never sends `renew_password` to a plugin that chose an older version, and
refuses to open a Google engine's session on one: renewal would be missing silently. A failed
renewal (a `cmd:` that fails, a plugin that answers with an error) is written to the session's
log, redacted, and the session keeps its token until Google refuses it; nothing the user ran is
re-run because of it (ADR-037).

### 5. Where a credential may go
A credential goes only to the engine's Google host, which the core fixes and the connection
cannot change: `firestore.googleapis.com` on port 443, TLS verified against that name, whatever
the connection's `tls` says. A tunnel, proxy or forward still applies (`connect_addr`, ADR-041),
and the plugin verifies TLS against the fixed name, so a credential reaches nobody else
through them either. **A connection that names a `host` is an emulator** (point 6); a
connection with a host and a password does not open, and says the emulator takes no
credential. The plugin is told which by the core: Google's host with a token, or the
emulator's address with none.

### 6. The emulator takes no credential
With a `host` (and `port`), the plugin speaks plain HTTP to that address, as Google's emulators
only speak it, and sends `Authorization: Bearer owner`, which Firestore's emulator reads as an
administrator past its security rules. No secret is resolved, no renewal task runs, and the
connection form shows no password field for it. Tests use only this mode: Google itself is not
tested, as for Spanner.

### 7. What is never written anywhere
A key's JSON, its private key, a signed token and an access token are secrets (ADR-009): never
in logs, the audit, history, error messages, configuration files, exports of settings, the
connection test's report or MCP responses. Every token the core sends a plugin, the first and
every renewal, joins the set of secrets the core takes out of that plugin's errors, notices and
log lines. A token is never part of a request (ADR-056): it is not in what is classified,
shown, recorded or sent as `execute`. The service account's e-mail is not a secret: the
connection test may show it as the identity that connected.

### 8. What files and imports may name
- **A connection file** names a Google credential only as `password = { secret = "…" }`. It has
  no field for a key file's path and no inline key; `deny_unknown_fields` refuses one. A
  repository's `cmd:` reference needs trust, as every command does (ADR-009).
- **The plugin never reads** `GOOGLE_APPLICATION_CREDENTIALS`, gcloud's configuration directory,
  Application Default Credentials, the metadata server (`169.254.169.254`,
  `metadata.google.internal`) or any file: only `connect` and `renew_password`.
- **The core never reads** those either. Choosing a key file in the form reads that one file,
  once, to store its four fields in the keychain; its path is not kept.
- **Imports from other tools** (DBeaver, DataGrip, TablePlus…) bring no Google credential and
  no key path. **A personal-connections file** (ADR-088) carries a keychain key like any other
  keychain secret, encrypted, and puts it back in the keychain.
- **The MCP server and the CLI** resolve a Google credential like any password when they open
  such a connection; ADR-090's desktop-only rule is for key passphrases and does not apply.
  Firestore is not listed by `spelaiondb mcp` anyway, having no agents (ADR-056, point 6).

### 9. What follows
- **Firestore (SDB-336)** is the first engine under this decision: protocol 1.5's
  `renew_password` and the core's signing and renewal come with it.
- **Bigtable (SDB-182)** uses it as written, with `bigtable.googleapis.com` (a gRPC API; its
  tokens travel the same way).
- **Spanner** moves to it in an item of its own: today its token goes to whatever host the
  connection names, and nothing renews it. Moving it means a fixed host with a credential, an
  emulator without, and keys signed by the core.
- **A login through SpelaionDB's own OAuth client** (a browser sign-in, the refresh token kept in
  the keychain under the connection's entry and exchanged by the core) is an item of its own,
  which needs a person to register and verify the client with Google.

## Implementation (2026-12-01, SDB-336)
- **Done:** protocol 1.5's `renew_password` (`docs/plugin-protocol.md`, the SDK, the host, which
  adds every renewed password to the secrets it scrubs, and `spelaion-test-plugin`); the
  configuration's rules of points 5, 6 and 8 (`spelaion-config`'s `google.rs`, and the resolver,
  which fixes Google's host, port 443 and `verify-full` for a connection without a host and
  plain HTTP for the emulator); the core's `google.rs` (points 1 to 4 for keys): a key read
  and its token signed as `connect_driver` runs, a plugin that refuses the first renewal
  refused, and a task that signs a new token every 50 minutes for as long as the session lives.
  `compact_service_account_key` is what a form stores; the form comes with the plugin's pin.
- **Point 4, as built:** a renewal that fails (a plugin's error) is tried again a minute later,
  and the session keeps its token meanwhile; it is not written to a log, since `connect_driver`
  has none to write to.

## Implementation (2026-12-13, SDB-556)
- **Access tokens from `cmd:`, `env:` and `op://` are renewed** (point 4): the resolver hands the
  core the reference with the connection (`spelaion-config`'s `renewal.rs`), with a backend that
  outlives it; the core's renewal task reads it again every 50 minutes on a blocking thread,
  with a secret command's time limit and process tree as at connect, and sends the new token
  through `renew_password`. The check right after connecting resends the token the session
  connected with instead of signing or running anything a second time.
- **Trust is read again at each renewal**, not taken from when the session opened (ADR-009,
  ADR-022): a repository that is no longer trusted, or a connection file that is not the one the
  session opened with (any field but its display name, even a change the user accepted since),
  ends the renewal for that session; the command is not run again. The session keeps its last
  token until Google refuses it, and reconnecting resolves the connection again, with whatever
  review it needs. A failed read (a variable unset, a command that fails or runs out of time)
  is tried again a minute later, as for a key.

## Consequences
- A Firestore connection works with a service account key stored once in the keychain, with
  no file left anywhere, and stays connected past an hour without the user doing anything.
- A user's own account works through gcloud, renewed as long as the reference is `cmd:`; there
  is no browser sign-in in the app until point 9's item.
- A plugin never holds anything that outlives an hour, so a bug or a crash dump in it leaks at
  most a token that expires.
- The core grows a small signer (JWT, RS256 through `ring`) and a renewal task per session;
  the protocol grows one request in 1.5.
- Private Service Connect and regional endpoints of Google's APIs cannot be reached with a
  credential until the fixed host gives way to a list (revisit).
- A key whose JSON is not a service account's, and workload identity federation, are refused.

## Alternatives
- **Give the plugin the key** (as the password) and let it sign or exchange tokens: no protocol
  change and no signer in the core, but the plugin would hold a key that never expires, and,
  for an exchange, reach Google's token endpoint on its own, outside the tunnel or proxy the
  core opened for the connection.
- **Let the plugin use Google's libraries** with `GOOGLE_APPLICATION_CREDENTIALS`: what Google's
  samples do, and a plugin reading files, environment variables and the metadata server on its
  own, which ADR-041 forbids.
- **Exchange the key for a token at `oauth2.googleapis.com`** in the core: the usual flow, and a
  network call the core would have to route through each connection's tunnel or proxy, with a
  `token_uri` taken from a file. Self-signed tokens make it unnecessary.
- **A key file's path in the connection** (as `identity_file` for SSH): a file read at every
  connect, which a repository could point at any key on the computer, and a key left on disk.
- **No renewal** (as Spanner today): a disconnect every hour.
- **Renewal by reconnecting**: the core would close and reopen the plugin's session before the
  token expires; invisible on Firestore's stateless API, not on Bigtable's streams or on a
  Spanner transaction.
- **Detect the emulator by the host's name** (`localhost`): a tunnel's local end looks the same,
  and an emulator may run on another machine. A host at all is the rule, and Google's host is
  never typed.

## Revisit if
- Firestore, Bigtable or Spanner stop accepting self-signed tokens, or a needed API does not
  take them: the core would then exchange at Google's fixed token endpoint, through the
  connection's network path, in its own ADR.
- Users need Private Service Connect or regional endpoints: a list of Google hosts per engine
  replaces the single fixed one.
- Users ask for the browser sign-in more than gcloud serves them: point 9's item comes first.

## Implementation (2026-12-21, SDB-557)
- **Spanner follows this decision** (point 9), with two differences from Firestore, both for
  files written before it: a `host` of `spanner.googleapis.com` means Google's own, the same as
  no host, and a connection without a host that goes through Kubernetes is an emulator there.
  Any other host is an emulator: a file with a password for it does not open and says what to
  remove. Its plugin takes renewed tokens from 0.2.0.
