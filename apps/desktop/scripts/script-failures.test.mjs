// A script run's failed statements as the Messages tab lists them, the rest a stop offers and
// the core's byte positions in the editor's text (SDB-570; src/scriptRun.ts, src/text.ts), run
// by `npm run build` with `node --test`.
import assert from "node:assert/strict";
import test from "node:test";
import { failureMessages, messagesUnderError, restAfter, summaryMessages } from "../src/scriptRun.ts";
import { byteIndexes, byteToIndex } from "../src/text.ts";

const summary = (stop, statements = 10) => ({
  statements,
  executed: stop ? stop.index + 1 : statements,
  succeeded: 0,
  failed: 1,
  notRun: stop ? statements - stop.index - 1 : 0,
  stop,
  executionMs: 0,
  fetchMs: 0,
  failures: [],
});

test("only a plain failure with statements after it offers the rest", () => {
  assert.deepEqual(restAfter(summary({ kind: "failed", index: 2 })), [3, 4, 5, 6, 7, 8, 9]);
  assert.equal(restAfter(summary({ kind: "failed", index: 9 })), null, "nothing after the last");
  for (const kind of ["transactionAborted", "transactionRolledBack", "cancelled", "closed", "sessionLost"]) {
    assert.equal(restAfter(summary({ kind, index: 2 })), null, kind);
  }
  assert.equal(restAfter(summary(null)), null, "a run that went to the end");
});

test("the stop line carries the offer only when there is a rest", () => {
  const stopped = summary({ kind: "failed", index: 2 });
  assert.equal(summaryMessages(stopped, true)[1].offers, "runRest");
  assert.equal(summaryMessages(stopped, false)[1].offers, undefined);
  const aborted = summary({ kind: "transactionAborted", index: 2 });
  assert.equal(summaryMessages(aborted, true)[1].offers, undefined);
});

test("the list says each statement's line and error, links what the editor marks, and how many more", () => {
  const listed = [
    { index: 2, line: 4, reason: "UNIQUE constraint failed", goTo: 40 },
    { index: 6, line: null, reason: "sub/a.sql, line 3: no such table", goTo: null },
  ];
  const lines = failureMessages(listed, 5);
  assert.deepEqual(lines.map((m) => m.translation.key), ["messages.failedList", "messages.failedAt", "messages.statementFailed", "messages.moreFailed"]);
  assert.deepEqual(lines[1].translation.values, { index: 3, line: 4, reason: "UNIQUE constraint failed" });
  assert.equal(lines[1].goTo, 40);
  assert.equal("goTo" in lines[2], false, "an included file's statement is not in the editor");
  assert.deepEqual(lines[3].translation.values, { count: 3 });
  assert.deepEqual(failureMessages([], 0), []);
});

test("a run of one statement says its error once, in the error's box (SDB-747)", () => {
  const line = (key, reason) => ({ kind: "error", text: reason, translation: { key, values: { index: 1, reason } } });
  const failed = line("messages.statementFailed", "no such table: nope");
  const error = { message: "no such table: nope", offset: 14 };
  const one = { ...summary(null, 1), failed: 1 };
  const notice = { kind: "notice", text: "a server's notice" };
  assert.deepEqual(messagesUnderError({ error, messages: [notice, failed], summary: one }), [notice]);
  assert.deepEqual(messagesUnderError({ error, messages: [failed], summary: undefined }), [], "before its summary arrives");
  const cancelled = line("messages.statementCancelled", "interrupted");
  assert.deepEqual(messagesUnderError({ error: { message: "interrupted", offset: null }, messages: [cancelled], summary: one }), []);
  for (const said of [line("messages.statementTimedOut", "no such table: nope"), line("messages.statementFailed", "sub/a.sql, line 3: no such table: nope")]) {
    assert.deepEqual(messagesUnderError({ error, messages: [said], summary: one }), [said], "it says more than the box");
  }
  const script = { ...summary({ kind: "failed", index: 0 }, 3) };
  assert.deepEqual(messagesUnderError({ error, messages: [failed], summary: script }), [failed], "which of several failed");
  assert.deepEqual(messagesUnderError({ error: null, messages: [failed], summary: one }), [failed]);
});

test("a run that could not connect says why once (SDB-790)", () => {
  const text = "db.example:3306 was not found";
  const translation = { key: "messages.connectionFailed", values: { detail: text } };
  const line = { kind: "error", text, translation };
  assert.deepEqual(messagesUnderError({ error: { message: text, offset: null, translation }, messages: [line], summary: undefined }), []);
  const other = { kind: "error", text: "another error" };
  assert.deepEqual(messagesUnderError({ error: { message: text, offset: null, translation }, messages: [other], summary: undefined }), [other]);
});

test("byte offsets become JS indices in one pass, in the order given", () => {
  const text = "select 'ñandú';\nselect '😀';\nselect 1;";
  const bytes = [0, 16, 9, 999, 30];
  assert.deepEqual(byteIndexes(text, bytes), bytes.map((b) => byteToIndex(text, b)));
  assert.deepEqual(byteIndexes("", [0, 3]), [0, 0]);
});
