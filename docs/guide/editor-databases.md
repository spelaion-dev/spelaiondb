# Choosing the database of a tab

## MySQL, MariaDB and SQL Server

The database selector beside the connection chooses the default database for that query tab. It
shows the current database after `USE` statements too. Other tabs and the saved connection are
unchanged.

- Connect first to load the databases available to the user.
- Double-click a MySQL or MariaDB database in the connected explorer to open a query tab already
  connected to it.

## PostgreSQL and SQL Server connections that open several databases

A connection that opens other databases of its server (see
[Adding connections](connections.md#open-other-databases-of-the-same-server)) gives its tabs a
selector with the connection's own database and the others it opens.

Choosing another database disconnects the tab and connects it to that one:

- It is refused while a script runs.
- It asks first if a transaction is open, which is rolled back.
- Nothing you ran is run again.
- The rows on screen, read in the other database, can no longer be edited.
- The password you typed is used again only for the same server, user and route. If the
  connection's file changed any of them, or the `kubeconfig` it uses, going back to its own
  database asks for it. Cancel leaves the tab where it was.
- If the connection is a repository's and it changed since you trusted it, going back to its own
  database shows the change for you to review first. In the explorer, disconnect the connection
  and connect it again.

A tab opened from a database in the explorer is on that database.

### What the tab remembers

- **After a restart** the tab comes back on its database.
- **A new query** on the connection opens on the last database chosen in a selector.
- If the connection no longer opens that database, the tab or query opens on the connection's
  own database, with a note.
- Bookmarks and a table's saved filters are kept per database.

On SQL Server a `USE` you type still runs, as the server allows, and the selector shows the
database the session is in. One the connection does not open shows there but cannot be chosen.
