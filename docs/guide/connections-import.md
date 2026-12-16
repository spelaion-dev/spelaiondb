# Importing from other clients

SpelaionDB can read the connections other database clients already hold, so you do not retype
them. Choose **Import from DBeaver…** in the Add connection window; the same window imports from the other clients.

Supported clients: DBeaver, DataGrip (and the other JetBrains IDEs), TablePlus, HeidiSQL, MySQL
Workbench 8.0, pgAdmin and Beekeeper Studio.

## Import from DBeaver

SpelaionDB reads DBeaver's workspace, or a folder you choose, and lists its connections.
PostgreSQL, MySQL, MariaDB, SQL Server, SQLite and DuckDB ones can be imported. Each keeps:

- its folder;
- its environment (DBeaver's connection type);
- its SSH tunnel: one SpelaionDB tunnel per bastion and user, shared by the connections that
  use it.

The user names and passwords DBeaver saved are read from its credentials file. The passwords go
to the system keychain only if you tick that option, and are asked when connecting otherwise.

A name already taken gets ` (DBeaver)` added; nothing existing is overwritten. As when adding a
connection, importing asks where to save them (project or personal).

Once imported, connections are ordinary connections: see [Adding connections](connections.md).
