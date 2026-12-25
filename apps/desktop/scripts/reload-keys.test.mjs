import assert from "node:assert/strict";
import { test } from "node:test";
import { isReloadKey } from "../src/reloadKeys.ts";

const press = (key, held = {}) => ({ key, ctrlKey: false, metaKey: false, shiftKey: false, altKey: false, ...held });

test("the web view's own reload keys, with and without its cache, are recognised", () => {
  assert.equal(isReloadKey(press("F5")), true);
  assert.equal(isReloadKey(press("F5", { ctrlKey: true })), true);
  assert.equal(isReloadKey(press("F5", { shiftKey: true })), true);
  assert.equal(isReloadKey(press("r", { ctrlKey: true })), true);
  assert.equal(isReloadKey(press("R", { ctrlKey: true, shiftKey: true })), true);
  assert.equal(isReloadKey(press("R", { ctrlKey: true })), true, "with Caps Lock on");
  assert.equal(isReloadKey(press("r", { metaKey: true })), true, "Cmd+R");
  assert.equal(isReloadKey(press("BrowserRefresh")), true, "a keyboard's own refresh key");
});

test("typing and the app's other keys are not", () => {
  assert.equal(isReloadKey(press("r")), false);
  assert.equal(isReloadKey(press("R", { shiftKey: true })), false);
  assert.equal(isReloadKey(press("r", { ctrlKey: true, altKey: true })), false, "AltGr types a character");
  assert.equal(isReloadKey(press("t", { ctrlKey: true })), false);
  assert.equal(isReloadKey(press("F6")), false);
  assert.equal(isReloadKey({ ctrlKey: true }), false, "an autofill's key event has no key");
});
