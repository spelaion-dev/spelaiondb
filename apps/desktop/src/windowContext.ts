// What this window shows (SDB-30, ADR-083), as the core's registry says it: the main window,
// a connection's window or a tab's results window. Read once before the first render
// (`main.tsx`) and never changed (a moved connection's window only follows its new
// identity): a window shows the same thing until it closes. The same answer says what the page
// before left open, when the window loaded its page again (SDB-791).
//
// Every window is a view over the one core, so session keys must never collide between
// windows: a window other than the main one prefixes its keys with its label
// (`connection-2/tab-1`, `connection-2/meta:[null,"~/shop"]`). The core keeps keys opaque and records
// which window opened each session, to close only that window's sessions with it.

import type { EndedPageItem, PageStartItem, WindowContextItem } from "./bindings";
import { connectionOfTag, connectionTag, type ConnectionKey } from "./connectionIdentity.ts";
import { afterMoves, connectionOfSession, sessionIdentity, type ConnectionMove } from "./connectionMoveLog.ts";

let current: WindowContextItem = { kind: "main" };
let ended: EndedPageItem | null = null;

export function pageStarted(start: PageStartItem) {
  current = start.context;
  ended = start.ended ?? null;
}

/** What the page before this one left open in this window, closed as this one started
 *  (SDB-791); null on the window's first page, or when it left nothing. */
export function endedPage(): EndedPageItem | null {
  return ended;
}

export function windowContext(): WindowContextItem {
  return current;
}

/** The label of this window, as the core named it. */
export function windowLabel(): string {
  switch (current.kind) {
    case "main":
      return "main";
    case "connection":
    case "results":
      return current.label;
    default:
      return unknownWindow(current);
  }
}

/** What this window's session keys start with: nothing in the main window. */
export function sessionPrefix(): string {
  return current.kind === "main" ? "" : `${current.label}/`;
}

/** The explorer's session on a connection, in this window: keyed by its folder and its id
 *  (ADR-075), so two folders' connections of the same id never share one. A connection moved
 *  to another folder keeps the key its session was opened with (SDB-717). */
export function explorerSession(connection: ConnectionKey): string {
  return `${sessionPrefix()}meta:${connectionTag(sessionIdentity(connection))}`;
}

/** The connection whose explorer session in this window `session` is, or null. */
export function explorerConnectionOf(session: string): ConnectionKey | null {
  const prefix = `${sessionPrefix()}meta:`;
  const identity = session.startsWith(prefix) ? connectionOfTag(session.slice(prefix.length)) : null;
  return identity === null ? null : connectionOfSession(identity);
}

/** The connection this window was opened for, or null in the main window. */
export function windowConnection(): ConnectionKey | null {
  return current.kind === "connection" ? { folder: current.connection.folder ?? null, id: current.connection.id } : null;
}

/** A connection's own window follows its connection to another folder (SDB-717). */
export function followWindowConnection(moves: readonly ConnectionMove[]) {
  const connection = windowConnection();
  if (current.kind === "connection" && connection !== null) current = { ...current, connection: afterMoves(moves, connection) };
}

function unknownWindow(context: never): never {
  throw new Error(`unknown window: ${JSON.stringify(context)}`);
}
