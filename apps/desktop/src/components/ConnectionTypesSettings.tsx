// Settings page for connection types (ADR-029): the built-in, team and personal types with every
// layer applied, as the core resolved them. Saving writes only the user's own definition; the
// core keeps every safeguard another layer turns on, so the form shows those as fixed.

import { useEffect, useId, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { call, commands, type ConnectionTypeDraft, type ConnectionTypeItem } from "../api";
import type { ToneItem } from "../bindings";
import { useApp } from "../store";
import { ConfirmDelete } from "./ConfirmDelete";
import { DialogFooter, DialogFrame, DialogGroup } from "./DialogFrame";
import { refreshConnections } from "./Sidebar";
import { TypeBadge } from "./TypeBadge";

/** The badge palette, in the order the picker offers it (ADR-029). */
const TONES: ToneItem[] = ["neutral", "green", "blue", "amber", "red"];

interface Editing {
  id: string;
  isNew: boolean;
  /** The type as the core resolved it; null for a new one. */
  base: ConnectionTypeItem | null;
  draft: ConnectionTypeDraft;
}

const EMPTY: ConnectionTypeDraft = {
  name: "",
  tone: null,
  description: "",
  confirmExecution: false,
  confirmDataChanges: false,
  closeIdleAfter: null,
  closeIdleTransactionAfter: null,
  manualCommit: false,
  smartCommit: false,
  confirmAgentWrites: false,
  maskColumns: [],
  waiveConfirmDataChanges: false,
  waiveConfirmExecution: false,
  waiveSmartCommit: false,
};

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export function ConnectionTypesSettings() {
  const { t } = useTranslation("settings");
  const [types, setTypes] = useState<ConnectionTypeItem[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<Editing | null>(null);
  const [removing, setRemoving] = useState<ConnectionTypeItem | null>(null);
  const connections = useApp((s) => s.connections);

  function refresh() {
    call(commands.listConnectionTypes(null, false))
      .then((list) => {
        setTypes(list);
        setError(null);
      })
      .catch((e: unknown) => setError(message(e)));
  }
  useEffect(refresh, []);

  async function changed() {
    setEditing(null);
    refresh();
    // The sidebar and the tabs show the new colors.
    await refreshConnections().catch(() => undefined);
  }

  /** Called by the confirmation (SDB-89); a failure is shown there. */
  async function remove(type: ConnectionTypeItem) {
    await call(commands.deleteConnectionType(type.id));
    setRemoving(null);
    await changed();
  }

  return (
    <section aria-label={t("types.title")}>
      <p className="muted small">{t("types.intro")}</p>
      {error && <p className="error small" role="alert">{error}</p>}
      {types && (
        <ul className="profile-list type-list">
          {types.map((type) => (
            <li key={type.id} className="profile-row" aria-label={type.name} data-type-id={type.id}>
              <div className="grow">
                <TypeBadge type={type} small /> <span className="mono small muted">{type.id}</span>{" "}
                <span className="muted small">{origin(type, t)}</span>
                {type.description && <div className="small">{type.description}</div>}
                <div className="muted small">{safeguardsText(type, t)}</div>
              </div>
              <button onClick={() => setEditing({ id: type.id, isNew: false, base: type, draft: type.personal ?? EMPTY })}>{t("types.edit")}</button>
              {type.personal && (
                <button className="ghost" onClick={() => setRemoving(type)}>
                  {type.builtIn || type.team ? t("types.reset") : t("types.delete")}
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      <button onClick={() => setEditing({ id: "", isNew: true, base: null, draft: { ...EMPTY, tone: "blue" } })}>{t("types.new")}</button>
      {editing && <TypeEditor editing={editing} onCancel={() => setEditing(null)} onSaved={() => void changed()} />}
      {removing && (
        <RemoveType type={removing} users={connections.filter((c) => c.kind?.id === removing.id).map((c) => c.name)} onConfirm={() => remove(removing)} onCancel={() => setRemoving(null)} />
      )}
    </section>
  );
}

/** Deleting a personal type, or resetting the personal changes to a built-in or team one. */
function RemoveType({ type, users, onConfirm, onCancel }: { type: ConnectionTypeItem; users: string[]; onConfirm(): Promise<void>; onCancel(): void }) {
  const { t } = useTranslation("settings");
  // Only the user's own definition goes: a built-in or team type comes back as that layer has it.
  const reset = type.builtIn || type.team;
  const prefix = reset ? "types.reset" : "types.delete";
  return (
    <ConfirmDelete title={t(`${prefix}Title`)} action={t(`${prefix}Action`)} onConfirm={onConfirm} onCancel={onCancel}>
      <p>
        <Trans t={t} i18nKey={`${prefix}Explanation`} values={{ name: type.name, id: type.id, layer: t(type.builtIn ? "types.builtIn" : "types.team") }} components={{ strong: <strong />, code: <code /> }} />
      </p>
      {users.length === 0 ? (
        <p className="muted small">{t("types.removeUnused")}</p>
      ) : (
        <>
          <p>{t(reset ? "types.resetUsed" : "types.deleteUsed", { count: users.length })}</p>
          <ul className="risk-list">
            {users.map((name) => (
              <li key={name}>
                <strong>{name}</strong>
              </li>
            ))}
          </ul>
        </>
      )}
    </ConfirmDelete>
  );
}

function origin(type: ConnectionTypeItem, t: (key: string) => string): string {
  const parts = [type.builtIn ? t("types.builtIn") : type.team ? t("types.team") : t("types.personal")];
  if ((type.builtIn || type.team) && type.personal) parts.push(t("types.changedByYou"));
  return parts.join(" · ");
}

function safeguardsText(type: ConnectionTypeItem, t: (key: string, options?: Record<string, unknown>) => string): string {
  const s = type.safeguards;
  const parts = [
    s.confirmExecution ? t("types.confirmExecution") : null,
    s.confirmDataChanges ? t("types.confirmDataChanges") : null,
    s.manualCommit ? t("types.manualCommit") : null,
    s.smartCommit ? t("types.smartCommit") : null,
    s.confirmAgentWrites ? t("types.confirmAgentWrites") : null,
    s.closeIdleAfter ? t("types.closesAfter", { minutes: Math.max(1, Math.round(s.closeIdleAfter / 60)) }) : null,
    s.closeIdleTransactionAfter ? t("types.rollsBackAfter", { minutes: Math.max(1, Math.round(s.closeIdleTransactionAfter / 60)) }) : null,
    type.maskColumns.length > 0 ? t("types.masks", { patterns: type.maskColumns.join(", ") }) : null,
    // ADR-098: the questions this user turned off still show, so none is forgotten.
    type.waivers.dataChanges && s.confirmDataChanges ? t("types.waivedDataChanges") : null,
    type.waivers.execution && s.confirmExecution ? t("types.waivedExecution") : null,
    // ADR-101: smart commit turned off for this user still shows, so it is not forgotten.
    type.waivers.smartCommit && s.smartCommit ? t("types.waivedSmartCommit") : null,
  ].filter((p): p is string => p !== null);
  return parts.length > 0 ? parts.join(" · ") : t("types.noSafeguards");
}

function TypeEditor({ editing, onCancel, onSaved }: { editing: Editing; onCancel(): void; onSaved(): void }) {
  const { t } = useTranslation("settings");
  const [id, setId] = useState(editing.id);
  const [draft, setDraft] = useState<ConnectionTypeDraft>(editing.draft);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const formId = useId();
  const base = editing.base;
  const inherited = base?.inherited;
  const update = (patch: Partial<ConnectionTypeDraft>) => setDraft((d) => ({ ...d, ...patch }));
  // What the badge looks like with this draft: another layer's tone when it leaves it empty.
  const shownTone: ToneItem = draft.tone ?? base?.tone ?? "neutral";
  const minutes = draft.closeIdleAfter ? String(Math.round(draft.closeIdleAfter / 60)) : "";
  const transactionMinutes = draft.closeIdleTransactionAfter ? String(Math.round(draft.closeIdleTransactionAfter / 60)) : "";
  // What the type asks with this draft, and whether this user may turn it off (ADR-098): the
  // core says a team type is not waivable.
  const asksDataChanges = draft.confirmDataChanges || Boolean(inherited?.confirmDataChanges);
  const asksExecution = draft.confirmExecution || Boolean(inherited?.confirmExecution);
  const holdsWrites = draft.smartCommit || Boolean(inherited?.smartCommit);
  const waivable = base?.waivable ?? true;

  async function save() {
    setSaving(true);
    setError(null);
    try {
      await call(commands.saveConnectionType(id.trim(), draft));
      onSaved();
    } catch (e) {
      setError(message(e));
    } finally {
      setSaving(false);
    }
  }

  return (
    <DialogFrame
      title={editing.isNew ? t("types.newTitle") : t("types.editTitle", { name: base?.name ?? id })}
      description={!editing.isNew && (base?.builtIn || base?.team) ? t("types.overrideHint") : undefined}
      className="type-editor"
      onClose={onCancel}
      closeDisabled={saving}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          if (!saving) onCancel();
        }
      }}
      footer={
        <DialogFooter>
          <button type="button" onClick={onCancel}>
            {t("types.cancel")}
          </button>
          <button type="submit" form={formId} className="primary" disabled={saving || (editing.isNew && id.trim() === "")}>
            {t("types.save")}
          </button>
        </DialogFooter>
      }
    >
      <form
        id={formId}
        className="dialog-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (!saving) void save();
        }}
      >
        <DialogGroup>
          <div className="form-pair">
            <label className="field grow">
              <span>{t("types.id")}</span>
              <input type="text" value={id} disabled={!editing.isNew} placeholder="staging" onChange={(e) => setId(e.target.value.toLowerCase())} autoFocus={editing.isNew} />
            </label>
            <label className="field grow">
              <span>{t("types.name")}</span>
              <input type="text" value={draft.name} placeholder={base?.name ?? ""} maxLength={40} onChange={(e) => update({ name: e.target.value })} autoFocus={!editing.isNew} />
            </label>
          </div>
          <div className="form-pair">
            <label className="field grow">
              <span>{t("types.tone")}</span>
              <select aria-label={t("types.tone")} value={draft.tone ?? ""} onChange={(e) => update({ tone: e.target.value === "" ? null : (e.target.value as ToneItem) })}>
                {!editing.isNew && <option value="">{t("types.toneDefault", { tone: t(`types.tones.${base?.tone ?? "neutral"}`) })}</option>}
                {TONES.map((tone) => (
                  <option key={tone} value={tone}>
                    {t(`types.tones.${tone}`)}
                  </option>
                ))}
              </select>
            </label>
            <div className="field grow">
              <span>{t("types.preview")}</span>
              <div className="form-row">
                <TypeBadge type={{ id: id || "new", name: draft.name.trim() || base?.name || id || "…", tone: shownTone, production: false, description: null }} />
              </div>
            </div>
          </div>
          <label className="field">
            <span>{t("types.description")}</span>
            <input type="text" value={draft.description} placeholder={base?.description ?? ""} maxLength={200} onChange={(e) => update({ description: e.target.value })} />
          </label>
        </DialogGroup>
        <DialogGroup legend={t("types.safeguards")}>
          <label className="check">
            <input
              type="checkbox"
              checked={draft.confirmExecution || Boolean(inherited?.confirmExecution)}
              disabled={Boolean(inherited?.confirmExecution)}
              onChange={(e) => update({ confirmExecution: e.target.checked })}
            />
            {t("types.confirmExecution")}
          </label>
          <label className="check">
            <input
              type="checkbox"
              checked={draft.confirmDataChanges || Boolean(inherited?.confirmDataChanges)}
              disabled={Boolean(inherited?.confirmDataChanges)}
              onChange={(e) => update({ confirmDataChanges: e.target.checked })}
            />
            {t("types.confirmDataChanges")}
          </label>
          <label className="check" title={t("types.manualCommitHint")}>
            <input
              type="checkbox"
              checked={draft.manualCommit || Boolean(inherited?.manualCommit)}
              disabled={Boolean(inherited?.manualCommit)}
              onChange={(e) => update({ manualCommit: e.target.checked })}
            />
            {t("types.manualCommit")}
          </label>
          <label className="check" title={t("types.smartCommitHint")}>
            <input
              type="checkbox"
              checked={draft.smartCommit || Boolean(inherited?.smartCommit)}
              disabled={Boolean(inherited?.smartCommit)}
              onChange={(e) => update({ smartCommit: e.target.checked })}
            />
            {t("types.smartCommit")}
          </label>
          {/* ADR-071: one more safeguard that only adds up; a team's stays on here. */}
          <label className="check">
            <input
              type="checkbox"
              name="confirmAgentWrites"
              checked={draft.confirmAgentWrites || Boolean(inherited?.confirmAgentWrites)}
              disabled={Boolean(inherited?.confirmAgentWrites)}
              onChange={(e) => update({ confirmAgentWrites: e.target.checked })}
            />
            {t("types.confirmAgentWrites")}
          </label>
          <p className="muted small">{t("types.confirmAgentWritesHint")}</p>
          <label className="field port">
            <span>{t("types.closeIdle")}</span>
            <input
              type="number"
              min={0}
              max={1440}
              value={minutes}
              placeholder={inherited?.closeIdleAfter ? String(Math.round(inherited.closeIdleAfter / 60)) : t("types.never")}
              onChange={(e) => update({ closeIdleAfter: e.target.value ? Math.max(0, Math.trunc(Number(e.target.value))) * 60 : null })}
            />
          </label>
          <p className="muted small">{t("types.closeIdleHint")}</p>
          {/* ADR-081: an idle open transaction is warned about, then rolled back. */}
          <label className="field port">
            <span>{t("types.closeIdleTransaction")}</span>
            <input
              type="number"
              name="closeIdleTransaction"
              min={0}
              max={1440}
              value={transactionMinutes}
              placeholder={inherited?.closeIdleTransactionAfter ? String(Math.round(inherited.closeIdleTransactionAfter / 60)) : t("types.never")}
              onChange={(e) => update({ closeIdleTransactionAfter: e.target.value ? Math.max(0, Math.trunc(Number(e.target.value))) * 60 : null })}
            />
          </label>
          <p className="muted small">{t("types.closeIdleTransactionHint")}</p>
          {(inherited?.confirmExecution || inherited?.confirmDataChanges || inherited?.closeIdleAfter || inherited?.closeIdleTransactionAfter || inherited?.manualCommit || inherited?.smartCommit || inherited?.confirmAgentWrites) && (
            <p className="muted small">{t("types.inheritedHint")}</p>
          )}
        </DialogGroup>
        {/* ADR-098: the editor's questions this user turns off for themselves; the core
            ignores them on a type the team defines, and the destructive risks always ask.
            ADR-101: smart commit, turned off the same way, next to them. */}
        {(asksDataChanges || asksExecution || holdsWrites) && (
          <DialogGroup legend={t("types.yourQuestions")}>
            {asksDataChanges && (
              <label className="check">
                <input
                  type="checkbox"
                  name="waiveConfirmDataChanges"
                  checked={waivable && draft.waiveConfirmDataChanges}
                  disabled={!waivable}
                  onChange={(e) => update({ waiveConfirmDataChanges: e.target.checked })}
                />
                {t("types.waiveDataChanges")}
              </label>
            )}
            {asksExecution && (
              <label className="check">
                <input
                  type="checkbox"
                  name="waiveConfirmExecution"
                  checked={waivable && draft.waiveConfirmExecution}
                  disabled={!waivable}
                  onChange={(e) => update({ waiveConfirmExecution: e.target.checked })}
                />
                {t("types.waiveExecution")}
              </label>
            )}
            {holdsWrites && (
              <label className="check">
                <input
                  type="checkbox"
                  name="waiveSmartCommit"
                  checked={waivable && draft.waiveSmartCommit}
                  disabled={!waivable}
                  onChange={(e) => update({ waiveSmartCommit: e.target.checked })}
                />
                {t("types.waiveSmartCommit")}
              </label>
            )}
            {holdsWrites && <p className="muted small">{t("types.waiveSmartCommitHint")}</p>}
            <p className="muted small">{waivable ? t("types.waiveHint") : t("types.waiveTeam")}</p>
          </DialogGroup>
        )}
        <DialogGroup legend={t("types.masking")}>
          {/* ADR-051: one pattern per line; every layer's patterns add up. */}
          <label className="field">
            <span>{t("types.maskColumns")}</span>
            <textarea
              className="masking-patterns"
              name="maskColumns"
              rows={3}
              spellCheck={false}
              value={(draft.maskColumns ?? []).join("\n")}
              placeholder={"*password*\n*email*"}
              onChange={(e) => update({ maskColumns: e.target.value.split("\n") })}
            />
          </label>
          {(base?.inheritedMaskColumns.length ?? 0) > 0 && (
            <p className="muted small">{t("types.maskInherited", { patterns: base?.inheritedMaskColumns.join(", ") ?? "" })}</p>
          )}
          <p className="muted small">{t("types.maskHint")}</p>
        </DialogGroup>
        {error && <p className="error small" role="alert">{error}</p>}
      </form>
    </DialogFrame>
  );
}
