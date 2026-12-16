# Prompts for AI agents

`spelaiondb mcp` offers three prompts, ready-made requests that a client which supports them
shows as commands. Every argument is optional: without one, the agent asks you for it.

| Prompt | Arguments | What the agent does |
| --- | --- | --- |
| `explain_plan` | `connection`, `statement` | Reads the statement's plan and its findings, then explains it step by step. |
| `find_slow_query` | `connection`, `statement` | The same, then looks at the columns and indexes of the plan's tables and says what to check. It changes nothing. |
| `table_overview` | `connection`, `table` | Describes what the table holds and how it relates to other tables. |

A prompt is only text for the agent: it runs nothing, and the agent's calls go through the same
safeguards as any other.

## Which clients show them

Checked in December 2026:

- **Claude Code** shows them as slash commands, such as `/mcp__spelaiondb__explain_plan`. It
  splits arguments at every space, so only a statement's first word arrives as the argument; the
  agent then uses the whole text you typed, or asks for it.
- **Cursor** supports prompts, but may not ask for their arguments: the agent then asks you.
- **Codex** does not show them.
- **Claude Desktop, Windsurf and Antigravity**: not checked.
