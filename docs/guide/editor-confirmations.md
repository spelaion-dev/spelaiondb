# Confirmations before risky statements

Before anything runs, SpelaionDB looks for statements that are easy to regret:

- `DELETE` or `UPDATE` without `WHERE`;
- `DROP` and `TRUNCATE`;
- on a Production connection, every statement that is not a read.

It lists them in a dialog where **Cancel** has the focus: nothing runs until you choose **Run
anyway**. This is a safety net against slips; for a connection that must never change, use
read-only mode.

On Spark and Kyuubi, a comment inside another comment can also ask: Spark versions differ on where
the outer one ends, so some would run a statement that is commented out on others. SpelaionDB asks
when that statement is one of the above.

On SQL Server, the usual ways of looking at a server, such as `sp_who`, `sp_help`,
`sp_spaceused`, `DBCC OPENTRAN` and `SET STATISTICS IO ON`, do not ask, as long as they are
written plainly, with simple arguments.

## Turn off the questions for yourself

The questions a connection type adds, such as Production's, can be turned off for yourself:

- **Run, and don't ask again on Production** in the dialog;
- **Don't ask me before data changes** and **Don't ask me before every run** in Settings →
  Connection types, where you can also turn them back on.

Dropping, truncating and changing every row always ask. A type your team defines in its
repository keeps every question the team set.

## Smart commit

On Production, smart commit makes your first write wait for **Commit** or **Rollback**, so a
change is never kept by accident.

**Don't make my writes wait for Commit**, in Settings → Connection types, turns it off for you on a
built-in or personal type: each write then commits as it runs. A type your team defines keeps
its smart commit.
