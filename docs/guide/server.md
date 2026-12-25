# Watching the server

The **Processes** button in the activity bar opens the process monitor. Pick a PostgreSQL,
MySQL, MariaDB or SQL Server connection on the left: the monitor opens a session of its own,
reusing the password of an open tab when there is one. Its four views, chosen at the top, answer
"why is it stuck?" and "how busy is it?":

- **Processes**: every session on the server, what it runs and for how long.
- **Locks**: who holds which lock, who waits, and who blocks whom.
- **Dashboard**: the server's activity as charts, live.
- **Settings**: the server's configuration, with search.

Nothing here changes the server unless you cancel a query or end a connection. Auto refresh (Off,
5, 10 or 30 seconds) and Refresh apply to the view shown; the Dashboard has neither, because it
reads on its own.

## Processes

The table lists each session with its user, host, database, command, time and running SQL,
filtered by text, state (active, idle, waiting) and database. Select one to see its SQL, copy
it or open it in an editor tab. **Cancel query** stops what it runs; **End connection** closes
it, rolling back its open transaction. Both ask first, are refused on a read-only connection,
and check that the session is still the one you selected before acting. SQL Server can only end
another session, not cancel its query alone.

## Locks

**Who blocks whom** shows each session that blocks others without waiting itself, with the
sessions waiting for it underneath, as deep as the chain goes. A deadlock the server has not
broken yet is marked where it closes. Under it, the table lists every lock: its session, the
object (a table, a transaction, a key…), the kind of resource, the mode, whether it is granted
or waiting, and for how long (since its transaction started, or since the wait began). Filter
it to waiting locks or to the sessions involved in a wait.

Select a session in the tree, or a lock in the table, to see the lock, the session's user,
host and SQL, who it waits for and who waits for it. **End connection** there ends the
blocking session with the same confirmation and checks as in the process view.

What each engine shows:

- **PostgreSQL**: every lock and wait. Tables of other databases show as their number.
- **MySQL 8.0+**: InnoDB's locks and metadata locks, so an `ALTER TABLE` waiting for a long
  transaction shows up. It needs the `PROCESS` privilege and `SELECT` on `performance_schema`.
- **MariaDB**: only the InnoDB locks that block or wait. It needs `PROCESS`.
- **SQL Server**: every lock and wait; keys and pages are named only in the connection's current
  database. It needs `VIEW SERVER STATE` (or `VIEW SERVER PERFORMANCE STATE`).

Without the permission the view shows the server's refusal.

## Dashboard

Four charts show how the server has been doing since you opened the view:

- **Sessions**: how many are connected, how many are active and how many are waiting. The note
  under the chart says what counts as waiting on your engine. The monitor's own session is left
  out.
- **Transactions**: how many per second.
- **Logical reads**: the pages read per second, from memory or from disk.
- **Log writes**: the bytes written per second to the server's log (WAL, redo log or transaction
  log), which is what every change costs.

Over each chart are its latest values and their time. Point at a chart, or select it and press
the left and right arrows, to read those of another moment; **Home** goes to the first one and
**End** back to the latest.

It takes a sample every 5 seconds while the view is shown and none while you are in another one,
so the lines have a gap there. The samples of the last 30 minutes are kept in memory only:
leaving the monitor or choosing another connection starts again. If the server refuses a reading,
the view says why, with **Try again**.

## Settings

PostgreSQL's `pg_settings` (with its category, description and where each value comes from),
MySQL's and MariaDB's global variables and status counters, and SQL Server's configuration
options and server properties. Search by name, value or description, and filter by kind.
Select one to see its whole value and description, and copy the value. Settings are changed in
the editor or in the server's configuration, not here.

## Table statistics

A table's details tab (double-click Columns, Indexes… under a table in the explorer) shows its
size on disk, the table without its indexes, its indexes, and the server's row estimate, all
from the catalog's statistics: nothing is counted or scanned, so they can lag behind the data
(MySQL caches them; PostgreSQL estimates rows after `ANALYZE`). DuckDB only estimates rows, and
SQLite keeps none of these.
