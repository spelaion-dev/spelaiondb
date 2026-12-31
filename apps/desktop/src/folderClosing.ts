// What is written, or changed in a table's rows, in the tabs of a folder while it closes: ending
// their sessions and keeping the tabs takes a moment, and the page can be used meanwhile (SDB-840,
// SDB-843). No imports, so that `scripts/folder-closing.test.mjs` runs it without React or the store.

/** A tab of the folder that is closing, as it is now. */
export interface ClosingTab {
  id: string;
  /** What the core keeps of it. */
  kept: string;
  /** It has row edits that are not applied, or an ER diagram that is not saved. */
  edited: boolean;
  /** It has a session open or opening. */
  session: boolean;
}

export interface ClosingSteps {
  /** The folder's tabs as they are now. */
  tabs(): ClosingTab[];
  /** Has the text of the notebooks written from their cells. */
  writeNotebooks(): Promise<void>;
  /** Asks about those edits of these tabs: true when they may be lost. */
  mayLoseEdits(ids: string[]): Promise<boolean>;
  /** Has these tabs kept, or asks: true when the folder may close with what they say. */
  mayCloseTabs(ids: string[]): Promise<boolean>;
}

/** Follows a folder's tabs from before the first question about closing it. */
export function folderClosing(steps: ClosingSteps) {
  /** What each tab said when it was last kept, or given up by the person. */
  let settled = new Map<string, string>();
  /** The tabs whose edits the person was asked about. */
  const asked = new Set(steps.tabs().filter((tab) => tab.edited).map((tab) => tab.id));
  const writtenSince = () => steps.tabs().filter((tab) => settled.get(tab.id) !== tab.kept).map((tab) => tab.id);
  const editedSince = () => steps.tabs().filter((tab) => tab.edited && !asked.has(tab.id)).map((tab) => tab.id);
  const changed = () => writtenSince().length > 0 || editedSince().length > 0;
  return {
    /** Something was written or edited since `mayGo`. */
    changed,
    /** Keeps what was written since the last time, and asks about what would be lost. */
    async mayGo(): Promise<boolean> {
      const edited = editedSince();
      if (edited.length > 0) {
        if (!(await steps.mayLoseEdits(edited))) return false;
        for (const id of edited) asked.add(id);
      }
      await steps.writeNotebooks();
      const written = writtenSince();
      settled = new Map(steps.tabs().map((tab) => [tab.id, tab.kept]));
      return steps.mayCloseTabs(written);
    },
    /** Once their sessions ended, right before the tabs leave the screen: "go"; "again" when
     *  something was written since; "inUse" when one was connected since, so the folder stays. */
    now(): "go" | "again" | "inUse" {
      if (steps.tabs().some((tab) => tab.session)) return "inUse";
      return changed() ? "again" : "go";
    },
  };
}
