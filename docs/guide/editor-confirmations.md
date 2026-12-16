# Confirmations before risky statements

Before anything runs, SpelaionDB looks for statements that are easy to regret:

- `DELETE` or `UPDATE` without `WHERE` (also inside a `WITH`);
- `DROP` and `TRUNCATE`;
- on connections whose environment is `prod`/`production`, every statement that is not a read.

They are listed in a confirmation dialog where **Cancel** has the focus; nothing runs until you
choose **Run anyway**. This is a safety net against slips; read-only mode remains the barrier
for connections that must never change.

## SQL Server statements that only look at the server

On SQL Server, the usual ways of looking at a server do not ask as data changes:

- `EXEC sp_who` and also `sp_who2`, `sp_help`, `sp_helpindex`, `sp_helptext`,
  `sp_helpconstraint`, `sp_helpdb`, `sp_helpfile`, `sp_columns`, `sp_tables`, `sp_spaceused`,
  `sp_databases` and `sp_lock`, with or without `EXEC`, unqualified or as `sys.`;
- `DBCC OPENTRAN`, `INPUTBUFFER`, `SHOW_STATISTICS`, `USEROPTIONS`, `TRACESTATUS` and
  `SQLPERF(LOGSPACE)`;
- `SET SHOWPLAN_XML`, `SHOWPLAN_TEXT`, `SHOWPLAN_ALL`, `STATISTICS IO`, `TIME`, `XML`,
  `PROFILE` or `NOCOUNT`, `ON` or `OFF`.

They must be written plainly: the procedure's name in lower case, arguments that are text,
numbers or names, and nothing after them. These still ask:

- a variable or an expression as an argument, `OUTPUT`, `AT`, `WITH RESULT SETS`;
- another schema (`dbo.sp_who`);
- `sp_spaceused` with `@updateusage`;
- any other `DBCC` command or option;
- a `SET` that also changes another option.

A type that confirms every run still asks for all of them, and agents and read-only connections
still refuse them.

## Turn off the questions for yourself

The questions a connection type adds can be turned off for yourself:

- **Run, and don't ask again on Production** in the dialog;
- **Don't ask me before data changes** and **Don't ask me before every run** in Settings →
  Connection types.

They are saved in your own `connection-types.toml` and can be turned back on there. Dropping,
truncating and changing every row still ask. A type your team defines in the repository's
`.spelaion/connection-types.toml` keeps every question the team set. `spelaiondb check` reminds
you of the Production types on which you turned them off.

## Smart commit

Smart commit, on for Production, makes your first write wait for Commit or Rollback (the SQL
Server statements above that only show the server are not writes for it).

**Don't make my writes wait for Commit**, next to those questions in Settings → Connection
types, turns it off for you on a built-in or personal type: each write then commits as it runs
(`waive_smart_commit = true` in your own `connection-types.toml`; tabs connected from then on
follow it).

- The questions still ask unless you turned them off too.
- A tab can still turn auto-commit off.
- A type your team defines keeps its smart commit.
