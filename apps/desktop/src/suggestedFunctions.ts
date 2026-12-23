import { useEffect, useState } from "react";
import { call, commands } from "./api";
import type { SuggestedFunction } from "./bindings";

// The functions the SQL editor suggests, from the core's lists (SDB-753).

const read = new Map<string, Promise<SuggestedFunction[]>>();
const none: SuggestedFunction[] = [];

/** An engine's functions, asked once: they are the same for every connection and every tab. */
function suggestedFunctions(engine: string): Promise<SuggestedFunction[]> {
  let functions = read.get(engine);
  if (!functions) {
    functions = call(commands.suggestedFunctions(engine)).catch((e: unknown) => {
      read.delete(engine);
      throw e;
    });
    read.set(engine, functions);
  }
  return functions;
}

/** The functions the editor suggests on `engine`: none while they are read, or where the core
 *  has no list. They are hints, so a failure leaves the editor without them and says nothing. */
export function useSuggestedFunctions(engine: string | null): readonly SuggestedFunction[] {
  const [found, setFound] = useState<{ engine: string; functions: SuggestedFunction[] } | null>(null);
  useEffect(() => {
    if (!engine) return;
    let current = true;
    suggestedFunctions(engine).then((functions) => { if (current) setFound({ engine, functions }); }, () => undefined);
    return () => { current = false; };
  }, [engine]);
  return found && found.engine === engine ? found.functions : none;
}
