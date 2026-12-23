// Which actions of the SQL editor's column fit in its height (src/editorColumn.ts), run by
// `npm run build` with `node --test`.
import assert from "node:assert/strict";
import test from "node:test";
import { entriesThatFit } from "../src/editorColumn.ts";

// Run, run script, run options, explain, the menu, a divider, format, save and save as.
const heights = [32, 32, 32, 32, 32, 5, 32, 32, 32];
const all = heights.reduce((sum, height) => sum + height, 0) + 2 * (heights.length - 1);
const fit = (available) => entriesThatFit(available, heights, 2, 32);

test("everything is drawn, with no More button, when there is room", () => {
  assert.equal(fit(all), heights.length);
  assert.equal(fit(1000), heights.length);
});

test("one pixel short, the room of the More button is taken too", () => {
  // Without More the last one would not fit; with it, Save as and Save go into the menu.
  assert.equal(fit(all - 1), heights.length - 2);
});

test("the first action is always drawn, whatever the height", () => {
  assert.equal(fit(0), 1);
  assert.equal(fit(40), 1);
  assert.equal(fit(32 + 34 + 34), 2);
});

test("an empty column has nothing to draw", () => {
  assert.equal(entriesThatFit(0, [], 2, 32), 0);
});
