# Settings

The gear button at the bottom of the activity bar (or **Ctrl+,**) opens **Settings**, a dialog
over your tabs.
Changes apply at once, are kept on this computer, and apply to every folder you open.

| Category | What it holds |
| --- | --- |
| **Appearance** | Light, dark or the system theme; the interface size; how the result grid shows rows, NULLs and booleans; how dates, numbers and binary values are shown. |
| **Language** | English, Spanish or the system language. Messages from databases and SSH servers are shown as they arrive. When a server cannot be reached, SpelaionDB says why in your language, with its address, and then your system's own message. When it is the end of a tunnel that cannot reach the database, see [When the tunnel opens but the database is not reached](connections-tunnels.md#when-the-tunnel-opens-but-the-database-is-not-reached). |
| **Explorer** | Showing system objects, the order of names, [server-side filters](explorer-filters.md) and how many [recent connections](explorer.md#recent-connections) are listed. |
| **Connections** | The pattern that names new connections, and moving your personal connections to another computer. |
| **Connection types** | Production and your own types: their badge and the [confirmations](editor-confirmations.md) and [approvals](mcp-approving-writes.md) they ask for. |
| **Masking** | Columns whose values are masked everywhere. |
| **History** | Opens the [query history](saved-queries-and-history.md). |
| **Network** | Your [network profiles](connections-tunnels.md) and the local ports tunnels use. |
| **Updates** | The version you have, a link to this documentation, checking for a new version at startup, and reporting a problem. |
| **Plugins** | The engines you installed, and plugins you added from a file. |
| **Scripts** | What a failed statement does in a transaction, and a notification when a long run ends. |
| **Editor** | Font, size, tabs, line numbers, wrapping, SQL formatting, and reconnecting restored tabs at startup. |
| **Snippets** | Your own editor snippets, and the built-in ones. |
| **Map** | The tile server behind maps of geometry values. |
| **Keyboard shortcuts** | Changing the keys of every command. |
| **Export and import** | Moving your settings to another computer. |
| **Logs** | The app's log, to read or export. It names your connections and servers: to report a problem in public, use **Copy diagnostic info** in **Updates**, which hides them. |

## Automatic updates

The app checks for a new version when it starts and shows a notice; nothing is downloaded until
you choose **Install and restart**. **Release notes…** shows what changed first.

Installing closes the app and starts it again. If a transaction is open, a query is running, or
row changes or a diagram were not saved, SpelaionDB asks first, as it does when you quit.
**Cancel** installs nothing, and you can install the update later.

It also asks, when you quit or install an update, if an export, an import, a copy of a table, a
backup, a restore, an SQL file, a saved task or a change to a database (a new table or a change to
its structure, for example) is still running. Going on stops it, and a file or a table may be left
half done. **Cancel** lets it finish.

It asks only about what runs in the app. On Windows, installing an update also closes the
`spelaiondb` command line without asking: a [scheduled task](tasks.md#running-tasks-on-a-schedule)
that is running stops halfway, and an AI agent loses its connection until it starts it again.

On macOS, ⌘Q and **Quit SpelaionDB** in the menu ask the same as closing the window. **Quit** in the
Dock and turning the computer off do not ask: close SpelaionDB first if you have work to keep. If
SpelaionDB does not respond to ⌘Q, use **Quit** in the Dock.

If the open tabs cannot be saved, for example because the disk is full, SpelaionDB also asks before
it quits, installs an update or closes a folder, and names the tabs whose SQL is not in a file.
Choose **Cancel** and save each one to a file to keep it. It also asks when a notebook's latest
changes cannot be saved, and says which cell to correct.

If the tabs of the last time cannot be read when SpelaionDB starts, it tells you why. **Try again**
reads them once more. **Go on without them** leaves them as they are for the next start, and new
tabs are not saved until then. **Discard them** deletes them, and new tabs are saved in their place.

If another SpelaionDB is open, with another personal folder, nothing is installed until you close
it: the update would close it, and what it had not saved would be lost.
