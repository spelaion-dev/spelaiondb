# ADR-116: The name pattern never refills a name the user touched, and a name in use is said while typing

- **Status:** Accepted
- **Date:** 2026-12-16
- **Supersedes:** ADR-030, point 4, the sentence "emptying the field gives it back to the
  pattern"
- **Builds on:** ADR-030 (naming new connections), ADR-075 (the folder a connection is saved in)
- **Decides:** SDB-697

## Context
ADR-030, point 4, lets the add-connection form fill the name from the personal pattern as the
fields change, until the user types a name, and gives the field back to the pattern when it is
emptied. In use that last part works against the user: deleting the whole name to type another
one refills it at once, so the field cannot be cleared. SDB-571 already stopped it for an edited
connection, whose name the pattern never writes; a new connection still did it.

The same form refused a name that another connection already has only on Save, with the
file's "a connection with that identifier already exists", after the rest of the form was
filled in.

## Decision
1. **Once the user has edited the name** (typed, deleted or pasted into it), the pattern never
   writes into that field again for the life of the form, even when the field is left empty.
   The pattern's suggestion is then shown as the field's placeholder, so the user still sees
   it. Until the user touches the field, the pattern fills it as ADR-030 says. The rest of
   ADR-030, point 4, stands: an edited connection and the DBeaver import keep their names, and
   an empty pattern suggests nothing.
2. **A name in use is said while the user types**, under the field, and Save is disabled while
   it is. The core decides, with the rule Save applies (`spelaion-config::connection_name_taken`):
   in the layer and folder the connection is saved in, a name is taken when another
   connection's file is the name's file name (`slug`, so case, accents and punctuation aside)
   or another connection's name has that same file name. The connection being edited never
   collides with itself. The form asks through a debounced command and shows the core's answer;
   React never compares names. Saving checks the same again: a new connection with a name in use
   is refused, and so is an edit that changes the name to one in use (an edit that keeps its
   name is not checked, so a pair of names that already clash can still be edited).

## Alternatives
- **Keep refilling an emptied field, but only after a pause.** Still writes over what the user
  is doing, only later.
- **Compare names in the form**, from the connection list it already has. Quicker to write, but
  the list has every open folder's connections and Save's rule is the core's: the two would
  drift.
- **Refuse only what collides on disk** (the file name), as Save did. Two connections in one
  folder could then read the same in the explorer, which is what the user asked to be warned of.

## Consequences
- A user who empties the name and saves gets Save's "the name cannot be empty", never a name
  they did not choose.
- An edit that renames a connection to a name in use is now refused on Save, where it used to
  write a second connection with that name.
