# Layout, app icon and verification

Part of the [Desktop UI guidelines](../ui-guidelines.md).

## Layout, keyboard and language

- Test the normal desktop layout and the configured minimum window size, including open side
  panels and long names. Important controls must remain reachable; wrap or scroll deliberately
  rather than clipping them. Resizable separators need a keyboard equivalent and visible focus.
- Prefer native controls and semantic HTML. Interactive elements need accessible names, a
  logical tab order and keyboard behavior matching their role. Avoid placing interactive
  elements inside other interactive elements.
- Keyboard focus is a 2px `--accent` outline with a 2px offset (inset in dense lists and the tab
  strip) on every focusable element. Never rely on hover alone for status, errors or the only
  way to act.
- Respect reduced motion. Do not use color as the sole indicator of status or risk.
- All UI strings go through the existing English and Spanish translations. Allow for longer
  translations and platform-specific rendering; do not put user-facing strings in CSS.

## App icon

The icon is the first thing anyone sees of the brand, at 16px in a taskbar as often as at
256px in an installer. It is the σ of σπήλαιον (a cave), the letter Spelaion starts with, drawn
as a database: a cylinder of stacked discs whose top disc, a ring with a bar to its right, is
the σ, lit from inside by a caver's lamp. The icon:

- has one bold silhouette that is recognizable at 16px and in a single color (system trays,
  monochrome taskbars);
- uses two brand colors and a neutral, in flat shapes: ink `#17233f` (the interface's accent
  blue, darkened), lamp amber `#f29d1d` and a limestone tile `#f1ece1`. No gradients, no gloss
  and no thin lines that vanish when small;
- keeps the σ whole. A database cylinder alone says "database" generically; the ring, its bar
  and the lamp are what make this one Spelaion's, so no size drops them;
- works as a family: every Spelaion product keeps the σ, its lamp, the tile and the colors, and
  changes one element. The brand's own mark is the σ alone, and SpelaionSSH (ADR-023) cuts its
  bar into the teeth of a key;
- has a single SVG source, `apps/desktop/src-tauri/icons/icon.svg`, from which `npm run icons`
  generates every size with `tauri icon`. Scaled down to 16px and 24px the mark blurs, so
  `icon.ico` carries those two sizes drawn on the pixel grid (`icon-16.svg` and `icon-24.svg`,
  next to the source): change the three together, and check the result on light and dark
  taskbars on Windows, macOS and Linux.

## Verification

For each UI change:

1. Run `npm run build` in `apps/desktop` and focused tests for changed behavior. Add regression
   coverage for new interaction behavior where practical.
2. Inspect the real Tauri app, not just source code, in light and dark themes and at a normal
   and constrained window size. Check relevant empty, loading, error, selected and disabled
   states with representative data. Use isolated test data and configuration. Put
   before-and-after screenshots of both themes in the pull request.
3. Check every color you add or change against its real backgrounds in both themes: 4.5:1 for
   text; 3:1 for icons, focus outlines and any border that alone shows a control's shape or
   state, such as a checkbox's.
4. Exercise keyboard focus, resizing, menus and dialogs, including nested dialogs where
   applicable. Check risky actions and unsaved changes without using a real production database.
5. Run `node e2e/smoke.mjs` after a Tauri build where supported. The current smoke test uses
   Windows/WebView2; report explicitly when it or a platform-specific check could not run.

Visual review and automated tests complement each other. A screenshot does not verify
accessibility, and a passing build or smoke test does not establish visual quality. Exercise
canvas-grid announcements and modal focus with an actual screen reader as well; semantic markup
alone does not demonstrate that the interaction is accessible.

Before committing, check that:

- no color, font size, radius, shadow or z-index is written outside the token blocks;
- each surface has at most one primary button, and no text character stands in for an icon;
- every action shown only on hover is also reachable from the keyboard and a context menu;
- a new action sits where "Where actions live" puts it, and a new shortcut is in the map and
  takes no key a focused area already uses;
- confirmations, errors and long operations read and behave as their sections say;
- every new string exists in English and Spanish;
- both themes were inspected, and anything that could not be checked is reported.
