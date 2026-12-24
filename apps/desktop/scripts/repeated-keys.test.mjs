import assert from "node:assert/strict";
import test from "node:test";
import { repeatedKeys } from "./repeated-keys.mjs";

test("a key given twice in one group is found, with its path", () => {
  assert.deepEqual(repeatedKeys(`{ "privileges": { "database": "Grants in database", "menu": "x", "database": "Database" } }`), ["privileges.database"]);
  assert.deepEqual(repeatedKeys(`{ "a": "1", "a": "2", "b": { "c": { "d": "1", "d": "2" } } }`), ["a", "b.c.d"]);
  // Written in two ways, it is still the same key.
  assert.deepEqual(repeatedKeys(String.raw`{ "a": "1", "\u0061" : "2" }`), ["a"]);
  // A whole group given twice: its first half would be lost.
  assert.deepEqual(repeatedKeys(`{ "a": { "x": "1" }, "a": { "y": "2" } }`), ["a"]);
});

test("the same key in different groups, and texts that look like JSON, are not repeated keys", () => {
  assert.deepEqual(repeatedKeys(`{ "a": { "x": "1" }, "b": { "x": "2" }, "x": "3" }`), []);
  assert.deepEqual(repeatedKeys(String.raw`{ "a": "\"a\": {", "b": "a: }", "c": "[\\", "d": "c" }`), []);
  assert.deepEqual(repeatedKeys(`{ "list": [{ "x": 1 }, { "x": 2 }, ["x", "x"]], "y": 1 }`), []);
});
