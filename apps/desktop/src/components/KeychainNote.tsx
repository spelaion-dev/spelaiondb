// What to know about the system keychain before saving a password in it, under the box that
// offers it: there is none, or it only lives in memory. Nothing when it keeps passwords.

import { useTranslation } from "react-i18next";
import type { KeychainStateItem } from "../bindings";

export function KeychainNote({ keychain, saving }: {
  keychain: KeychainStateItem | null;
  /** Whether the password would be saved: only then can the keychain lose it. */
  saving: boolean;
}) {
  const { t } = useTranslation("connections");
  if (keychain === null) return null;
  switch (keychain) {
    case "missing":
      return <p className="muted small">{t("auth.noKeychainHint")}</p>;
    case "inMemory":
      return saving ? <p className="warn small">{t("auth.inMemoryHint")}</p> : null;
    case "kept":
      return null;
    default: {
      const never: never = keychain;
      return never;
    }
  }
}
