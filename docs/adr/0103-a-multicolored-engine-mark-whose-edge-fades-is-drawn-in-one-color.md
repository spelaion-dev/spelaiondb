# ADR-103: A multicolored engine mark whose edge fades is drawn in one color

- **Status:** Accepted
- **Date:** 2026-12-07 (decided in SDB-596 from a contrast check of the three multicolored files
  against both themes' tokens)
- **Supersedes:** ADR-099, point 6, only where it says that multicolored logos keep their colors
  in both themes; its rule for one-color marks stays as it is
- **Builds on:** ADR-099 (compact panels and engine marks that follow the theme), ADR-062
  (shared design tokens), SDB-363 (licensed engine marks, `assets/engines/README.md`)
- **Decides:** SDB-596

## Context
ADR-099 draws a one-color engine mark in its brand color, or in the first 5% step toward black
(light theme) or white (dark theme) that reaches 3:1 on every surface a mark is drawn on:
`--sidebar`, `--panel`, `--bg`, `--accent-soft` over `--sidebar` and over `--panel`, and
`--hover` over `--sidebar`. It keeps the three multicolored marks (`colored` in `marks.json`:
Devicon's PostgreSQL, SQL Server and Firebird `-original` files) as their files are, in both
themes. SDB-578 found that some of them lose parts on the dark surfaces.

Each color of the three files (each stop of a gradient) was checked against those six surfaces
in both themes (lowest and highest ratio over the six):

| Mark | Part | Color | Dark | Light |
|---|---|---|---|---|
| PostgreSQL | outer outline (no fill, so black) | `#000000` | 1.19–1.84 | 15.09–21 |
| PostgreSQL | body | `#336791` | 1.90–2.92 | 4.32–6.02 |
| PostgreSQL | rim and lines, inside the outline | `#ffffff` | 11.41–17.60 | 1.00–1.39 |
| SQL Server | grey cylinder, gradient stops | `#909ca9` `#ededee` `#939fab` `#dcdee1` | 4.08–15.04 | 1.02–2.79 |
| SQL Server | red ribbon, gradient stops | `#ee352c` `#a91d22` | 1.57–4.34 | 2.91–7.28 |
| Firebird | disk and lettering | `#111111` | 1.07–1.65 | 13.57–18.88 |
| Firebird | flame ring, gradient stops | `#f40a0b` `#f5e710` | 2.66–13.68 | 1.03–4.29 |

What decides whether a mark can be recognized is its edge, the parts that meet the surface; a
part inside the mark is seen against the mark's other parts (PostgreSQL's white rim lies on its
black outline and blue body). By its edge:

- **PostgreSQL** keeps its silhouette in the light theme (the black outline) and loses it in the
  dark one: the outline is black and the body under 3:1, so only the white rim inside is left.
- **SQL Server** fails in both: in the dark theme its dark red stop (1.57:1), in the light one its
  grey cylinder (1.02–2.79:1), which a screenshot shows nearly gone on `--panel`.
- **Firebird** fails in both: in the dark theme its disk and lettering (1.07:1) merge with the
  surface, in the light one the yellow top of its ring (1.03:1) does.

The light theme's failures were not in SDB-578's report; the same check finds them, so the rule
below covers both themes.

The marks' sources limit the answers. `assets/engines/README.md` keeps every file byte for byte
as its package ships it, under its licence, and vendors' trademark guidelines (Microsoft's among
them) do not allow altering a logo's colors or drawing. Devicon 2.18.0, the same package and
licence (MIT), ships a one-color `plain` version of all three (`postgresql-plain.svg`,
`microsoftsqlserver-plain.svg`, `firebird-plain.svg`), with a brand `color` in its `devicon.json`:
`#336791`, `#ee352c` and `#f4790e`. Devicon's MySQL, Oracle and YugabyteDB marks are already
drawn that way, as tints.

## Decision
1. **A multicolored mark is drawn as its file in a theme only if its edge reaches 3:1 there.**
   Every color on the mark's edge (every stop of a gradient that reaches it) must reach 3:1 on
   each of ADR-099's six mark surfaces of that theme. The edge colors are written down with the
   mark in `marks.json`, since they cannot be told from the file without drawing it, and
   `scripts/contrast.test.mjs` checks them as it checks the tints.
2. **Otherwise, in that theme, it is its source's one-color version, drawn as a tint.** The
   file is the same package's one-color version at the same version (Devicon's `-plain`), added
   byte for byte to `assets/engines/` and its README with its source and licence. It is drawn
   as ADR-099 draws one-color marks: its shape as a mask, painted in its brand color (Devicon's
   `color`) or the first 5% step toward black or white that reaches 3:1, per theme. Its tint
   values follow ADR-099's rule and test.
3. **Applied to today's three marks:**
   - PostgreSQL: its `-original` file in the light theme; `postgresql-plain.svg` in the dark
     theme, brand `#336791`, which the rule gives as `#668dad`.
   - SQL Server: `microsoftsqlserver-plain.svg` in both themes, brand `#ee352c`: `#e2322a` light,
     `#f04941` dark. Its `-original` file is no longer shown and leaves the folder.
   - Firebird: `firebird-plain.svg` in both themes, brand `#f4790e`: `#b75b0b` light, `#f4790e`
     dark. Its `-original` file leaves the folder too.
   These values are what the rule gives with today's tokens; the test, not this record, keeps
   them current.
4. **No mark gets a backing chip, and no file is edited.** A mark is never set on a plate of its
   own, and no file is recolored or redrawn, in either theme.
5. **A new multicolored mark** follows the same rule: its edge colors are checked when it is
   added, and where they fail, its source's one-color version is used in that theme. A mark
   whose source has no one-color version and whose edge fails is not added; the engine shows the
   interface's database icon, as an engine without a mark does.
6. **The guidelines change with the code.** As ADR-099, point 9, says, `docs/ui-guidelines.md`
   ("A multicolored logo … is drawn as its file is, in both themes"), the engine marks' README
   and the agent map change in the pull request that implements this.

## Alternatives
- **A light backing chip in the dark theme.** It keeps the files' colors, and white is the
  backing most brand guidelines allow. But a light plate is the brightest thing in a dark
  explorer, it makes three marks look unlike the other thirty-six, at 18px it shrinks the mark
  inside it, it needs a token of its own in both themes, and it does nothing for SQL Server's and
  Firebird's light-theme failures.
- **A dark-theme variant of each file.** Recoloring PostgreSQL's outline or Firebird's lettering
  would keep the marks multicolored, but it breaks the README's byte-for-byte rule and alters
  vendors' logos, which their trademark guidelines forbid; the variant would also have no source
  to be checked against.
- **Every multicolored mark as one color, in both themes.** Simpler, with one list fewer in
  `marks.json`, but it drops PostgreSQL's full-color mark in the light theme, where it reads well.
- **Keep the files as they are (ADR-099).** The marks are decorative (the engine's name is always
  next to them), but a mark that cannot be recognized does not do the job it is drawn for, and
  ADR-099 already holds one-color marks to 3:1.

## Revisit if
Devicon or Simple Icons ships a dark-theme version of a mark, a vendor's guidelines ask for its
multicolored logo in a context where the one-color one is shown, or people stop recognizing an
engine by its one-color mark.
