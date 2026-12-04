// What the Messages tab says about a script run as a whole (ADR-035): the core counts and
// decides; this only turns its summary into translated lines.

import type { ScriptSummaryItem } from "./api";
import type { Message, Translation } from "./store";

/** Whether the Messages tab sums the run up: a script of several statements, or one whose
 *  statement never ran. A single statement that failed or was cancelled already said so. */
export function showsSummary(summary: ScriptSummaryItem): boolean {
  return summary.statements > 1 || summary.notRun > 0;
}

/** "5 statements: 4 OK, 1 failed, 0 not run (12 ms execute, 3 ms fetch)", then why it stopped. */
export function summaryMessages(summary: ScriptSummaryItem): Message[] {
  const failed = summary.failed > 0 || summary.stop != null;
  const out: Message[] = [{ kind: failed ? "error" : "info", text: "", translation: summaryTranslation(summary) }];
  if (summary.stop) {
    out.push({
      kind: "error",
      text: "",
      translation: { key: `messages.stop.${summary.stop.kind}`, values: { index: summary.stop.index + 1 } },
    });
  }
  return out;
}

export function summaryTranslation(summary: ScriptSummaryItem): Translation {
  return {
    key: "messages.summary",
    values: {
      count: summary.statements,
      ok: summary.succeeded,
      failed: summary.failed,
      notRun: summary.notRun,
      execution: Math.round(summary.executionMs ?? 0),
      fetch: Math.round(summary.fetchMs ?? 0),
    },
  };
}

/** The status line's short form, for a script of several statements. */
export function summaryShort(summary: ScriptSummaryItem | undefined): Translation | null {
  if (!summary || summary.statements < 2) return null;
  return {
    key: "results.summary",
    values: { ok: summary.succeeded, failed: summary.failed, notRun: summary.notRun },
  };
}

/** Whether the messages say more than the status line: anything but a statement's own line of
 *  its rows and time ("Statement 1: 3 rows in 12 ms"), which every statement that ends adds. A
 *  run of one statement and one result has only that line, so a picker would offer nothing new;
 *  a script adds its summary, and notices, echoes and errors are their own lines. */
export function messagesSayMore(messages: Message[]): boolean {
  return messages.some((message) => message.translation?.key !== "messages.statementOk" && message.translation?.key !== "messages.statementRows");
}
