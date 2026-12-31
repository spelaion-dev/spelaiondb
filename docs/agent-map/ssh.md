# Ssh

- `crates/spelaion-ssh`: tunnels with `russh` (ADR-007). It does not know the configuration:
  it receives a `TunnelSpec`. `KnownHosts` checks the teams' `.spelaion/known_hosts` first
  (ADR-022). The resolver passes immutable parsed entries that matched the user's review.
  Negotiation and verification use these entries directly. A folder's connection checks its
  folder's, and a personal one checks every open trusted folder's (ADR-075). A key any of them pins
  differently blocks, and one pinning the presented key is enough only when none differs
  (`hostkeys::verify`, `a_key_any_open_folder_pins_differently_blocks`). Then the user's and
  SpelaionDB's, where the first that names the host decides. A key it trusts must not be revoked
  in the person's files that did not decide: `verify` reads those too, for `@revoked` lines alone
  (`revoked_in`). One that cannot be read refuses the host, since it may revoke the key; one that
  is not there, and any other broken line, does not. Each hop
  asks its server for the key types pinned for it first (`hostkeys::pinned`, as
  OpenSSH does), so a file that pins only an ECDSA or RSA key still verifies the server; the
  check never changes. Post-quantum hybrid host keys (SDB-639, russh's `key-mldsa`): where the
  deciding file pins a `ssh-mldsa44-ed25519` key for the host, only that type is asked for and
  only a hybrid pin can match (`Pins::verdict`); the classical lines beside it stay in the file
  but no longer authenticate the host, and a server without the hybrid key is a
  `HostKeyChanged` at the hybrid line (`HandshakeFailed::no_host_key_type` in `tunnel.rs`),
  never a fallback. SpelaionDB never writes a hybrid line: an unknown host presenting only one
  is refused before the dialog. `ssh-mldsa87-p384` stays off (never asked, never pinned) until
  an OpenSSH release has it. Host certificates are still never negotiated, so a hybrid
  `@cert-authority` line is read and, like any authority, pins nothing. Live tests:
  `tests/tunnel.rs`'s hybrid tests against testing/docker's `bastion-pq` (OpenSSH 10.6) with
  `SPELAION_TEST_SSH_PQ=127.0.0.1:2231`. Its key exchanges, ciphers and MACs are `tunnel.rs`'s `KEX_ORDER`,
  `CIPHER_ORDER` and `MAC_ORDER` (ADR-097): russh's defaults widened only with what OpenSSH's
  client offers by default (the ECDH curves, `aes128-gcm@openssh.com`, and HMAC-SHA1 after
  every SHA-2 MAC), never anything older (MD5, `diffie-hellman-group1-sha1`, CBC, 3DES,
  arcfour); `a_hop_offers_what_openssh_offers_and_nothing_older` holds that against OpenSSH
  10.0's list, and testing/docker's `bastion2:2200` and `:2201` are old servers to reach and to
  refuse. What each hop agreed (SDB-564): `HopHandler::kex_done` keeps russh's `Names` as a
  `HopAlgorithms` (key exchange, host key type, each direction's cipher and `PacketMac`), and
  `Tunnel::connect_observed` reports it as `TunnelEvent::Agreed` once the handshake returns,
  before authenticating. Its `shared_secret` argument is key material: never read, kept or
  logged. russh still names a shared MAC with an AEAD cipher, so the MAC is `InCipher` wherever
  `authenticates_itself` says the cipher is ChaCha20-Poly1305 or AES-GCM; a cipher added to
  `CIPHER_ORDER` must be classified there (`a_hop_names_the_mac_only_where_one_is_used`). Live
  test: `each_hop_reports_the_algorithms_it_agreed` sees `hmac-sha1` on `bastion2:2200`. A tunnel's `TunnelState` is opening, up, down (with its reason) or
  closed, changed only through its `open`, `lose` and `close` (the first reason wins; closing
  keeps a lost tunnel's reason); SSH and Kubernetes tunnels share it, and every reader matches
  it exhaustively. A hop or SSM session lost while a later hop opens fails the opening with
  its own reason (`Lifecycle::unless_lost` in `tunnel.rs`). A hop's loss is reported when its
  `HopHandler` is dropped (its session ended), since russh skips `disconnected` after a
  connection reset. Dialogs go through the
  `Interaction` trait. A key file is OpenSSH, PEM or PuTTY's `.ppk` (versions 2 and 3, read by
  russh): `auth.rs` asks for its passphrase (three attempts) when russh says it is encrypted
  or, for a `.ppk`, when its `Encryption` header does, since russh reports that case with an
  error of its own (SDB-528); the agent filter reads a `.ppk`'s public key from its unencrypted
  public lines, and an OpenSSH key's from its own public part. A hop that names a key offers that
  one of the agent's or none: when its public key cannot be read, `chosen_key` gives the reason
  and the agent is not asked (`tests/agent.rs`, Unix only: an agent and a server of its own, never
  the person's). A key's passphrase may be remembered (ADR-090): `load_key` asks the interaction
  for one remembered under the key file's canonical path before asking the person, forgets one
  that no longer decrypts the key, and remembers a typed one only after it decrypted the key and
  only when the answer asks (`ask_key_passphrase`'s `remember`; the box is offered when
  `passphrases_kept`). Those methods default to nothing: only the desktop's interaction reads and
  writes the keychain (`spelaion-config`'s `remembered_key_passphrase` and the rest, entry
  `key:<canonical path>`), so the MCP server and the CLI never read one. Every wrapper of an
  `Interaction` (`tunnel.rs`'s `Timed`, the connection test's `Recording`, which redacts a
  remembered passphrase too) forwards all of them. The `.ppk` test keys are committed in `tests/fixtures/ppk` (made with puttygen;
  `gen-keys.sh` lets their public keys into the bastions). Tests against the
  Docker bastions with `SPELAION_TEST_SSH=127.0.0.1:2221`. A tunnel may go through a
  SOCKS5, SOCKS4 or HTTP proxy (`proxy.rs`, ADR-027): its first hop, or the database itself with
  no hops; tests against `testing/docker/proxy` with `SPELAION_TEST_SOCKS=127.0.0.1:11080` and
  `SPELAION_TEST_HTTP_PROXY=127.0.0.1:13128`. SOCKS4 (the format is shared with SpelaionSSH)
  sends an IPv4 target as an address and a name as SOCKS4a, the user as its user id, and has no
  password: `ProxyKind::has_password` and `ProxySpec::needs_password` keep every place that asks
  for or sends one from doing so, a SOCKS4 proxy with a password is refused (`load.rs` and
  `proxy::refuse_socks4_password`), and an IPv6 target is refused. Its tests run a fake SOCKS4
  proxy in the test process (`tests/socks4.rs`); Docker has no SOCKS4 server. A new proxy type
  is matched in `ProxyType` (config, schema), `ProxyKind`, `open.rs`, `conn_test.rs`,
  `tunnel_draft.rs`, the desktop's `ProxyTypeItem` and `TunnelEditor.tsx`.
  Every program a tunnel starts is stopped with its whole process tree (SDB-511): the first hop's
  `command` (ADR-007's `ProxyCommand`, run through `sh -c` or `cmd /C`, which starts `ssh -W`,
  `cloudflared` or `aws ssm`; the shell stays, for the pipes, quotes and variables people write,
  so `unfit_for_command` checks the host that replaces `%h`), the AWS CLI with its Session
  Manager plugin, and `kubectl port-forward` with any credential plugin it starts. All three start through
  `process_tree.rs`'s `ProcessTree::spawn` (a process group on Unix; on Windows a job object that
  ends its processes when closed; no `unsafe`; never by an id that may be another program's by
  then, SDB-807 and SDB-814) and never get a copy of their own. On Unix the group's id is the
  program's, free again once the program is reaped, so a tree is stopped only before that: wait
  for a program with `ProcessTree::ended` (which does not reap it) and then `stop`, never with
  the child's own `wait` or `try_wait`; `ProcessTree::wait` is for one whose leftovers stay, and
  a struct that holds both drops the tree before the child. On Windows the program starts suspended and `process-wrap`'s
  `resume_process` lets it run once it is in its jobs, so no child is born outside them; that
  needs the creation flags, so whether it has a console is `ProcessTree`'s `Console`, never flags
  set on the command. With no job, only the program itself is stopped, by an id that a handle
  keeps Windows from giving to another; what it started goes on, since it could be found only by
  ids (SDB-814). A job's count reaches zero
  while its last processes are still ending, with their ports open, so a stop notes what is in
  the job before closing it and waits for each one (`Process`, through `winsafe`): never take the
  count alone as "nothing listens there any more". So on Unix a hop command that reads the
  terminal is stopped (SIGTTIN): we do not hand it the terminal (SDB-658), and its timeout says so
  (`SshError::Timeout::command`). A secret's command (spelaion-config's
  `secrets.rs`, synchronous code) uses the same tree through `ProcessTree::spawn_sync` and
  `stop_sync`, with `OnDrop::Leave`: its tree is killed only at the time limit, never on drop, or
  by `ProcessTree::end_waited` when the program that waits for it is about to end (SDB-830), or by
  `WaitedPrograms::stop` when nobody wants the result any more (SDB-855): whatever resolves a
  connection behind a Cancel does it inside `job::resolve_apart`, which runs it on a thread of its
  own as one `WaitedPrograms`. No lock is held while a program starts, since a folder of the `PATH`
  that does not answer would hold the others and the exit: it is counted as `starting`, and
  stopped by its own thread if it starts too late. On Linux a group whose processes have all ended
  counts as gone though nobody collected them, as in a container (`only_ended`).
  Nothing waits for ever for a program that the system does not let us end, such as one under
  `sudo` (SDB-818): `stop` and `stop_sync` have `STOP_WAIT` and say whether nothing is left, which
  a message must follow (`spelaion_config::stop_said`); after a program closes its output use
  `stop_closed`, and read its error output to the end with `ProcessTree::output_read`.
  A close (and a hop or kubectl that fails while opening) waits until every process of the tree has exited (`ProcessTree::stop`); a drop,
  such as a cancelled opening, stops it without waiting. A lost hop stops its command's tree at
  once (a watcher in `Tunnel::new`), leaving the state and its reason as they are, and nothing
  is restarted. On Windows a child the command starts usually inherits its output pipe, so
  the end of that output is no sign that the command has exited: kubectl's exit is read with
  `Child::wait`. `TunnelPool::close_all` (the app's exit) stops the programs that run before a
  route (`[before]`), the SSH tunnels (hop commands and SSM sessions) and the Kubernetes ones, all
  at once, so that programs that cannot be ended hold the exit for one `STOP_WAIT` in all
  (SDB-825, SDB-826): whatever is added to it joins that wait, never one before or after it. It
  first gives up every route that is still opening, and none opens after it: `start_tunnel` runs
  inside `TunnelPool::until_ended`, because an opening holds the pool's lock while it connects, and
  it may be waiting for the answer to a question whose window is gone. Tests: `process_tree.rs`'s own; `tests/tunnel.rs`'s
  SDB-511 section runs the stand-in `tests/support/fake_hop.rs` (`spelaion-test-fake-hop`, which
  starts a child) for a failed, timed-out and cancelled opening with no server, and a close and a
  lost hop against the bastions; `spelaion-core`'s `tests/kube.rs` uses the fake kubectl's
  `+child` resources, and its `tests/app_exit.rs` ends the app while a route opens.
  AWS SSM (ADR-050) is a tunnel file's `[ssm]` table: `ssm.rs` runs `aws ssm start-session` with
  an argument list (values checked, options as `--name=value`) and stops the CLI and its plugin
  together through `ProcessTree`, a close waiting until both
  have exited; `tunnel.rs` uses it like the proxy. The local port is chosen before the plugin binds it, so a
  start that fails because the port is in use is tried again on another (`PORT_ATTEMPTS`); no
  other failure is retried. Its tests run the stand-in
  `tests/support/fake_aws.rs` (the `spelaion-test-fake-aws` binary); a real AWS account is only
  tested by hand.
  Why a forward's connection did not reach its target (SDB-800, `target.rs`): the local end has
  already accepted the driver, so the forward leaves the `SshError` in its `Failures` before it
  closes that end, and `Tunnel::failures` gives it to whoever waits (`ForwardFailures`). russh
  ends a refused channel with its code alone and gives the server's words to
  `HopHandler::channel_open_failure` without saying which opening they are about: `Openings`
  uses them only while every channel being opened on the hop goes to the same target, so one
  target's answer is never told of another. Any new channel opened on a hop registers there.
  SSM's plugin says it on its output (`ssm.rs`'s `UNREACHED`). Tests: `tests/target.rs`, with an
  SSH server and a proxy of its own, and `tests/ssm.rs`.
  A program before the route (ADR-076) is a tunnel file's `[before]` table, with any route or
  alone (then the connection has no tunnel: `ResolvedConnection::before` is the only trace of the
  profile, and the pool holds an `ActiveTunnel::Direct`). `spelaion-config`'s `before.rs` has the
  load rules and refuses a repository's program inside that repository, as written and resolved;
  `spelaion-core`'s `before.rs` is the only place that starts it, and asks again once it has
  found the file on the `PATH`. `TunnelPool` takes one turn per route key while a route is
  prepared (`openings`), so two openings run it once and a program that takes minutes does not
  hold the pool's locks. It is stopped with its tree at the time limit, on a cancel and on the
  app's exit; once it ends by itself, what it left running stays (`OnDrop::Leave`). Its outputs
  are read on threads of their own: as tokio reads they would keep the MCP server from ending
  while what it left running held them open. On Windows `.cmd` and `.bat` files are started too,
  their arguments quoted by Rust's standard library.
  What it wrote is only for the person who connects: `BeforeError`'s `Display` and `Debug` never
  have it, so nothing that logs, stores or sends an error to an agent can; the app's commands use
  `OpenError::shown` for what they answer (`ConnectErrorItem::opening`, which calls it, for the
  commands that open a tab's or the explorer's session). A new place that opens a route and shows
  its error to the user does the same. Tests: `tests/before.rs` in both crates (the core's with the stand-in
  `tests/support/fake_before.rs`), and `spelaion-mcp`'s
  `an_agent_never_gets_what_a_profiles_program_wrote`.
  Kubernetes (ADR-015) is a connection's `[kubernetes]` section, or a tunnel file's (a
  Kubernetes network profile, ADR-050: the resolver merges the two, each setting from one
  place, into the connection's `ResolvedKubernetes`):
  `spelaion-core::kube` runs `kubectl port-forward` and lists contexts, namespaces, names and
  ports for the form's Kubernetes tab; tests against a kind cluster with
  `SPELAION_TEST_K8S=<kubeconfig>` (see `testing/k8s`). Its state rules (opening until the
  first kubectl listens; one kubectl ending stops the others) are also tested with no cluster,
  through the stand-in `crates/spelaion-core/tests/support/fake_kubectl.rs` (the
  `spelaion-test-fake-kubectl` binary). Why a connection did not reach the pod (SDB-805) is a line
  of kubectl's error output, which it writes just before it closes the connection and ends:
  `kube::unreached` reads its three forms and `KubeTunnel::failures` gives it, as a tunnel's
  forward does. Its forms were taken from a real kubectl 1.36 against a stand-in for the cluster,
  and from its source. The connection test shows it at the step that logs in (SDB-807).
  A long answer is cut between words and marked (`readable_answer`, `CUT`), so that the
  `Redactor` knows where the beginning of a secret may be. It has no character that turns text
  around, and neither has what a proxy says as it refuses, nor an SSH server's questions
  (`without_turning_marks`): any new text of a server's goes through one of the two. The `Redactor`
  looks for each secret also as such an answer would have it, and for a login in base64 wherever it
  starts inside a longer text (SDB-817); ADR-120 says what is no secret. An engine's own errors keep
  those characters, since its rows and names may have them too.
