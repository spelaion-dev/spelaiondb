import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { dropLoss } from "../src/dropLoss.ts";

const texts = (language) => JSON.parse(readFileSync(new URL(`../src/locales/${language}/shell.json`, import.meta.url), "utf8")).dropFacts.lost;
const relation = (kind) => dropLoss({ kind: "relation", schema: "public", name: "orders", relation: kind });

test("what is lost with each kind of object", () => {
  assert.equal(relation("table"), "rows");
  assert.equal(relation("partitioned_table"), "rows");
  assert.equal(relation("view"), "view");
  assert.equal(relation("materialized_view"), "storedRows");
  assert.equal(relation("foreign_table"), "foreignTable");
  // A kind some engine adds later: never said to lose nothing.
  assert.equal(relation("something_new"), "rows");
  assert.equal(dropLoss({ kind: "schema", name: "public" }), "schema");
  assert.equal(dropLoss({ kind: "column", schema: "public", table: "orders", name: "id" }), "column");
  assert.equal(dropLoss({ kind: "index", schema: "public", table: "orders", name: "i", primary: false }), "index");
  assert.equal(dropLoss({ kind: "foreignKey", schema: "public", table: "orders", name: "f" }), "constraint");
  assert.equal(dropLoss({ kind: "schemaObject", object: { schema: "public", name: "f", kind: "function" } }), "definition");
});

test("each has its text in both languages, and none promises a way back", () => {
  const kinds = ["schema", "rows", "storedRows", "foreignTable", "view", "column", "index", "constraint", "definition", "account"];
  for (const language of ["en", "es"]) assert.deepEqual(Object.keys(texts(language)), kinds, language);
  for (const text of Object.values(texts("en"))) assert.doesNotMatch(text, /undo|restore|recover/i);
});
