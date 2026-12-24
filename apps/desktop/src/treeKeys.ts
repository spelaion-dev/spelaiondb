// Moving through the explorer's tree with the keyboard (SDB-731, docs/ui/actions.md, "Explorer
// row"). The tree is one Tab stop: one row has `tabindex="0"`, the one the focus was last on. Up,
// Down, Home and End go from row to row, Right to the first row inside and Left to the one it is
// in; opening and closing them is the row's own (`TreeRow`). It reads the rows from the page, so
// a tree of thousands of rows renders nothing when the focus moves.

import { useCallback, useEffect, useRef, type FocusEvent, type KeyboardEvent, type RefObject } from "react";

const ROW = '[role="treeitem"]';

const levelOf = (row: HTMLElement) => Number(row.getAttribute("aria-level") ?? 1);
/** What tells a row from the others beside it, the same after the tree is drawn again. */
const keyOf = (row: HTMLElement) => row.dataset.row ?? `${row.getAttribute("aria-label") ?? ""}\n${row.title}`;

/** The rows on screen or a scroll away: not those of a folded folder, which stay in the page. */
function shownRows(tree: HTMLElement): HTMLElement[] {
  return [...tree.querySelectorAll<HTMLElement>(ROW)].filter((row) => {
    const folded = row.closest("[hidden]");
    return folded === null || !tree.contains(folded);
  });
}

/** The row a row is in: the closest one above it with a lower level. */
function parentAt(rows: readonly HTMLElement[], at: number): number {
  const row = rows[at];
  if (!row) return -1;
  const level = levelOf(row);
  for (let i = at - 1; i >= 0; i--) {
    const above = rows[i];
    if (above && levelOf(above) < level) return i;
  }
  return -1;
}

/** Where a key goes from the row at `at`; the same row when there is nowhere to go, null when it
 *  is not one of the tree's keys. */
export function treeMove(rows: readonly HTMLElement[], at: number, key: string): number | null {
  switch (key) {
    case "ArrowDown":
      return Math.min(at + 1, rows.length - 1);
    case "ArrowUp":
      return Math.max(at - 1, 0);
    case "Home":
      return 0;
    case "End":
      return rows.length - 1;
    case "ArrowRight": {
      const row = rows[at];
      const next = rows[at + 1];
      return row && next && levelOf(next) > levelOf(row) ? at + 1 : at;
    }
    case "ArrowLeft": {
      const parent = parentAt(rows, at);
      return parent < 0 ? at : parent;
    }
    default:
      return null;
  }
}

/** The keys of a row and of the rows it is in, from the outside in. */
export function treePath(rows: readonly HTMLElement[], at: number): string[] {
  const path: string[] = [];
  for (let i = at; i >= 0; i = parentAt(rows, i)) {
    const row = rows[i];
    if (row) path.unshift(keyOf(row));
  }
  return path;
}

/** The row at `path` or, when it is gone, the closest one it was in; the first row without any. */
export function rowAtPath(rows: readonly HTMLElement[], path: readonly string[]): HTMLElement | null {
  let found: HTMLElement | null = null;
  let depth = 0;
  const keys: string[] = [];
  for (const row of rows) {
    const level = levelOf(row);
    keys.length = Math.min(keys.length, level - 1);
    keys.push(keyOf(row));
    if (keys.length <= depth || keys.length > path.length || !keys.every((key, i) => key === path[i])) continue;
    found = row;
    depth = keys.length;
    if (depth === path.length) break;
  }
  return found ?? rows[0] ?? null;
}

/** The tree's keys and its one Tab stop. `focus` puts the focus on the row it was last on. */
export function useTreeKeys(tree: RefObject<HTMLElement | null>) {
  /** The row Tab goes to. */
  const stop = useRef<HTMLElement | null>(null);
  /** Where the focus last was in the tree: the stop goes back there when its row comes back
   *  (a refresh, the quick filter, a folder opened again). */
  const path = useRef<string[]>([]);
  /** Whether that row still has the focus, or a dialog opened from it does. */
  const held = useRef(false);

  const setStop = useCallback((row: HTMLElement | null) => {
    if (stop.current === row) return;
    if (stop.current) stop.current.tabIndex = -1;
    if (row) row.tabIndex = 0;
    stop.current = row;
  }, []);

  useEffect(() => {
    const element = tree.current;
    if (!element) return;
    const settle = () => {
      const rows = shownRows(element);
      const row = rowAtPath(rows, path.current);
      const lost = held.current && document.activeElement === document.body;
      // The row that has the focus is the stop, whatever became of the rest.
      if (!rows.includes(document.activeElement as HTMLElement)) setStop(row);
      if (lost) row?.focus();
    };
    settle();
    const changes = new MutationObserver(settle);
    changes.observe(element, { childList: true, subtree: true, attributes: true, attributeFilter: ["hidden"] });
    const focused = (e: globalThis.FocusEvent) => {
      if (!(e.target instanceof Element) || e.target.closest('[role="dialog"]')) return;
      held.current = element.contains(e.target);
    };
    document.addEventListener("focusin", focused);
    return () => {
      changes.disconnect();
      document.removeEventListener("focusin", focused);
    };
  }, [tree, setStop]);

  return {
    focus: () => stop.current?.focus(),
    onBlur: (e: FocusEvent) => {
      // A press on nothing takes the focus from the row; a row that goes away does not count.
      if (e.relatedTarget === null && e.target.isConnected) held.current = false;
    },
    onFocus: (e: FocusEvent) => {
      const row = (e.target as Element).closest<HTMLElement>(ROW);
      if (!row || !tree.current) return;
      // A press on a row's own button (its arrow) leaves the focus on the row.
      if (row !== e.target) {
        row.focus({ preventScroll: true });
        return;
      }
      const rows = shownRows(tree.current);
      path.current = treePath(rows, rows.indexOf(row));
      setStop(row);
    },
    onKeyDown: (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey || !tree.current) return;
      const rows = shownRows(tree.current);
      const at = rows.indexOf(e.target as HTMLElement);
      if (at < 0) return;
      const next = treeMove(rows, at, e.key);
      if (next === null) return;
      e.preventDefault();
      if (next !== at) rows[next]?.focus();
    },
  };
}
