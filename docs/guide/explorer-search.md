# Searching names and data

The magnifying glass in the activity bar (or **Ctrl+H**) opens **Search**. It has two modes.

## Search names

**Names** finds tables, views, routines and other schema objects, and columns, whose name
contains the text. Case is ignored, and `orders.cust` finds the column by table and name. It
searches every schema the explorer has read, on every connection at once.

- It searches what the explorer has already read, without asking the databases as you type.
  **Include columns** reads the columns once, the first time.
- Click a table, view or column to open its table data tab, or a routine to open its
  definition. **Enter** opens the first match.

## Search data

**Data** looks for a value in the tables you choose on one connection. **Select shown** takes
every table the filter shows.

| Option | Effect |
| --- | --- |
| (default) | Text and UUID columns match when they contain the value. |
| **Match case** | Case-sensitive matching. |
| **Numeric columns** | Numbers equal to the value, when it is a number. |
| **Large text and binary columns** | JSON, XML, `TEXT`…, and the value's bytes in binary ones. |
| Rows per table | At most 100 by default, up to 1,000. |

Dates, booleans and other types are not searched.

A data search only reads, so it also works on read-only connections.

- The panel says which table it is on and how many hits it has found.
- **Cancel search** stops the running statement and the tables after it.
- A search stops at 1,000 hits.
- Click a hit to open its table data tab filtered to that row (by its primary key or, without
  one, by the matching value).

On GreptimeDB only tables are searched. Views, external tables and system tables you choose are
listed as not searched, with the reason. Binary and JSON columns are not searched there, even
with **Large text and binary columns**.

SQLite files on a server have no data search.
