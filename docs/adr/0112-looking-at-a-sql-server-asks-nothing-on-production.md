# ADR-112: Looking at a SQL Server asks nothing on Production, and stays refused for agents and read-only connections

- **Status:** Accepted (implemented in SDB-566)
- **Date:** 2026-12-13
- **Amends:** ADR-029, point 3 (`confirm_data_changes` asks before "any statement that is not a
  read") and ADR-031, point 6 (smart commit's "not a read"), for the SQL Server statements below
- **Builds on:** ADR-008 (the read-only classifier), ADR-020 (agents' read barriers), ADR-053
  (read-only connections), ADR-065 (comments as the dialect reads them)
- **Decides:** SDB-566

## Context

On a connection whose type confirms data changes (Production), the editor asks before every
statement `classify_read_only` does not read as a read. The usual ways of looking at a SQL
Server all asked: `EXEC sp_who` and the other system procedures (sqlparser reads `EXECUTE`, never
a read), `sp_who` without `EXEC` and every `DBCC` (sqlparser does not read them), and `SET
SHOWPLAN_XML ON` or `SET STATISTICS IO ON` (a `SET`, never a read). A person looking at a busy
server answered "Run anyway" for each, which teaches the dialog to be clicked through.

`classify_read_only` is also the agents' read barrier and, with session settings and
transaction control, a read-only connection's (ADR-053). For those, a statement passes only when
the text proves that it reads, and a procedure's name does not prove what runs:

- SQL Server resolves a system `sp_` name to its own procedure before one of the database's
  (tried with `sp_who`, unqualified, as `sys.` and as `dbo.`), but that is not proved for another
  database's path (`master..sp_x`) or another case of the name under a case-sensitive collation;
  on Babelfish the resolution is its own;
- some system procedures write (`sp_rename`, `sp_configure`), and some only with one argument
  (`sp_spaceused @updateusage = 'true'` runs `DBCC UPDATEUSAGE`, which corrects the catalog);
- `DBCC` commands repair, shrink, reseed, free caches and clear statistics
  (`DBCC SQLPERF('sys.dm_os_wait_stats', CLEAR)`) as well as report;
- `INSERT … EXEC`, `EXEC … AT` a linked server, `EXEC @rc = …`, `OUTPUT` arguments and `WITH
  RESULT SETS` change what an `EXEC` is.

The guard is not that barrier: it is a safety net against slips (ADR-029), and its confirmation
is answered by the person who typed the statement.

## Decision

1. **The guard does not ask about these SQL Server statements as data changes**, written
   exactly as follows and read token by token after the comments are blanked as the dialect
   reads them (`tsql_inspection.rs`, called by `guard::only_shows_the_server`):
   - `[EXEC | EXECUTE] [sys.]name [argument, …]` where `name` is one of `sp_who`, `sp_who2`,
     `sp_help`, `sp_helpindex`, `sp_helptext`, `sp_helpconstraint`, `sp_helpdb`, `sp_helpfile`,
     `sp_columns`, `sp_tables`, `sp_spaceused`, `sp_databases` and `sp_lock`, in lower case as
     the server names them (and `sys` too). Each argument is a string, a number, `NULL`,
     `DEFAULT` or a name T-SQL passes as text (plain and not reserved, or in brackets or double
     quotes), optionally after `@parameter =`. No variable, expression, `OUTPUT`, `WITH`, `AT`,
     return value, other schema or database. `sp_spaceused` takes no `@updateusage`, so at most
     one argument by position. Without `EXEC`, as SQL Server runs a procedure first in its
     batch.
   - `DBCC OPENTRAN | INPUTBUFFER | SHOW_STATISTICS | USEROPTIONS | TRACESTATUS [( argument, …
     )]` and `DBCC SQLPERF(LOGSPACE)`, with `WITH` options only from `NO_INFOMSGS`,
     `TABLERESULTS`, `STAT_HEADER`, `DENSITY_VECTOR` and `HISTOGRAM`.
   - `SET option, … ON | OFF` where every option is `SHOWPLAN_XML`, `SHOWPLAN_TEXT`,
     `SHOWPLAN_ALL`, `NOCOUNT` or `STATISTICS IO | TIME | XML | PROFILE`. One option outside
     the list (`XACT_ABORT`, `IMPLICIT_TRANSACTIONS`) makes the whole `SET` ask.

   Nothing may follow but a `;`: a statement after one, without a `;` as T-SQL allows, makes it
   ask. Anything else on SQL Server asks as before, and so does every other engine.
2. **Only the data change question.** Where the type confirms execution, these ask like every
   statement. The destructive risks (a `DELETE` or `UPDATE` without `WHERE`, `DROP`, `TRUNCATE`)
   are looked for first and unchanged. Smart commit (ADR-031, point 6) uses the same
   classification, so it does not switch to manual commit before them either.
3. **Agents and read-only connections are unchanged.** `classify_read_only` and
   `classify_read_only_connection` still refuse every one of them: what a procedure runs, and
   what a `DBCC` reports from, is the server's to decide, and those barriers accept only what the
   text proves. `SET NOCOUNT` stays the session setting ADR-053 already let a read-only
   connection run; the display `SET`s are not added to that list.
4. **Tests:** the guard's tests run each form on a SQL Server connection that confirms data
   changes, every refused shape, and check that agents and a read-only connection still refuse
   them; against a real SQL Server (`SPELAION_TEST_MSSQL`), each form runs, and with a writing
   `dbo.sp_who` in the database, `EXEC sp_who`, `sp_who`, `EXEC sys.sp_who` and `EXEC dbo.sp_who`
   (which still asks) all run the system procedure.

## Alternatives

- **Reading them as reads in `classify_read_only`.** One change for the guard, agents and
  read-only connections, but it would let an agent run what the core cannot prove reads: the
  name's resolution, Babelfish's own procedures and what a later version of a procedure does
  are the server's. Refused.
- **A list of every read-only system procedure and `DBCC` command.** Long, never complete, and
  each entry is a promise about the server's code. The list is the few a person uses to look at
  a server; a new one is added with its refused shapes in the tests.
- **Leaving them to ADR-098's waiver.** A user may turn off the data change questions for
  themselves, but that turns them off for real writes too, and never on a team's type.

## Consequences

- On Production, `EXEC sp_who`, `DBCC OPENTRAN` or `SET STATISTICS IO ON` run without the dialog;
  `EXEC sp_rename …`, `EXEC dbo.sp_who`, `SET XACT_ABORT ON` and the rest still ask.
- On Babelfish the same statements ask nothing either: the guard reads the dialect, not the
  server's family. Babelfish's own name resolution was not tested; agents and read-only
  connections still refuse them there too.

## What would change this

- A procedure on the list is found to write with some argument: that argument is refused, or
  the procedure leaves the list.
- Agents or read-only connections need these: a separate decision, with a server-side proof
  (a read-only user, or a check of what the name resolves to), never this list.
