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

- **No database link**, public or private: a link opens a session as another user, who is not
  read-only. A database that uses links is not offered.
- **No Java outside Oracle's own schemas.** A writable user's Java can open a connection back
  into the database and commit.
- **No network access entry (`connect` host ACE) for a user outside Oracle's own schemas.**
  Without one, no code can reach a service (`UTL_HTTP`, `UTL_TCP`) that writes back.
- **No library outside Oracle's own schemas.** An external procedure needs one.

## What SpelaionDB checks

SpelaionDB checks all of the above every time a session opens, and checks again for links, Java,
network entries and libraries before each agent's read. If a check fails, the session does not
open or the agent's read is refused, and the message says which check failed. **Test
connection** runs the same checks and says what to ask the DBA.

- A user made read-only, or writable again, while the app is connected: reconnect to check again.
- **Agents never write on Oracle**, whatever the connection allows.

For the agent side, see [For AI agents (MCP)](mcp.md).
