# ADR-117: New schemas and databases come from a form, run as shown and recorded in the history

- **Status:** Accepted
- **Date:** 2026-12-16
- **Builds on:** ADR-026 (the explorer's object actions), ADR-047 (structure editing with forms),
  ADR-053 (read-only connections refuse writes), ADR-029 (connection types and their safeguards)
- **Amends:** ADR-026, point 2, for schemas

## Context
ADR-026, point 2, made "New schema" open a `CREATE SCHEMA` or `CREATE DATABASE` template in a new
tab, where the user renames it and runs it. On MySQL and MariaDB a database has a character set
and a collation, and the template leaves them out: the user has to know the server's names and
type them. DBeaver's "Create database" asks for them in a dialog, from the server's own lists,
with the server's defaults chosen. PostgreSQL's schema has an owner, chosen the same way among
the server's roles. ADR-047 already replaced ADR-026's template for tables with a form whose
script the core writes and runs only as shown.

## Decision
1. **"New schema" opens a form where the engine has one** (`objects/new_schema.rs`). The core
   says which (`ObjectActions::new_schema`): a database on MySQL and MariaDB (name, character set,
   collation), a schema on PostgreSQL (name, owner). The menu names it "New database…" or "New
   schema…". Every other engine keeps ADR-026's template ("New schema", opened in the editor):
   SQL Server (whose `CREATE SCHEMA` must be alone in its batch and whose owner is a database
   principal), DuckDB (a schema has only a name) and the engines of the same families whose
   catalog has no such lists.
2. **The lists are the server's.** The core reads the character sets and collations from
   `information_schema` (`CHARACTER_SETS`; MariaDB's `COLLATION_CHARACTER_SET_APPLICABILITY`,
   whose full names include the `uca1400` collations that serve several character sets, else
   `COLLATIONS`), each character set's default collation (MariaDB's
   `@@character_set_collations` first, where it changes one), the server's defaults
   (`@@character_set_server`, `@@collation_server`), and PostgreSQL's roles from `pg_roles`
   without its own `pg_*` ones. A list the server cannot give is empty and the form asks less:
   it never offers a name of its own.
3. **The core writes the statement and checks the choices.** The form sends what it wants
   (`NewSchema`), never SQL. The core reads the lists again, refuses a character set, collation
   or owner the server did not list (and a collation of another character set), writes the name
   with the engine's quoting and the character set and collation unquoted only when they are
   letters, digits and `_`. A collation alone writes its character set too.
4. **Applied as ADR-047's forms are.** The dialog shows the statement, with "Open in editor" as
   the other way. Create sends the form again with the script it showed: the core writes it again
   and refuses it if it differs, refuses a read-only connection or session (ADR-053) and a
   session with a transaction open, and runs it only once the user confirmed it where the
   connection's type asks (ADR-029: Production confirms data changes). Unlike ADR-047's forms,
   the statement is **recorded in the connection's history**, as a statement the user ran: it is
   one statement the user named and chose, and nothing in it is a secret. The explorer then reads
   the connection's schemas again.

## Consequences
- A database gets the character set and collation the user chose from what the server has; a
  typo or a name of another server cannot reach the statement.
- `tests/object_actions.rs` runs the form on MySQL, MariaDB and PostgreSQL: the server's defaults
  are offered, a choice outside the lists is refused, read-only and Production behave as above,
  the database or schema is created with what was chosen, the explorer lists it and the history
  has it.
- SQL Server and DuckDB keep the template until a card gives them a form of their own.
