// Where a dragged connection or folder may drop in the explorer, and when the tree scrolls under
// it (src/explorerFolders.ts, SDB-717). Run by `npm run build` with `node --test`.
import assert from "node:assert/strict";
import test from "node:test";
import { dropFolder, edgeScroll, folderName, insideFolder, parentFolder } from "../src/explorerFolders.ts";

test("a folder's name and parent come from its path", () => {
  assert.deepEqual([folderName("prod/eu"), parentFolder("prod/eu")], ["eu", "prod"]);
  assert.deepEqual([folderName("prod"), parentFolder("prod")], ["prod", ""]);
  assert.ok(insideFolder("prod/eu", "prod") && insideFolder("prod", "prod"));
  assert.ok(!insideFolder("production", "prod"));
});

test("a connection drops on any folder of its own scope, and on none", () => {
  const item = { kind: "connection", tag: "t", scope: "/repo", from: "prod" };
  assert.equal(dropFolder(item, { scope: "/repo", folder: "dev" }), "dev");
  assert.equal(dropFolder(item, { scope: "/repo", folder: "" }), "");
  assert.equal(dropFolder(item, { scope: "", folder: "dev" }), null);
  assert.equal(dropFolder(item, null), null);
});

test("a folder does not drop into itself or what it holds", () => {
  const item = { kind: "folder", scope: "", path: "prod", from: "" };
  assert.equal(dropFolder(item, { scope: "", folder: "prod" }), null);
  assert.equal(dropFolder(item, { scope: "", folder: "prod/eu" }), null);
  assert.equal(dropFolder(item, { scope: "", folder: "production" }), "production");
  assert.equal(dropFolder(item, { scope: "/repo", folder: "dev" }), null);
});

test("the tree scrolls only near its edges, faster nearer them", () => {
  assert.equal(edgeScroll(300, 100, 500), 0);
  assert.ok(edgeScroll(105, 100, 500) < edgeScroll(120, 100, 500) && edgeScroll(120, 100, 500) < 0);
  assert.ok(edgeScroll(495, 100, 500) > edgeScroll(480, 100, 500) && edgeScroll(480, 100, 500) > 0);
  assert.equal(edgeScroll(-900, 100, 500), -edgeScroll(1500, 100, 500));
});
