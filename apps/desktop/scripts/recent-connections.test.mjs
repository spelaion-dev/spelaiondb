// The welcome screen's recent connections (src/recentConnections.ts, SDB-603), run by
// `npm run build` with `node --test`.
import assert from "node:assert/strict";
import test from "node:test";
import { WELCOME_RECENT_CONNECTIONS, recentDetail, shownRecentConnections, usedWhen } from "../src/recentConnections.ts";

const listed = (folder, id, extra = {}) => ({ folder, id, name: id, host: null, ...extra });
const used = (folder, id, usedMs) => ({ connection: { folder, id }, usedMs });

test("only the connections the explorer lists now, newest first", () => {
  const connections = [listed("/shop", "prod/orders"), listed(null, "~/local"), listed("/crm", "prod/orders")];
  const shown = shownRecentConnections(
    [
      used("/shop", "prod/orders", 10),
      used(null, "~/local", 30),
      // Deleted, or its folder is closed or not trusted: not listed, so not shown.
      used("/closed", "prod/orders", 40),
      used(null, "~/deleted", 50),
      used("/crm", "prod/orders", 20),
    ],
    connections,
  );
  assert.deepEqual(
    shown.map((item) => [item.connection.folder, item.connection.id, item.usedMs]),
    [
      [null, "~/local", 30],
      ["/crm", "prod/orders", 20],
      ["/shop", "prod/orders", 10],
    ],
  );
});

test("a renamed connection shows its new name", () => {
  const [item] = shownRecentConnections([used(null, "~/local", 1)], [listed(null, "~/local", { name: "Renamed" })]);
  assert.equal(item.connection.name, "Renamed");
});

test("at most the welcome screen's count", () => {
  const connections = Array.from({ length: 12 }, (_, i) => listed(null, `~/c${i}`));
  const recent = connections.map((c, i) => used(null, c.id, i));
  const shown = shownRecentConnections(recent, connections);
  assert.equal(shown.length, WELCOME_RECENT_CONNECTIONS);
  assert.equal(shown[0].connection.id, "~/c11");
});

test("the detail is the host, or the id for a file database", () => {
  assert.equal(recentDetail({ host: "db.example.com", id: "prod/orders" }), "db.example.com");
  assert.equal(recentDetail({ host: null, id: "~/local" }), "~/local");
  assert.equal(recentDetail({ host: " ", id: "~/local" }), "~/local");
});

test("when it was used, in the largest whole unit", () => {
  const now = Date.UTC(2026, 11, 7, 12);
  const ago = (ms) => usedWhen(now - ms, now);
  const minute = 60_000;
  const hour = 60 * minute;
  const day = 24 * hour;
  assert.deepEqual(ago(5_000), { value: 0, unit: "second" });
  // A time ahead of this clock is now, never "in 2 minutes".
  assert.deepEqual(ago(-2 * minute), { value: 0, unit: "second" });
  assert.deepEqual(ago(3 * minute), { value: -3, unit: "minute" });
  assert.deepEqual(ago(5 * hour), { value: -5, unit: "hour" });
  assert.deepEqual(ago(day), { value: -1, unit: "day" });
  assert.deepEqual(ago(15 * day), { value: -2, unit: "week" });
  assert.deepEqual(ago(90 * day), { value: -3, unit: "month" });
  assert.deepEqual(ago(800 * day), { value: -2, unit: "year" });
});
