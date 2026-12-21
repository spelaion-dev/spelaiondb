# Activity log of AI agents

Every call an agent makes, run or refused, is recorded on your computer, with secrets masked.
The MCP server page's **Activity** tab shows, filters, exports and clears the log;
`spelaiondb audit` does the same from the command line.

## What each call shows

- The kind of call (Read, Write or Catalog) and how it ended, so a refused write is easy to spot.
- Why it was refused or failed (see the codes below).
- For a write that waited for you, how the approval ended ("Approved by you", "Not answered in
  time"…).
- The database the statement ran in, and the folder the call ran for. Calls on personal
  connections have no folder.

**Open in editor** puts a call's statement, secrets masked, in a new editor tab on its
connection. Nothing runs until you run it.

The **Status** filter's **Refused: function not on the list** counts, per connection, which
functions agents asked for and were refused, so you can decide which to
[add](mcp-functions.md).

## Why a call was refused or failed

| Code | Meaning |
| --- | --- |
| `not_exposed` | The connection does not exist or is not exposed to agents. |
| `not_trusted` | An SSH host key you have not accepted or that changed, or a repository change you have not reviewed. |
| `read_only` | A write on a connection where agents may only read. |
| `refused_by_guard` | A statement agents may never run, or a write sent as a read. |
| `function_not_listed` | A call to a function not on the list. See [Functions agents may call](mcp-functions.md). |
| `engine_without_barrier` | Agents are not offered on this engine. |
| `plugin_missing` | The engine's plugin is not installed. |
| `connection_unavailable` | The connection could not be opened. |
| `session_lost` | The connection was lost during the call. |
| `cancelled`, `timed_out` | The statement was cancelled, or took longer than the time limit. |
| `statement_failed` | The database refused or failed the statement. |
| `approval_denied` | You denied the write. |
| `approval_unavailable` | The write needed your approval and SpelaionDB could not ask you: it was not open, or too many writes were waiting. |
| `approval_timed_out` | Nobody approved the write in time. |
| `invalid_arguments`, `internal` | The agent's call was malformed, or something went wrong inside SpelaionDB. |

The agent gets the same code and a sentence saying why. People who write agents find the details
in the [MCP tools reference](../reference/mcp-tools.md).
