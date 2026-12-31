# Saved queries and query history

## Saved queries

In a query tab that is not a file, **Ctrl+S** (or **Save** in the editor toolbar) saves its SQL
under a name, with its connection; saving again under the same name replaces it.

**Saved queries** in the activity bar lists them, with a search box. **Open** puts one in a new
tab without connecting or running it. They are kept on this computer, each with the folder of its
connection, or as **personal**. With several folders open you see the queries of all of them;
those of a folder you close come back when you open it again.

To group them, press **New folder…**, name it and choose in **Save in** the open folder whose
queries it is for, or **Personal**. Then **Organize** on a query moves it into a folder or
deletes it: it offers only the folders for queries kept in the same place. **Folder**, next to the
search box, shows the queries of one of them.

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
