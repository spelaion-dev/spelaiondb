// Dragging a connection or a folder to another folder of the explorer (SDB-13, SDB-717).
//
// The pressed row is lifted: a copy of it follows the pointer and the row itself is dimmed. The
// folder it would drop into is marked whole. When it is let go it settles in its new place, the
// rows around it slide to theirs, or it goes back where it was. The copy is moved by hand, so a
// pointer move never renders the tree; only a change of target does. With reduced motion the
// copy still follows the pointer, and nothing else moves.

import { useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { connectionRowId, dropFolder, edgeScroll, folderRowId, type DragItem, type DropPlace } from "../explorerFolders";

/** How far the pointer moves before pressing a row becomes dragging it. */
const DRAG_THRESHOLD = 5;
/** How long over a folded folder opens it. */
const OPEN_FOLDER_MS = 600;

/** What the tree shows of a drag. */
export type ExplorerDragState =
  /** `target`: the folder it would move to, or null over nothing that changes anything. */
  | { kind: "dragging"; item: DragItem; target: string | null }
  /** Let go: the lifted copy is on its way to this row. */
  | { kind: "landing"; row: string };

interface Options {
  /** Moves it; the `data-row` of where it is now, or null when it could not. */
  move(item: DragItem, folder: string): Promise<string | null>;
  folderClosed(scope: string, folder: string): boolean;
  openFolder(scope: string, folder: string): void;
}

/** A press on a row, from the button going down until it is let go. */
interface Press {
  item: DragItem;
  pointer: number;
  row: HTMLElement;
  startX: number;
  startY: number;
  x: number;
  y: number;
  /** The lifted copy, once it is a drag, and where the row was when it was lifted. */
  lifted: { ghost: HTMLElement; left: number; top: number } | null;
  folder: string | null;
  stop(): void;
}

function rowIdOf(item: DragItem): string {
  switch (item.kind) {
    case "connection":
      return connectionRowId(item.tag);
    case "folder":
      return folderRowId(item.scope, item.path);
    default: {
      const unknown: never = item;
      return unknown;
    }
  }
}

const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

/** The motion tokens (docs/ui/look.md), as an animation takes them. */
function motion(): KeyframeAnimationOptions {
  const style = getComputedStyle(document.documentElement);
  return { duration: Number.parseFloat(style.getPropertyValue("--duration-overlay")), easing: style.getPropertyValue("--ease-out").trim() };
}

/** A copy of `row` over the page, exactly where the row is. */
function lift(row: HTMLElement): NonNullable<Press["lifted"]> {
  const { left, top, width, height } = row.getBoundingClientRect();
  const ghost = document.createElement("div");
  ghost.className = "explorer-ghost";
  ghost.setAttribute("aria-hidden", "true");
  Object.assign(ghost.style, { left: `${left}px`, top: `${top}px`, width: `${width}px`, height: `${height}px` });
  const copy = row.cloneNode(true) as HTMLElement;
  copy.inert = true;
  for (const name of ["data-row", "data-drop-folder", "data-drop-scope", "data-drop-personal", "tabindex"]) copy.removeAttribute(name);
  copy.classList.remove("revealed", "drop-target");
  ghost.append(copy);
  document.body.append(ghost);
  return { ghost, left, top };
}

const rowsOf = (tree: HTMLElement) => [...tree.querySelectorAll<HTMLElement>("[data-row]")];

/** Where each row the tree shows is, by its `data-row`. */
function places(tree: HTMLElement): Map<string, number> {
  const view = tree.getBoundingClientRect();
  const found = new Map<string, number>();
  for (const row of rowsOf(tree)) {
    const { top, bottom, height } = row.getBoundingClientRect();
    if (height > 0 && bottom > view.top && top < view.bottom) found.set(row.dataset.row ?? "", top);
  }
  return found;
}

/** Slides the rows from where they were to where they are; one that was not there fades in. */
function slide(tree: HTMLElement, before: Map<string, number>, landing: string) {
  const view = tree.getBoundingClientRect();
  const timing = motion();
  const moves = rowsOf(tree).flatMap((row) => {
    const id = row.dataset.row ?? "";
    const { top, bottom, height } = row.getBoundingClientRect();
    if (id === landing || height === 0 || bottom <= view.top || top >= view.bottom) return [];
    const was = before.get(id);
    if (was === top) return [];
    return [{ row, from: was === undefined ? { opacity: 0 } : { transform: `translateY(${was - top}px)` } }];
  });
  for (const { row, from } of moves) row.animate([from, {}], timing);
}

export function useExplorerDrag(tree: React.RefObject<HTMLDivElement | null>, options: Options) {
  const [state, setState] = useState<ExplorerDragState | null>(null);
  const latest = useRef(options);
  latest.current = options;
  const press = useRef<Press | null>(null);
  /** From letting go until it has settled: no other drag starts meanwhile. */
  const settling = useRef(false);

  useEffect(() => () => {
    press.current?.stop();
    press.current?.lifted?.ghost.remove();
    press.current = null;
  }, []);

  /** The lifted copy goes to the row it stands for and gives way to it. */
  async function land(lifted: NonNullable<Press["lifted"]>, row: string) {
    const { ghost } = lifted;
    const found = tree.current?.querySelector<HTMLElement>(`[data-row="${CSS.escape(row)}"]`);
    const to = (found?.querySelector<HTMLElement>(".connection-row") ?? found)?.getBoundingClientRect();
    if (!reducedMotion()) {
      ghost.classList.add("landing");
      const end = to && to.height > 0
        ? { transform: `translate(${to.left - lifted.left}px, ${to.top - lifted.top}px)`, width: `${to.width}px` }
        // Where it went is not shown (a filter hides it).
        : { opacity: 0 };
      await ghost.animate([{}, end], { ...motion(), fill: "forwards" }).finished.catch(() => undefined);
    }
    // The row shows in the same frame its copy goes.
    flushSync(() => setState(null));
    ghost.remove();
  }

  async function letGo(current: Press, cancelled: boolean) {
    const { item, lifted, folder } = current;
    if (!lifted) return;
    settling.current = true;
    try {
      let row = rowIdOf(item);
      if (!cancelled && folder !== null && folder !== item.from) {
        const before = tree.current ? places(tree.current) : new Map<string, number>();
        const now = await latest.current.move(item, folder);
        if (now !== null) {
          row = now;
          flushSync(() => {
            latest.current.openFolder(item.scope, folder);
            setState({ kind: "landing", row });
          });
          const list = tree.current;
          list?.querySelector(`[data-row="${CSS.escape(row)}"]`)?.scrollIntoView({ block: "nearest" });
          if (list && !reducedMotion()) slide(list, before, row);
        }
      }
      setState({ kind: "landing", row });
      await land(lifted, row);
    } finally {
      lifted.ghost.remove();
      setState(null);
      settling.current = false;
    }
  }

  /** The folder at the pointer: the block it is over, or its own scope's root over the tree's
   *  empty space. */
  function placeAt(x: number, y: number, item: DragItem): DropPlace | null {
    const at = document.elementFromPoint(x, y);
    if (!at || !tree.current?.contains(at)) return null;
    const marked = at.closest<HTMLElement>("[data-drop-folder]");
    if (marked) return { scope: marked.dataset.dropScope ?? "", folder: marked.dataset.dropFolder ?? "" };
    return at === tree.current ? { scope: item.scope, folder: "" } : null;
  }

  /** A press on a row that can be dragged (its `onPointerDown`). */
  function start(e: React.PointerEvent<HTMLElement>, item: DragItem) {
    if (e.button !== 0 || press.current || settling.current) return;
    // A row's buttons are not a handle, but a folder's row is one button.
    const button = (e.target as Element).closest("button, input, a");
    if (button && !button.classList.contains("connection-folder-toggle")) return;
    let frame = 0;
    let opening = 0;

    const current: Press = {
      item, pointer: e.pointerId, row: e.currentTarget, startX: e.clientX, startY: e.clientY, x: e.clientX, y: e.clientY, lifted: null, folder: null,
      stop() {
        cancelAnimationFrame(frame);
        window.clearTimeout(opening);
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        window.removeEventListener("blur", onCancel);
        window.removeEventListener("keydown", onKey, true);
      },
    };

    const aim = () => {
      const folder = dropFolder(item, placeAt(current.x, current.y, item));
      if (folder === current.folder) return;
      current.folder = folder;
      setState({ kind: "dragging", item, target: folder === item.from ? null : folder });
      window.clearTimeout(opening);
      if (folder !== null && latest.current.folderClosed(item.scope, folder)) {
        opening = window.setTimeout(() => latest.current.openFolder(item.scope, folder), OPEN_FOLDER_MS);
      }
    };
    // Near the tree's edges it scrolls, also while the pointer is still.
    const scroll = () => {
      frame = 0;
      const list = tree.current;
      if (!list) return;
      const { top, bottom, left, right } = list.getBoundingClientRect();
      const by = current.x < left || current.x > right ? 0 : edgeScroll(current.y, top, bottom);
      const was = list.scrollTop;
      if (by !== 0) list.scrollTop += by;
      if (list.scrollTop === was) return;
      aim();
      frame = requestAnimationFrame(scroll);
    };
    const onMove = (event: PointerEvent) => {
      if (event.pointerId !== current.pointer) return;
      current.x = event.clientX;
      current.y = event.clientY;
      if (!current.lifted) {
        if (Math.hypot(current.x - current.startX, current.y - current.startY) < DRAG_THRESHOLD) return;
        // On the tree, not on the row: the row may be drawn again while it is dragged.
        tree.current?.setPointerCapture(current.pointer);
        current.lifted = lift(current.row);
        setState({ kind: "dragging", item, target: null });
      }
      current.lifted.ghost.style.transform = `translate(${current.x - current.startX}px, ${current.y - current.startY}px)`;
      aim();
      if (frame === 0) frame = requestAnimationFrame(scroll);
    };
    const end = (cancelled: boolean) => {
      current.stop();
      press.current = null;
      if (!current.lifted) return;
      if (tree.current?.hasPointerCapture(current.pointer)) tree.current.releasePointerCapture(current.pointer);
      void letGo(current, cancelled);
    };
    const onUp = (event: PointerEvent) => {
      if (event.pointerId !== current.pointer) return;
      if (current.lifted) swallowClick();
      end(false);
    };
    const onCancel = () => end(true);
    // Escape puts it back where it was.
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !current.lifted) return;
      event.preventDefault();
      event.stopPropagation();
      end(true);
    };
    press.current = current;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    window.addEventListener("blur", onCancel);
    window.addEventListener("keydown", onKey, true);
  }

  return { state, start };
}

/** A drag ends with a click on whatever is there: it must not act. */
function swallowClick() {
  const swallow = (event: MouseEvent) => {
    event.stopPropagation();
    event.preventDefault();
  };
  window.addEventListener("click", swallow, { capture: true, once: true });
  window.setTimeout(() => window.removeEventListener("click", swallow, true), 0);
}
