# Adding connections

Use the **+** button at the top of the sidebar to open **Add connection**. Pick a database from
the catalog, fill in its form, choose **Test connection**, then **Save**. Testing writes nothing,
and saving never overwrites an existing connection. If something is missing, both mark every
field to fill in, say what to write in it and take you to the first one. The
[supported engines reference](../reference/engines.md) lists every engine and what each supports.

A database behind a bastion, a proxy, Kubernetes or AWS SSM is reached through a
[tunnel](connections-tunnels.md), and connections other clients already have can be
[imported](connections-import.md).

## Name the connection

While you fill in the form, the name follows the pattern set in **Settings → Name of new
connections** (by default the database, or the host when there is none). Once you type, delete
or paste in the name field, the pattern stops writing there, even if you empty it; its
suggestion stays visible as the field's placeholder. If the name is already used by another
connection in the place you save it to (ignoring case, accents and punctuation), the form says
so under the field while you type and **Save** stays disabled until you change it.

## Paste a connection URL

Paste a URL instead of filling the form, and SpelaionDB picks the engine and fills in the host,
port, database, user, SSL mode and password:

```text
postgres://user:pass@host:5432/db?sslmode=require
```

It accepts `postgres://`, `mysql://`, `mariadb://`, `sqlserver://`, their `jdbc:` forms,
`sqlite:path` and `duckdb:path`.

## Choose where to save it and how to keep the password

- **Save in:** *Project* saves it in the folder you have open, shared with your team through git
  (see [Sharing connections with a team](team.md)). With several folders open, choose one by its
  name. *Personal* keeps it on your computer only. A
  pasted connection is always personal.
- **Password:** kept in the system keychain, asked every time, or read from an environment
  variable. It is never written to the connection file.
  On Linux, the form warns you if the default keyring only lives in memory: passwords saved in it
  are lost when it restarts. To keep them, make a saved keyring the default one (in GNOME's
  *Passwords and Keys*, right-click a keyring and choose **Set as default**).

## Let AI agents use the connection

In the Options tab, tick **Expose to AI agents**, then choose what **Agents can** do: **Only
read** (the default), **Write after I approve** or **Read and write**. **Functions agents may
call** adds functions to the ones agents may call.

See [For AI agents (MCP)](mcp.md) for what each choice allows, and
[Functions agents may call](mcp-functions.md).

## Open a file or a folder

| Source | How |
| --- | --- |
| **SQLite** or **DuckDB** file | Pick it with **Browse…**, or create an empty one with **New database…** (it never replaces an existing file). |
| **CSV / Parquet folder** | Pick the folder. See below. |
| **SQLite file on a server** | In the SSH tab, choose a tunnel whose last hop holds the file, and write its path on that server. See below. |
| **H2** or **HSQLDB** file | See [H2 and HSQLDB files](connections-standard-sql.md#h2-and-hsqldb-files). |

**A folder of CSV and Parquet files.** Each `.csv`, `.tsv` (also gzipped), `.parquet` and dBase
or FoxPro `.dbf` file in the folder shows as a table named after the file. You can also query a
file by its path:

```sql
select * from 'orders.csv';
select * from read_dbf('…/clients.dbf');
```

The connection is read-only and reads nothing outside the folder; AI agents never see it. Files
added later appear when you reconnect.

**A SQLite file on a server.** SpelaionDB runs the server's own `sqlite3` (3.37 or later)
through the tunnel, so the file is never copied and the server's application can keep writing to
it. The last hop must allow running commands, not only port forwarding. Cancelling a query ends
the session: reconnect to go on.

## Open other databases of the same server

For PostgreSQL and SQL Server, **Databases** says what the connection opens besides its own
database: **Only** its database, **These databases too** (one name per line) or **Every
database of the server**.

Each one opens with this connection's settings (read-only mode, type, masking, route), and shows
in the [explorer](explorer.md#other-databases-of-the-server-postgresql-and-sql-server) and in a
[tab's database selector](editor-databases.md). AI agents only reach the connection's own
database.

The list is what SpelaionDB opens, not a permission: a statement can still name another database
(`other.dbo.t`) if the server allows it.

## Google Cloud Spanner

**Database** is `projects/<project>/instances/<instance>/databases/<database>`. Leave **Emulator
address** empty and put your credential in **Service account key or access token**, as for
[Firestore](connections-document-stores.md#sign-in-to-google). To use the **emulator**, type its
address and port instead: it takes no credential.

A connection file written for an earlier version, with `host = "spanner.googleapis.com"` and a
token, keeps working, unless it turns TLS off or names certificates in `[tls]`. SpelaionDB sends
a credential to that host only: a file that names another host and a password does not open, and
says what to remove. An emulator reached through Kubernetes names its address too, for example
`localhost`.

## Organize connections in folders

- **New folder:** right-click the empty space of the explorer, a folder or a connection and choose
  **New folder…**. From a folder or a connection, the new one goes inside that folder. Type
  `prod/eu` to make one inside another.
- **Move:** drag a connection or a folder. Its row follows the pointer and the folder it would go
  into lights up. Let go to move it, or press **Escape** to leave it where it was. Hold it over a
  folded folder to open it, near the top or bottom to scroll, and over **No folder** to take it out
  of its folder.
- **Move without the mouse:** **Move to folder…** in its menu, which the **Menu** key or
  **Shift+F10** opens.
- **Delete a folder:** **Delete folder** in its menu, once it holds no connections.

You can move a connection while you use it: its tabs, their text and their open transactions stay
as they are. Its saved password, filters and bookmarks go with it, and its
saved tasks keep running.

Project connections move among the folders of their own project, and personal ones among the
personal folders. In a project, your team gets the move when you commit it; git does not keep empty
folders, so they see a new folder once it holds a connection. Folders are listed by name; the
connections in a folder cannot be put in an order of your own.

## Edit or delete a connection

Right-click a connection for **Edit…** and **Delete…**.

- Editing rewrites only the values you change, so comments and settings the form does not show
  are kept.
- Deleting asks first, removes the connection and its saved password, and leaves its open tabs
  without a connection.
