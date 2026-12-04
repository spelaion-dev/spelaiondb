// Confirmation before deleting a connection: it removes its file (shared through git for
// project connections) and its saved password. Open sessions on it are closed first.

import { useState } from "react";
import { explorerSession } from "../windowContext";
import { keyOf, tabOnConnection } from "../connectionKey";
import { Trans, useTranslation } from "react-i18next";
import { call, commands, type ConnectionItem } from "../api";
import { useApp } from "../store";
import { DISCONNECTED, connectionBusy } from "../tabState";
import { confirmOpenTransactions } from "../connect";
import { refreshConnections } from "./Sidebar";
import { DialogFooter, DialogFrame } from "./DialogFrame";

export function DeleteConnection({ connection }: { connection: ConnectionItem }) {
  const { t } = useTranslation("connections");
  const close = () => useApp.getState().setDeletingConnection(null);
  const busyTabs = useApp((s) => connectionBusy(s.tabs, keyOf(connection)));
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const file = connection.personal
    ? `connections/${connection.id.replace(/^~\//, "")}.toml`
    : `.spelaion/connections/${connection.id}.toml`;

  async function remove() {
    setDeleting(true);
    setError(null);
    try {
      const app = useApp.getState();
      const tabs = app.tabs.filter((tab) => tabOnConnection(tab, keyOf(connection)));
      if (!(await confirmOpenTransactions(tabs.map((tab) => tab.id), "disconnect"))) return;
      // Close what uses it before the file disappears: tabs stay open, without a connection.
      await Promise.all(
        [...tabs.map((tab) => tab.id), explorerSession(keyOf(connection))].map((session) =>
          call(commands.disconnect(session)).catch(() => undefined),
        ),
      );
      for (const tab of tabs) app.updateTab(tab.id, { connectionId: null, connectionFolder: null, connectionState: DISCONNECTED });
      await call(commands.deleteConnection(keyOf(connection)));
      await refreshConnections();
      close();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setDeleting(false);
    }
  }

  return (
    <DialogFrame
      title={t("deleteTitle")}
      onClose={close}
      closeDisabled={deleting}
      onKeyDown={(e) => {
        if (e.key === "Escape") { e.stopPropagation(); if (!deleting) close(); }
      }}
      footer={
        <DialogFooter>
          <button onClick={close} disabled={deleting}>
            {t("cancel")}
          </button>
          <button className="danger" onClick={() => void remove()} disabled={deleting || busyTabs}>
            {deleting ? t("deleting") : t("deleteConfirm")}
          </button>
        </DialogFooter>
      }
    >
      <p>
        <Trans t={t} i18nKey="deleteExplanation" values={{ name: connection.name, file }} components={{ strong: <strong />, code: <code /> }} />
      </p>
      <p className="muted small">{connection.personal ? t("deletePersonalHint") : t("deleteProjectHint")}</p>
      {busyTabs && <p className="error small">{t("deleteBusy")}</p>}
      {error && <p className="error small" role="alert">{error}</p>}
    </DialogFrame>
  );
}
