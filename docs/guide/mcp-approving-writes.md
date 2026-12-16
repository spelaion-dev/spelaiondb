# Approving agents' writes

A connection can ask for your approval of each write an agent makes. It does when:

- `[mcp] writes = "confirm"`: in the connection form, "Agents can: Write after I approve"; or
- `writes = "allow"` and its connection type has `confirm_agent_writes = true`; or
- you asked for it for every connection (below).

A type's setting only adds up, as its other safeguards do: your own file cannot switch off a
team's, and the form shows a team's setting ticked and locked. The built-in Production type does
not turn it on. Every read-only reason wins over an approval, and reads are never asked about.

## How a write waits for you

On such a connection `execute_write` goes like this:

1. **The barriers go first.** The statement goes through every barrier that needs no server. A
   statement a barrier refuses (a `DROP`, a `DELETE` without `WHERE`, two statements…) is
   refused at once, and you are never asked about it: an approval never lets through what the
   barriers refuse.
2. **SpelaionDB is asked.** `spelaiondb mcp` asks the app you have open for the same personal
   folder, over its local channel, and waits for your answer: at most the wait you chose (120
   seconds by default, from 10 seconds to 10 minutes). Without the app open nothing waits: the
   write is refused at once with `approval_unavailable`. The server never starts the app.
3. **You answer.** You approve or deny the statement as the agent sent it; it cannot be edited.
   A denial may carry a short note, which the agent gets in the refusal (`approval_denied`). A
   denial is final for that statement: the agent sends a corrected one, which is asked about
   again.
4. **Everything is checked again.** After an approval, the configuration, the trust store and
   what agents may do there are checked again before anything runs. If you made every agent
   read-only, hid the connection or set `writes = "deny"` while the request waited, that wins.
   Only then is the write session opened, so no transaction waits on you, and the statement
   runs, byte for byte what was approved, through the barriers once more.
5. **No answer is a no.** No answer in time is `approval_timed_out`, and the request is
   withdrawn. If the AI client cancels the call, the request is withdrawn too. Nothing is queued
   and nothing is retried.

The activity log records each such call with how the approval ended (`approved`, `denied`,
`no_app`, `refused`, `too_many_waiting`, `lost`, `unreadable_answer`, `no_answer` or
`withdrawn`), when it was asked and when the wait ended.

## The approval dialog

When a write waits for you, SpelaionDB shows a dialog in its main window, one request at a time,
oldest first, above anything else that is open. It shows:

- the whole statement, exactly as it will run. It is drawn as text and scrolls rather than being
  cut. A character that would hide or reorder what you read (a control character, a
  right-to-left override or another bidirectional control, a zero-width space) is shown as its
  code, such as `U+202E`, and the dialog says how many there are;
- the connection, with its type's badge, and the folder the agent's server runs for;
- the kind of statement and what it changes (`INSERT` into `product`), as SpelaionDB's own
  parser reads the statement, never from its comments;
- the AI client's name, marked as what the client says about itself;
- the time left before the agent stops waiting.

Its buttons are **Deny**, **Approve** and **Deny and make every agent read-only**, which also
turns on read-only mode for every agent. A denial may carry a short note, sent to the agent in
the refusal.

- The focus starts on Deny. Approve is never the default button and has no key of its own: an
  Enter or a space meant for another window denies, it never approves. No keyboard shortcut
  answers the dialog.
- Closing the dialog (Escape or its close button) only puts the request aside. It keeps waiting
  on the MCP page's Activity tab, at the top, with the same Approve and Deny, until its time runs
  out.
- When the agent stops waiting (no answer in time, or the AI client cancelled the call), the
  dialog says so: nothing ran.

When a request arrives, SpelaionDB asks for attention in the taskbar or dock and, if the window is
not in front, shows a system notification that names the client and the connection, never the
statement.

## Settings

The Security tab's **Approval of agents' writes** holds:

- **Ask me to approve every agent's write** (`mcp.approval`, off by default): every connection
  that lets agents write asks. A connection or its type can ask on their own; this switch only
  adds to them.
- **Wait for an answer**: from 10 to 600 seconds (120 by default).
- **Show a notification when a write waits** (on by default) and **Bring the window to the front
  when a write waits** (off by default). These only change how the app tells you: none of them
  changes what is approved.

The list of connections shows "Write after approval" where agents write only after you approve.
In Settings → Connection types, "Approve each write from AI agents" turns it on for a type.
