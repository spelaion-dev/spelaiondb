// What the page keeps of connections that move to another folder while they are open
// (src/connectionMoveLog.ts, SDB-717). Run by `npm run build` with `node --test`.
import assert from "node:assert/strict";
import test from "node:test";
import { databaseOf, onDatabase } from "../src/connectionIdentity.ts";
import { connectionOfSession, movedSince, moveMark, recordMoves, sessionIdentity } from "../src/connectionMoveLog.ts";

const key = (id, folder = "/repo") => ({ folder, id });
const move = (from, to, folder) => ({ from: key(from, folder), to: key(to, folder) });

test("a moved connection keeps its session's key, there and back", () => {
  const shop = key("a/shop");
  recordMoves([move("a/shop", "b/shop")]);
  assert.deepEqual(sessionIdentity(key("b/shop")), shop);
  assert.deepEqual(connectionOfSession(shop), key("b/shop"));
  recordMoves([move("b/shop", "c/shop")]);
  assert.deepEqual(sessionIdentity(key("c/shop")), shop);
  assert.deepEqual(connectionOfSession(shop), key("c/shop"));
  recordMoves([move("c/shop", "a/shop")]);
  assert.deepEqual(sessionIdentity(shop), shop);
  assert.deepEqual(connectionOfSession(shop), shop);
});

test("another connection made where it was does not answer to its session", () => {
  recordMoves([move("old/pg", "new/pg")]);
  const later = sessionIdentity(key("old/pg"));
  assert.notDeepEqual(later, key("old/pg"));
  assert.deepEqual(connectionOfSession(later), key("old/pg"));
  assert.deepEqual(connectionOfSession(key("old/pg")), key("new/pg"));
});

test("a session on another database of it follows too", () => {
  recordMoves([move("x/many", "y/many")]);
  const now = onDatabase(key("y/many"), "sales");
  assert.deepEqual(sessionIdentity(now), onDatabase(key("x/many"), "sales"));
  assert.equal(databaseOf(connectionOfSession(sessionIdentity(now))), "sales");
  assert.deepEqual(connectionOfSession(sessionIdentity(now)), now);
});

test("a move in one open folder leaves the same id of another alone", () => {
  recordMoves([move("same", "z/same", "/one")]);
  assert.deepEqual(sessionIdentity(key("same", "/two")), key("same", "/two"));
  assert.deepEqual(sessionIdentity(key("~/same", null)), key("~/same", null));
});

test("what waited since before a move finds the connection, and only the moves since count", () => {
  const before = moveMark();
  recordMoves([move("w/one", "v/one"), move("w/two", "v/two")]);
  const after = moveMark();
  recordMoves([move("v/one", "u/one")]);
  assert.deepEqual(movedSince(before, key("w/one")), key("u/one"));
  assert.deepEqual(movedSince(before, key("w/two")), key("v/two"));
  assert.deepEqual(movedSince(after, key("w/one")), key("w/one"));
  recordMoves([]);
  assert.equal(moveMark(), after + 1);
});
