# Agent map

Guidance per component, split into topic files so that pull requests rarely edit the same one.
Search it with `rg -in -C 3 'search term' docs/agent-map`. Keep new guidance in the topic file
it belongs to, or start a new file when no topic fits; a file past about 300 lines is split.

- Core: `core-*.md` (sessions and connections, statement barriers and transactions, scripts
  and navigation, observation and export, edits and values, import / objects / tasks, app
  support, agents' writes and lifecycles), `configuration.md`, `store.md`, `ssh.md`, `https.md`,
  `driver-contract.md`, `dialects.md`.
- Engines: `engines-*.md` (SQL plugins, plugins with their own language, analytics and
  enterprise, standard SQL and more), `plugins.md`.
- Desktop and release: `desktop-*.md` (the app and its release, layout and lifecycles, windows
  / connections / editor, styling / results / dialogs).
- MCP and CLI: `mcp-and-cli.md`.
