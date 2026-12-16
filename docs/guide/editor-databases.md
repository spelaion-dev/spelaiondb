# Choosing the database of a tab

## MySQL, MariaDB and SQL Server

The database selector beside the connection chooses the default database for that query tab. It
shows the current database after `USE` statements too. Other tabs and the saved connection are
unchanged.

- Connect first to load the databases available to the user.
- Double-click a MySQL or MariaDB database in the connected explorer to open a query tab already
  connected to it.
- Queries and table tabs opened from the connected explorer use their own sessions, without
  asking again for the password already provided there.

## PostgreSQL and SQL Server connections that open several databases

A connection that opens other databases of its server (see
[Adding connections](connections.md#open-other-databases-of-the-same-server)) gives its tabs a
selector with the connection's own database and the others it opens.

Each database has sessions of its own (a PostgreSQL session cannot change database, and such a
SQL Server connection never moves one with `USE`). Choosing another database therefore
disconnects the tab and connects it to that one:

- It is refused while a script runs.
- It asks first if a transaction is open, which is rolled back.
- Nothing you ran is run again.
- The rows on screen, read in the other database, can no longer be edited.

A tab opened from a database in the explorer is on that database.

### What the tab remembers

- **After a restart** the tab comes back disconnected and connects to its database when run. If
  the connection no longer opens it, the tab comes back on the connection's own database, with a
  note.
- **A new query** on the connection opens on the last database chosen in a tab's selector
  (choosing the connection's own database again forgets it). If the connection no longer opens
  that one, the query opens on its own database, with a note.
- The choice is kept on this computer only, never in the connection's file.
- Bookmarks and a table's saved filters are kept per database.

On SQL Server a `USE` you type still runs, as the server allows, and the selector shows the
database the session is in. One the connection does not open shows there but cannot be chosen.
