// "New database…" (MySQL, MariaDB) and "New schema…" (PostgreSQL), SDB-698, ADR-117: a name, and
// the character set and collation the server lists (its defaults chosen first), or the schema's
// owner among its roles. The core reads the lists, checks the choices against them and writes the
// statement; the dialog shows it, and Create runs exactly that statement (or it opens in the
// editor). A read-only connection refuses it, Production asks first, and the history records it.

import { useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { call, commands } from "../api";
import type { AlterationPreviewItem, NewSchemaChoicesItem_Serialize as NewSchemaChoicesItem, NewSchemaItem_Serialize as NewSchemaItem } from "../bindings";
import { connectTabFromExplorer } from "../connect";
import { listedConnection, type ConnectionKey } from "../connectionKey";
import { errorText, scriptText, type Loaded } from "../dialogState";
import { useApp } from "../store";
import { confirmShown, usePreviewThenApply } from "../useDialogState";
import { DialogFooter, DialogFrame } from "./DialogFrame";

/** Which form opens: a database (MySQL, MariaDB) or a schema (PostgreSQL), as the core says. */
export type NewSchemaKind = "database" | "schema";

export function NewSchemaDialog({ session, identity, kind, onClose, onDone }: {
  session: string;
  identity: ConnectionKey;
  kind: NewSchemaKind;
  onClose(): void;
  /** After it ran: the explorer reads the connection's schemas again. */
  onDone(): void;
}) {
  const { t } = useTranslation("shell");
  const ids = useId();
  const connection = useApp((s) => listedConnection(s.connections, identity));
  const [choices, setChoices] = useState<Loaded<NewSchemaChoicesItem>>({ kind: "loading" });
  const [name, setName] = useState("");
  const [charset, setCharset] = useState("");
  const [collation, setCollation] = useState("");
  const [owner, setOwner] = useState("");
  const previousFocus = useRef(document.activeElement instanceof HTMLElement ? document.activeElement : null);
  useEffect(() => () => { if (previousFocus.current?.isConnected) previousFocus.current.focus(); }, []);

  // The server's lists, read once; its defaults are chosen first.
  useEffect(() => {
    let current = true;
    call(commands.newSchemaChoices(session))
      .then((value) => {
        if (!current) return;
        setChoices({ kind: "ready", value });
        if (value.kind === "database") {
          setCharset(value.defaultCharset ?? "");
          setCollation(value.defaultCollation ?? "");
        }
      })
      .catch((e: unknown) => { if (current) setChoices({ kind: "failed", message: errorText(e) }); });
    return () => { current = false; };
  }, [session]);

  const listed = choices.kind === "ready" ? choices.value : null;
  const database = listed?.kind === "database" ? listed : null;
  const schema = listed?.kind === "schema" ? listed : null;
  /** The collations of the chosen character set: picking one narrows them. */
  const collations = useMemo(
    () => (database ? database.collations.filter((c) => c.charset === charset) : []),
    [database, charset],
  );

  function chooseCharset(next: string) {
    setCharset(next);
    // A character set brings its default collation, as the server would give it.
    setCollation(database?.charsets.find((c) => c.name === next)?.defaultCollation ?? "");
  }

  const request: NewSchemaItem = {
    name,
    charset: database && charset ? charset : null,
    collation: database && collation ? collation : null,
    owner: schema && owner ? owner : null,
  };
  // Nothing to preview until the lists are in and a name is typed.
  const key = listed && name.trim() !== "" ? JSON.stringify(request) : null;
  const flow = usePreviewThenApply<AlterationPreviewItem>(session, key, 150, (asked) =>
    call(commands.previewNewSchema(session, JSON.parse(asked) as NewSchemaItem)));
  const { preview, busy } = flow;
  const ready = key !== null && preview.kind === "ready";
  const error = flow.apply.kind === "failed" ? flow.apply.message : null;
  const readOnly = connection?.readOnly ?? false;
  const production = connection?.kind?.safeguards.confirmDataChanges ?? false;

  async function create() {
    if (!ready || preview.kind !== "ready") return;
    const shown = preview.value;
    const confirmed = await confirmShown(connection?.name ?? "", shown);
    if (confirmed === null) return;
    await flow.run(async () => {
      await call(commands.applyNewSchema(session, request, shown.sql, confirmed));
      onDone();
    }, (detail) => t(`newSchema.${kind}.failed`, { detail }));
  }

  function openInEditor() {
    if (!ready || preview.kind !== "ready") return;
    const tab = useApp.getState().addTab(identity, preview.value.sql);
    connectTabFromExplorer(tab, session);
    onClose();
  }

  return (
    <DialogFrame
      title={t(`newSchema.${kind}.title`)}
      description={connection ? t("newSchema.on", { connection: connection.name }) : undefined}
      className="object-change-dialog new-schema-dialog"
      onClose={onClose}
      closeDisabled={busy}
      onKeyDown={(e) => { if (e.key === "Escape") { e.stopPropagation(); if (!busy) onClose(); } }}
      footer={
        <DialogFooter
          secondary={
            <button type="button" className="ghost" onClick={openInEditor} disabled={!ready || busy}>{t("objectChange.openInEditor")}</button>
          }
        >
          <button type="button" onClick={onClose} disabled={busy}>{t("cancel")}</button>
          <button type="submit" form={`${ids}-form`} className="primary" disabled={!ready || readOnly || busy}>
            {busy ? t("objectChange.running") : t(`newSchema.${kind}.create`)}
          </button>
        </DialogFooter>
      }
    >
      <form id={`${ids}-form`} className="dialog-form" autoComplete="off"
        onSubmit={(e) => { e.preventDefault(); if (ready && !readOnly && !busy) void create(); }}>
        <label className="field">
          <span id={`${ids}-name`}>{t(`newSchema.${kind}.name`)}</span>
          <input type="text" name="name" aria-labelledby={`${ids}-name`} className="mono" value={name} autoFocus spellCheck={false} disabled={busy} onChange={(e) => setName(e.target.value)} />
        </label>
        {database && database.charsets.length > 0 && (
          <div className="form-pair">
            <label className="field grow">
              <span id={`${ids}-charset`}>{t("newSchema.charset")}</span>
              <select name="charset" aria-labelledby={`${ids}-charset`} value={charset} disabled={busy} onChange={(e) => chooseCharset(e.target.value)}>
                {database.defaultCharset === null && <option value="">{t("newSchema.serverDefault")}</option>}
                {database.charsets.map((c) => (
                  <option key={c.name} value={c.name} title={c.description}>{c.name}</option>
                ))}
              </select>
            </label>
            <label className="field grow">
              <span id={`${ids}-collation`}>{t("newSchema.collation")}</span>
              <select name="collation" aria-labelledby={`${ids}-collation`} value={collation} disabled={busy || charset === ""} onChange={(e) => setCollation(e.target.value)}>
                {charset === "" && <option value="">{t("newSchema.serverDefault")}</option>}
                {collations.map((c) => <option key={c.name} value={c.name}>{c.name}</option>)}
              </select>
            </label>
          </div>
        )}
        {schema && (
          <label className="field">
            <span id={`${ids}-owner`}>{t("newSchema.owner")}</span>
            <select name="owner" aria-labelledby={`${ids}-owner`} value={owner} disabled={busy} onChange={(e) => setOwner(e.target.value)}>
              <option value="">
                {schema.currentOwner ? t("newSchema.currentOwner", { name: schema.currentOwner }) : t("newSchema.noOwner")}
              </option>
              {schema.owners.map((o) => <option key={o} value={o}>{o}</option>)}
            </select>
          </label>
        )}
        {choices.kind === "failed" && <p className="error small" role="alert">{t("newSchema.listsFailed", { detail: choices.message })}</p>}
        <span className="muted small">{t("objectChange.sql")}</span>
        <pre className="object-change-sql mono" aria-label={t("objectChange.sql")} aria-live="polite">
          {key === null ? "" : scriptText(preview)}
        </pre>
        {production && <p className="warn small">{t("objectChange.production")}</p>}
        {readOnly && <p className="warn small">{t("objectChange.readOnly")}</p>}
        {error && <p className="error small" role="alert">{error}</p>}
      </form>
    </DialogFrame>
  );
}
