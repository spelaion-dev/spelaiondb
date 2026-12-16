# Tabs and `.sql` files

## Work with tabs

Right-click a tab (or press Shift+F10 on it) to rename, duplicate, pin or close it, or to close
the others, the ones to its right or all of them.

- Double-click a tab to rename it, drag it to reorder, and middle-click it to close it.
- A spinner on the tab shows that its query is running.
- Closing tabs asks once, listing every tab whose transaction the server would roll back and
  every tab whose running query would be cancelled.
- Pinned tabs sort first and stay open when you close the others, the ones to the right or all.
  Their × becomes an unpin button so a stray click never closes one, but closing that tab
  itself (Ctrl+W or **Close** in its menu) does.
- A reopened tab brings back its SQL, connection and name, never its results or session: it
  starts disconnected and runs nothing until you do.

All the shortcuts are in [Keyboard shortcuts](editor-shortcuts.md).

## Open and save `.sql` files

**Ctrl+O** (or the folder button next to **+**) opens a `.sql` file in a tab named after it; the
same button lists the recent files.

- **Ctrl+S** saves it, keeping its encoding (UTF-8 with or without a BOM, UTF-16, Windows-1252)
  and its line endings. **Ctrl+Shift+S** saves any tab as a file.
- A ● on the tab marks unsaved changes, and closing it asks to save them.
- If the file changed on disk since it was opened (a `git pull`, another editor), saving asks
  before overwriting it.
- Files are written whole or not at all (a temporary file, then a rename).

## Tabs that survive a restart

Open tabs, consoles and files alike, come back after a restart or a crash (losing at most the
last second of typing), with their text, name and connection, and unsaved changes still
unsaved.

- They come back **disconnected** and never with their results: nothing runs on its own.
- A tab whose connection was deleted keeps its text and says so.
- Each folder keeps its own tabs.
- **Settings → Editor → Reconnect the last connections at startup** connects the restored tabs
  (it may ask for a password), and still runs nothing.
