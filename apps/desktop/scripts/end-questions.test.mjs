// The questions before the app ends (src/endQuestions.ts, SDB-813), run by `npm run build` with
// `node --test`: the tabs are kept before a yes, and an update waits for the question of quitting.
import assert from "node:assert/strict";
import test from "node:test";
import { setImmediate as turn } from "node:timers/promises";
import { endQuestions } from "../src/endQuestions.ts";

/** The questions over a pretend page and core: `said` is what they did, in order, and
 *  `answers[ending](yes)` is the person's answer. `broken` steps fail. */
function rig(broken = []) {
  const said = [];
  const answers = {};
  const step = (name) => async (value) => {
    await turn();
    said.push(value === undefined ? name : `${name} ${value}`);
    if (broken.includes(name)) throw new Error(name);
  };
  const questions = endQuestions({
    mayEnd: (ending) => {
      said.push(`ask ${ending}`);
      return new Promise((resolve, reject) => {
        answers[ending] = (yes) => (yes === "fails" ? reject(new Error("page")) : resolve(yes));
      });
    },
    keepTabs: step("keep"),
    quitAsking: step("asking"),
    quitApp: step("quit"),
    quitCancelled: step("stay"),
    updateAnswer: step("install"),
  });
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

test("tabs that cannot be written do not keep the app from ending", async () => {
  const { questions, said, answers } = rig(["keep"]);
  const done = questions.install();
  await settled();
  answers.install(true);
  await done;
  assert.deepEqual(said, ["ask install", "keep", "install true"]);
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
