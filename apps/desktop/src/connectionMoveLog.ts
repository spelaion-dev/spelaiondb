// What the page remembers of the connections that moved to another folder while it is open
// (SDB-717). A connection's identity is its file's path, so a move changes it, but its sessions
// stay open in the core under the keys they were opened with, and what was waiting for an answer
// when it moved still holds the identity from before.
//
// Pure (no store), so its tests can use it.

import { connectionOfTag, connectionTag, databaseOf, onDatabase, sameConnection, type ConnectionKey } from "./connectionIdentity.ts";

/** One connection's identity before and after a move. */
export interface ConnectionMove {
  from: ConnectionKey;
  to: ConnectionKey;
}

/** Each batch moved at once (one connection, or every one in a folder), in order. */
const batches: ConnectionMove[][] = [];

/** By a connection's tag now: the identity its explorer sessions' keys are made of. Only those
 *  that moved are here; any other's is its own. */
const openedAs = new Map<string, ConnectionKey>();

/** Where `moves` leaves `key`, with its database; itself when it did not move. */
export function afterMoves(moves: readonly ConnectionMove[], key: ConnectionKey): ConnectionKey {
  const move = moves.find((item) => sameConnection(item.from, key));
  return move ? onDatabase(move.to, databaseOf(key)) : key;
}

const own = (key: ConnectionKey) => connectionTag(onDatabase(key, null));

/** Records what moved. Once per move: each one is a step from where the last left it. */
export function recordMoves(moves: readonly ConnectionMove[]) {
  if (moves.length === 0) return;
  const sessions = moves.map((move) => ({ to: own(move.to), key: openedAs.get(own(move.from)) ?? onDatabase(move.from, null) }));
  batches.push([...moves]);
  // A connection made later where one was must not answer to its sessions. No file's path has
  // an empty part, so this names no connection.
  for (const { from } of moves) openedAs.set(own(from), { folder: from.folder, id: `${from.id}//${batches.length}` });
  for (const { to, key } of sessions) openedAs.set(to, key);
}

/** Where the record stands, taken before waiting for something (`movedSince`). */
export function moveMark(): number {
  return batches.length;
}

/** The identity now of what was `key` at `mark`. */
export function movedSince(mark: number, key: ConnectionKey): ConnectionKey {
  return batches.slice(mark).reduce((now, moves) => afterMoves(moves, now), key);
}

/** The identity a connection's explorer sessions are keyed by: the one it had when the page
 *  first knew it. */
export function sessionIdentity(key: ConnectionKey): ConnectionKey {
  const first = openedAs.get(own(key));
  return first ? onDatabase(first, databaseOf(key)) : key;
}

/** The connection now whose sessions are keyed by `identity`. */
export function connectionOfSession(identity: ConnectionKey): ConnectionKey {
  for (const [tag, first] of openedAs) {
    if (!sameConnection(first, identity)) continue;
    const now = connectionOfTag(tag);
    if (now) return onDatabase(now, databaseOf(identity));
  }
  return identity;
}
