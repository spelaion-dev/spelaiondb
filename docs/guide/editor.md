# Running SQL

Write SQL in a query tab and run it against the tab's connection.

![The editor with a query and its result, in the light theme](../release-pictures/query-results-light.png)
![The editor with a query and its result, in the dark theme](../release-pictures/query-results-dark.png)

## Run a statement or a script

| Keys | Action |
| --- | --- |
| **Ctrl+Enter** | Run the selection or, without one, the statement under the cursor (highlighted for a moment). Also **Run** in the editor's side toolbar. |
| **Ctrl+Shift+Enter** | Run the whole script, statement by statement. Also **Run script**. |
| **Shift+Alt+F** | Format the selection or the whole script. Also **Format**. |

In a short window, the buttons of the side toolbar that do not fit are in its **More actions** menu.

What is highlighted is exactly what runs. Before a risky statement runs, SpelaionDB asks first:
see [Confirmations before risky statements](editor-confirmations.md). On MySQL, MariaDB, SQL
Server and PostgreSQL, a selector beside the connection chooses the tab's database: see
[Choosing the database of a tab](editor-databases.md).

Every shortcut is in the [keyboard shortcuts reference](../reference/shortcuts.md); Settings →
Keyboard shortcuts changes them, and the command palette (**Ctrl+Shift+P**) shows each command
with its keys.

## Use the suggestions

While you type, the editor suggests what fits at the cursor: tables after `FROM` and `JOIN`,
columns of the tables in the statement, keywords, and the engine's functions wherever a value can
go. **Ctrl+Space** opens the list without typing. **Enter** or **Tab** accepts the marked one and
**Escape** closes the list.

Functions are suggested on MySQL, MariaDB, PostgreSQL, SQL Server, Oracle, SQLite, DuckDB,
ClickHouse, Trino and Presto. Not every function is: some that wait, read files or reach other
servers (such as MySQL's `SLEEP` and `LOAD_FILE`) are left out, and so are your own. You can still
write them.

Keywords and functions are written in the case chosen in **Settings › Editor › Keyword case**.
Functions whose name must be written one way, as ClickHouse's `toDate`, keep it.

## Find and replace

**Ctrl+F** opens the find box at the editor's top right, with the selected text in it. Every match
is highlighted and counted ("2 of 14").

| Keys | Action |
| --- | --- |
| **Enter**, **F3** | Go to the next match. |
| **Shift+Enter**, **Shift+F3** | Go to the previous match. |
| **Alt+C** | Match case. |
| **Alt+W** | Match whole words only. |
| **Alt+R** | Read the text as a regular expression. |
| **Escape** | Close the box. |

The arrow at its left shows the replace box: **Enter** there replaces the selected match and goes
to the next, and **Replace all** replaces every one. Going to a match selects it, so **Ctrl+Enter**
would run only that text: click elsewhere in the script first.

## Go to a line

**Ctrl+Alt+G** opens a small box at the editor's top right with the current line's number. Type
another and press **Enter**. `+5` or `-5` moves that many lines from where you are, and `12:4` goes
to line 12, after its fourth character. **Escape** closes the box.

## Choose what happens when a statement fails

In the tab's **Run options › When a statement fails**, pick **Stop** (the default, set in
Settings → Scripts), **continue** with the next statement, or **ask**.

When the run ends, the Messages tab sums it up ("10 statements: 8 OK, 2 failed, 0 not run") and
lists the statements that failed, with their line and error. Each failed statement is also
underlined in the editor until you change the text or run again; click one in the list to go
there. **Ctrl+Shift+M** lists the errors under the text and **F8** goes to the next one.

A run that stopped at a failed statement offers **Run the rest, continuing past errors**. It is
not offered when the failure rolled back the transaction (any error in a PostgreSQL
transaction): roll back first, then run what is left.

If the connection is lost while a statement is being cancelled, the message says so instead of
"Query cancelled". The statement may have been done: check before you run it again.

## Use placeholders

`:name` placeholders ask for their values before running:

```sql
select * from orders where customer_id = :customer and status = :status
```

- The same name gets the same value everywhere, and the tab remembers the values for the next
  run.
- Numbers, `NULL`, `TRUE` and `FALSE` are written as they are, anything else as text.
- Strings, comments and PostgreSQL `::casts` are never taken for placeholders.

For `${name}` variables, `@set` and `@include`, see
[Variables and included files in scripts](editor-scripts.md).
