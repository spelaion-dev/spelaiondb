# Running SQL

For MySQL, MariaDB and SQL Server, the database selector beside the connection chooses the
default database for that query tab. It shows the current database after `USE` statements too; other
tabs and the saved connection are unchanged. Connect first to load the databases available
to the user. Double-click a MySQL or MariaDB database in the connected explorer to open a
query tab already connected to it. Queries and table tabs opened from the connected explorer
use their own sessions, without asking again for the password already provided there.

A PostgreSQL or SQL Server connection that opens other databases of its server (see
[Connections](connections.md)) gives its tabs a database selector with the connection's own
database and the others it opens. Each database has sessions of its own (a PostgreSQL session
cannot change database, and such a SQL Server connection never moves one with `USE`), so
choosing another one disconnects the tab and connects it to that database: it is refused
while a script runs, it asks first if a transaction is open (which is rolled back), nothing
you ran is run again, and the rows on screen, read in the other database, can no longer be
edited. A tab opened from a database in the explorer is on that database. The tab remembers
its database: restored after a restart it comes back disconnected, and connects to that
database when run; if the connection no longer opens it, the tab comes back on the
connection's own database with a note. A new query on the connection opens on the last
database chosen in a tab's selector (choosing its own again forgets it); if the connection no
longer opens that one, the query opens on its own database with a note. The choice is kept on
this computer only, never in the connection's file. Bookmarks and a table's saved filters are
kept per database. On SQL Server a `USE` you type still runs, as the server allows, and the selector
shows the database the session is in; one the connection does not open shows there but cannot
be chosen.

**Ctrl+Enter** runs the selection or, without one, the statement under the cursor, which is
highlighted for a moment. The core finds it with the same dialect splitter that runs scripts
(quotes, comments, dollar-quoted bodies and MySQL `DELIMITER` included), so what is
highlighted is exactly what runs. **Run** in the editor's side toolbar does the same.
**Ctrl+Shift+Enter** or **Run script** runs the whole script,
statement by statement, stopping at the first error. **Shift+Alt+F** or **Format** formats
the selection or the whole script in the connection's dialect (one undo step).

What a script does when a statement fails is the tab's **Run options › When a statement
fails**: stop (the default, set in Settings › Scripts), continue with the next one, or ask.
When the run ends, the Messages tab sums it up ("10 statements: 8 OK, 2 failed, 0 not run")
and lists the statements that failed, each with its line and its error. Each is marked in the
editor, underlined with a dot in the gutter and its error in the tooltip, until you change the
text or run again; click one in the list to go there. Statements that never ran are not
marked. A script whose text was changed on its way (values written in, client commands,
included files) is listed but not marked, and offers no rest. A run that stopped at a failed statement offers **Run the rest,
continuing past errors**, which runs the statements after it as a new run that goes on past
errors; like any run, it asks again before risky statements. It is not offered when the
failure aborted or rolled back the transaction (any error in a PostgreSQL transaction):
roll back first, then run what is left. **When a statement fails…** beside it opens the run
options. **Run SQL file…** lists the statements of the file that failed, with their lines,
when it ends.

`:name` placeholders (like those in generated SQL) ask for their values before running; the
same name gets the same value everywhere, and the tab remembers them for the next run. The
core writes them in as literals with the engine's quoting: numbers, `NULL`, `TRUE` and
`FALSE` as they are, anything else as text. Strings, comments and PostgreSQL `::casts` are
never mistaken for placeholders.

A script can carry its own `${name}` values and messages in lines for SpelaionDB, not the
server (client commands). A line that starts with `@`, alone on its line where a statement
could begin:

- `@set name = value` gives `${name}` that value for the statements after it, in this run only.
  The value is the rest of the line, as written: nothing in it is expanded.
- `@unset name` removes it: a later `${name}` stops the run before anything is sent.
- `@echo text` writes the text to the Messages tab when the run reaches it. It is not a
  statement and the summary does not count it.
