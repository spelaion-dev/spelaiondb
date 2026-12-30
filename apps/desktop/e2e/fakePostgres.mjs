// A pretend PostgreSQL for steps that are about where a connection goes and with which password,
// so they need no testing/docker and CI runs them. It asks for the password in clear, lets anyone
// in, and keeps each login. What it is asked is answered by `ANSWERS`, and by no rows otherwise:
// enough for a session to open, list its databases and run `select current_database()`.

import { once } from "node:events";
import { createServer } from "node:net";

const TEXT = 25; // the type `text`

/** One row of one text column for each value, for the first pattern the SQL matches. */
const ANSWERS = [
  [/current_setting\('server_version'\)/i, () => ["17.0"]],
  [/version\(\)/i, () => ["PostgreSQL 17.0 on x86_64, pretended by the smoke test"]],
  [/from\s+(pg_catalog\.)?pg_database/i, ({ databases }) => databases],
  [/^\s*select current_database\(\)/i, ({ database }) => [database]],
  [/^\s*select 1\b/i, () => ["1"]],
  [/^\s*show\s+(transaction_read_only|default_transaction_read_only)/i, () => ["off"]],
];

const int16 = (n) => { const b = Buffer.alloc(2); b.writeInt16BE(n); return b; };
const int32 = (n) => { const b = Buffer.alloc(4); b.writeInt32BE(n); return b; };
const text = (s) => Buffer.from(`${s}\0`);
const message = (kind, ...parts) => {
  const body = Buffer.concat(parts);
  return Buffer.concat([Buffer.from(kind), int32(body.length + 4), body]);
};
const ready = message("Z", Buffer.from("I"));
const columns = message("T", int16(1), text("value"), int32(0), int16(0), int32(TEXT), int16(-1), int32(-1), int16(0));
const returnsRows = (sql) => /^\s*(select|show|with|values)\b/i.test(sql);

/** Starts one that has `databases`. `logins` has a `{ database, user, password }` for each session
 *  opened, and `asked` the SQL, in order. `close()` ends it and its sessions. */
export async function fakePostgres(databases) {
  const logins = [];
  const asked = [];
  const sockets = new Set();
  const server = createServer((socket) => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    socket.on("error", () => {});
    let pending = Buffer.alloc(0);
    let session = null;
    let prepared = new Map();
    let portal = "";

    const rows = (sql) => {
      asked.push(sql);
      const answer = ANSWERS.find(([pattern]) => pattern.test(sql));
      const values = answer ? answer[1]({ databases, database: session.database }) : [];
      const sent = values.map((value) => message("D", int16(1), int32(Buffer.byteLength(value)), Buffer.from(value)));
      return Buffer.concat([...sent, message("C", text(returnsRows(sql) ? `SELECT ${values.length}` : sql.trim().split(/\s+/)[0].toUpperCase()))]);
    };
    const cut = (body, at) => { const end = body.indexOf(0, at); return [body.toString("utf8", at, end), end + 1]; };

    const answers = {
      p: (body) => {
        logins.push({ ...session, password: cut(body, 0)[0] });
        const says = ["server_version", "17.0", "server_encoding", "UTF8", "client_encoding", "UTF8"];
        const parameters = [];
        for (let i = 0; i < says.length; i += 2) parameters.push(message("S", text(says[i]), text(says[i + 1])));
        return Buffer.concat([message("R", int32(0)), ...parameters, message("K", int32(1), int32(1)), ready]);
      },
      Q: (body) => {
        const sql = cut(body, 0)[0];
        return Buffer.concat([...(returnsRows(sql) ? [columns] : []), rows(sql), ready]);
      },
      P: (body) => {
        const [name, at] = cut(body, 0);
        prepared.set(name, cut(body, at)[0]);
        return message("1");
      },
      D: (body) => {
        const sql = prepared.get(cut(body, 1)[0]) ?? "";
        const parameters = Math.max(0, ...[...sql.matchAll(/\$(\d+)/g)].map((m) => Number(m[1])));
        const described = returnsRows(sql) ? columns : message("n");
        if (body[0] !== "S".charCodeAt(0)) return described;
        return Buffer.concat([message("t", int16(parameters), ...Array.from({ length: parameters }, () => int32(TEXT))), described]);
      },
      B: (body) => {
        portal = prepared.get(cut(body, cut(body, 0)[1])[0]) ?? "";
        return message("2");
      },
      E: () => rows(portal),
      C: () => message("3"),
      S: () => ready,
      H: () => Buffer.alloc(0),
      X: () => { socket.end(); return Buffer.alloc(0); },
    };

    socket.on("data", (data) => {
      pending = Buffer.concat([pending, data]);
      while (pending.length >= (session ? 5 : 4)) {
        const head = session ? 1 : 0;
        const length = pending.readInt32BE(head);
        if (pending.length < head + length) return;
        const kind = String.fromCharCode(pending[0]);
        const body = pending.subarray(head + 4, head + length);
        pending = pending.subarray(head + length);
        if (session) {
          socket.write(answers[kind]?.(body) ?? message("E", text("SERROR"), Buffer.from([0])));
          continue;
        }
        const code = body.readInt32BE(0);
        if (code === 80877103 || code === 80877104) {
          socket.write("N"); // no TLS
        } else if (code === 80877102) {
          socket.end(); // a cancel
        } else {
          const said = body.toString("utf8", 4).split("\0");
          const field = (name) => said[said.indexOf(name) + 1];
          session = { database: field("database"), user: field("user") };
          socket.write(message("R", int32(3))); // the password, in clear
        }
      }
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return {
    port: server.address().port,
    logins,
    asked,
    close: async () => {
      for (const socket of sockets) socket.destroy();
      server.close();
      await once(server, "close");
    },
  };
}
