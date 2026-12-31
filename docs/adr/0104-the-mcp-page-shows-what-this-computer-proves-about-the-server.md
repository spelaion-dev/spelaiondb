# ADR-104: The MCP page shows what this computer proves about the server, never that it runs

- **Status:** Accepted
- **Date:** 2026-12-07
- **Amends:** ADR-100, point 5 (its example of a full page's state, "Running on stdio")
- **Builds on:** ADR-033 (the MCP page, the AI clients' files and the activity log), ADR-060 (a
  state the core has is read as its generated type), ADR-100 (the full page archetype)
- **Decides:** SDB-609

## Context
ADR-100, point 5, puts a full page's state at the right of its header and gives the MCP page's
as the example: the server's "Running on stdio" as a status chip with its dot. The app cannot
say that. It does not run `spelaiondb mcp`: each AI client starts its own over stdio, as many
as it likes, and stops it when it likes, and nothing tells the app. A server that answered a
call a minute ago may be gone, and one that is running may never have been called. So the
header had no state at all.

Two things on this computer are facts the core already reads (ADR-033): which AI clients'
files have our entry, and the calls every `spelaiondb mcp` recorded in the activity log, with
their process's session.

## Decision
1. **The page's state is what those two facts prove, and nothing more.** One enum owned by the
   core, `spelaion_core::McpServerState` (`mcp_server_state.rs`), with its decision in one
   function:
   - `NotSetUp`: no AI client's file has the server and no call is recorded. A neutral chip
     with a ring for its dot: "Not set up".
   - `SetUp { clients }`: that many of the clients the page knows have our entry (with this
     command or another: both start a `spelaiondb mcp`; an unreadable file proves nothing and
     does not count, nor, since SDB-828, does an entry whose command goes away when the app
     closes), and no call is recorded. "Set up in 2 AI clients", filled dot.
   - `Called { at_ms, client, clients }`: the latest call a `spelaiondb mcp` recorded (the end
     of the most recent session in the log) and the client that made it. "Last call
     07/12/2026, 14:03", filled dot; its tooltip names the client. It wins over the files: a
     call proves the server was set up, even through a file the page does not read (a
     project's own, a client it does not know).
2. **It never says the server is running**, and no wording suggests it ("active", "online",
   "connected"). Each chip's tooltip says that the app does not run the server and each AI
   client starts its own.
3. **The app only draws it.** A Tauri command (`mcp_server_state`) carries the core's answer
   as a generated type (`McpServerStateItem`); the page switches over its `kind` with a `never`
   check and formats the time. It reads it when the page opens, when its section changes and
   after a client is set up; it does not poll.
4. **No file of a security barrier changes.** The core reads the clients' files through
   `spelaion-config::mcp_clients::install_state` and the latest session through the store's
   existing `audit_sessions`; neither changes. Clearing the log leaves a record with no
   session, so it is no call, and the state falls back to what the files say.
5. **The status chip gets its dot** (`.status-chip-dot`): a ring of the chip's text color,
   filled while the state holds (`.status-chip-dot-filled`), so the state is not told by color
   alone. It is the page header's chip; the AI clients' rows keep their chips without one.

## Alternatives
- **"Running" from the processes on the computer.** Listing processes named `spelaiondb` would
  find servers, but not whose client they serve or whether they serve this user's store, and it
  needs a platform API per OS for a guess.
- **"Active" when a call is recent** (the last five minutes, say). A threshold turns a fact
  into a guess about a process that may already have exited; the time of the last call says
  the same without claiming anything.
- **The configured clients only.** Honest, but it says nothing once the server is in use, and
  nothing at all when it was set up outside the page.
- **No state, as before.** Honest too, but the header's place stays empty on the one page
  ADR-100 drew with a state.

## Revisit if
The app ever runs or supervises the server itself (an HTTP transport, a server it starts), or
AI clients expose which servers they have running: then "Running" becomes something the core
can know.
