// What the approval dialog draws of an agent's statement and which keys it reads
// (src/approvalText.ts and components/ApprovalDialog.tsx, ADR-071 point 10). Run by
// `npm run build` with `node --test`.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  APPROVAL_FOCUS_START,
  approvalKey,
  escapedCount,
  escapeText,
  secondsLeft,
  statementPieces,
  timeLeftText,
  visibleName,
} from "../src/approvalText.ts";

const joined = (statement) => statementPieces(statement).map((piece) => piece.text).join("");

test("a right-to-left override is shown as an escape, never applied", () => {
  // "DELETE FROM orders" that a right-to-left override would draw as something else.
  const statement = "UPDATE accounts SET role = 'user' /* ‮nimda' = elor */ WHERE id = 7";
  const pieces = statementPieces(statement);
  assert.deepEqual(
    pieces.filter((piece) => piece.kind === "escape"),
    [{ kind: "escape", text: "U+202E", codePoint: 0x202e }],
  );
  assert.equal(joined(statement), "UPDATE accounts SET role = 'user' /* U+202Enimda' = elor */ WHERE id = 7");
  assert.ok(!joined(statement).includes("‮"));
  assert.equal(escapedCount(statement), 1);
});

test("every bidirectional control and invisible character is an escape", () => {
  for (const codePoint of [0x061c, 0x200b, 0x200e, 0x200f, 0x202a, 0x202b, 0x202c, 0x202d, 0x2066, 0x2067, 0x2068, 0x2069, 0x2028, 0x2029, 0xfeff, 0x00ad]) {
    const statement = `insert into t values ('a${String.fromCodePoint(codePoint)}b')`;
    assert.equal(escapedCount(statement), 1, escapeText(codePoint));
    assert.ok(joined(statement).includes(escapeText(codePoint)));
  }
});

test("a control character is an escape; tabs, line feeds and CRLF only lay the text out", () => {
  assert.deepEqual(statementPieces("a\u0000b"), [
    { kind: "text", text: "a" },
    { kind: "escape", text: "U+0000", codePoint: 0 },
    { kind: "text", text: "b" },
  ]);
  assert.equal(joined("x\u001bY\u007f\u0085"), "xU+001BYU+007FU+0085");
  assert.equal(escapedCount("update t\r\n\tset a = 1\nwhere id = 2"), 0);
  // A carriage return alone would move the line back over what was drawn.
  assert.equal(joined("delete from a\rselect 1"), "delete from aU+000Dselect 1");
});

test("nothing is dropped or cut, however long", () => {
  const long = `insert into t values ('${"x".repeat(100_000)}')`;
  assert.equal(joined(long), long);
  assert.equal(joined(""), "");
  assert.equal(joined("é 😀 名前"), "é 😀 名前");
});

test("a name is drawn on one line, its hidden characters and line breaks as escapes", () => {
  assert.equal(visibleName("Shop"), "Shop");
  assert.equal(visibleName("Shop‮\nProd"), "Shop‹U+202E›‹U+000A›Prod");
});

test("the time left is whole seconds from the core's deadline", () => {
  assert.equal(secondsLeft(10_500, 10_000), 1);
  assert.equal(secondsLeft(10_000, 12_000), 0);
  assert.equal(timeLeftText(65), "1:05");
  assert.equal(timeLeftText(9), "0:09");
});

test("no key approves: focus starts on Deny, Escape only puts the request aside", () => {
  assert.equal(APPROVAL_FOCUS_START, "deny");
  for (const key of ["Enter", " ", "Spacebar", "a", "A", "y", "Y", "Tab"]) assert.equal(approvalKey(key), null, key);
  assert.equal(approvalKey("Escape"), "later");
});

test("the dialog's Approve is no default button and has no key of its own", () => {
  const source = readFileSync(new URL("../src/components/ApprovalDialog.tsx", import.meta.url), "utf8");
  const approve = source.match(/<button[^>]*className="approval-approve"[^>]*>/);
  assert.ok(approve, "the dialog has its Approve button");
  for (const attribute of ["primary", "autoFocus", "accessKey", "type=\"submit\"", "ref="]) {
    assert.ok(!approve[0].includes(attribute), `Approve has no ${attribute}`);
  }
  // The focus is put on Deny, and the dialog's own keys go through `approvalKey`.
  assert.match(source, /<button type="button" ref=\{deny\} className="approval-deny"/);
  assert.match(source, /approvalKey\(e\.key\)/);
  // Nothing in it is a form a key could submit.
  assert.ok(!/<form\b/.test(source), "no form");
});
