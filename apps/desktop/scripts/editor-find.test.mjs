import assert from "node:assert/strict";
import { test } from "node:test";
import { EditorState } from "@codemirror/state";
import { SearchQuery } from "@codemirror/search";
import { findMatches, matchNumber } from "../src/editorFind.ts";

const state = EditorState.create({ doc: "select id from orders;\nselect ID from orders_old;" });
const find = (spec, limit) => findMatches(state, new SearchQuery(spec), limit);

test("matches follow the case, whole word and regular expression options", () => {
  assert.equal(find({ search: "id" }).ranges.length, 2);
  assert.equal(find({ search: "id", caseSensitive: true }).ranges.length, 1);
  assert.equal(find({ search: "orders" }).ranges.length, 2);
  assert.equal(find({ search: "orders", wholeWord: true }).ranges.length, 1);
  assert.equal(find({ search: "orders\\w*;", regexp: true }).ranges.length, 2);
});

test("no text, an invalid expression and empty matches count as none", () => {
  assert.equal(find({ search: "" }).ranges.length, 0);
  assert.equal(find({ search: "(", regexp: true }).ranges.length, 0);
  assert.equal(find({ search: "z*", regexp: true }).ranges.length, 0);
});

test("counting stops at the limit and says there are more", () => {
  assert.deepEqual([find({ search: "e" }, 3).ranges.length, find({ search: "e" }, 3).more], [3, true]);
  assert.equal(find({ search: "id" }, 2).more, false);
});

test("the selected match has its number; any other selection has none", () => {
  const matches = find({ search: "orders" });
  const [first, second] = matches.ranges;
  assert.equal(matchNumber(matches, first.from, first.to), 1);
  assert.equal(matchNumber(matches, second.from, second.to), 2);
  assert.equal(matchNumber(matches, second.from, second.to - 1), 0);
  assert.equal(matchNumber(matches, 0, 0), 0);
});
