// Moving connections and their folders in the explorer: drag and drop, and "Move to folder…" in
// their menus. The core moves the files, their stored passwords and what repository trust pinned
// for them (a move never makes a changed connection trusted, ADR-022), and their explorer
// settings follow. A connection in use moves too (SDB-717): its sessions stay open in the core,
// and here everything that names it follows its new identity. Nothing connects or runs again.

import { call, commands, type ConnectionItem } from "./api";
import type { ConnectionMoveItem, MovedItem } from "./bindings";
import { refreshConnections } from "./components/Sidebar";
import { connectionTag, holdsConnection, keyOf, type ConnectionKey } from "./connectionKey";
import { recordMoves, type ConnectionMove } from "./connectionMoveLog";
import { useApp } from "./store";
import { followWindowConnection } from "./windowContext";

/** A connection's folder path as the core takes it: `prod/eu`, or `""` for none. */
export function folderOf(connection: ConnectionItem): string {
  return connection.folders.join("/");
}

/** The explorer nodes that were connected when they moved, by their new `connectionTag`: whether
 *  each was expanded. The node drawn in the new place takes its entry and goes on with the
 *  session that is still open. */
const resuming = new Map<string, boolean>();

/** Takes what a moved connection's node goes on with, if it was connected. */
export function takeResumed(connection: ConnectionKey): { open: boolean } | null {
  const tag = connectionTag(connection);
  const open = resuming.get(tag);
  resuming.delete(tag);
  return open === undefined || !holdsConnection(useApp.getState().explorerConnected, connection) ? null : { open };
}

/** Makes everything this window holds follow `moves`. Exactly once per move: the window that
 *  asked does it from the core's answer, the others from its event. */
export function applyMoves(moves: ConnectionMove[]) {
  if (moves.length === 0) return;
  const { explorerConnected, openConnections } = useApp.getState();
  for (const { from, to } of moves) {
    if (holdsConnection(explorerConnected, from)) resuming.set(connectionTag(to), holdsConnection(openConnections, from));
  }
  recordMoves(moves);
  followWindowConnection(moves);
  useApp.getState().connectionsMoved(moves);
}

/** Moves as the core sends them, with whole identities. */
export function movesOf(items: ConnectionMoveItem[]): ConnectionMove[] {
  const whole = ({ folder, id }: { folder?: string | null; id: string }): ConnectionKey => ({ folder: folder ?? null, id });
  return items.map(({ from, to }) => ({ from: whole(from), to: whole(to) }));
}

/** What a move did: the folder it is in now (a moved folder's own path now), and every
 *  connection whose identity changed. */
export interface Moved {
  folder: string;
  moves: ConnectionMove[];
}

async function moved(answer: MovedItem): Promise<Moved> {
  const moves = movesOf(answer.moves);
  useApp.getState().setMoveNotice(answer.warning ?? null);
  await refreshConnections(moves);
  return { folder: answer.folder, moves };
}

/** Moves a connection to `folder` (`""` for none). */
export async function moveConnection(connection: ConnectionItem, folder: string): Promise<Moved> {
  return moved(await call(commands.moveConnection(keyOf(connection), folder)));
}

/** Moves a folder, with everything in it, into the folder `parent` (`""` for none).
 *  `repository`: the open folder whose it is, null for the personal connections'. */
export async function moveFolder(repository: string | null, folder: string, parent: string): Promise<Moved> {
  return moved(await call(commands.moveConnectionFolder(repository, folder, parent)));
}

/** Creates an empty folder, shows it and returns its path as the core wrote it. */
export async function createFolder(repository: string | null, folder: string): Promise<string> {
  const path = await call(commands.createConnectionFolder(repository, folder));
  await refreshConnections();
  useApp.getState().revealFolder(repository ?? "", path);
  return path;
}

/** Deletes a folder that holds nothing; the core refuses any other. */
export async function deleteFolder(repository: string | null, folder: string): Promise<void> {
  await call(commands.deleteConnectionFolder(repository, folder));
  await refreshConnections();
}
