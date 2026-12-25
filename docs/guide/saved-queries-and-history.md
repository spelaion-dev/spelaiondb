# Saved queries and query history

## Saved queries

In a query tab that is not a file, **Ctrl+S** (or **Save** in the editor toolbar) saves its SQL
under a name, with its connection; saving again under the same name replaces it.

**Saved queries** in the activity bar lists them, with a search box. **Open** puts one in a new
tab without connecting or running it, and **Delete** asks for a second click. They are kept on
this computer, per repository.

## Query history

**Query history** in the activity bar lists every statement you ran, with its connection, start
time, duration, rows and error, and searches it by SQL or connection. Opening one puts it in a
new, disconnected tab: it never runs it.

History is kept on this computer, outside the repository, and survives restarts.

**Save query history**, in the **Options** tab of a connection's form (right-click the connection
and choose **Edit…**), turns recording off for that connection. Turn it off before running SQL
that holds passwords or other secrets, which history keeps as written. Turning it off does not
erase what was already recorded.

What AI agents run is recorded apart, in their [activity log](mcp-activity.md).
