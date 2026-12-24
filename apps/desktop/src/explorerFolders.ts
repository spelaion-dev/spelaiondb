// The explorer's connection folders as paths (`prod/eu`), and where a dragged connection or
// folder may drop (SDB-717). The core checks every move again; this only decides what the tree
// offers. Pure (no store, no DOM), so its tests can use it.

/** What is being dragged. */
export type DragItem =
  | { kind: "connection"; tag: string; scope: string; from: string }
  | { kind: "folder"; scope: string; path: string; from: string };

/** A place it can be over: a folder of a scope (`""`: none, the scope's root). */
export interface DropPlace {
  scope: string;
  folder: string;
}

/** The folder a folder is in, or `""`. */
export function parentFolder(path: string): string {
  const cut = path.lastIndexOf("/");
  return cut < 0 ? "" : path.slice(0, cut);
}

/** A folder's own name. */
export function folderName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

/** Whether `path` is `folder` or inside it. */
export function insideFolder(path: string, folder: string): boolean {
  return path === folder || path.startsWith(`${folder}/`);
}

/** The folder `item` would go to if dropped on `place`, or null where it cannot: another
 *  scope's (a connection moves only among its own scope's folders, ADR-075), or a folder into
 *  itself. */
export function dropFolder(item: DragItem, place: DropPlace | null): string | null {
  if (!place || place.scope !== item.scope) return null;
  switch (item.kind) {
    case "connection":
      return place.folder;
    case "folder":
      return insideFolder(place.folder, item.path) ? null : place.folder;
    default: {
      const unknown: never = item;
      return unknown;
    }
  }
}

/** How far to scroll this frame with the pointer at `y` over a list from `top` to `bottom`:
 *  faster the nearer the edge, 0 away from both. */
export function edgeScroll(y: number, top: number, bottom: number, edge = 28, fastest = 12): number {
  if (y < top + edge) return -Math.ceil(fastest * Math.min(1, (top + edge - y) / edge));
  if (y > bottom - edge) return Math.ceil(fastest * Math.min(1, (y - (bottom - edge)) / edge));
  return 0;
}

/** What names a row of the tree in the page (`data-row`), so a drag finds it again where it
 *  landed: a connection's, by its `connectionTag`, or a folder's. */
export function connectionRowId(tag: string): string {
  return `connection:${tag}`;
}

export function folderRowId(scope: string, path: string): string {
  return `folder:${JSON.stringify([scope, path])}`;
}
