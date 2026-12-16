# Oracle: read-only mode and AI agents

On Oracle, read-only mode and AI agents rest on the database, not on SpelaionDB: SpelaionDB
cannot make an Oracle session read-only by itself. It offers them only when the database keeps
the connection's user read-only and nothing in the database can write for that user. That needs
**Oracle Database 23ai or later** and a DBA.

## What the DBA sets

For the user the connection logs in as (here `app_reader`):

```sql
-- The database keeps the user read-only (23ai and later).
ALTER USER app_reader READ ONLY;

-- The user may read the dictionary views SpelaionDB checks, either all of them at once:
GRANT SELECT_CATALOG_ROLE TO app_reader;
-- or only those five, run as SYS (SYSTEM cannot grant them):
GRANT SELECT ON SYS.DBA_DB_LINKS TO app_reader;
GRANT SELECT ON SYS.DBA_OBJECTS TO app_reader;
GRANT SELECT ON SYS.DBA_USERS TO app_reader;
GRANT SELECT ON SYS.DBA_HOST_ACES TO app_reader;
GRANT SELECT ON SYS.DBA_LIBRARIES TO app_reader;
```

`SELECT_CATALOG_ROLE` is broader: it lets the user, and so the agents, read every schema's
entries in the dictionary. The user must be a local user of its pluggable database, not a
common user (`C##…`).

## What the database must not have

A read-only user cannot write, but code owned by a writable user can write for it. Each of
these is such a way, and the database must have none:

- **No database link**, public or private. A link opens a session of its own as the link's
  user, who is not read-only. A writable user's code reaches that user's own private link even
  when the read-only session cannot see it, so every link counts. A database that uses links is
  not offered.
- **No Java outside Oracle's own schemas.** A writable user's Java can open a connection back
  into the database and commit.
- **No network access entry (`connect` host ACE) for a user outside Oracle's own schemas.**
  Without one, no code can reach a service (`UTL_HTTP`, `UTL_TCP`) that writes back.
- **No library outside Oracle's own schemas.** An external procedure needs one.

## What SpelaionDB checks

Every time a session opens, after a reconnect too, SpelaionDB asks the database whether the
user is read-only (the dictionary's answer, and a `ROLLBACK` it must refuse) and whether any of
the above exists. Before each agent's read it asks again about links, Java, network entries and
libraries, because a writable user can create one at any time.

If an answer is not the right one, the session does not open, or the agent's read is refused,
and the message says which answer it was. **Test connection** shows the same check and what to
ask the DBA. It counts links and the rest, and never lists their names.

- A user made read-only, or writable again, while the app is connected: the session keeps what
  the user was when it connected. Reconnect to check again.
- A link (or Java, a network entry, a library) created later stops agents' reads at their next
  read.
- **Agents never write on Oracle**, whatever the connection allows.

For the agent side, see [For AI agents (MCP)](mcp.md).
