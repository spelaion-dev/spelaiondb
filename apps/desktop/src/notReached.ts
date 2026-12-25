// Why a server was not reached, in the app's language (SDB-790). The core reads the reason out of
// what the driver or the tunnel said (`NotReachedItem`) and keeps the system's own words apart,
// once; what a server answers never comes here and is shown as it arrives.

import type { NotReachedItem_Serialize as NotReachedItem } from "./bindings";

/** The server as it is written: an IPv6 address in brackets before its port. */
export function addressOf({ host, port }: Pick<NotReachedItem, "host" | "port">): string {
  if (port === null) return host;
  return host.includes(":") && !host.startsWith("[") ? `[${host}]:${port}` : `${host}:${port}`;
}

type Say = (key: string, values: Record<string, string | number>) => string;

function reason(problem: NotReachedItem, say: Say): string {
  const address = addressOf(problem);
  switch (problem.why) {
    case "nameNotFound":
    case "refused":
    case "noRoute":
      return say(`messages.notReached.${problem.why}`, { address });
    case "noAnswer":
      return problem.seconds === null
        ? say("messages.notReached.noAnswer", { address })
        : say("messages.notReached.noAnswerIn", { address, seconds: problem.seconds });
    default: {
      const unknown: never = problem.why;
      return unknown;
    }
  }
}

/** The sentence, with the system's words after it if it said any. `say` is the translation of
 *  the `editor` texts. */
export function notReachedText(problem: NotReachedItem, say: Say): string {
  const why = reason(problem, say);
  return problem.detail === null ? why : say("messages.notReached.withDetail", { why, detail: problem.detail });
}
