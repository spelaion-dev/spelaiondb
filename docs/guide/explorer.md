# Schema explorer

Expanding a connection in the sidebar lists its schemas (databases in MySQL) and, inside each,
folders by type. Only the folders with something in them appear.

Double-click a table to [open its data](explorer-table-data.md) and [edit it](explorer-editing.md).
You can also [draw a diagram](explorer-diagrams.md) of your tables and
[hide what you do not need](explorer-filters.md).

## What the explorer lists

| Level | Contents |
| --- | --- |
| Schemas | System schemas and the roles, users and logins built into each engine appear only with **Settings → Explorer → Show system objects**. |
| Folders of a schema | **Tables** (partitioned ones marked P), **Foreign tables**, **Views**, **Materialized views**, **Functions**, **Procedures**, **Aggregate functions**, **Sequences**, **Triggers**, **Data types** (enums, domains and other types), **Events** (MySQL) and **Synonyms** (SQL Server). |
| After the schemas | **Roles**, **Users**, **Logins**, **Tablespaces** and **Extensions**, as the engine has them (MySQL's accounts only for users that may read `mysql.user`). |

Expanding a table shows its **Columns** (the primary key marked 🔑), and folders of its
**Constraints** (primary key, unique and check; SQLite keeps check constraints only in its
`CREATE TABLE` text), **Foreign keys** and **Indexes**. Double-click an index to open its
definition. Tables and views show their estimated rows; **Count rows** in the right-click menu
gets the exact number.

## Use it with the keyboard

**Tab** goes to the row you were last on. From the quick filter (**Ctrl+Shift+F**), **Down** goes
there too.

| Keys | Action |
| --- | --- |
| **Up**, **Down**, **Home**, **End** | Go from row to row |
| **Right** | Open the row, then go to the first one inside |
| **Left** | Close the row, then go to the one it is in |
| **Enter** | Open or close the row; open the definition of an index, a function or another object with nothing inside |
| **Ctrl+Enter** | What a double click does: a table's data, a new query on a connection, a folder's overview |
| **Ctrl+Space** | Add a table or a column to the selection, or take it out |
| **Shift+F10** or the Menu key | Open the row's menu |

## Drop an object

**Drop…** is the last item of an object's menu. Before anything runs, the dialog says which object it
is, on which connection and in which schema, what is lost with it (a table's rows, only the
definition of a view), and the statement it will run.

## Create a database or a schema

A connection's menu offers a new database or schema:

- **MySQL and MariaDB: New database…** asks for a name, a character set and a collation. Both
  lists come from the server, with its defaults chosen; picking a character set offers its own
  collations.
- **PostgreSQL: New schema…** asks for a name and, if you want one, an owner from the server's
  roles.
- **Other engines: New schema** opens a `CREATE SCHEMA` statement in the editor to finish by hand.

The dialog shows the statement it will run; **Open in editor** takes it there instead. **Create**
runs it once, as you would: a Production connection asks for confirmation first, a read-only
connection refuses, and it is saved in the connection's history. The explorer then lists the new
database or schema.

## Recent connections

**Recent connections**, above the tree (under your bookmarks), lists the connections you used
last, newest first, with when you used each one. Click a row to show the connection in the tree,
or double-click it (or press **Enter**) to open a new query on it. Its right-click menu has
**Remove from recent** (also **Del**), which takes it out of the list and keeps the connection.

It lists 5 connections; change that in **Settings → Explorer** (1 to 20). The plug, the quick
filter and the tags narrow this list as they narrow the tree.

## Show only connected connections, or find a name

- **The plug** over the explorer shows only the connected connections (those opened in the
  explorer or used by a connected tab). Click it again to see all of them.
- **The magnifying glass** marks the quick filter, the box over the explorer: click it, or press
  **Ctrl+Shift+F**, and type. Only the connections, schemas and objects whose name contains the
  text stay, with the folders that hold them opened. A connection or schema whose name matches
  shows everything in it. Expanded connections stay, and objects of schemas never opened are not
  searched. **Escape** clears the text; the box stays where it is.

To search every connection at once, or the data itself, see
[Searching names and data](explorer-search.md).

## Keep the explorer up to date

The explorer keeps what it has read until you refresh it:

- **F5** on a schema or table (or **Refresh schema** and **Refresh** in their right-click menus)
  reads it again.
- **Refresh all schemas** (in the right-click menu of a schema or of the connection, or F5 on
  the connection) reads everything again, autocompletion included.

What is expanded stays expanded.

## Sort the names

Names are sorted alphabetically, ignoring case. **Settings → Explorer** can keep the database's
order instead, sort with case (upper case first), or put the folders before the schemas.
Columns always keep their table's order.

## Other databases of the server (PostgreSQL and SQL Server)

A connection that opens other databases of its server (its file names them in `databases`, or
sets `all_databases`; see [Adding connections](connections.md#open-other-databases-of-the-same-server))
has a level more: under it, its databases, its own first, each with its schemas and what belongs
to that database. PostgreSQL's **Roles** and **Tablespaces**, and SQL Server's **Logins**, belong
to the server and stay under the connection.

- Another database connects when you first expand it, with the connection's settings.
- Its menu has **New query** (a tab on that database), **Back up…**, **Restore…** and
  **Disconnect**.
- What you open under it (a diagram, table details, a role's grants) reads that database.
- A database that another of your connections has as its own shows **Open in** that connection
  instead.
