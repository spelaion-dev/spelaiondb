// What the main window asks before the app ends, to quit or to install an update (ADR-031,
// SDB-809, SDB-813): one question at a time, and the open tabs kept before the answer is yes,
// since the way to the installer on Windows ends the app without its last save.

export type Ending = "quit" | "install";

/** What was not kept of the open tabs. */
export type NotKept =
  /** None could be written: why, or null when they took longer than the limit. */
  | { reason: string | null }
  /** Only the new tabs of these folders, whose kept ones were not read (SDB-830). */
  | { unread: string[] };

/** What the questions need from the page and the core. */
export interface EndingSteps {
  /** Asks what ending the app would lose, over every window: true when it may end. */
  mayEnd(ending: Ending): Promise<boolean>;
  /** Has the core write the open tabs as they are now; fails when it could not. The folders whose
   *  new tabs it does not keep. */
  keepTabs(): Promise<string[]>;
  /** Some tabs were not kept: whether the app may end without them. */
  mayLoseTabs(ending: Ending, notKept: NotKept): Promise<boolean>;
  /** Tells the core that the page got its request to quit. */
  quitAsking(): Promise<unknown>;
  quitApp(): Promise<unknown>;
  quitCancelled(): Promise<unknown>;
  updateAnswer(install: boolean): Promise<unknown>;
}

/** How long the end of the app waits for its tabs before it asks: writing them can wait for
 *  something else, such as a connection being moved (SDB-816). */
const KEEP_LIMIT_MS = 5_000;

/** Has the tabs written, within the limit: null once they all are, or what was not kept. */
export async function keptInTime(keepTabs: () => Promise<string[]>, limitMs = KEEP_LIMIT_MS): Promise<NotKept | null> {
  try {
    const unread = await within(keepTabs(), limitMs);
    return unread.length === 0 ? null : { unread };
  } catch (e) {
    return { reason: e === null ? null : e instanceof Error ? e.message : String(e) };
  }
}

/** Settles as `work` does, or fails with `null` after `ms`. */
function within<T>(work: Promise<T>, ms: number): Promise<T> {
  return new Promise((done, fail) => {
    const timer = setTimeout(() => fail(null), ms);
    work.then(done, fail).finally(() => clearTimeout(timer));
  });
}

/** What the core may have asked while nobody listened. */
export interface AskedBeforeSteps {
  /** Tells the core that the page listens, and gets what it asked before. */
  listens(): Promise<{ quit: boolean; install: boolean; close: { install: boolean } | null }>;
  quit(): Promise<void>;
  install(): Promise<void>;
  /** A connection's window: `install` is what the main window ends for. */
  close(install: boolean): Promise<void>;
}

/** Once every one of `listening` is, asks what the core asked before (SDB-816, SDB-820). */
export async function answerAskedBefore(listening: (Promise<unknown> | null)[], steps: AskedBeforeSteps): Promise<void> {
  try {
    await Promise.all(listening);
    const asked = await steps.listens();
    if (asked.quit) void steps.quit();
    if (asked.install) void steps.install();
    if (asked.close) void steps.close(asked.close.install);
  } catch {
    // The core closes a window that does not listen without asking it.
  }
}

export function endQuestions(steps: EndingSteps, keepLimitMs = KEEP_LIMIT_MS) {
  /** The question that is open, settled once it is answered. */
  let open: Promise<void> | null = null;
  /** The update's question, waiting for its turn or open, until it has an answer. */
  let installing: Promise<void> | null = null;

  function ask(question: () => Promise<void>): Promise<void> {
    const asked = question().finally(() => {
      if (open === asked) open = null;
    });
    open = asked;
    return asked;
  }

  async function agreed(ending: Ending): Promise<boolean> {
    if (!(await steps.mayEnd(ending))) return false;
    const notKept = await keptInTime(() => steps.keepTabs(), keepLimitMs);
    // Tabs that could not be written never keep the app from ending: the person decides.
    return notKept === null || steps.mayLoseTabs(ending, notKept);
  }

  /** A second request while a question is open only tells the core that the page is alive. */
  async function quit(): Promise<void> {
    if (open) {
      await steps.quitAsking().catch(() => undefined);
      return;
    }
    // Its turn is taken first: an update heard of at the same time waits for it (SDB-824).
    await ask(async () => {
      await steps.quitAsking().catch(() => undefined);
      try {
        if (await agreed("quit")) await steps.quitApp();
        else await steps.quitCancelled();
      } catch {
        await steps.quitCancelled().catch(() => undefined);
      }
    });
  }

  /** Asks about the update once, however many times the page hears of it (SDB-816). */
  function install(): Promise<void> {
    return (installing ??= askToInstall());
  }

  /** Waits for its turn: when the person goes back from quitting, it asks about the update. */
  async function askToInstall(): Promise<void> {
    while (open) await open;
    await ask(async () => {
      const yes = await agreed("install").catch(() => false);
      // Answered: what is heard from here on is another question.
      installing = null;
      await steps.updateAnswer(yes).catch(() => undefined);
    });
  }

  return { quit, install };
}
