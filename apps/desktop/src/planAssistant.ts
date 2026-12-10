// "Copy for an assistant" (docs/execution-plans.md): which tabs show a plan now, so the command
// palette offers the action only there, and the event the palette sends to the plan view of the
// active tab, which opens the dialog as its own button does.

/** Sent with `{ tab }`: the plan view of that tab opens "Copy for an assistant". */
export const PLAN_ASSISTANT_EVENT = "spelaion:plan-assistant";

const showing = new Set<string>();

/** Whether a tab shows a plan now (its own plan tab, or an editor's plan view). */
export function showsPlan(tab: string): boolean {
  return showing.has(tab);
}

/** Marks a tab as showing a plan; the returned function unmarks it. */
export function markShowingPlan(tab: string): () => void {
  showing.add(tab);
  return () => { showing.delete(tab); };
}
