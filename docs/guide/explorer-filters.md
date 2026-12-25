# Filtering what the explorer shows

Filters hide schemas, objects or columns you do not need. They change only what the explorer
shows, not autocompletion.

## Set a filter

- Right-click a connection and choose **Configure filters…**: its schemas, its objects and its
  columns, each with a filter of its own, in one window.
- Right-click a folder of objects such as **Tables**, or a table's **Columns**, and choose
  **Configure filter…** to set only that one.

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

## Where filters are kept

Filters are personal: they are kept on this computer, not in the connection's file. They are
applied on the server, so one with thousands of tables sends only what passes them
(**Settings → Explorer → Use server-side filters** turns that off).
