# ADR-105: Oracle shows the database icon, because its mark cannot be read small

- **Status:** Accepted
- **Date:** 2026-12-07 (Paco chose this after SDB-597 found no compact Oracle or MySQL mark in
  either allowed source)
- **Amends:** ADR-099, point 6, only where it lists Devicon's Oracle file among the one-color
  marks drawn as a tint; its rule for one-color and multicolored marks stays as it is
- **Builds on:** ADR-099 (compact panels and engine marks that follow the theme), SDB-363
  (licensed engine marks, `assets/engines/README.md`)
- **Decides:** SDB-597

## Context
An engine's mark is drawn by `EngineIcon` at 18px in the explorer, the object bar, the process
monitor and the connection import, and at 25px on the "add connection" picker's cards. ADR-099 draws a one-color mark as a tint that
reaches 3:1 on every mark surface; contrast is not the problem here, size is.

- **Oracle**'s mark is Devicon 2.18.0's `oracle-original.svg`: the word "ORACLE", a wide
  wordmark. Fitted into 18px its letters are about 2px tall, a red line that cannot be read in
  either theme. Devicon has no other Oracle file (no `-plain` icon, no symbol), and Simple
  Icons 16.36.0 has no Oracle mark at all.
- **MySQL**'s mark is Devicon's `mysql-original.svg`, the dolphin. At 18px its strokes are thin,
  but its outline still reads as MySQL's. Simple Icons has no MySQL mark either.

`assets/engines/README.md` allows only those two sources, byte for byte, never a vendor's site,
and no file is redrawn or cropped (a crop of a wordmark is an altered logo). An engine without
a usable mark already has an answer: the interface's own database icon (Lucide's, through
`Icon`), as Databend, Dremio or Harper show.

## Decision
1. **Oracle shows the interface's database icon.** It moves from `marks` and `tints` to
   `without` in `marks.json`, with `shows: "database"` and the reason, as an engine with no mark
   does. `oracle.svg` leaves `assets/engines/` and its README, since nothing else draws it; the
   Devicon licence stays for the other Devicon files.
2. **MySQL keeps its dolphin**, drawn as ADR-099 draws one-color marks.
3. **A mark that cannot be read at 18px is treated as no mark.** An engine whose only licensed
   mark is a wordmark or another shape that does not survive the explorer's size shows the
   database icon, as point 1 does, and its reason in `without` says so. ADR-103's rule for a
   multicolored mark whose edge fades, where it applies, is unchanged: this point is about size,
   not color.
4. **The list of engines without a mark grows by one.** `scripts/engine-marks.test.mjs` caps it;
   the cap rises to 17 with Oracle, and the test checks that Oracle is in `without` and that every
   file of the folder is shown by some engine.
5. **When a source ships a compact Oracle mark** (a symbol, or a wordmark that reads at 18px),
   it is added as any new mark is, and Oracle returns to `marks`.

## Alternatives
- **Keep the wordmark.** It is Oracle's own logo, but at 18px it is a red smear: a mark that
  cannot be recognized does not do the job it is drawn for, and the engine's name is always next
  to it.
- **Crop or redraw the wordmark (an "O").** It breaks the README's byte-for-byte rule and alters
  a vendor's logo, which trademark guidelines forbid; the result would have no source to be
  checked against.
- **A mark from Oracle's site.** The README allows only Simple Icons and Devicon, whose licences
  are known.
- **The database icon for MySQL too.** Its dolphin is thin but recognisable, and MySQL is one of
  the most used engines: losing its mark costs more than its thin strokes do.

## Revisit if
Simple Icons or Devicon ships a compact Oracle mark, the explorer's mark size changes, or people
stop recognizing MySQL's dolphin at 18px.
