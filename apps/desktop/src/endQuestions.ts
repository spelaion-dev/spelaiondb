// What the main window asks before the app ends, to quit or to install an update (ADR-031,
// SDB-809, SDB-813): one question at a time, and the open tabs kept before the answer is yes,
// since the way to the installer on Windows ends the app without its last save.

export type Ending = "quit" | "install";

/** What the questions need from the page and the core. */
export interface EndingSteps {
  /** Asks what ending the app would lose, over every window: true when it may end. */
  mayEnd(ending: Ending): Promise<boolean>;
  /** Has the core write the open tabs as they are now. */
  keepTabs(): Promise<unknown>;
  /** Tells the core that the page got its request to quit. */
  quitAsking(): Promise<unknown>;
  quitApp(): Promise<unknown>;
  quitCancelled(): Promise<unknown>;
  updateAnswer(install: boolean): Promise<unknown>;
}

export function endQuestions(steps: EndingSteps) {
  /** The question that is open, settled once it is answered. */
  let open: Promise<void> | null = null;

  function ask(question: () => Promise<void>): Promise<void> {
    const asked = question().finally(() => {
      if (open === asked) open = null;
    });
    open = asked;
    return asked;
  }

  async function agreed(ending: Ending): Promise<boolean> {
    if (!(await steps.mayEnd(ending))) return false;
    // Tabs that could not be written never keep the app from ending.
    await steps.keepTabs().catch(() => undefined);
    return true;
  }

  /** A second request while a question is open only tells the core that the page is alive. */
  async function quit(): Promise<void> {
    await steps.quitAsking().catch(() => undefined);
    if (open) return;
    await ask(async () => {
      try {
        if (await agreed("quit")) await steps.quitApp();
        else await steps.quitCancelled();
      } catch {
        await steps.quitCancelled().catch(() => undefined);
      }
    });
  }

  /** Waits for its turn: when the person goes back from quitting, it asks about the update. */
  async function install(): Promise<void> {
    while (open) await open;
    await ask(async () => {
      const yes = await agreed("install").catch(() => false);
      await steps.updateAnswer(yes).catch(() => undefined);
    });
  }

  return { quit, install };
}
