# Running SQL

Write SQL in a query tab and run it against the tab's connection. This page covers running a
statement or a script and what happens when one fails.

## Run a statement or a script

| Keys | Action |
| --- | --- |
| **Ctrl+Enter** | Run the selection or, without one, the statement under the cursor (highlighted for a moment). **Run** in the editor's side toolbar does the same. |
| **Ctrl+Shift+Enter** | Run the whole script, statement by statement, stopping at the first error. Also **Run script**. |
| **Shift+Alt+F** | Format the selection or the whole script in the connection's dialect (one undo step). Also **Format**. |

The statement under the cursor is found with the same splitter that runs scripts (quotes,
comments, dollar-quoted bodies and MySQL `DELIMITER` included), so what is highlighted is
exactly what runs. All shortcuts are in [Keyboard shortcuts](editor-shortcuts.md).

Before a risky statement runs, SpelaionDB asks first: see
[Confirmations before risky statements](editor-confirmations.md).

## Choose what happens when a statement fails

In the tab's **Run options › When a statement fails**, pick one:

- **Stop** (the default, set in Settings › Scripts);
- **continue** with the next statement;
- **ask**.

When the run ends, the Messages tab sums it up ("10 statements: 8 OK, 2 failed, 0 not run") and
lists the statements that failed, each with its line and its error.

- Each failed statement is marked in the editor, underlined with a dot in the gutter and its
  error in the tooltip, until you change the text or run again. Click one in the list to go
  there.
- Statements that never ran are not marked.
- A script whose text was changed on its way (values written in, client commands, included
  files) is listed but not marked, and offers no rest.

A run that stopped at a failed statement offers **Run the rest, continuing past errors**: it
runs the statements after the failed one as a new run that goes on past errors, and, like any
run, asks again before risky statements. It is not offered when the failure aborted or rolled
back the transaction (any error in a PostgreSQL transaction): roll back first, then run what is
left. **When a statement fails…** beside it opens the run options.

**Run SQL file…** lists the statements of the file that failed, with their lines, when it ends.

## Use placeholders

`:name` placeholders (like those in generated SQL) ask for their values before running.

```sql
select * from orders where customer_id = :customer and status = :status
```

- The same name gets the same value everywhere, and the tab remembers the values for the next
  run.
- SpelaionDB writes them in as literals with the engine's quoting: numbers, `NULL`, `TRUE` and
  `FALSE` as they are, anything else as text.
- Strings, comments and PostgreSQL `::casts` are never mistaken for placeholders.

For `${name}` variables and other commands for SpelaionDB inside a script, see
[Variables and included files in scripts](editor-scripts.md).

## Pick the database of a tab

For MySQL, MariaDB, SQL Server, and PostgreSQL or SQL Server connections that open several
databases, a selector chooses the tab's database: see
[Choosing the database of a tab](editor-databases.md).

## More about the editor

- [Keyboard shortcuts](editor-shortcuts.md)
- [Tabs and `.sql` files](editor-tabs-and-files.md)
- [Variables and included files in scripts](editor-scripts.md)
- [Confirmations before risky statements](editor-confirmations.md)
- [Choosing the database of a tab](editor-databases.md)
