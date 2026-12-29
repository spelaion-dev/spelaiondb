// How the open tabs reach the core (`tabPersistence.ts`): only when they changed, and waiting for
// the core to have the last ones before they are written. Its own file, with no runtime import, so
// that `node --test` loads it as it is (scripts/tab-sender.test.mjs).

export interface TabSenderSteps<T> {
  /** Gives the core the tabs as they are now. */
  save(tabs: T): Promise<unknown>;
  /** Has the core write what it was given. */
  write(): Promise<unknown>;
}

export function tabSender<T>(steps: TabSenderSteps<T>) {
  let last = "";
  /** The last tabs sent: settled once the core has them, with why it could not take them. */
  let sending: Promise<{ failed: unknown } | null> = Promise.resolve(null);
  /** Why no tabs are sent, until the core has some again. */
  let stopped: { failed: unknown } | null = null;

  /** Sends the tabs if they changed since the last time. */
  function send(tabs: T): void {
    const text = JSON.stringify(tabs);
    if (text === last) return;
    last = text;
    sending = steps.save(tabs).then(
      () => null,
      (failed: unknown) => {
        // Sent again with the next change.
        if (last === text) last = "";
        return { failed };
      },
    );
  }

  return {
    send,
    /** Writes the tabs sent; fails when the last ones could not be sent or written. */
    async write(): Promise<void> {
      if (stopped) throw stopped.failed;
      // Written before the core has them, they would wait for its next write (SDB-813).
      const sent = await sending;
      await steps.write();
      if (sent) throw sent.failed;
    },
    /** The core has these already. */
    has(tabs: T): void {
      stopped = null;
      last = JSON.stringify(tabs);
    },
    /** The kept tabs could not be read, so none is sent over them: writing fails (SDB-820). */
    stop(failed: unknown): void {
      stopped = { failed };
    },
    /** The next tabs are sent whatever they are. */
    forget(): void {
      last = "";
    },
  };
}
