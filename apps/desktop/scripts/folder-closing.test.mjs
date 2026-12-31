// What is done in a folder's tabs while it closes (src/folderClosing.ts, SDB-843), run by
// `npm run build` with `node --test`.
import assert from "node:assert/strict";
import test from "node:test";
import { folderClosing } from "../src/folderClosing.ts";

/** A folder with one tab; `during` runs while the tabs are being kept. */
function rig({ edited = false, answer = true } = {}) {
  const tab = { id: "a", kept: "select 1", edited, session: false };
  const said = [];
  const rigged = { tab, said, during: () => undefined, tabs: [tab] };
  rigged.closing = folderClosing({
    tabs: () => rigged.tabs.map((one) => ({ ...one })),
    writeNotebooks: async () => { said.push("notebooks"); },
    mayLoseEdits: async (ids) => { said.push(`edits ${ids}`); return answer; },
    mayCloseTabs: async (ids) => { said.push(`keep ${ids}`); rigged.during(); return true; },
  });
  return rigged;
}

test("a folder closes once its tabs are kept and nothing changed since", async () => {
  const { closing, said } = rig();
  assert.equal(closing.now(), "again", "they were not kept yet");
  assert.equal(await closing.mayGo(), true);
  assert.equal(closing.now(), "go");
  assert.deepEqual(said, ["notebooks", "keep a"]);
});

test("what is written while the tabs are kept is kept before the folder closes", async () => {
  const rigged = rig();
  rigged.during = () => { rigged.tab.kept = "select 1 -- more"; };
  await rigged.closing.mayGo();
  assert.equal(rigged.closing.now(), "again");
  rigged.during = () => undefined;
  await rigged.closing.mayGo();
  assert.equal(rigged.closing.now(), "go");
});

test("a tab opened meanwhile is kept too", async () => {
  const rigged = rig();
  await rigged.closing.mayGo();
  rigged.tabs.push({ id: "b", kept: "select 2", edited: false, session: false });
  assert.equal(rigged.closing.now(), "again");
  await rigged.closing.mayGo();
  assert.deepEqual(rigged.said.at(-1), "keep b");
});

test("row edits begun after the question are asked about, once", async () => {
  const rigged = rig();
  await rigged.closing.mayGo();
  rigged.tab.edited = true;
  assert.equal(rigged.closing.now(), "again");
  assert.equal(await rigged.closing.mayGo(), true);
  assert.equal(rigged.closing.now(), "go");
  await rigged.closing.mayGo();
  assert.equal(rigged.said.filter((what) => what === "edits a").length, 1);
});

test("row edits that were there at the first question are not asked about again", async () => {
  const { closing, said } = rig({ edited: true });
  await closing.mayGo();
  assert.equal(closing.now(), "go");
  assert.ok(!said.includes("edits a"));
});

test("the folder stays when the person keeps the new row edits", async () => {
  const rigged = rig({ answer: false });
  rigged.tab.edited = true;
  assert.equal(await rigged.closing.mayGo(), false);
  assert.deepEqual(rigged.said, ["edits a"], "nothing goes on after a no");
});

test("a tab connected meanwhile leaves the folder open", async () => {
  const rigged = rig();
  await rigged.closing.mayGo();
  rigged.tab.session = true;
  assert.equal(rigged.closing.now(), "inUse");
});
