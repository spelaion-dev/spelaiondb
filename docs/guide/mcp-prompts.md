# Prompts for AI agents

`spelaiondb mcp` offers three prompts. A client that supports them shows them as commands of its
own. Every argument is optional: a prompt without one tells the agent to ask you for it.

| Prompt | Arguments | What it asks the agent to do |
|---|---|---|
| `explain_plan` | `connection`, `statement` | Call `explain_query` with `structured: true`, read the findings first, then explain the plan step by step. |
| `find_slow_query` | `connection`, `statement` | The same, then `describe_table` on the plan's tables to look at their columns and indexes, and say what to check before changing anything. It changes nothing: no `execute_write`. |
| `table_overview` | `connection`, `table` | Call `describe_table`, then give a short account of what the table holds and how it relates to other tables. |

## What a prompt does not do

A prompt is text only. Getting one reads no configuration, opens no connection, runs nothing and
is not recorded in the activity log. It gives the agent nothing the tools would not.

The connection in its text is only what you typed: whether it exists or is exposed is answered
by the tools the agent then calls, behind the same barriers. What you type goes into the text
between fences that it cannot close, marked as data.

## Which clients show them

Checked in December 2026:

- **Claude Code** shows them as slash commands: `/mcp__spelaiondb__explain_plan` and so on
  ([its documentation](https://code.claude.com/docs/en/slash-commands)). It splits the arguments
  at every space, and quoting does not help (tried with 2.1.178), so only the first word of a
  statement arrives as `statement`. The prompt then tells the agent to use the whole statement
  you typed, or to ask for it.
- **Cursor** lists prompts as supported in its documentation. Reports on its forum say it may
  not ask for their arguments, so a prompt then asks the agent to get them from you.
- **Codex** does not show a server's prompts (openai/codex issues 5059 and 8342).
- **Claude Desktop, Windsurf and Antigravity**: not checked by us.
