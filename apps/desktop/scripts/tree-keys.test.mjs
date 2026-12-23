import assert from "node:assert/strict";
import { test } from "node:test";
import { rowAtPath, treeMove, treePath } from "../src/treeKeys.ts";

/** Rows as the page gives them: [level, name]. */
const tree = (...rows) =>
  rows.map(([level, name]) => ({
    name,
    title: "",
    dataset: {},
    getAttribute: (attribute) => (attribute === "aria-level" ? String(level) : attribute === "aria-label" ? name : null),
  }));
const shop = tree([1, "Shop"], [2, "main"], [3, "Tables"], [4, "customer"], [4, "orders"], [3, "Views"], [1, "docker"], [2, "Postgres"]);
const at = (rows, name) => rows.findIndex((row) => row.name === name);
const move = (from, key) => {
  const next = treeMove(shop, at(shop, from), key);
  return next === null ? null : shop[next].name;
};

test("the arrows, Home and End go from row to row and stop at the ends", () => {
  assert.equal(move("Tables", "ArrowDown"), "customer");
  assert.equal(move("customer", "ArrowUp"), "Tables");
  assert.equal(move("Shop", "ArrowUp"), "Shop");
  assert.equal(move("Postgres", "ArrowDown"), "Postgres");
  assert.equal(move("orders", "Home"), "Shop");
  assert.equal(move("orders", "End"), "Postgres");
});

test("Right goes to the first row inside, Left to the row it is in", () => {
  assert.equal(move("Tables", "ArrowRight"), "customer");
  assert.equal(move("customer", "ArrowRight"), "customer", "the next row is beside it, not inside");
  assert.equal(move("orders", "ArrowRight"), "orders");
  assert.equal(move("orders", "ArrowLeft"), "Tables");
  assert.equal(move("Views", "ArrowLeft"), "main");
  assert.equal(move("docker", "ArrowLeft"), "docker");
});

test("the other keys are not the tree's", () => {
  for (const key of ["Enter", "F2", "Tab", "a"]) assert.equal(move("orders", key), null, key);
});

test("a row is found again in a tree drawn anew, or the closest one it was in", () => {
  const path = treePath(shop, at(shop, "orders"));
  assert.equal(path.length, 4);
  const again = tree([1, "New"], [1, "Shop"], [2, "main"], [3, "Tables"], [4, "a"], [4, "orders"]);
  assert.equal(rowAtPath(again, path).name, "orders");
  assert.equal(rowAtPath(again.slice(0, 5), path).name, "Tables");
  assert.equal(rowAtPath(tree([1, "New"], [1, "Shop"]), path).name, "Shop");
  // The same name in another connection is another row.
  assert.equal(rowAtPath(tree([1, "Other"], [2, "main"], [3, "Tables"], [4, "orders"]), path).name, "Other");
  assert.equal(rowAtPath([], path), null);
  assert.equal(rowAtPath(shop, []).name, "Shop");
});
