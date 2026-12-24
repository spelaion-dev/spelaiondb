// The SQL editor's find: counting the matches of CodeMirror's search query, for "N of M" (SDB-716).

import type { EditorState } from "@codemirror/state";
import type { SearchQuery } from "@codemirror/search";

/** Most matches counted: past it the panel says "10,000+". */
export const MAX_FIND_MATCHES = 10_000;

export interface FindMatches {
  /** Start and end of each match, in the document's order. */
  ranges: readonly { from: number; to: number }[];
  /** There are more matches than `ranges` holds. */
  more: boolean;
}

export const NO_MATCHES: FindMatches = { ranges: [], more: false };

/** The matches of `query` in the whole document. Empty matches (`x*`) are not matches. */
export function findMatches(state: EditorState, query: SearchQuery, limit = MAX_FIND_MATCHES): FindMatches {
  if (!query.valid) return NO_MATCHES;
  const ranges: { from: number; to: number }[] = [];
  const cursor = query.getCursor(state);
  for (let next = cursor.next(); !next.done; next = cursor.next()) {
    const { from, to } = next.value;
    if (from === to) continue;
    if (ranges.length === limit) return { ranges, more: true };
    ranges.push({ from, to });
  }
  return { ranges, more: false };
}

/** The position (from 1) of the match that is exactly `from`..`to`, or 0 when none is. */
export function matchNumber({ ranges }: FindMatches, from: number, to: number): number {
  let low = 0;
  let high = ranges.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (ranges[middle]!.from < from) low = middle + 1;
    else high = middle;
  }
  const match = ranges[low];
  return match && match.from === from && match.to === to ? low + 1 : 0;
}
