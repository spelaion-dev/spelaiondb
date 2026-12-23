// Which actions of the SQL editor's column fit in its height (SDB-744). The rest go, in the same
// order, into the "More" menu at its end.

/**
 * How many entries, from the first one, are drawn in `available` px: all of them when they fit;
 * otherwise those that leave room for the "More" button, `more` px high, and always the first
 * (Run, or Cancel while a query runs).
 */
export function entriesThatFit(available: number, heights: readonly number[], gap: number, more: number): number {
  const all = heights.reduce((sum, height) => sum + height, 0) + gap * Math.max(0, heights.length - 1);
  // Half a pixel for rounding, at interface sizes that are not whole pixels.
  if (all <= available + 0.5) return heights.length;
  let used = more;
  let shown = 0;
  for (const height of heights) {
    used += gap + height;
    if (used > available + 0.5) break;
    shown++;
  }
  return Math.max(Math.min(1, heights.length), shown);
}
