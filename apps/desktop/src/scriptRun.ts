// What the Messages tab says about a script run as a whole (ADR-035): the core counts and
// decides; this only turns its summary into translated lines.

import type { ScriptSummaryItem } from "./api";
import type { Message, RunState, Translation } from "./store";

/** Whether the Messages tab sums the run up: a script of several statements, or one whose
 *  statement never ran. A single statement that failed or was cancelled already said so. */
export function showsSummary(summary: ScriptSummaryItem): boolean {
  return summary.statements > 1 || summary.notRun > 0;
}

/** "5 statements: 4 OK, 1 failed, 0 not run (12 ms execute, 3 ms fetch)", then why it stopped.
 *  `offersRest`: the stop at a failed statement offers to run the rest (SDB-570). */
export function summaryMessages(summary: ScriptSummaryItem, offersRest = false): Message[] {
  const failed = summary.failed > 0 || summary.stop != null;
  const out: Message[] = [{ kind: failed ? "error" : "info", text: "", translation: summaryTranslation(summary) }];
  if (summary.stop) {
    out.push({
      kind: "error",
      text: "",
      translation: { key: `messages.stop.${summary.stop.kind}`, values: { index: summary.stop.index + 1 } },
      ...(offersRest && summary.stop.kind === "failed" ? { offers: "runRest" as const } : {}),
    });
  }
  return out;
}

/** The messages drawn under a run's error (SDB-747): a run of one statement has said its failure
 *  in the error's box, so the statement's own line would only repeat it. With several, the line
 *  says which one failed; the line of a timeout, or of a file that `@include` brought, says
 *  more than the box. A run that never started, as when its tab could not connect, has the
 *  box's own text as its line (SDB-790). */
export function messagesUnderError(run: Pick<RunState, "error" | "messages" | "summary">): Message[] {
  const { error, messages, summary } = run;
  if (!error || (summary ? showsSummary(summary) : messages.length > 1)) return messages;
  return messages.filter(({ kind, text, translation }) => {
    if (kind === "error" && text === error.message && translation?.key === error.translation?.key) return false;
    if (translation?.key === "messages.statementCancelled") return false;
    return translation?.key !== "messages.statementFailed" || translation.values?.reason !== error.message;
  });
}

/** The statements that may run after a run that stopped at a failed one (SDB-570): those after
 *  it, when there are any. Only a plain failure offers them: a statement that aborted or rolled
 *  back its transaction would leave the rest to run without what came before. */
export function restAfter(summary: ScriptSummaryItem): number[] | null {
  const stop = summary.stop;
  if (stop?.kind !== "failed" || stop.index + 1 >= summary.statements) return null;
  return Array.from({ length: summary.statements - stop.index - 1 }, (_, i) => stop.index + 1 + i);
}

/** A failed statement as the run's list shows it (SDB-570). */
export interface ListedFailure {
  index: number;
  /** The line it starts on as the user reads it; none for a statement of an included file,
   *  whose `reason` names its file and line. */
  line: number | null;
  reason: string;
  /** Where the editor marks it (a JS index); none when the text that ran is not the editor's. */
  goTo: number | null;
}

/** The list of failed statements after the summary (SDB-570): a heading, each statement with
 *  its line and error, and how many more there were than the core lists. */
export function failureMessages(listed: ListedFailure[], failed: number): Message[] {
  if (listed.length === 0) return [];
  const out: Message[] = [{ kind: "error", text: "", translation: { key: "messages.failedList" } }];
  for (const failure of listed) {
    const translation: Translation = failure.line == null
      ? { key: "messages.statementFailed", values: { index: failure.index + 1, reason: failure.reason } }
      : { key: "messages.failedAt", values: { index: failure.index + 1, line: failure.line, reason: failure.reason } };
    out.push({ kind: "error", text: failure.reason, translation, ...(failure.goTo != null ? { goTo: failure.goTo } : {}) });
  }
  if (failed > listed.length) {
    out.push({ kind: "error", text: "", translation: { key: "messages.moreFailed", values: { count: failed - listed.length } } });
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
