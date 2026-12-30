// How the open tabs reach the core (`tabPersistence.ts`): only when they changed, and waiting for
// the core to have the last ones before they are written. Its own file, with no runtime import, so
// that `node --test` loads it as it is (scripts/tab-sender.test.mjs).

export interface TabSenderSteps<T> {
  /** Gives the core the tabs as they are now: the folders whose new tabs it does not keep, since
   *  their kept ones were not read (SDB-830). */
  save(tabs: T): Promise<string[]>;
  /** Has the core write what it was given. */
  write(): Promise<unknown>;
}

export function tabSender<T>(steps: TabSenderSteps<T>) {
  let last = "";
  /** The last tabs sent: settled once the core has them, with what `save` said of them or why it
   *  could not take them. */
  let sending: Promise<{ unread: string[] } | { failed: unknown }> = Promise.resolve({ unread: [] });
  /** Why no tabs are sent, until the core has some again. */
  let stopped: { failed: unknown } | null = null;
  /** The core may hold tabs of the page before, which it could not write (SDB-824). */
  let behind = false;
  /** What `save` last said: also known when the tabs cannot be written (SDB-835). */
  let unread: string[] = [];

  /** Sends the tabs if they changed since the last time. */
  function send(tabs: T): void {
    const text = JSON.stringify(tabs);
    if (text === last) return;
    last = text;
    sending = steps.save(tabs).then(
      (folders) => {
        unread = folders;
        return { unread: folders };
      },
      (failed: unknown) => {
        // Sent again with the next change.
        if (last === text) last = "";
        return { failed };
      },
    );
  }

  return {
    send,
    /** Writes the tabs sent; fails when the last ones could not be sent or written. The folders
     *  whose new tabs are not kept. */
    async write(): Promise<string[]> {
      if (stopped) {
        // What the page before sent is written if it can be: this one does not have it.
        await steps.write();
        behind = false;
        throw stopped.failed;
      }
      // Written before the core has them, they would wait for its next write (SDB-813).
      const sent = await sending;
      await steps.write();
      if ("failed" in sent) throw sent.failed;
      return sent.unread;
    },
    /** The core has these already. */
    has(tabs: T): void {
      stopped = null;
      behind = false;
      last = JSON.stringify(tabs);
    },
    /** The kept tabs could not be read, so none is sent over them: writing fails (SDB-820). */
    stop(failed: unknown): void {
      stopped = { failed };
      behind = true;
    },
    /** The person gave up the kept tabs that could not be read: the next ones replace them. */
    replace(): void {
      stopped = null;
      behind = false;
      last = "";
    },
    /** The folders whose new tabs the core does not keep, as it last said. */
    unread(): string[] {
      return unread;
    },
    /** Whether ending now may lose tabs of the page before, which this one never had. */
    losesUnseen(): boolean {
      return behind;
    },
    /** The next tabs are sent whatever they are. */
    forget(): void {
      last = "";
    },
  };
}
