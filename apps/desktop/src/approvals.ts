// Agents' writes waiting for the person's approval (ADR-071): the core holds them, in memory
// only, and says when one arrives or stops waiting. The page lists what the core lists and
// keeps nothing of its own in the store: whether a request still waits, and what an answer
// means, are the core's.

import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useCallback, useEffect, useRef, useState } from "react";
import { call, commands, events, type ApprovalAnsweredItem, type ApprovalAnswerItem, type ApprovalChangeItem, type PendingApprovalItem } from "./api";

/** The requests waiting, oldest first, as the core lists them: read again on every change the
 *  core reports. `null` until the first answer. */
export function usePendingApprovals(onChange?: (change: ApprovalChangeItem, pending: PendingApprovalItem[]) => void): PendingApprovalItem[] | null {
  const [pending, setPending] = useState<PendingApprovalItem[] | null>(null);
  const changed = useRef(onChange);
  changed.current = onChange;
  const reload = useCallback(async () => {
    try {
      const list = await call(commands.pendingApprovals());
      setPending(list);
      return list;
    } catch {
      setPending([]);
      return [];
    }
  }, []);
  useEffect(() => {
    let live = true;
    void reload().then((list) => {
      // Requests that arrived before this page listened.
      if (live) for (const request of list) changed.current?.({ kind: "arrived", id: request.id }, list);
    });
    const here = getCurrentWebviewWindow();
    const unlisten = events.approvalsChanged(here).listen((event) => {
      void reload().then((list) => {
        if (live) changed.current?.(event.payload.change, list);
      });
    });
    return () => {
      live = false;
      void unlisten.then((stop) => stop());
    };
  }, [reload]);
  return pending;
}

/** Passes a person's answer to the core, which says what it did. */
export function answerApproval(id: number, answer: ApprovalAnswerItem): Promise<ApprovalAnsweredItem> {
  return call(commands.answerApproval(id, answer));
}

/** A note for the agent, as typed: nothing when it is blank. The core trims and bounds it. */
export function noteOf(text: string): string | null {
  return text.trim() === "" ? null : text;
}

/** Ticks once a second while `running`: the time left is drawn from the core's deadline. */
export function useNow(running: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!running) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [running]);
  return now;
}