- `@include path` puts the statements of another `.sql` file in the script at that line, so
  shared scripts can be reused without pasting them. See below.

They start from the tab's values (over the connection's) and never change them: the variables
panel is the same after the run. Running a selection or the statement under the cursor reads only
the commands in it. A value in a script is text in a file and, once written into a statement, in
the history: a variable is not for passwords. `@export` is not supported (run the query, then use
Export), and any other `@word` line is refused: a line starting with `@` and a letter is never
sent to the server as SQL. Only the editor's runs read client commands: agents, "Run SQL file",
exports and plans refuse such a line.

`@include` works only in a tab that shows a `.sql` file: a console has no folder for the path to
be relative to. The path is relative to the file, written with `/` (`@include ../shared/setup.sql`),
and must name a `.sql` file inside the script's folder tree: the open folder when the file is in
one, otherwise the file's own folder. Paths in an included file are relative to that file, inside
the same tree. An absolute path, a drive letter, a `\`, a `~`, a `:` or a `${…}` in the path is
refused, and so is a link or a `..` that leads out of the tree.

- Each file is read once, before anything runs: a missing or unreadable file stops the run before
  its first statement. If an included file changes after you answered the confirmation and before
  the run starts, the run is refused: run it again.
- Each file is a script of its own: a string it leaves open or a `DELIMITER` it sets stops at the
  end of the file. A `@set` in it stays in force for the rest of the run.
- The included statements are checked like typed ones: the confirmation names the file and line
  of each statement it asks about, a read-only connection refuses the script if one of them
  writes, and an error names the file and line it came from. The Messages tab names each file as
  the run reaches it.
- At most 8 levels of `@include`, 100 included files and 64 MiB of included text in one run. A
  file that includes itself, directly or not, is refused; including the same file twice in a row
  is fine.

Before anything runs, the core looks for statements that are easy to regret: `DELETE` or
`UPDATE` without `WHERE` (also inside a `WITH`), `DROP` and `TRUNCATE`, and, on connections
whose environment is `prod`/`production`, every statement that is not a read. They are listed
in a confirmation dialog where **Cancel** has the focus; nothing runs until you choose
**Run anyway**. This is a safety net against slips; read-only mode remains the barrier for
connections that must never change.

On SQL Server, the usual ways of looking at a server do not ask as data changes: `EXEC sp_who`
(also `sp_who2`, `sp_help`, `sp_helpindex`, `sp_helptext`, `sp_helpconstraint`, `sp_helpdb`,
`sp_helpfile`, `sp_columns`, `sp_tables`, `sp_spaceused`, `sp_databases` and `sp_lock`, with or
without `EXEC`, unqualified or as `sys.`), `DBCC OPENTRAN`, `INPUTBUFFER`, `SHOW_STATISTICS`,
`USEROPTIONS`, `TRACESTATUS` and `SQLPERF(LOGSPACE)`, and `SET SHOWPLAN_XML`, `SHOWPLAN_TEXT`,
`SHOWPLAN_ALL`, `STATISTICS IO`, `TIME`, `XML`, `PROFILE` or `NOCOUNT` `ON` or `OFF`. They must
be written plainly: the procedure's name in lower case, arguments that are text, numbers or
names, and nothing after them. A variable or an expression as an argument, `OUTPUT`, `AT`,
`WITH RESULT SETS`, another schema (`dbo.sp_who`), `sp_spaceused` with `@updateusage`, any other
`DBCC` command or option, and a `SET` that also changes another option still ask. A type that
confirms every run still asks for them, and agents and read-only connections still refuse them
(ADR-112).

The questions a connection type adds can be turned off for yourself: **Run, and don't ask again
on Production** in that dialog, or **Don't ask me before data changes** and **Don't ask me before
every run** in Settings → Connection types. They are saved in your own `connection-types.toml`
and can be turned back on there. Dropping, truncating and changing every row still ask, and a
type your team defines in the repository's `.spelaion/connection-types.toml` keeps every question
the team set. `spelaiondb check` reminds you of the Production types on which you turned them off.

Smart commit, on for Production, makes your first write wait for Commit or Rollback (the SQL
Server statements above that only show the server are not writes for it). **Don't make
my writes wait for Commit**, next to those questions in Settings → Connection types, turns it off
for you on a built-in or personal type: each write then commits as it runs (`waive_smart_commit =
true` in your own `connection-types.toml`; tabs connected from then on follow it). The questions
still ask unless you turned them off too, a tab can still turn auto-commit off, and a type your
team defines keeps its smart commit.

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Ctrl+Enter | Run the selection or the statement under the cursor |
| Ctrl+Shift+Enter | Run the whole script |
| Shift+Alt+F | Format the selection or the script |
| Ctrl+S | Save the file of a file tab; in a console, save the SQL as a named query |
| Ctrl+O | Open a `.sql` file in a new tab |
| Ctrl+Shift+S | Save the tab as a `.sql` file (a console becomes a file tab) |
| Ctrl+T / Ctrl+W | New query tab / close the tab (its connection and results are freed) |
| Ctrl+Shift+T | Reopen the last closed tab with its SQL, connection and name (disconnected) |
| Ctrl+Tab, Ctrl+Shift+Tab | Switch to a recently used tab: keep Ctrl down, press Tab to move, release to switch |
| Ctrl+PageDown / Ctrl+PageUp | Next / previous tab in the bar |
| Ctrl+Shift+PageDown / PageUp | Move the tab right / left |
| Ctrl+F2 (F2 on a focused tab) | Rename the tab |
| Ctrl+Alt+D / Ctrl+Alt+P | Duplicate / pin or unpin the tab |
| Ctrl+Alt+W / Ctrl+Alt+R / Ctrl+Shift+W | Close the other tabs / the tabs to the right / all tabs |
| Ctrl+Alt+M | Maximize or restore the results panel |
| Ctrl+, | Settings |
| Ctrl+C, Ctrl+Shift+C | Copy the grid selection (with headers) |
| Enter, Esc | Open / close the cell viewer |
| Ctrl+Shift+J | Jump to a column of the result by name |

## Tabs

Right-click a tab (or press Shift+F10 on it) to rename, duplicate, pin or close it, or to
close the others, the ones to its right or all of them. Double-click a tab to rename it, drag
it to reorder, and middle-click it to close it. A spinner on the tab shows that its query is
running.

Closing tabs asks once, listing every tab whose transaction the server would roll back and
every tab whose running query would be cancelled. Pinned tabs sort first and stay open when
you close the others, the ones to the right or all; their × becomes an unpin button so a stray
click never closes one, but closing that tab itself (Ctrl+W or **Close** in its menu) does.
A reopened tab brings back its SQL, connection and name, never its results or session: it
starts disconnected and runs nothing until you do.

## SQL files and tabs that survive a restart

**Ctrl+O** (or the folder button next to **+**) opens a `.sql` file in a tab named after it;
the same button lists the recent files. **Ctrl+S** saves it, keeping its encoding (UTF-8 with
or without a BOM, UTF-16, Windows-1252) and its line endings; **Ctrl+Shift+S** saves any tab as
a file. A ● on the tab marks unsaved changes, and closing it asks to save them. If the file
changed on disk since it was opened (a `git pull`, another editor), saving asks before
overwriting it. Files are written whole or not at all (a temporary file, then a rename).

Open tabs, consoles and files alike, come back after a restart or a crash (losing at most the
last second of typing), with their text, name and connection, and unsaved changes still
unsaved. They come back **disconnected** and never with their results: nothing runs on its
own. A tab whose connection was deleted keeps its text and says so. Each folder keeps its own
tabs. **Settings → Editor → Reconnect the last connections at startup** connects the restored
tabs (it may ask for a password), and still runs nothing.
