# Approving agents' writes

A connection asks you to approve each write an agent makes when:

- its form says **Agents can: Write after I approve**;
- its connection type has **Approve each write from AI agents** (Settings → Connection types),
  even when the connection says **Read and write** (the built-in Production type does not, unless
  you turn it on); or
- you turned on **Ask me to approve every agent's write** (below).

Reads are never asked about.

## How a write waits for you

1. **The safeguards go first.** A statement agents may never run (a `DROP`, a `DELETE` without
   `WHERE`…) is refused at once and never reaches you: approving cannot let it through.
2. **SpelaionDB asks you.** The write waits for your answer, 2 minutes by default. If the app is
   not open, the write is refused at once: nothing waits.
3. **You approve or deny it** as the agent sent it; you cannot edit it. A denial can carry a
   short note for the agent, which can then send a corrected statement.
4. **It runs exactly as approved**, after everything is checked again: if you made agents
   read-only or hid the connection while it waited, that wins.

No answer in time is a no. Nothing is queued or retried.

## The approval dialog

The dialog shows:

- the whole statement, exactly as it will run. Invisible characters that could hide what you
  read are shown as their code, such as `U+202E`;
- the connection, with its type's badge, and the folder the agent works in;
- what the statement changes (`INSERT` into `product`);
- the AI client's name, as the client gives it;
- the time left.

Its buttons are **Deny**, **Approve** and **Deny and make every agent read-only**.

- The focus starts on Deny, and no key approves: an Enter meant for another window denies.
- Closing the dialog only puts the request aside: it keeps waiting at the top of the MCP server
  page's Activity tab, with the same buttons, until its time runs out.
- Several requests are shown one at a time, oldest first.

## Settings

In the MCP server page's Security tab, **Approval of agents' writes**:

- **Ask me to approve every agent's write** (off by default): every connection that lets agents
  write asks.
- **Wait for an answer**: from 10 to 600 seconds (120 by default).
- **Show a notification when a write waits** (on by default). The notification names the client
  and the connection, never the statement.
- **Bring the window to the front when a write waits** (off by default).

A team can require approval on its connections: see
[Rules for AI agents on team connections](team-agent-rules.md).
