# Schema explorer

Expanding a connection in the sidebar lists its schemas (databases in MySQL) and, inside each,
folders by type. Only the folders with something in them appear.

Double-click a table to [open its data](explorer-table-data.md) and [edit it](explorer-editing.md),
and [hide what you do not need](explorer-filters.md).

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

## Show only connected connections, or find a name

- **The plug** over the explorer shows only the connected connections (those opened in the
  explorer or used by a connected tab). Click it again to see all of them.
- **The magnifying glass** over the explorer (or **Ctrl+Shift+F**) opens the quick filter: only
  the connections, schemas and objects whose name contains the text stay, with the folders that
  hold them opened. A connection or schema whose name matches shows everything in it. Expanded
  connections stay, and objects of schemas never opened are not searched. **Escape** clears the
  text, and a second **Escape** closes the box.

To search every connection at once, or the data itself, see
[Searching names and data](explorer-search.md).

## Keep the explorer up to date

The explorer keeps what it has read until you refresh it:

- **F5** on a schema or table (or **Refresh schema** and **Refresh** in their right-click menus)
  reads it again.
- **Refresh all schemas** (in a schema's menu, the connection's "⋯" menu, or F5 on the
  connection) reads everything again, autocompletion included.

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
