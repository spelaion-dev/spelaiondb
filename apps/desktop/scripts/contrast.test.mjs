// Contrast of text, icons and focus outlines on the surfaces they use, in both app themes.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import postcss from "postcss";
import { themeRules } from "./check-ui-tokens.mjs";

const css = readFileSync(resolve(import.meta.dirname, "../src/styles.css"), "utf8");

function tokens(block) {
  return Object.fromEntries(block.nodes
    .filter((node) => node.type === "decl" && node.prop.startsWith("--"))
    .map((decl) => [decl.prop, decl.value]));
}

const [lightBlock, darkBlock] = themeRules(postcss.parse(css));
const light = tokens(lightBlock);
const dark = { ...light, ...tokens(darkBlock) };

function tokenColor(theme, token) {
  const names = new Set();
  while (!names.has(token)) {
    names.add(token);
    const value = theme[token];
    const alias = /^var\(\s*(--[\w-]+)\s*\)$/.exec(value);
    if (alias) token = alias[1];
    else {
      assert.match(value ?? "", /^#(?:[\da-f]{3}|[\da-f]{6})$/i, `${token} defines an opaque color`);
      return value.length === 4 ? value.replace(/[\da-f]/gi, (c) => c + c) : value;
    }
  }
  assert.fail(`Circular color token: ${[...names].join(" → ")} → ${token}`);
}

function luminance(hex) {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a, b) {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

const textPairs = [
  // Secondary text: the explorer's group headers and section labels, the grid's header, panels.
  ["--muted", "--sidebar"],
  ["--muted", "--activity-bg"],
  ["--muted", "--grid-header"],
  ["--muted", "--panel"],
  ["--muted", "--bg"],
  ["--fg", "--sidebar"],
  ["--fg", "--panel"],
  // A hovered result tab on the segmented control's track (ADR-099).
  ["--fg", "--bg"],
  // A table data tab's row edit bar (ADR-100): its buttons and "No pending changes" on the
  // editor's quieter surface.
  ["--fg", "--editor-bg"],
  ["--muted", "--editor-bg"],
  // Values colored by their type in the grid (SDB-385), on its rows and its striped rows.
  ["--value-number", "--grid-bg"],
  ["--value-number", "--grid-stripe"],
  ["--value-date", "--grid-bg"],
  ["--value-date", "--grid-stripe"],
  ["--value-bool", "--grid-bg"],
  ["--value-bool", "--grid-stripe"],
  ["--value-text", "--grid-bg"],
  ["--value-text", "--grid-stripe"],
  ["--value-null", "--grid-bg"],
  ["--value-null", "--grid-stripe"],
  // The connected status (the toolbar) and the connection test's "ok" marks.
  ["--success", "--panel"],
  ["--success", "--bg"],
  // Status chips, alerts and the foreground of solid buttons.
  ...["success", "warning", "danger", "info"].map((name) => [`--${name}-fg`, `--${name}-soft`]),
  ["--accent-text", "--accent"],
  ["--danger-text", "--danger"],
  // Solid connection-type and transaction badges (ADR-029).
  ["--tone-neutral-text", "--tone-neutral"],
  ...["green", "blue", "amber", "red"].map((tone) => ["--tone-text", `--tone-${tone}`]),
];

const iconPairs = [
  // Selected activity button, active tab, and the explorer and test status icons.
  ["--fg", "--activity-bg"],
  ["--accent", "--panel"],
  ["--muted", "--sidebar"],
  ["--success", "--bg"],
];

const focusPairs = ["--bg", "--panel", "--sidebar", "--activity-bg", "--grid-bg"]
  .map((surface) => ["--accent", surface]);

for (const [name, theme] of [["light", light], ["dark", dark]]) {
  for (const [role, pairs, minimum] of [["text", textPairs, 4.5], ["icons", iconPairs, 3], ["focus outlines", focusPairs, 3]]) {
    test(`${role} contrast meets ${minimum}:1 in the ${name} theme`, () => {
      for (const [foreground, surface] of pairs) {
        const fg = tokenColor(theme, foreground);
        const bg = tokenColor(theme, surface);
        const ratio = contrast(fg, bg);
        assert.ok(ratio >= minimum, `${foreground} ${fg} on ${surface} ${bg} is ${ratio.toFixed(2)}:1`);
      }
    });
  }
}

/** A translucent token (`rgba(…)`) laid over an opaque surface, as the grid's canvas draws it. */
function blended(theme, overlay, surface) {
  const value = theme[overlay] ?? "";
  const parts = /^rgba\(\s*(\d+),\s*(\d+),\s*(\d+),\s*(0?\.\d+|1|0)\s*\)$/.exec(value);
  assert.ok(parts, `${overlay} defines a translucent color: ${value}`);
  const [r, g, b, alpha] = parts.slice(1).map(Number);
  const base = tokenColor(theme, surface);
  return "#" + [r, g, b].map((channel, i) => {
    const under = parseInt(base.slice(1 + i * 2, 3 + i * 2), 16);
    return Math.round(under * (1 - alpha) + channel * alpha).toString(16).padStart(2, "0");
  }).join("");
}

// The grid's highlights (SDB-75) over its rows and striped rows: the cell's text, plain or
// colored by its type, stays readable.
const gridHighlights = ["--grid-edited", "--grid-found", "--grid-found-current", "--grid-deleted"];
const gridTexts = ["--grid-text", "--value-number", "--value-date", "--value-bool", "--value-text", "--value-null"];
for (const [name, theme] of [["light", light], ["dark", dark]]) {
  test(`the grid's highlights keep its text at 4.5:1 in the ${name} theme`, () => {
    for (const highlight of gridHighlights) {
      for (const surface of ["--grid-bg", "--grid-stripe"]) {
        const bg = blended(theme, highlight, surface);
        for (const text of gridTexts) {
          const fg = tokenColor(theme, text);
          const ratio = contrast(fg, bg);
          assert.ok(ratio >= 4.5, `${text} ${fg} on ${highlight} over ${surface} (${bg}) is ${ratio.toFixed(2)}:1`);
        }
      }
    }
  });
}

// The soft selection (ADR-099): `--accent-soft` laid over each surface a selected row or item
// sits on (the explorer and side panels, the activity bar, pages and panels, the Settings
// sections). Its text is --fg, and the icons in it (the activity bar's, the explorer's muted
// ones) stay at 3:1.
const selectionSurfaces = ["--sidebar", "--activity-bg", "--panel", "--bg"];
for (const [name, theme] of [["light", light], ["dark", dark]]) {
  test(`the soft selection keeps its text at 4.5:1 and its icons at 3:1 in the ${name} theme`, () => {
    for (const surface of selectionSurfaces) {
      const bg = blended(theme, "--accent-soft", surface);
      for (const [foreground, minimum] of [["--fg", 4.5], ["--muted", 3]]) {
        const fg = tokenColor(theme, foreground);
        const ratio = contrast(fg, bg);
        assert.ok(ratio >= minimum, `${foreground} ${fg} on --accent-soft over ${surface} (${bg}) is ${ratio.toFixed(2)}:1`);
      }
    }
  });
}

// The neutral tint under the pointer (`--hover`, SDB-738): the muted text of what it covers (a
// folder of the explorer, a menu item's shortcut) stays --muted, so the tint itself keeps it at
// 4.5:1 on the panels and pages. The activity bar has icons only.
for (const [name, theme] of [["light", light], ["dark", dark]]) {
  test(`text under the pointer stays at 4.5:1 in the ${name} theme`, () => {
    for (const surface of ["--sidebar", "--panel", "--bg"]) {
      const bg = blended(theme, "--hover", surface);
      for (const foreground of ["--fg", "--muted"]) {
        const fg = tokenColor(theme, foreground);
        const ratio = contrast(fg, bg);
        assert.ok(ratio >= 4.5, `${foreground} ${fg} on --hover over ${surface} (${bg}) is ${ratio.toFixed(2)}:1`);
      }
    }
  });
}

// On the soft fill --muted falls under 4.5:1 on some surface (as low as 3.64:1), so the details
// of a selected row or item are --fg: one rule names every list whose selected item has some.
test("the details of a selected row or item are --fg on the soft fill", () => {
  let found = null;
  postcss.parse(css).walkRules((rule) => {
    if (rule.selectors.includes(".row.selected .muted")) found = rule;
  });
  assert.ok(found, "the rule of the selected details");
  assert.equal(found.nodes.find((node) => node.prop === "color")?.value, "var(--fg)");
  for (const selector of [
    '.palette-item[aria-selected="true"] .muted',
    '.palette-item[aria-selected="true"] .menu-shortcut',
    '.open-object-results li[aria-selected="true"] .muted',
    ".table-filter-suggestions li.active .muted",
    ".row-field.active .muted",
    ".value-picker-row.selected .muted",
    ".schema-compare-objects button.selected .muted",
    ".plan-table tr.selected .muted",
  ]) assert.ok(found.selectors.includes(selector), selector);
});

// Hover is the neutral tint, never the selection's fill (look.md), so a menu item or a row under
// the pointer is not taken for the chosen one. The one exception is a card of the "add
// connection" picker, whose border turns to the accent too.
test("only the engine cards take the selection's fill under the pointer", () => {
  const hovered = [];
  postcss.parse(css).walkRules((rule) => {
    if (!rule.nodes.some((node) => node.prop === "background" && node.value.includes("var(--accent-soft)"))) return;
    hovered.push(...rule.selectors.filter((selector) => selector.includes(":hover")));
  });
  assert.deepEqual(hovered, [".engine-card:not(:disabled):hover"]);
});

// Every toggle that draws a color on the soft accent fill when it is on (SDB-610: `.active`,
// `[aria-pressed="true"]`, `-on`): one with text needs 4.5:1 on every surface the fill sits on,
// an icon-only one 3:1. The icon-only toggles are named here; any other is read as text, so a
// new text toggle in --accent fails until it uses --fg.
const iconOnlySoftRules = new Set([
  ".sidebar-header .icon-button.active",
  ".editor-actions .editor-action-on",
  ".result-chart-toggle.active",
  ".result-transpose-toggle.active",
]);
const softRules = [];
postcss.parse(css).walkRules((rule) => {
  if (rule.parent?.type === "atrule") return;
  const decls = rule.nodes.filter((node) => node.type === "decl");
  const background = decls.find((decl) => decl.prop === "background")?.value;
  const color = decls.find((decl) => decl.prop === "color")?.value;
  if (background !== "var(--accent-soft)" || color === undefined) return;
  const token = /^var\((--[\w-]+)\)$/.exec(color)?.[1];
  for (const selector of rule.selectors) {
    if (/\.active\b|\[aria-pressed="true"\]|-on\b/.test(selector)) softRules.push({ selector, token: token ?? color });
  }
});
test("the soft accent fill's toggles are found", () => {
  const selectors = softRules.map((rule) => rule.selector);
  for (const selector of [".grid-find-case.active", ...iconOnlySoftRules]) assert.ok(selectors.includes(selector), selector);
});
for (const [name, theme] of [["light", light], ["dark", dark]]) {
  test(`toggles on the soft accent fill keep their text at 4.5:1 and their icons at 3:1 in the ${name} theme`, () => {
    const failures = [];
    for (const { selector, token } of softRules) {
      assert.match(token, /^--[\w-]+$/, `${selector} draws a token, not ${token}`);
      const minimum = iconOnlySoftRules.has(selector) ? 3 : 4.5;
      const fg = tokenColor(theme, token);
      for (const surface of selectionSurfaces) {
        const bg = blended(theme, "--accent-soft", surface);
        const ratio = contrast(fg, bg);
        if (ratio < minimum) failures.push(`${selector}: ${token} ${fg} on --accent-soft over ${surface} (${bg}) is ${ratio.toFixed(2)}:1, under ${minimum}:1`);
      }
    }
    assert.deepEqual(failures, []);
  });
}

// One-color engine marks (ADR-099), drawn in each theme on the explorer (`--sidebar`, its hovered
// row and its selected row's `--accent-soft`), the "add connection" picker's cards (`--panel`
// and their hovered `--accent-soft`), the import preview and the process monitor (`--panel`,
// `--bg`). The rule: the brand color, or the first step of 5% toward black (light theme) or
// white (dark theme) that reaches 3:1 on all of them. marks.json keeps the result, so a
// change of theme tokens fails here with the values to write.
const markSurfaces = (theme) => [
  ["--sidebar", tokenColor(theme, "--sidebar")],
  ["--panel", tokenColor(theme, "--panel")],
  ["--bg", tokenColor(theme, "--bg")],
  ["--accent-soft over --sidebar", blended(theme, "--accent-soft", "--sidebar")],
  ["--accent-soft over --panel", blended(theme, "--accent-soft", "--panel")],
  ["--hover over --sidebar", blended(theme, "--hover", "--sidebar")],
];

/** `hex` moved `share` of the way to `target` (sRGB channels, rounded). */
function mixed(hex, target, share) {
  return "#" + [0, 1, 2].map((i) => {
    const from = parseInt(hex.slice(1 + i * 2, 3 + i * 2), 16);
    return Math.round(from + (target - from) * share).toString(16).padStart(2, "0");
  }).join("");
}

function markColor(brand, surfaces, target) {
  for (let step = 0; step <= 20; step++) {
    const color = mixed(brand.toLowerCase(), target, step / 20);
    if (surfaces.every(([, surface]) => contrast(color, surface) >= 3)) return color;
  }
  assert.fail(`${brand} reaches 3:1 on no step`);
}

const marks = JSON.parse(readFileSync(resolve(import.meta.dirname, "../src/assets/engines/marks.json"), "utf8"));
for (const [name, theme, target] of [["light", light, 0], ["dark", dark, 255]]) {
  test(`one-color engine marks reach 3:1 on their surfaces in the ${name} theme`, () => {
    const surfaces = markSurfaces(theme);
    assert.ok(Object.keys(marks.tints).length > 30);
    for (const [engine, tint] of Object.entries(marks.tints)) {
      const color = tint[name];
      assert.match(color, /^#[\da-f]{6}$/, `${engine}: ${color}`);
      for (const [surfaceName, surface] of surfaces) {
        const ratio = contrast(color, surface);
        assert.ok(ratio >= 3, `${engine} ${color} on ${surfaceName} ${surface} is ${ratio.toFixed(2)}:1`);
      }
      assert.equal(color, markColor(tint.brand, surfaces, target), `${engine}'s ${name} color follows the rule`);
    }
  });
}

// A multicolored mark is drawn as its file only where every color on its edge reaches 3:1 on
// those surfaces (ADR-103); in the other theme some edge color fails and the one-color mark shows.
for (const [name, theme] of [["light", light], ["dark", dark]]) {
  test(`multicolored engine marks are drawn only where their edge reaches 3:1, ${name} theme`, () => {
    for (const [engine, entry] of Object.entries(marks.colored)) {
      const readable = entry.edge.every((color) => markSurfaces(theme).every(([, surface]) => contrast(color, surface) >= 3));
      assert.equal(entry.themes.includes(name), readable, `${engine}: its file ${readable ? "reads" : "fades"} in the ${name} theme`);
    }
  });
}

test("the connected status and the test's ok marks use --success, not a literal green", () => {
  for (const selector of [".status-connected", ".test-result .ok", ".test-log header .ok", ".test-log .step.ok .icon"]) {
    const start = css.indexOf(`\n${selector} {`);
    assert.ok(start >= 0, selector);
    const rule = css.slice(start, css.indexOf("}", start));
    assert.match(rule, /color:\s*var\(--success\)/, `${selector}: ${rule.trim()}`);
  }
});

// A connected connection's dot on its logo (ADR-106; none when it is not connected): green,
// at 3:1 on every surface its row can have in the explorer: the panel, a hovered row and the
// selected row's soft fill.
for (const [name, theme] of [["light", light], ["dark", dark]]) {
  test(`the explorer's connected dot stays at 3:1 on its surfaces in the ${name} theme`, () => {
    const surfaces = [
      ["--sidebar", tokenColor(theme, "--sidebar")],
      ["--hover over --sidebar", blended(theme, "--hover", "--sidebar")],
      ["--accent-soft over --sidebar", blended(theme, "--accent-soft", "--sidebar")],
    ];
    const fg = tokenColor(theme, "--success");
    for (const [surface, bg] of surfaces) {
      const ratio = contrast(fg, bg);
      assert.ok(ratio >= 3, `--success ${fg} on ${surface} (${bg}) is ${ratio.toFixed(2)}:1`);
    }
  });
}

// The focused row of the explorer (SDB-733): the accent ring of the other dense lists, drawn
// inside the row, at 3:1 on each fill the row can have. Without a rule of its own the browser
// drew a 1px near-black outline, 1.13:1 on the dark theme's panel.
test("the explorer's focused row has the accent ring at 3:1 on its surfaces in both themes", () => {
  const ring = declarations(".row:focus-visible");
  assert.equal(ring.outline, "2px solid var(--accent)");
  assert.equal(ring["outline-offset"], "-2px");
  for (const [name, theme] of [["light", light], ["dark", dark]]) {
    for (const [surface, bg] of [
      ["--sidebar", tokenColor(theme, "--sidebar")],
      ["--hover over --sidebar", blended(theme, "--hover", "--sidebar")],
      ["--accent-soft over --sidebar", blended(theme, "--accent-soft", "--sidebar")],
    ]) {
      const ratio = contrast(tokenColor(theme, "--accent"), bg);
      assert.ok(ratio >= 3, `--accent on ${surface} (${bg}) is ${ratio.toFixed(2)}:1 in the ${name} theme`);
    }
  }
});

// Production's icon in the explorer (SDB-735), in any of the tones its type can have.
for (const [name, theme] of [["light", light], ["dark", dark]]) {
  test(`Production's icon stays at 3:1 on the explorer's rows in the ${name} theme`, () => {
    for (const token of ["neutral", "green", "blue", "amber", "red"].map((tone) => `--tone-${tone}-fg`)) {
      for (const [surface, bg] of [
        ["--sidebar", tokenColor(theme, "--sidebar")],
        ["--hover over --sidebar", blended(theme, "--hover", "--sidebar")],
        ["--accent-soft over --sidebar", blended(theme, "--accent-soft", "--sidebar")],
      ]) {
        const ratio = contrast(tokenColor(theme, token), bg);
        assert.ok(ratio >= 3, `${token} on ${surface} is ${ratio.toFixed(2)}:1`);
      }
    }
  });
}

test("the connected dot is drawn from --success, not a literal color", () => {
  const start = css.indexOf("\n.status-dot::after {");
  assert.ok(start >= 0, ".status-dot::after");
  const rule = css.slice(start, css.indexOf("}", start));
  assert.match(rule, /background:\s*var\(--success\)/, rule.trim());
});

/** The declarations of the rule written exactly as `selector`, by property. */
function declarations(selector) {
  const found = {};
  postcss.parse(css).walkRules((rule) => {
    if (rule.selector === selector) for (const decl of rule.nodes.filter((node) => node.type === "decl")) found[decl.prop] = decl.value.trim();
  });
  return found;
}

// A segmented control (the full pages' sections, the MCP activity's views, a dialog's choice,
// the chart's kind, the process monitor's views, the ER diagram's columns, the search's mode;
// SDB-594, SDB-605): the chosen option's text is --fg on --panel, the others --muted on the --bg track,
// and both pairs reach 4.5:1. The MCP page's sections once drew --accent on --accent-soft,
// about 3.6:1 in the light theme.
test("a segmented control's options keep their text at 4.5:1 in both themes", () => {
  const track = declarations(".segment-control");
  const option = declarations(".segment-control .segment");
  const chosen = declarations(".segment-control .segment.active");
  assert.equal(track.background, "var(--bg)");
  assert.equal(option.color, "var(--muted)");
  assert.equal(chosen.background, "var(--panel)");
  assert.equal(chosen.color, "var(--fg)");
  for (const theme of [light, dark]) {
    for (const [foreground, surface] of [["--fg", "--panel"], ["--muted", "--bg"], ["--fg", "--bg"]]) {
      const ratio = contrast(tokenColor(theme, foreground), tokenColor(theme, surface));
      assert.ok(ratio >= 4.5, `${foreground} on ${surface} is ${ratio.toFixed(2)}:1`);
    }
  }
});

// The border of a field says where to type (SDB-739, WCAG 1.4.11): 3:1 on each surface a field
// sits on. The dividers' --line was 1.29:1 there and --line-strong 1.67:1.
test("the fields' border reaches 3:1 on its surfaces in both themes", () => {
  for (const [name, theme] of [["light", light], ["dark", dark]]) {
    for (const surface of ["--panel", "--sidebar", "--bg", "--editor-bg"]) {
      const ratio = contrast(tokenColor(theme, "--line-field"), tokenColor(theme, surface));
      assert.ok(ratio >= 3, `--line-field on ${surface} is ${ratio.toFixed(2)}:1 in the ${name} theme`);
    }
  }
});

test("every kind of field has the fields' border", () => {
  const borders = new Map();
  postcss.parse(css).walkRules((rule) => {
    const border = rule.nodes.findLast((node) => node.prop === "border" || node.prop === "border-color");
    if (border) for (const selector of rule.selectors) borders.set(selector, border.value);
  });
  for (const selector of [
    "select", "textarea", "input:where(:not([type]))",
    'input[type="text"]', 'input[type="password"]', 'input[type="number"]', 'input[type="search"]',
    ".explorer-filter-field", ".tag-input", ".tab-rename", ".editor-find-field", ".table-clause", ".cell-viewer-editor",
    ".connection-form textarea.description", ".connection-form textarea.session-setup", ".new-table-element-fields textarea",
    "textarea.tasks-sql", ".command-palette .palette-input",
  ]) assert.match(borders.get(selector) ?? "none", /var\(--line-field\)$/, selector);
});

// One segmented control (SDB-605): the old bordered `.segmented`, its chosen option --fg on
// --accent-soft and no arrow keys, does not come back beside `.segment-control`.
test("the only segmented control is .segment-control", () => {
  const old = [];
  postcss.parse(css).walkRules((rule) => {
    if (/\.segmented/.test(rule.selector)) old.push(rule.selector);
  });
  assert.deepEqual(old, []);
});

test("no rule of the full pages draws --accent text on the soft fill", () => {
  const offenders = [];
  postcss.parse(css).walkRules((rule) => {
    if (!/\.(?:mcp|tasks|page|segment)-/.test(rule.selector)) return;
    const decls = rule.nodes.filter((node) => node.type === "decl");
    const soft = decls.some((decl) => /^background(?:-color)?$/.test(decl.prop) && decl.value.includes("var(--accent-soft)"));
    const accentText = decls.some((decl) => decl.prop === "color" && decl.value.trim() === "var(--accent)");
    if (soft && accentText) offenders.push(rule.selector);
  });
  assert.deepEqual(offenders, []);
});

// The error box (a query's error, a script's error dialog, a failed notebook cell) is the status
// pair, as the danger banner: --danger-fg on the opaque --danger-soft, so it reads at 4.5:1 on
// every surface it sits on. It once drew --danger on --accent-soft, as low as 3.62:1 (SDB-617).
test("the error box draws its text on the danger pair at 4.5:1 in both themes", () => {
  const box = declarations(".error-box");
  assert.equal(box.color, "var(--danger-fg)");
  assert.equal(box.background, "var(--danger-soft)");
  for (const theme of [light, dark]) {
    const ratio = contrast(tokenColor(theme, "--danger-fg"), tokenColor(theme, "--danger-soft"));
    assert.ok(ratio >= 4.5, `--danger-fg on --danger-soft is ${ratio.toFixed(2)}:1`);
  }
});
