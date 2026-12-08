# ADR-106: The tab strip is a panel, and an idle workspace draws no borders

- **Status:** Accepted
- **Date:** 2026-12-08 (Paco asked for these after using the compact workspace)
- **Amends:** ADR-099, point 2 (nothing but the editor and the results becomes a panel) and
  point 7 (a status dot on every connection); ADR-100, point 3 (the welcome screen is a `--line`
  panel)

## Context
Using ADR-099's workspace showed four places that did not hold together:
- every connection carried a dot, a muted ring on those not connected, so the explorer was full
  of marks that said nothing had happened;
- the tab strip was a flat bar above rounded panels, and a stub of a vertical line beside it
  stopped partway down the window;
- with nothing open, the welcome panel's bottom border ended some 20px below the explorer's
  count line, two lines that never meet;
- Add connection and the arrow that holds Import connections looked like two buttons.

## Decision
1. **Only a connected connection has a dot.** The green dot on the logo appears while the
   connection is connected; otherwise there is none. A tab follows the same rule (it keeps its
   amber dot while connecting). The state is still said in words (the logo's name, the tooltip,
   the tab's connection row), and a dot that is or is not there does not rely on color.
2. **The tab strip is a panel** while a tab is open: a 1px `--line` border, `--radius-panel` and
   6px around it, as the panels under it. The line beside the side panel is removed: the change
   of surface separates them.
3. **An idle workspace draws no borders.** With no tab open, the tab strip has no border or
   surface (it keeps its size) and the welcome screen is its centered column straight on the
   window, with no panel. The recent lists keep their own border.
4. **A split button is one control:** its two parts touch, divided by a hairline.
5. **What sits among the panels matches them.** History and saved queries are a panel with the
   same border, corners and gap; a query tab's connection row has no surface or line of its own.

## Alternatives
- **Keep the welcome panel and line its bottom up with the explorer's count.** It ties two
  unrelated regions to one height, which breaks as soon as either one changes.
- **One + button that opens a menu with Add and Import.** It adds a click to the most frequent
  action of the explorer.

## Revisit if
Without a mark, users cannot tell at a glance which connections are open, or the side panel and
the workspace read as one surface in either theme.
