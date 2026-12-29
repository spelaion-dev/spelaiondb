// What the app says of a server that was not reached (SDB-790): why, to which host and port, in
// the app's language, with the system's own words once after it.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { addressOf, beyondTunnelText, notReachedText } from "../src/notReached.ts";

const texts = (language) => JSON.parse(readFileSync(new URL(`../src/locales/${language}/editor.json`, import.meta.url), "utf8"));

/** The `sentence` as i18next writes it in `language`. */
function said(language, problem, sentence = notReachedText) {
  const editor = texts(language);
  return sentence(problem, (key, values) => {
    const text = key.split(".").reduce((at, part) => at[part], editor);
    return text.replace(/\{\{(\w+)\}\}/g, (_, name) => {
      assert.notEqual(values[name], undefined, `${key} has no ${name}`);
      return String(values[name]);
    });
  });
}

const problem = (why, rest = {}) => ({ host: "db.example", port: 3306, why, seconds: null, detail: null, ...rest });

test("each reason is said once, with the host and the port, in both languages", () => {
  const unknown = "Host desconocido. (os error 11001)";
  const name = problem("nameNotFound", { detail: unknown });
  assert.equal(said("en", name), `db.example:3306 was not found: check the server's name. The system says: ${unknown}`);
  assert.equal(said("es", name), `db.example:3306 no se encuentra: revisa el nombre del servidor. El sistema dice: ${unknown}`);

  const refused = problem("refused");
  assert.equal(said("en", refused), "db.example:3306 refused the connection: check the port, and that the server is running");
  assert.equal(said("es", refused), "db.example:3306 rechaza la conexión: revisa el puerto y que el servidor esté en marcha");

  const timeout = problem("noAnswer", { seconds: 15 });
  assert.equal(said("en", timeout), "db.example:3306 did not answer in 15 s");
  assert.equal(said("es", timeout), "db.example:3306 no ha respondido en 15 s");

  for (const why of ["noRoute", "noAnswer"]) {
    for (const language of ["en", "es"]) {
      assert.match(said(language, problem(why)), /^db\.example:3306 /);
    }
  }
});

test("a server is written with its port when it has one, an IPv6 address in brackets", () => {
  assert.equal(addressOf({ host: "::1", port: 5432 }), "[::1]:5432");
  assert.equal(addressOf({ host: "[::1]", port: 5432 }), "[::1]:5432");
  assert.equal(addressOf({ host: "cluster0.example.net", port: null }), "cluster0.example.net");
});

test("the end of a tunnel is named with the server it could not reach and its own answer, once", () => {
  const answer = "connect failed: Connection refused";
  const server = { host: "db.internal", port: 5432, answer };
  const ends = [
    [{ end: "ssh", host: "bastion.example", port: 22 }, "SSH server bastion.example:22", "servidor SSH bastion.example:22"],
    [{ end: "proxy", host: "::1", port: 1080 }, "proxy [::1]:1080", "proxy [::1]:1080"],
    [{ end: "ssm", target: "i-0abc" }, "AWS SSM (i-0abc)", "AWS SSM (i-0abc)"],
  ];
  for (const [from, en, es] of ends) {
    const [english, spanish] = ["en", "es"].map((language) => said(language, { ...server, from }, beyondTunnelText));
    assert.ok(english.includes(`${en} could not connect to db.internal:5432: `), english);
    assert.ok(spanish.includes(`${es} no ha podido conectar con db.internal:5432: `), spanish);
    for (const sentence of [english, spanish]) {
      assert.ok(sentence.endsWith(`: ${answer}`), sentence);
      assert.equal(sentence.split(answer).length, 2, sentence);
    }
  }
});

test("behind Kubernetes the resource is named with its port, and the node's answer", () => {
  const problem = { host: "svc/orders", port: 5432, from: { end: "kubernetes" }, answer: "connection refused" };
  assert.equal(
    said("en", problem, beyondTunnelText),
    "Kubernetes could not connect to svc/orders:5432: check the port, and that the database is running in that pod. It answered: connection refused",
  );
  assert.equal(
    said("es", problem, beyondTunnelText),
    "Kubernetes no ha podido conectar con svc/orders:5432: revisa el puerto y que la base de datos esté en marcha en ese pod. Ha respondido: connection refused",
  );
});
