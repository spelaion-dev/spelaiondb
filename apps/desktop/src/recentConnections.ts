// The recent connections of the welcome screen (SDB-603, ADR-100 point 3) and of the explorer's
// section (SDB-708). The core keeps which
// connections the user opened a session on and when (`RecentConnectionItem`: an identity and a
// time, nothing else); the page shows those the explorer lists now, as it lists them, so a
// deleted connection, one of a folder that is closed or not trusted, or one the core no longer
// lists, is simply not there. A renamed connection shows its new name; a moved one moved its
// place in the core.
//
// Pure (no store, no runtime imports but the identity's), so its tests can use it.

import type { ConnectionItem } from "./api";
import type { RecentConnectionItem_Serialize } from "./bindings";
import { listedConnection } from "./connectionIdentity.ts";

/** How many the welcome screen shows; the core keeps more, so a closed folder's do not push
 *  the others out. */
export const WELCOME_RECENT_CONNECTIONS = 5;

export interface ShownRecentConnection {
  connection: ConnectionItem;
  usedMs: number;
}

/** The recent connections the explorer lists now, newest first, at most `max`. */
export function shownRecentConnections(
  recent: RecentConnectionItem_Serialize[],
  connections: ConnectionItem[],
  max = WELCOME_RECENT_CONNECTIONS,
): ShownRecentConnection[] {
  const shown: ShownRecentConnection[] = [];
  for (const item of [...recent].sort((a, b) => b.usedMs - a.usedMs)) {
    if (shown.length >= max) break;
    const connection = listedConnection(connections, item.connection);
    if (connection) shown.push({ connection, usedMs: item.usedMs });
  }
  return shown;
}

/** What a recent connection's row says about where it is: its server's host name as its file
 *  writes it, or its id for a file database. Never a connection string, a user or a password:
 *  `ConnectionItem` carries none. */
export function recentDetail(connection: Pick<ConnectionItem, "host" | "id">): string {
  return connection.host && connection.host.trim() !== "" ? connection.host : connection.id;
}

/** How long ago `usedMs` was, for `Intl.RelativeTimeFormat` with `numeric: "auto"`: under a
 *  minute (or a time ahead of this clock) is 0 seconds, which it says as "now". */
export function usedWhen(usedMs: number, nowMs: number): { value: number; unit: Intl.RelativeTimeFormatUnit } {
  const seconds = Math.max(0, Math.floor((nowMs - usedMs) / 1000));
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  const days = Math.floor(hours / 24);
  if (minutes < 1) return { value: 0, unit: "second" };
  if (hours < 1) return { value: -minutes, unit: "minute" };
  if (days < 1) return { value: -hours, unit: "hour" };
  if (days < 7) return { value: -days, unit: "day" };
  if (days < 30) return { value: -Math.floor(days / 7), unit: "week" };
  if (days < 365) return { value: -Math.floor(days / 30), unit: "month" };
  return { value: -Math.floor(days / 365), unit: "year" };
}
