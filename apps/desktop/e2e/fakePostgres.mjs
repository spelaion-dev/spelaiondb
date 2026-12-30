// A PostgreSQL that is only its front door, for the smoke test's steps about who gets which
// password (SDB-853), which need no testing/docker: it asks for the password, keeps every login
// it was sent, says its version and lists its databases. Anything else it is asked has no rows.
import { once } from "node:events";
import { createServer } from "node:net";

const TEXT = 25;
const int16 = (n) => { const b = Buffer.alloc(2); b.writeInt16BE(n); return b; };
const int32 = (n) => { const b = Buffer.alloc(4); b.writeInt32BE(n); return b; };
const text = (s) => Buffer.from(`${s}\0`);
/** One message of the protocol: its letter, its length and its parts. */
const message = (type, ...parts) => {
  const body = Buffer.concat(parts);
  return Buffer.concat([Buffer.from(type), int32(body.length + 4), body]);
};
const ready = message("Z", Buffer.from("I"));
const refused = (code, reason) => message("E", text("SFATAL"), text(`C${code}`), text(`M${reason}`), Buffer.from([0]));

/** The rows of the few queries it knows, one column each. */
function rowsOf(sql, databases) {
  if (/^\s*select version\(\)/i.test(sql)) return ["PostgreSQL 17.2 on x86_64-pc-linux-gnu"];
  if (/current_setting\('server_version'\)/i.test(sql)) return ["17.2"];
  if (/from pg_catalog\.pg_database/i.test(sql)) return databases;
  return null;
}

/** Listens on a free port of this computer. `logins` has every `{ user, password, database }`
 *  it was sent, let in or not; `firstLogin` settles with the first one. */
export async function fakePostgres({ password, databases }) {
  const logins = [];
  const first = Promise.withResolvers();
  const sockets = new Set();
  const server = createServer((socket) => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    socket.on("error", () => {});
    let pending = Buffer.alloc(0);
    let login = null;
    const statements = new Map();
    const portals = new Map();
    const description = (sql) => rowsOf(sql, databases) === null
      ? message("n")
      : message("T", int16(1), text("value"), int32(0), int16(0), int32(TEXT), int16(-1), int32(-1), int16(0));
    const start = (packet) => {
      const code = packet.readInt32BE(4);
      // TLS and Kerberos are not offered; a cancel has nothing to cancel.
      if (code === 80877103 || code === 80877104) return socket.write("N");
      if (code === 80877102) return socket.end();
      const words = packet.subarray(8).toString().split("\0");
      const said = Object.fromEntries(words.flatMap((word, i) => (i % 2 === 0 && word ? [[word, words[i + 1]]] : [])));
      login = { user: said.user, database: said.database };
      socket.write(message("R", int32(3)));
    };
    const answer = (type, body) => {
      const words = body.toString().split("\0");
      switch (type) {
        case "p":
          logins.push({ ...login, password: words[0] });
          first.resolve();
          if (words[0] !== password) return socket.end(refused("28P01", `password authentication failed for user "${login.user}"`));
          return socket.write(Buffer.concat([
            message("R", int32(0)),
            ...[["server_version", "17.2"], ["client_encoding", "UTF8"]].map(([name, value]) => message("S", text(name), text(value))),
            message("K", int32(1), int32(1)),
            ready,
          ]));
        case "Q":
          return socket.write(Buffer.concat([message("C", text("SELECT 0")), ready]));
        case "P":
          statements.set(words[0], words[1]);
          return socket.write(message("1"));
        case "D": {
          const name = words[0].slice(1);
          if (body[0] !== "S".charCodeAt(0)) return socket.write(description(portals.get(name)));
          const sql = statements.get(name);
          const asks = Math.max(0, ...[...sql.matchAll(/\$(\d+)/g)].map((found) => Number(found[1])));
          return socket.write(Buffer.concat([message("t", int16(asks), ...Array(asks).fill(int32(TEXT))), description(sql)]));
        }
        case "B":
          portals.set(words[0], statements.get(words[1]));
          return socket.write(message("2"));
        case "E": {
          const rows = rowsOf(portals.get(words[0]), databases) ?? [];
          return socket.write(Buffer.concat([
            ...rows.map((row) => message("D", int16(1), int32(Buffer.byteLength(row)), Buffer.from(row))),
            message("C", text(`SELECT ${rows.length}`)),
          ]));
        }
        case "C":
          return socket.write(message("3"));
        case "S":
          return socket.write(ready);
        case "X":
          return socket.end();
        default:
          return undefined;
      }
    };
    socket.on("data", (data) => {
      pending = Buffer.concat([pending, data]);
      // Until the login starts, a message has no letter.
      for (;;) {
        const letter = login === null ? 0 : 1;
        if (pending.length < letter + 4) return;
        const end = letter + pending.readInt32BE(letter);
        if (pending.length < end) return;
        const packet = pending.subarray(0, end);
        pending = pending.subarray(end);
        if (letter === 0) start(packet);
        else answer(String.fromCharCode(packet[0]), packet.subarray(5));
      }
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return {
    port: server.address().port,
    logins,
    firstLogin: first.promise,
    close: () => {
      server.close();
      for (const socket of sockets) socket.destroy();
    },
  };
}
