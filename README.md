<p align="center">
  <img src="apps/desktop/src-tauri/icons/128x128.png" width="96" height="96" alt="">
</p>

<h1 align="center">SpelaionDB</h1>

<p align="center">
  An open-source desktop database client: fast and lightweight, with first-class SSH tunnels,<br>
  a built-in MCP server for AI agents and connections your team shares through git.<br>
  Part of the <a href="https://spelaion.dev">Spelaion</a> family.
</p>

<p align="center">
  <a href="https://github.com/spelaion-dev/spelaiondb/releases/latest"><img src="https://img.shields.io/github/v/release/spelaion-dev/spelaiondb" alt="Latest release"></a>
  <a href="https://github.com/spelaion-dev/spelaiondb/actions/workflows/ci.yml"><img src="https://github.com/spelaion-dev/spelaiondb/actions/workflows/ci.yml/badge.svg?branch=dev" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="License: Apache-2.0"></a>
</p>

<p align="center">
  <a href="https://github.com/spelaion-dev/spelaiondb/releases/latest"><b>Download</b></a> ·
  <a href="https://spelaion.dev/db/docs/">Documentation</a> ·
  <a href="docs/releases/">Release notes</a> ·
  <a href="docs/code-signing-policy.md">Code signing policy</a> ·
  <a href="https://ko-fi.com/spelaion">Support the project</a>
</p>

![SpelaionDB with a query, its results and connections to several engines](docs/images/app-dark.png)

> **Status:** preview. The desktop app, SSH tunnels, `spelaiondb mcp` and the engines marked
> *Available* in [supported engines](docs/reference/engines.md) work. Installers are not signed yet.

## What it does

- **SSH tunnels built in:** several hops, an SSH agent (Pageant included), keys, passwords and
  2FA, SOCKS5, SOCKS4 and HTTP proxies, and Kubernetes port-forwarding. A changed host key is
  always a blocking error.
- **Connections your team shares through git:** plain files in `.spelaion/` that never hold a
  password. A connection someone else changed is not used until you have seen what changed.
- **An MCP server for AI agents:** read-only unless you allow writes on a connection, never
  destructive, and every call is recorded. One click sets it up in Claude Desktop, Claude Code,
  Codex, Cursor, Windsurf and Antigravity.
- **Many engines:** relational, analytical and NoSQL, from PostgreSQL, MySQL, SQL Server and
  Oracle to DuckDB, ClickHouse, MongoDB and Redis, including a SQLite file that lives on a
  server. The [supported engines](docs/reference/engines.md) page lists them all and what each
  supports, AI agents included.
- **An editor and a grid for long days:** run the statement under the cursor or a whole
  script, transactions you control, autocompletion, a command palette, sorting, filtering and
  exports that stream to a file, table data you edit in place, and file imports.
- **Execution plans** on many of the SQL engines, as an overview, a tree, a graph or the raw output.
- **Safeguards:** Production connections confirm data changes, risky statements (`DROP`,
  `DELETE` without `WHERE`…) ask first, and read-only connections refuse to write.
- **Bring your connections:** import from DBeaver, DataGrip, TablePlus, HeidiSQL, MySQL
  Workbench, pgAdmin and Beekeeper Studio.

![The execution plan of a query, as a tree with its metrics](docs/images/execution-plan-dark.png)

## Install

