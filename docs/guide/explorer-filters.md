# Filtering what the explorer shows

Filters work as in DBeaver. They change only what the explorer shows, not autocompletion.

## Set a filter

- Right-click a connection and choose **Configure schema filter…**.
- Right-click a folder of objects such as **Tables**, or a table's **Columns**, and choose
  **Configure filter…**.
- Open the connection's "⋯" menu and choose **Configure filters…** to reach all three.

Include and exclude patterns are separated by commas:

| Pattern | Matches |
| --- | --- |
| `*` | any run of characters |
| `?` | one character |
| `\` | escapes the next character |

Case is ignored. For example, `tmp_*, *_old` excludes every name that starts with `tmp_` or ends
with `_old` when given as an exclude list.

## Hide or show one name

The right-click menu of a schema, an object or a column also has:

- **Hide**: its name joins the excluded ones;
- **Show only**: it becomes the only included one.

**Ctrl+click** several tables or views and both commands act on all of them.

## Remove a filter

A filtered folder says **filtered**. **Show everything** removes its filter.

## Where filters live

- Filters are personal: they are kept on this computer, not in the connection's file.
- They go into each engine's catalog query, so a server with thousands of schemas or tables
  sends only what passes them.
- **Settings → Explorer → Use server-side filters** can turn that off: every name is then read
  and filtered on this computer, with the same result.
