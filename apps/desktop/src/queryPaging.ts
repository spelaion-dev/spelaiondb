// Moving through a paged query's result (ADR-054, SDB-386): Load more, Count, Go to row and
// Load every row, for an editor tab's results and a notebook cell's (SDB-536). Every page is
// the core's: keyset pages read in order (`append_query_page`, `load_query_rows`), counted on the
// server (`count_query_rows`), stored and masked in the result there. The page only keeps the
// result's metadata — how many rows it holds, whether there are more — never a row.

import { Channel } from "@tauri-apps/api/core";
import type { TFunction } from "i18next";
import { call, commands } from "./api";
import type { LoadEstimateItem_Serialize as LoadEstimateItem, LoadSourceItem } from "./bindings";
import { startJob, type Job } from "./jobs";
import { byteSize } from "./plugins";
import { ended } from "./resultEnd";
import { useDialogs, type ResultMeta } from "./store";

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** What a tab gives the paging of its results. Read when an action runs. */
export type PagingHost = {
  /** The tab's session, where the result is stored. */
  session: string;
  /** The result as the tab has it now. */
  result(id: number): ResultMeta | undefined;
  /** Changes the tab's metadata of result `id`. */
  patch(id: number, update: (result: ResultMeta) => ResultMeta): void;
  /** One page load at a time in the tab: set while one is read. */
  busy: { current: boolean };
  /** A load of many pages under way, for its Cancel. */
  load: { current: { job: Job; result: number } | null };
  /** A run of the tab, or anything else that keeps a page from being read now (unsaved edits). */
  blocked(): boolean;
  notice(notice: { text: string; error: boolean } | null): void;
  t: TFunction<"editor">;
  numbers: Intl.NumberFormat;
  language: string;
};

/** Whether the rows the grid shows are the result's own, in its pages' order: a sort, a filter or
 *  column conditions of the loaded rows stop the paging until they are cleared. */
function viewChanged(result: ResultMeta): boolean {
  return !!(result.sort?.length || result.filter || result.columnFilters?.length);
}

function patchPaging(host: PagingHost, id: number, patch: Partial<NonNullable<ResultMeta["paging"]>>, rows?: number) {
  host.patch(id, (item) => item.paging ? { ...item, ...(rows === undefined ? {} : { rows }), paging: { ...item.paging, ...patch } } : item);
}

/** Asks before loading every row (SDB-386): how many rows the server counts and roughly how
 *  much memory they take, from what the rows loaded take now (both the core's). */
export async function confirmLoadAll(host: PagingHost, resultId: number, source: LoadSourceItem): Promise<boolean> {
  const { t, numbers } = host;
  host.notice({ text: t("pages.counting"), error: false });
  let estimate: LoadEstimateItem;
  try {
    estimate = await call(commands.loadEstimate(host.session, resultId, source));
  } catch (e) {
    host.notice({ text: t("pages.loadFailed", { detail: message(e) }), error: true });
    return false;
  }
  host.notice(null);
  // Counts cross as f64, which the bindings type as nullable.
  const rows = estimate.total ?? 0;
  if (estimate.tooMany) {
    host.notice({ text: t("pages.tooMany", { total: numbers.format(rows), max: numbers.format(estimate.maxRows ?? 0) }), error: true });
    return false;
  }
  const total = numbers.format(rows);
  const choice = await useDialogs.getState().askChoice({
    title: t("pages.loadAllTitle"),
    message: estimate.bytes === null
      ? t("pages.loadAllBodyUnknown", { total })
      : t("pages.loadAllBody", { total, size: byteSize(estimate.bytes, host.language) }),
    choices: [
      { id: "cancel", label: t("results.cancel") },
      { id: "load", label: t("pages.loadAllConfirm", { count: rows, formattedCount: total }), primary: true },
    ],
  });
  return choice === "load";
}

/** Loads a paged query's rows until the result holds `until` rows (every row when `null`, after
 *  asking), by keyset pages in order (ADR-054). Resolves to the rows held, or `null` if nothing
 *  was loaded. */
