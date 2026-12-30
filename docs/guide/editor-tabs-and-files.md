# Tabs and `.sql` files

## Work with tabs

Right-click a tab (or press Shift+F10 on it) to rename, duplicate, pin or close it, or to close
the others, the ones to its right or all of them.

- Double-click a tab (or press **F2** on it) to rename it, drag it to reorder, and middle-click it
  to close it.
- **Ctrl+Tab** switches to a recently used tab: keep Ctrl down, press Tab to move, release to
  switch.
- A spinner on the tab shows that its query is running.
- Closing tabs asks once, listing every tab whose transaction the server would roll back and
  every tab whose running query would be cancelled.
- Pinned tabs sort first and stay open when you close the others, the ones to the right or all.
  Their × becomes an unpin button so a stray click never closes one, but closing that tab
  itself (Ctrl+W or **Close** in its menu) does.
- A reopened tab (**Ctrl+Shift+T**) brings back its SQL, connection and name, never its results:
  it starts disconnected.

## Open and save `.sql` files

**Ctrl+O** (or the folder button next to **+**) opens a `.sql` file in a tab named after it; the
same button lists the recent files.

- **Ctrl+S** saves the file, keeping its encoding and line endings. In a tab that is not a file,
  Ctrl+S saves the query under a name instead (see
  [Saved queries](saved-queries-and-history.md)); **Ctrl+Shift+S** saves it as a file.
- A ● on the tab marks unsaved changes, and closing it asks to save them.
- If the file changed on disk since it was opened (a `git pull`, another editor), saving asks
  before overwriting it.

## Tabs that survive a restart

Open tabs come back after a restart or a crash, with their text, name and connection, and
unsaved changes still unsaved. They come back **disconnected** and without their results:
nothing runs on its own. **Settings → Editor → Reconnect the last connections at startup**
connects them again, and still runs nothing.

If a tab's file is on a disk that does not answer, such as a network drive that is off, all the tabs
come back after 10 seconds, that one with the text it had, as unsaved, and it says so.

You can write while the tabs are still coming back, or while a folder opens or closes. If you quit or
install an update then, SpelaionDB saves what you wrote first, and so it does with the tabs of a
folder that is closing before they leave the screen. If it cannot within 5 seconds, it asks, and names
the tabs that you would lose.

If the window has to load again while SpelaionDB stays open, its tabs come back the same way. A
notice at the top says that its connections were closed, and names the ones that had a
transaction open: the server rolls back what was not committed. A connection's own window starts
with a new query, as when it opens.
