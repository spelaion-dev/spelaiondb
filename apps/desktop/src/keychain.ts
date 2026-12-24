// What the system's keychain does with a password saved in it. On Linux it needs a Secret
// Service (GNOME Keyring, KWallet, KeePassXC…) running; without one, "Save password" cannot
// be offered and passwords are asked when connecting. One that only lives in memory saves
// them, but loses them when it restarts: that is said where saving is offered (KeychainNote).

import { useEffect, useState } from "react";
import { commands } from "./api";
import type { KeychainStateItem } from "./bindings";

/** `null` while it is asked. Asked each time a form opens: a Secret Service started in the
 *  meantime is found without restarting the app. */
export function useKeychain(): KeychainStateItem | null {
  const [state, setState] = useState<KeychainStateItem | null>(null);
  useEffect(() => {
    let live = true;
    void commands.keychainState().then(
      // Unknown (an error): the form behaves as before, and a failure is reported when saving.
      (result) => live && setState(result.status === "ok" ? result.data : "kept"),
      () => live && setState("kept"),
    );
    return () => {
      live = false;
    };
  }, []);
  return state;
}