Download the installer for your system from the
[releases](https://github.com/spelaion-dev/spelaiondb/releases):

- **Windows:** `SpelaionDB_<version>_x64-setup.exe` (current user, no admin rights) or the
  `.msi`. Not signed yet: SmartScreen may ask, "More info" → "Run anyway".
- **macOS:** the `.dmg` for Apple Silicon (`aarch64`) or Intel (`x64`). Not notarized yet: on
  macOS 15 (Sequoia) and later, open it once, then System Settings → Privacy & Security →
  "Open Anyway" and confirm; on earlier versions, right-click → Open the first time.
- **Linux:** `.deb`, `.rpm` or AppImage.
- **CLI and MCP server:** the `spelaiondb-<version>-<target>` archives hold the `spelaiondb` binary.

The app tells you when a new version is out and installs it when you ask. What is signed, by
whom, and what the app contacts are in the [code signing policy](#code-signing-policy).

## For AI agents (MCP)

`spelaiondb mcp` gives an agent access to the connections you mark as exposed to AI agents.
The app's **MCP server** page sets it up in your AI client; from a terminal, for Claude Code:

```bash
claude mcp add spelaiondb -- spelaiondb mcp
```

What agents may and may not do is in the [guide](https://spelaion.dev/db/docs/guide/mcp/).

### No assistant inside, by design

There is no AI assistant inside SpelaionDB, by design: the app has no chat, makes no call to a
model, sends nothing to a model provider and holds no provider's key. You bring your own agent,
and the app's **MCP server** page sets it up in one click.

Through the MCP tools your agent can explore the schema, query behind the read-only barriers
and read a query's estimated plan with `explain_query`; with `structured: true` (on the engines
with *Agent plans* in [supported engines](docs/reference/engines.md)) it gets the same tree,
metrics and findings as the app's plan viewer. Those findings, such as a large sequential scan or
a sort that spills to disk, are rules the app computes itself, so the viewer explains what stands
out in a plan with no model. What your agent reads through the tools goes wherever your agent
sends it.

The reasons, and what would reopen the decision, are in
[ADR-073](docs/adr/0073-no-built-in-ai-assistant.md).

## Documentation

- **[Documentation site](https://spelaion.dev/db/docs/):** the guide, the reference and the
  release notes, for the latest release.
- **[User guide](https://spelaion.dev/db/docs/guide/):**
  [connections](https://spelaion.dev/db/docs/guide/connections/),
  [sharing them with a team](https://spelaion.dev/db/docs/guide/team/),
  the [explorer](https://spelaion.dev/db/docs/guide/explorer/),
  [running SQL](https://spelaion.dev/db/docs/guide/editor/) (with the
  [keyboard shortcuts](https://spelaion.dev/db/docs/reference/shortcuts/)),
  [results](https://spelaion.dev/db/docs/guide/results/),
  [saved queries and history](https://spelaion.dev/db/docs/guide/saved-queries-and-history/),
  [AI agents](https://spelaion.dev/db/docs/guide/mcp/) and
  [settings](https://spelaion.dev/db/docs/guide/settings/).
- **[Release notes](docs/releases/):** what each version added.
- **[Architecture](docs/architecture.md)** and the **[decisions](docs/adr/README.md)** behind it.

## Build from source

With Rust, Node and the [Tauri prerequisites](https://tauri.app/start/prerequisites/):

```bash
python examples/demo/make-shop-db.py
```

```bash
cd apps/desktop && npm install && npm run tauri dev -- -- ../../examples/demo
```

`examples/demo` ships a local SQLite database and, if you start `testing/docker`, a direct
PostgreSQL, MySQL, MariaDB and SQL Server, and a PostgreSQL behind two SSH bastions with TLS.

## Contributing

Bug reports, ideas and pull requests are welcome: see [`CONTRIBUTING.md`](CONTRIBUTING.md) for
how to build, test and send changes (against `dev`, with every commit signed off). Report
security problems privately, as [`SECURITY.md`](SECURITY.md) explains, never in an issue. Taking
part means following the [code of conduct](CODE_OF_CONDUCT.md).

Most of the code is written by AI coding agents following [`AGENTS.md`](AGENTS.md); the
compiler, the tests and CI are its reviewers.

## Support the project

SpelaionDB is free and open source. If it is useful to you, a donation on Ko-fi helps keep its
development going:

<a href="https://ko-fi.com/spelaion"><img src="https://ko-fi.com/img/githubbutton_sm.svg" height="36" alt="Support SpelaionDB on Ko-fi"></a>

Starring the repository, reporting a bug or telling a colleague about it helps just as much.

## Code signing policy

The Windows installers are not signed yet: SignPath Foundation declined the application for
now, until the project is more widely known, and SpelaionDB will apply again. The policy the
signatures will follow is in [docs/code-signing-policy.md](docs/code-signing-policy.md).

- **Signed:** on Windows, the app, `spelaiondb.exe` and the installers, built only by the
  release workflow on GitHub-hosted runners from tags on `main`.
- **Committers and reviewers:** the [organization's members](https://github.com/orgs/spelaion-dev/people)
  and the repository's collaborators. **Approvers:** the
  [organization's owners](https://github.com/orgs/spelaion-dev/people?query=role%3Aowner), who
  approve each release's signing by hand.
- **Privacy:** SpelaionDB collects nothing about you. Besides the servers you connect to, it
  contacts only GitHub, for the update check (a setting, on by default) and the downloads you
  ask for, and a map tile server if you turn tiles on and name one.

The whole policy, with the privacy statement: [docs/code-signing-policy.md](docs/code-signing-policy.md).

## License

[Apache License 2.0](LICENSE).
