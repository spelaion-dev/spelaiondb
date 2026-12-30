// The questions before the app ends (src/endQuestions.ts, SDB-813), run by `npm run build` with
// `node --test`: the tabs are kept before a yes, and an update waits for the question of quitting.
import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate as turn } from "node:timers/promises";
import { answerAskedBefore, endQuestions, keptInTime } from "../src/endQuestions.ts";

/** The questions over a pretend page and core: `said` is what they did, in order, and
 *  `answers[ending](yes)` is the person's answer. `broken` steps fail. */
function rig(broken = [], keepLimitMs = 5_000, unread = []) {
  const said = [];
  const answers = {};
  const step = (name) => async (value) => {
    await turn();
    said.push(value === undefined ? name : `${name} ${value}`);
    if (broken.includes(name)) throw new Error(name);
    return [];
  };
  const questions = endQuestions({
    mayEnd: (ending) => {
      said.push(`ask ${ending}`);
      return new Promise((resolve, reject) => {
        answers[ending] = (yes) => (yes === "fails" ? reject(new Error("page")) : resolve(yes));
      });
    },
    keepTabs: broken.includes("stuck") ? () => (said.push("keep"), new Promise(() => {})) : async () => [...await step("keep")(), ...unread],
    mayLoseTabs: (ending, notKept) => {
      said.push(`lose ${ending} ${"unread" in notKept ? `new of ${notKept.unread}` : notKept.reason}`);
      return new Promise((resolve) => { answers.lose = resolve; });
    },
    quitAsking: step("asking"),
    quitApp: step("quit"),
    quitCancelled: step("stay"),
    updateAnswer: step("install"),
  }, keepLimitMs);
  return { questions, said, answers };
}

async function settled() {
  for (let i = 0; i < 10; i++) await turn();
}

test("the tabs are kept before the yes that installs the update", async () => {
  const { questions, said, answers } = rig();
  const done = questions.install();
  await settled();
  assert.deepEqual(said, ["ask install"], "nothing is answered while the person decides");
  answers.install(true);
  await done;
  assert.deepEqual(said, ["ask install", "keep", "install true"]);
});

test("quitting keeps the tabs first too", async () => {
  const { questions, said, answers } = rig();
  const done = questions.quit();
  await settled();
  answers.quit(true);
  await done;
  assert.deepEqual(said, ["asking", "ask quit", "keep", "quit"]);
});

test("tabs that cannot be written are lost only if the person says so (SDB-816)", async () => {
  for (const [ending, yes, end] of [
    ["install", true, "install true"], ["install", false, "install false"], ["quit", true, "quit"], ["quit", false, "stay"],
  ]) {
    const { questions, said, answers } = rig(["keep"]);
    const done = questions[ending]();
    await settled();
    answers[ending](true);
    await settled();
    const before = [...(ending === "quit" ? ["asking"] : []), `ask ${ending}`, "keep", `lose ${ending} keep`];
    assert.deepEqual(said, before, "nothing ends while the person decides");
    answers.lose(yes);
    await done;
    assert.deepEqual(said, [...before, end]);
  }
});

test("the new tabs of a folder whose kept ones were not read are asked about, and only those (SDB-830)", async () => {
  const { questions, said, answers } = rig([], 5_000, ["/held"]);
  const done = questions.quit();
  await settled();
  answers.quit(true);
  await settled();
  assert.deepEqual(said, ["asking", "ask quit", "keep", "lose quit new of /held"]);
  answers.lose(false);
  await done;
  assert.equal(said.at(-1), "stay");
});

test("tabs that take too long do not hold the end of the app (SDB-816)", async () => {
  const { questions, said, answers } = rig(["stuck"], 20);
  const done = questions.quit();
  await settled();
  answers.quit(true);
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.deepEqual(said, ["asking", "ask quit", "keep", "lose quit null"]);
  answers.lose(true);
  await done;
  assert.equal(said.at(-1), "quit");
});

test("an update heard of twice is asked about once (SDB-816)", async () => {
  const { questions, said, answers } = rig();
  const quitting = questions.quit();
  await settled();
  const twice = [questions.install(), questions.install()];
  answers.quit(false);
  await quitting;
  await settled();
  twice.push(questions.install());
  answers.install(false);
  await Promise.all(twice);
  await settled();
  assert.deepEqual(said, ["asking", "ask quit", "stay", "ask install", "install false"]);
  const again = questions.install();
  await settled();
  answers.install(true);
  await again;
  assert.deepEqual(said.slice(5), ["ask install", "keep", "install true"], "and the next update asks");
});

