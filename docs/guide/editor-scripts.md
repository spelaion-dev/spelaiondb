# Variables and included files in scripts

A script can hold lines for SpelaionDB rather than the server, called client commands: a line
that starts with `@`, where a statement could begin.

| Command | What it does |
| --- | --- |
| `@set name = value` | Gives `${name}` that value for the statements after it, in this run only. The value is the rest of the line, as written: nothing in it is expanded. |
| `@unset name` | Removes it: a later `${name}` stops the run before anything is sent. |
| `@echo text` | Writes the text to the Messages tab when the run reaches it. It is not a statement and the summary does not count it. |
| `@include path` | Puts the statements of another `.sql` file in the script at that line. See below. |

```sql
@set schema = sales
@echo Cleaning up ${schema}
delete from ${schema}.tmp_orders where created < now() - interval '30 days';
@include ../shared/refresh.sql
```

## Rules for variables and commands

- Commands start from the tab's variables and never change them: the variables panel is the same
  after the run.
- Running a selection or the statement under the cursor reads only the commands in it.
- A variable ends up in the history once written into a statement: do not use one for a
  password.
- Any other line that starts with `@` and a letter is refused, never sent to the server.
- Only the editor reads client commands: **Run SQL file**, exports and AI agents refuse them.

## Reuse a script with `@include`

`@include` works in a tab that shows a `.sql` file. The path is relative to that file, written
with `/`, and must stay inside the file's folder (or the open folder that holds it): absolute
paths, `~`, `..` that leads out, and variables in the path are refused.

- Every file is read before anything runs, and its statements are checked like typed ones: a
  confirmation or an error names the file and line each statement came from.
- A `@set` in an included file holds for the rest of the run.
- One run includes at most 8 levels, 100 files and 64 MiB of text. A file that includes itself
  is refused.
