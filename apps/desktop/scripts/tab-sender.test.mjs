// How the open tabs reach the core (src/tabSender.ts, SDB-816), run by `npm run build` with
// `node --test`: they are written once the core has them, and a failure is told.
import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate as turn } from "node:timers/promises";
import { tabSender } from "../src/tabSender.ts";

/** A sender over a pretend core that takes the tabs when `take` says so. */
function rig() {
  const said = [];
  const waiting = [];
  const sender = tabSender({
    save: (tabs) => {
      said.push(`send ${tabs}`);
      return new Promise((done, fail) => waiting.push({ done, fail }));
    },
    write: async () => { said.push("write"); },
  });
  return { sender, said, take: () => waiting.shift().done(), refuse: () => waiting.shift().fail(new Error("full disk")) };
}

test("the tabs are written only once the core has the last ones", async () => {
  const { sender, said, take } = rig();
  sender.send("a");
  const written = sender.write();
  await turn();
  assert.deepEqual(said, ["send a"], "written now, the core would keep the ones before");
  take();
  await written;
  assert.deepEqual(said, ["send a", "write"]);
});

test("tabs that the core could not take are told, and sent again", async () => {
  const { sender, said, take, refuse } = rig();
  sender.send("a");
  refuse();
  await assert.rejects(sender.write(), /full disk/);
  sender.send("a");
  take();
  await sender.write();
  assert.deepEqual(said, ["send a", "write", "send a", "write"]);
});

test("tabs that did not change are not sent again", async () => {
  const { sender, said, take } = rig();
  sender.has("a");
  sender.send("a");
  assert.deepEqual(said, []);
  sender.forget();
  sender.send("a");
  take();
  await sender.write();
  assert.deepEqual(said, ["send a", "write"]);
});

test("tabs that are not sent, since the kept ones could not be read, are not said to be written (SDB-820)", async () => {
  const { sender, said } = rig();
  sender.stop(new Error("the store is damaged"));
  // The folders change, and nothing more is known of the kept tabs.
  sender.forget();
  await assert.rejects(sender.write(), /the store is damaged/);
  assert.deepEqual(said, []);
  sender.has("a");
  await sender.write();
  assert.deepEqual(said, ["write"], "they were read after all");
});