export async function loadQueryRowsUntil(host: PagingHost, resultId: number, until: number | null): Promise<number | null> {
  const { t, numbers } = host;
  const result = host.result(resultId);
  const paging = result?.paging;
  if (!result || !ended(result) || !paging || paging.loading || host.busy.current || host.blocked() || viewChanged(result)) return null;
  if (!paging.hasMore || (until !== null && result.rows >= until)) return result.rows;
  if (until === null && !(await confirmLoadAll(host, resultId, { kind: "query", sql: paging.sql }))) return null;
  if (host.busy.current) return null;
  host.busy.current = true;
  const job = startJob();
  host.load.current = { job, result: resultId };
  patchPaging(host, resultId, { loading: true, progress: result.rows });
  const channel = new Channel<number>();
  channel.onmessage = (rows) => { if (host.load.current?.job === job) patchPaging(host, resultId, { progress: rows }); };
  try {
    const loaded = await call(commands.loadQueryRows(host.session, job.channel, resultId, paging.sql, result.rows, paging.sort ?? [], until, channel));
    const outcome = loaded.outcome;
    patchPaging(host, resultId, { hasMore: outcome.kind !== "complete" }, loaded.rows);
    if (outcome.kind === "cancelled") host.notice({ text: t("pages.loadCancelled", { rows: numbers.format(loaded.rows) }), error: false });
    else if (outcome.kind === "failed") host.notice({ text: t("pages.loadFailed", { detail: outcome.message }), error: true });
    return loaded.rows;
  } catch (e) {
    host.notice({ text: t("pages.loadFailed", { detail: message(e) }), error: true });
    return null;
  } finally {
    host.load.current = null;
    host.busy.current = false;
    patchPaging(host, resultId, { loading: false, progress: undefined });
  }
}

/** Stops a load of query rows: the page being read and every page after it. */
export function cancelRowLoad(host: PagingHost) {
  host.load.current?.job.cancel();
}

/** "Go to row" past the rows of a paged query that are loaded: they are loaded up to it. */
export async function goToQueryRow(host: PagingHost, resultId: number, row: number) {
  const rows = await loadQueryRowsUntil(host, resultId, row);
  if (rows === null) return;
  if (row > rows) host.notice({ text: host.t("goToRow.past", { rows: host.numbers.format(rows), row: host.numbers.format(row) }), error: false });
  if (rows === 0) return;
  host.patch(resultId, (item) => ({ ...item, goToRow: { row: Math.min(row, rows) - 1, seq: Date.now() } }));
}

/** Fetches the next page of the query without replacing the rows already shown. */
export async function loadMoreQueryRows(host: PagingHost, resultId: number): Promise<number> {
  const result = host.result(resultId);
  const paging = result?.paging;
  if (!result || !ended(result) || !paging || !paging.hasMore || paging.loading || host.busy.current || host.blocked() || viewChanged(result) ||
      (paging.total !== undefined && result.rows >= paging.total)) return 0;
  host.busy.current = true;
  patchPaging(host, resultId, { loading: true });
  try {
    const added = await call(commands.appendQueryPage(host.session, resultId, paging.sql, paging.pageSize, result.rows, paging.sort ?? []));
    host.patch(resultId, (item) => item.paging ? { ...item, rows: item.rows + added, paging: { ...item.paging, hasMore: added === paging.pageSize } } : item);
    return added;
  } catch (e) {
    host.notice({ text: message(e), error: true });
    return 0;
  } finally {
    host.busy.current = false;
    patchPaging(host, resultId, { loading: false });
  }
}

/** Counts the query's rows on the server, for the pages' "of N". */
export async function countQueryResult(host: PagingHost, resultId: number) {
  const result = host.result(resultId);
  const paging = result?.paging;
  if (!result || !ended(result) || !paging || host.busy.current || host.blocked() || viewChanged(result)) return;
  host.busy.current = true;
  patchPaging(host, resultId, { loading: true });
  try {
    const total = await call(commands.countQueryRows(host.session, paging.sql));
    if (total === null) throw new Error(host.t("queryPaging.countFailed"));
    patchPaging(host, resultId, { total });
  } catch (e) {
    host.notice({ text: message(e), error: true });
  } finally {
    host.busy.current = false;
    patchPaging(host, resultId, { loading: false });
  }
}