test("a no, and a question that fails, install nothing", async () => {
  for (const answer of [false, "fails"]) {
    const { questions, said, answers } = rig();
    const done = questions.install();
    await settled();
    answers.install(answer);
    await done;
    assert.deepEqual(said, ["ask install", "install false"]);
  }
});

test("an update that is ready while quitting is asked about waits, and asks if the app stays", async () => {
  const { questions, said, answers } = rig();
  const quitting = questions.quit();
  await settled();
  const installing = questions.install();
  await settled();
  assert.deepEqual(said, ["asking", "ask quit"], "one question at a time");
  answers.quit(false);
  await quitting;
  await settled();
  assert.deepEqual(said, ["asking", "ask quit", "stay", "ask install"]);
  answers.install(true);
  await installing;
  assert.deepEqual(said.slice(4), ["keep", "install true"]);
});

test("an update that asks while the last answer is on its way is asked about (SDB-816)", async () => {
  const said = [];
  const got = [];
  const questions = endQuestions({
    mayEnd: async (ending) => { said.push(`ask ${ending}`); return false; },
    // The core takes its time to say that it got the answer.
    updateAnswer: (yes) => (said.push(`install ${yes}`), new Promise((resolve) => got.push(resolve))),
  });
  const first = questions.install();
  await settled();
  const next = questions.install();
  got[0]();
  await first;
  await settled();
  assert.deepEqual(said, ["ask install", "install false", "ask install", "install false"]);
  got[1]();
  await next;
});

test("a request to quit while a question is open only says that the page is alive", async () => {
  const { questions, said, answers } = rig();
  const installing = questions.install();
  await settled();
  await questions.quit();
  assert.deepEqual(said, ["ask install", "asking"]);
  answers.install(false);
  await installing;
  const again = questions.quit();
  await settled();
  answers.quit(false);
  await again;
  assert.deepEqual(said.slice(2), ["install false", "asking", "ask quit", "stay"], "and the next one asks");
});

test("what was asked before the page listened is asked once it does (SDB-816, SDB-820)", async () => {
  for (const [asked, expected] of [
    [{ quit: true, install: false }, ["quit"]],
    [{ quit: false, install: true }, ["install"]],
    [{ quit: true, install: true }, ["quit", "install"]],
    [{ quit: false, install: false, close: null }, []],
    [{ quit: false, install: false, close: { install: true } }, ["close true"]],
  ]) {
    const said = [];
    let listening;
    const done = answerAskedBefore([new Promise((resolve) => { listening = resolve; }), null], {
      listens: async () => { said.push("listens"); return asked; },
      quit: async () => { said.push("quit"); },
      install: async () => { said.push("install"); },
      close: async (install) => { said.push(`close ${install}`); },
    });
    await settled();
    assert.deepEqual(said, [], "the core is told only once the page listens");
    listening();
    await done;
    assert.deepEqual(said, ["listens", ...expected]);
  }
});

test("a close and an update that waited for the page are both asked, the close first (SDB-824)", async () => {
  const { questions, said, answers } = rig();
  await answerAskedBefore([], {
    listens: async () => ({ quit: true, install: true, close: null }),
    quit: questions.quit,
    install: questions.install,
    close: async () => undefined,
  });
  await settled();
  assert.deepEqual(said, ["asking", "ask quit"]);
  answers.quit(false);
  await settled();
  assert.deepEqual(said, ["asking", "ask quit", "stay", "ask install"]);
  answers.install(false);
  await settled();
  assert.equal(said.at(-1), "install false");
});

test("tabs are kept in time, or it is said why not (SDB-824)", async () => {
  assert.equal(await keptInTime(async () => []), null);
  assert.deepEqual(await keptInTime(async () => ["/held"]), { unread: ["/held"] });
  assert.deepEqual(await keptInTime(async () => { throw new Error("full disk"); }), { reason: "full disk" });
  assert.deepEqual(await keptInTime(() => new Promise(() => {}), 5), { reason: null });
});

test("a page that cannot listen does not say that it does", async () => {
  const said = [];
  await answerAskedBefore([Promise.reject(new Error("no events"))], {
    listens: async () => { said.push("listens"); return { quit: true, install: true }; },
    quit: async () => { said.push("quit"); },
    install: async () => { said.push("install"); },
  });
  assert.deepEqual(said, []);
});
