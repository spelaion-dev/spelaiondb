// Modal dialogs: password, repository trust, changes to trusted repository items, query
// parameters, risky statements, a script paused after an error and SSH tunnel questions.

import { useEffect, useId, useRef, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { call, commands } from "../api";
import type { ProgramKindItem, RepositoryProgramsItem_Serialize } from "../bindings";
import { errorText, type Loaded } from "../dialogState";
import { useKeychain } from "../keychain";
import { usePreferences } from "../preferences";
import { tabLabel } from "../connect";
import { useApp, useDialogs } from "../store";
import { shownPath } from "../folderLabels";
import { refreshConnections } from "./Sidebar";
import { DialogFooter, DialogFrame } from "./DialogFrame";
import { KeychainNote } from "./KeychainNote";

export function Dialogs() {
  const password = useDialogs((s) => s.password);
  const trust = useDialogs((s) => s.trust);
  const change = useDialogs((s) => s.change);
  const variables = useDialogs((s) => s.variables);
  const risk = useDialogs((s) => s.risk);
  const scriptError = useDialogs((s) => s.scriptError);
  const openTransactions = useDialogs((s) => s.openTransactions);
  const params = useDialogs((s) => s.params);
  const statements = useDialogs((s) => s.statements);
  const text = useDialogs((s) => s.text);
  const choice = useDialogs((s) => s.choice);
  const interaction = useDialogs((s) => s.interactions[0]);
  if (interaction) return <InteractionDialog key={interaction.id} />;
  if (trust) return <TrustDialog />;
  if (change) return <ChangeDialog key={change.item} />;
  if (variables) return <VariablesDialog key={variables.names.join(",")} />;
  if (params) return <ParamsDialog />;
  if (statements) return <StatementsDialog key={statements.statements.length} />;
  if (text) return <TextDialog />;
  if (choice) return <ChoiceDialog key={choice.title} />;
  if (risk) return <RiskDialog />;
  // Closing a tab whose run waits for this answer asks first; closing it stops that run.
  if (openTransactions) return <OpenTransactionsDialog />;
  if (scriptError) return <ScriptErrorDialog key={`${scriptError.tab}-${scriptError.statement}`} />;
  if (password) return <PasswordDialog key={password.connectionName + (password.error ?? "")} />;
  return null;
}

/** These dialogs on the shared frame (ADR-100): Escape and the close button are `onCancel`, the
 *  safe answer; `footer` is their actions, as they were. */
function Modal({ title, children, footer, onCancel, closeDisabled }: { title: string; children: React.ReactNode; footer: React.ReactNode; onCancel(): void; closeDisabled?: boolean }) {
  return (
    <DialogFrame
      title={title}
      footer={footer}
      onClose={onCancel}
      closeDisabled={closeDisabled}
      onKeyDown={(e) => {
        if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onCancel(); }
      }}
    >
      {children}
    </DialogFrame>
  );
}

function PasswordDialog() {
  const { t } = useTranslation("shell");
  const request = useDialogs((s) => s.password);
  const [value, setValue] = useState("");
  const [remember, setRemember] = useState(false);
  const keychain = useKeychain();
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current?.focus(), []);
  if (!request) return null;
  const submit = () => request.resolve({ password: value, remember });
  return (
    <Modal title={t("passwordFor", { connection: request.connectionName })} onCancel={() => request.resolve(null)} footer={
      <DialogFooter>
        <button onClick={() => request.resolve(null)}>{t("cancel")}</button>
        <button className="primary" onClick={submit}>
          {t("connect")}
        </button>
      </DialogFooter>
    }>
      {request.error && <p className="error">{request.error}</p>}
      <label className="modal-field">
        <span>{t("password")}</span>
        <input
          ref={input}
          type="password"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") submit();
          }}
          autoComplete="off"
        />
      </label>
      {request.canRemember && (
        <label className="check">
          <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
          {t("rememberPassword")}
        </label>
      )}
      {request.canRemember && <KeychainNote keychain={keychain} saving />}
    </Modal>
  );
}

/** What starts each kind of program the core lists (`ProgramKindItem`). */
function programKindLabel(kind: ProgramKindItem, t: TFunction<"shell">): string {
  switch (kind) {
    case "secretCommand":
      return t("programs.kind.secretCommand");
    case "onePassword":
      return t("programs.kind.onePassword");
    case "hopCommand":
      return t("programs.kind.hopCommand");
    case "beforeRoute":
      return t("programs.kind.beforeRoute");
    case "kubectl":
      return t("programs.kind.kubectl");
    case "kubeconfig":
      return t("programs.kind.kubeconfig");
    case "awsCli":
      return t("programs.kind.awsCli");
    case "remoteSqlite3":
      return t("programs.kind.remoteSqlite3");
    case "localDb":
      return t("programs.kind.localDb");
    case "java":
      return t("programs.kind.java");
    case "externalPlugin":
      return t("programs.kind.externalPlugin");
    default: {
      const unexpected: never = kind;
      return unexpected;
    }
  }
}

/** The programs the repository's files can start, as the core listed them (ADR-022, ADR-076
 *  point 7): only shown, before the user trusts. The texts are the repository's, already
 *  bounded and with hidden characters escaped by the core. */
function TrustPrograms({ programs }: { programs: Loaded<RepositoryProgramsItem_Serialize> }) {
  const { t } = useTranslation("shell");
  switch (programs.kind) {
    case "idle":
    case "loading":
      return <p className="muted small" role="status">{t("programs.loading")}</p>;
    case "failed":
      return <p className="error" role="alert">{t("programs.failed", { detail: programs.message })}</p>;
    case "ready": {
      const { programs: items, unread } = programs.value;
      return (
        <section className="trust-programs" aria-label={t("programs.title")}>
          {items.length > 0 ? (
            <>
              <p>{t("programs.intro", { count: items.length })}</p>
              <div className="change-table-wrap">
                <table className="change-table">
                  <thead>
                    <tr>
                      <th>{t("programs.file")}</th>
                      <th>{t("programs.key")}</th>
                      <th>{t("programs.starts")}</th>
                      <th>{t("programs.text")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {items.map((item) => (
                      <tr key={`${item.file}\n${item.key}`}>
                        <td className="mono" dir="ltr">{item.file}</td>
                        <td className="mono" dir="ltr">{item.key}</td>
                        <td>{programKindLabel(item.kind, t)}</td>
                        <td className="mono" dir="ltr">{item.text ?? t("programs.notSet")}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </>
          ) : (
            unread.length === 0 && <p>{t("programs.none")}</p>
          )}
          {unread.length > 0 && (
            <div className="error" role="alert">
              <p>{t("programs.unread", { count: unread.length })}</p>
              <ul className="trust-programs-unread">
                {unread.map((file) => (
                  <li key={file.file}>
                    <span className="mono" dir="ltr">{file.file}</span>: {file.problem}
                  </li>
                ))}
              </ul>
            </div>
          )}
        </section>
      );
    }
    default: {
      const unexpected: never = programs;
      return unexpected;
    }
  }
}

function TrustDialog() {
  const { t } = useTranslation("shell");
  const request = useDialogs((s) => s.trust);
  const workspace = request?.workspace ?? null;
  const [programs, setPrograms] = useState<Loaded<RepositoryProgramsItem_Serialize>>({ kind: "loading" });
  useEffect(() => {
    let current = true;
    setPrograms({ kind: "loading" });
    call(commands.repositoryPrograms(workspace ?? ""))
      .then((value) => current && setPrograms({ kind: "ready", value }))
      .catch((e) => current && setPrograms({ kind: "failed", message: errorText(e) }));
    return () => {
      current = false;
    };
  }, [workspace]);
  if (!request) return null;
  // Trust waits for the list, so nobody trusts before it could be shown; a list that could not
  // be read does not hold trust back (what is trusted does not depend on it).
  const listing = programs.kind === "idle" || programs.kind === "loading";
  return (
    <Modal title={t("trustRepository")} onCancel={() => request.resolve(false)} footer={
      <DialogFooter>
        <button onClick={() => request.resolve(false)}>{t("dontTrust")}</button>
        <button className="primary" disabled={listing} title={listing ? t("programs.loading") : undefined} onClick={() => request.resolve(true)}>
          {t("trust")}
        </button>
      </DialogFooter>
    }>
      <p className="mono small shown-path">{request.workspace == null ? t("thisRepository") : shownPath(request.workspace)}</p>
      <p>
        {t("trustExplanation")}
      </p>
      <TrustPrograms programs={programs} />
      <p className="muted small">{t("trustAdvice")}</p>
    </Modal>
  );
}

/** The personal values a repository connection needs (`${user.…}`, ADR-022), asked once and
 *  saved in the user's `user.toml`, outside the repository. */
function VariablesDialog() {
  const { t } = useTranslation("shell");
  const request = useDialogs((s) => s.variables);
  const [values, setValues] = useState<Record<string, string>>({});
  const first = useRef<HTMLInputElement>(null);
  // The footer's Save submits the form from outside it.
  const formId = useId();
  useEffect(() => first.current?.focus(), []);
  if (!request) return null;
  const complete = request.names.every((name) => (values[name] ?? "").trim() !== "");
  const submit = () => {
    if (complete) request.resolve(Object.fromEntries(request.names.map((name) => [name, (values[name] ?? "").trim()])));
  };
  return (
    <Modal title={t(request.purpose === "testProfile" ? "variables.profileTitle" : "variables.title")} onCancel={() => request.resolve(null)} footer={
      <DialogFooter>
        <button type="button" onClick={() => request.resolve(null)}>
          {t("cancel")}
        </button>
        <button type="submit" form={formId} className="primary" disabled={!complete}>
          {t(request.purpose === "connect" ? "variables.save" : "variables.saveAndTest")}
        </button>
      </DialogFooter>
    }>
      <p>{t("variables.explanation")}</p>
      <form
        id={formId}
        className="variables-form"
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        {request.names.map((name, i) => (
          <label key={name} className="field">
            <span className="mono">{`\${user.${name}}`}</span>
            <input
              ref={i === 0 ? first : undefined}
              type="text"
              aria-label={name}
              autoComplete="off"
              value={values[name] ?? ""}
              onChange={(e) => setValues((v) => ({ ...v, [name]: e.target.value }))}
            />
          </label>
        ))}
        <p className="muted small">{t("variables.advice")}</p>
      </form>
    </Modal>
  );
}

/** What changed in a repository connection or tunnel since the user trusted it: nothing of
 *  it is used (no secret read, no command run) until they accept (ADR-022). */
function ChangeDialog() {
  const { t } = useTranslation("shell");
  const request = useDialogs((s) => s.change);
  if (!request) return null;
  const [kind, name] = request.item.includes(":") ? request.item.split(/:(.*)/s) : [request.item, ""];
  const what =
    kind === "tunnel"
      ? t("change.tunnel", { name })
      : kind === "known_hosts"
        ? t("change.knownHosts")
        : t("change.connection", { name });
  return (
    <Modal title={request.isNew ? t("change.newTitle") : t("change.title")} onCancel={() => request.resolve(false)} footer={
      <DialogFooter>
        <button onClick={() => request.resolve(false)}>{t("change.reject")}</button>
        <button className="primary" onClick={() => request.resolve(true)}>
          {t("change.accept")}
        </button>
      </DialogFooter>
    }>
      <p>{request.isNew ? t("change.newExplanation", { what }) : t("change.explanation", { what })}</p>
      <div className="change-table-wrap">
        <table className="change-table">
          <thead>
            <tr>
              <th>{t("change.field")}</th>
              {!request.isNew && <th>{t("change.before")}</th>}
              <th>{request.isNew ? t("change.value") : t("change.after")}</th>
            </tr>
          </thead>
          <tbody>
            {request.fields.map((f) => (
              <tr key={f.field}>
                <td className="mono">{f.field}</td>
                {!request.isNew && <td className="mono">{f.before ?? t("change.none")}</td>}
                <td className="mono">{f.after ?? t("change.none")}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <p className="muted small">{t("change.advice")}</p>
    </Modal>
  );
}

function TextDialog() {
  const { t } = useTranslation("shell");
  const request = useDialogs((s) => s.text);
  const [value, setValue] = useState(request?.initial ?? "");
  if (!request) return null;
  const submit = () => value.trim() && request.resolve(value.trim());
  return (
    <Modal title={request.title} onCancel={() => request.resolve(null)} footer={
      <DialogFooter>
        <button onClick={() => request.resolve(null)}>{t("params.cancel")}</button>
        <button className="primary" disabled={!value.trim()} onClick={submit}>
          {request.confirm}
        </button>
      </DialogFooter>
    }>
      <label className="field">
        <span>{request.label}</span>
        <input
          autoFocus
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onFocus={(e) => e.currentTarget.select()}
          onKeyDown={(e) => {
            if (e.key === "Enter") submit();
          }}
          maxLength={200}
        />
      </label>
    </Modal>
  );
}

function ParamsDialog() {
  const { t } = useTranslation("shell");
  const request = useDialogs((s) => s.params);
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries((request?.names ?? []).map((n) => [n, request?.previous[n] ?? ""])),
  );
  if (!request) return null;
  const submit = () => request.resolve(values);
  return (
    <Modal title={t(request.variables ? "params.variablesTitle" : "params.title")} onCancel={() => request.resolve(null)} footer={
      <DialogFooter>
        <button onClick={() => request.resolve(null)}>{t("params.cancel")}</button>
        <button className="primary" onClick={submit}>
          {t("params.run")}
        </button>
      </DialogFooter>
    }>
      <p className="muted small">{t(request.variables ? "params.variablesExplanation" : "params.explanation")}</p>
      <div
        className="params-list"
        onKeyDown={(e) => {
          if (e.key === "Enter") submit();
        }}
      >
        {request.names.map((name, i) => (
          <label key={name} className="field">
            <span className="mono">{request.variables ? `\${${name}}` : `:${name}`}</span>
            <input
              autoFocus={i === 0}
              value={values[name] ?? ""}
              onChange={(e) => setValues((v) => ({ ...v, [name]: e.target.value }))}
              spellCheck={false}
              autoComplete="off"
            />
          </label>
        ))}
      </div>
    </Modal>
  );
}

/** The picker lists at most this many statements; the rest run only with all of them. */
const SHOWN_PICKS = 100;
/** A statement's first characters are enough to tell it from its neighbours. */
const SHOWN_PICK_SQL = 240;

/** Run with several statements selected: one of them (its number key), the ticked ones, or
 *  all. The core split the selection and writes the text of what is chosen; whatever is
 *  chosen then goes through the guard like every run. "Run all" has the focus: Enter runs
 *  what Run ran before this question existed. */
function StatementsDialog() {
  const { t } = useTranslation("shell");
  const request = useDialogs((s) => s.statements);
  const [checked, setChecked] = useState<ReadonlySet<number>>(new Set());
  const all = useRef<HTMLButtonElement>(null);
  useEffect(() => all.current?.focus(), []);
  if (!request) return null;
  const count = request.statements.length;
  const shown = request.statements.slice(0, SHOWN_PICKS);
  const toggle = (index: number) => setChecked((before) => {
    const next = new Set(before);
    if (!next.delete(index)) next.add(index);
    return next;
  });
  return (
    <Modal title={t("pick.title")} onCancel={() => request.resolve(null)} footer={
      <DialogFooter>
        <button onClick={() => request.resolve(null)}>{t("pick.cancel")}</button>
        <button disabled={checked.size === 0} onClick={() => request.resolve([...checked].sort((a, b) => a - b))}>
          {t("pick.runChecked", { count: checked.size })}
        </button>
        <button ref={all} className="primary" onClick={() => request.resolve("all")}>
          {t("pick.runAll", { count })}
        </button>
      </DialogFooter>
    }>
      <p>{t("pick.explanation", { count })}</p>
      <ol
        className="pick-list"
        aria-label={t("pick.list")}
      >
        {shown.map((sql, index) => (
          <li key={index}>
            <label>
              <input type="checkbox" checked={checked.has(index)} onChange={() => toggle(index)} />
              {index < 9 ? <kbd className="pick-key">{index + 1}</kbd> : <span className="pick-key" aria-hidden="true" />}
              <code className="mono small">{sql.length > SHOWN_PICK_SQL ? `${sql.slice(0, SHOWN_PICK_SQL)}…` : sql}</code>
            </label>
          </li>
        ))}
      </ol>
      {count > shown.length && <p className="muted small">{t("pick.more", { count: count - shown.length })}</p>}
      <PickKeys count={Math.min(count, 9)} onPick={(index) => request.resolve([index])} />
    </Modal>
  );
}

/** The picker's number keys: 1–9 run that statement alone, wherever the focus is inside it. */
function PickKeys({ count, onPick }: { count: number; onPick(index: number): void }) {
  const pick = useRef(onPick);
  pick.current = onPick;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey || !/^[1-9]$/.test(e.key)) return;
      const index = Number(e.key) - 1;
      if (index >= count) return;
      e.preventDefault();
      e.stopPropagation();
      pick.current(index);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [count]);
  return null;
}

/** Long statements are cut in the list: the reason is what matters. */
const SHOWN_SQL = 400;
/** A connection that asks before every run lists at most this many statements. */
const SHOWN_STATEMENTS = 20;

/** Turning a type's data change questions off from the dialog (ADR-098): a state of this
 *  page only. */
type Waiving = { kind: "idle" } | { kind: "saving" } | { kind: "failed"; error: string };

function RiskDialog() {
  const { t } = useTranslation("shell");
  const request = useDialogs((s) => s.risk);
  const cancel = useRef<HTMLButtonElement>(null);
  const [waiving, setWaiving] = useState<Waiving>({ kind: "idle" });
  // Each question starts without the last one's failure.
  useEffect(() => setWaiving({ kind: "idle" }), [request]);
  // Cancel has the focus: Enter by habit must not run a DROP.
  useEffect(() => cancel.current?.focus(), []);
  // Only because the connection's type asks before every run (ADR-029): nothing risky as such.
  const onlyExecution = request?.statements.every((s) => s.risk === "execution") ?? true;
  // The engine is read as standard SQL, and its server may read these statements otherwise
  // (ADR-079, point 6): the explanation says so instead of "can lose or change data".
  const onlyOtherReading = request?.statements.every((s) => s.risk === "otherReading") ?? false;
  // The server's version may end a comment elsewhere than the core does (ADR-118).
  const onlyOtherCommentEnd = request?.statements.every((s) => s.risk === "otherCommentEnd") ?? false;
  // The personal pause before "Run anyway" (Settings → Scripts): read once, when it opens. It
  // only delays the button; the core decided that this run must be confirmed (guard.rs).
  const [wait, setWait] = useState(() => (onlyExecution ? 0 : usePreferences.getState().script.confirmDelaySeconds));
  useEffect(() => {
    if (wait <= 0) return;
    const timer = window.setTimeout(() => setWait((left) => left - 1), 1000);
    return () => window.clearTimeout(timer);
  }, [wait]);
  if (!request) return null;
  const hidden = request.statements.length - SHOWN_STATEMENTS;
  // "Don't ask again" only when every question is a data change on a type the core says this
  // user may waive: never for a drop, a truncate or a change of every row (ADR-098).
  const waiver = request.waiver && request.statements.every((s) => s.risk === "dataChange") ? request.waiver : null;
  const busy = waiving.kind === "saving";
  async function waiveAndRun(typeId: string) {
    if (!request) return;
    setWaiving({ kind: "saving" });
    try {
      await call(commands.setConnectionTypeWaiver(typeId, "dataChanges", true));
      await refreshConnections();
      request.resolve(true);
    } catch (e) {
      setWaiving({ kind: "failed", error: e instanceof Error ? e.message : String(e) });
    }
  }
  const waiveError = (() => {
    switch (waiving.kind) {
      case "idle":
      case "saving":
        return null;
      case "failed":
        return waiving.error;
      default: {
        const never: never = waiving;
        return never;
      }
    }
  })();
  return (
    <Modal title={t("risk.title")} onCancel={() => !busy && request.resolve(false)} closeDisabled={busy} footer={
      <DialogFooter>
        <button ref={cancel} disabled={busy} onClick={() => request.resolve(false)}>
          {t("risk.cancel")}
        </button>
        {waiver && (
          <button disabled={wait > 0 || busy} onClick={() => void waiveAndRun(waiver.typeId)}>
            {busy ? t("risk.waiving") : t("risk.waiveAndRun", { type: waiver.typeName })}
          </button>
        )}
        <button
          className={onlyExecution ? undefined : "danger"}
          disabled={wait > 0 || busy}
          title={wait > 0 ? t("risk.runInHint") : undefined}
          onClick={() => request.resolve(true)}
        >
          {onlyExecution ? t("risk.runConfirmed") : wait > 0 ? t("risk.runIn", { seconds: wait }) : t("risk.run")}
        </button>
      </DialogFooter>
    }>
      <p>
        {t(
          onlyExecution
            ? "risk.executionExplanation"
            : onlyOtherReading
              ? "risk.otherReadingExplanation"
              : onlyOtherCommentEnd
                ? "risk.otherCommentEndExplanation"
                : "risk.explanation",
          { connection: request.connection },
        )}
      </p>
      <ul className="risk-list">
        {request.statements.slice(0, SHOWN_STATEMENTS).map((s, i) => (
          <li key={i}>
            <strong>{t(`risk.${s.risk}`)}</strong>
            {s.place && <span className="muted small"> {t("risk.from", { place: s.place })}</span>}
            <pre className="mono small">{s.sql.length > SHOWN_SQL ? `${s.sql.slice(0, SHOWN_SQL)}…` : s.sql}</pre>
          </li>
        ))}
        {hidden > 0 && <li className="muted small">{t("risk.more", { count: hidden })}</li>}
      </ul>
      {waiver && <p className="muted small">{t("risk.waiveWhere", { type: waiver.typeName })}</p>}
      {waiveError && (
        <p className="error small" role="alert">
          {t("risk.waiveFailed", { detail: waiveError })}
        </p>
      )}
    </Modal>
  );
}

/** A run paused after an error (ADR-035). Stop has the focus and Escape stops: going on is
 *  always a choice. The core decides what each answer runs. */
function ScriptErrorDialog() {
  const { t } = useTranslation("editor");
  const request = useDialogs((s) => s.scriptError);
  // Two runs paused at once ask one after the other (SDB-139): the title says which tab.
  const tab = useApp((s) => s.tabs.find((item) => item.id === request?.tab));
  const stop = useRef<HTMLButtonElement>(null);
  useEffect(() => stop.current?.focus(), []);
  if (!request) return null;
  const title = tab
    ? t("scriptError.titleInTab", { index: request.statement, tab: tabLabel(tab) })
    : t("scriptError.title", { index: request.statement });
  return (
    <Modal title={title} onCancel={() => request.resolve("stop")} footer={
      <DialogFooter>
        <button ref={stop} onClick={() => request.resolve("stop")}>
          {t("scriptError.stop")}
        </button>
        <button onClick={() => request.resolve("skip")}>{t("scriptError.skip")}</button>
        <button onClick={() => request.resolve("skipAll")}>{t("scriptError.skipAll")}</button>
      </DialogFooter>
    }>
      <pre className="error-box">{request.message}</pre>
      <p>{t("scriptError.remaining", { count: request.remaining })}</p>
      <p className="muted small">{t("scriptError.hint")}</p>
    </Modal>
  );
}

/** A question with a few answers, such as saving a file before closing its tab (ADR-036). */
function ChoiceDialog() {
  const request = useDialogs((s) => s.choice);
  const first = useRef<HTMLButtonElement>(null);
  useEffect(() => first.current?.focus(), []);
  if (!request) return null;
  const primary = request.choices.findIndex((c) => c.primary);
  return (
    <Modal title={request.title} onCancel={() => request.resolve(null)} footer={
      <DialogFooter>
        {request.choices.map((c, i) => (
          <button
            key={c.id}
            ref={i === (primary < 0 ? 0 : primary) ? first : undefined}
            className={c.danger ? "danger" : c.primary ? "primary" : undefined}
            onClick={() => request.resolve(c.id)}
          >
            {c.label}
          </button>
        ))}
      </DialogFooter>
    }>
      <p className="choice-message">{request.message}</p>
    </Modal>
  );
}

/** Closing, disconnecting, quitting or opening another folder with a transaction open
 *  (ADR-031), a query running or row edits not applied: the server rolls back what was not
 *  committed, the query is cancelled and the edits are lost, so the user decides. Nothing is
 *  committed, applied or saved either way. Cancel has the focus. */
function OpenTransactionsDialog() {
  const { t } = useTranslation("shell");
  const request = useDialogs((s) => s.openTransactions);
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => cancel.current?.focus(), []);
  if (!request) return null;
  const transactions = request.tabs.length > 0;
  // The title and the button name the gravest loss: a rollback, then a cancelled query.
  const kind = transactions ? "" : request.running.length > 0 ? "Running" : request.unsaved.length > 0 ? "Unsaved" : request.diagrams.length > 0 ? "Diagram" : "Unkept";
  const title = t(`openTransactions.title${kind}.${request.action}`);
  const proceed = t(`openTransactions.proceed${kind}.${request.action}`);
  return (
    <Modal title={title} onCancel={() => request.resolve(false)} footer={
      <DialogFooter>
        <button ref={cancel} onClick={() => request.resolve(false)}>
          {t("openTransactions.cancel")}
        </button>
        <button className="danger" onClick={() => request.resolve(true)}>
          {proceed}
        </button>
      </DialogFooter>
    }>
      {transactions && (
        <>
          <p>{t("openTransactions.explanation", { count: request.tabs.length })}</p>
          <ul className="risk-list open-transaction-list">
            {request.tabs.map((tab) => <li key={tab}><strong>{tab}</strong></li>)}
          </ul>
        </>
      )}
      {request.running.length > 0 && (
        <>
          <p>{t("openTransactions.running", { count: request.running.length })}</p>
          <ul className="risk-list running-list">
            {request.running.map((tab) => <li key={tab}><strong>{tab}</strong></li>)}
          </ul>
        </>
      )}
      {request.unsaved.length > 0 && (
        <>
          <p>{t("openTransactions.unsaved", { count: request.unsaved.length })}</p>
          <ul className="risk-list unsaved-edits-list">
            {request.unsaved.map((tab) => <li key={tab}><strong>{tab}</strong></li>)}
          </ul>
        </>
      )}
      {request.diagrams.length > 0 && (
        <>
          <p>{t("openTransactions.diagram", { count: request.diagrams.length })}</p>
          <ul className="risk-list unsaved-diagram-list">
            {request.diagrams.map((tab) => <li key={tab}><strong>{tab}</strong></li>)}
          </ul>
        </>
      )}
      {request.unkept.length > 0 && (
        <>
          <p>{t("openTransactions.unkept", { count: request.unkept.length })}</p>
          <ul className="risk-list unkept-sql-list">
            {request.unkept.map((tab) => <li key={tab}><strong>{tab}</strong></li>)}
          </ul>
        </>
      )}
      {transactions && <p className="muted small">{t("openTransactions.hint")}</p>}
      {request.unsaved.length > 0 && <p className="muted small">{t("openTransactions.unsavedHint")}</p>}
      {request.diagrams.length > 0 && <p className="muted small">{t("openTransactions.diagramHint")}</p>}
      {request.unkept.length > 0 && <p className="muted small">{t("openTransactions.unkeptHint")}</p>}
    </Modal>
  );
}

function InteractionDialog() {
  const { t } = useTranslation("shell");
  const item = useDialogs((s) => s.interactions[0]);
  const pop = useDialogs((s) => s.popInteraction);
  const [value, setValue] = useState("");
  // Off each time the question opens (ADR-090): remembering is the person's choice every time.
  const [remember, setRemember] = useState(false);
  const keychain = useKeychain();
  if (!item) return null;
  const canRemember = item.request.kind === "secret" && item.request.label.kind === "keyPassphrase" && item.request.label.canRemember;
  const answer = (accept: boolean) => {
    void call(commands.answerInteraction(item.id, accept, accept && item.request.kind === "secret" ? value : null, accept && canRemember && remember));
    pop(item.id);
  };
  const r = item.request;
  if (r.kind === "unknownHost") {
    return (
      <Modal title={t("unknownSshServer")} onCancel={() => answer(false)} footer={
        <DialogFooter>
          <button onClick={() => answer(false)}>{t("cancel")}</button>
          <button className="primary" onClick={() => answer(true)}>
            {t("trustAndRemember")}
          </button>
        </DialogFooter>
      }>
        <p>
          <Trans t={t} i18nKey="unknownHostPrompt" values={{ host: r.host, port: r.port, hop: r.hop }} components={{ strong: <strong /> }} />
        </p>
        <p className="mono fingerprint">
          {r.algorithm} {r.fingerprint}
        </p>
      </Modal>
    );
  }
  const label = r.label;
  let title: string;
  let prompt: string;
  // The answering button says what it does (docs/ui-guidelines.md); what it sends is the same.
  let action: string;
  switch (label.kind) {
    case "keyPassphrase":
      title = t("sshKeyPassphrase");
      prompt = label.retry ? t("wrongPassphrase", { path: label.path }) : label.path;
      action = t("unlockKey");
      break;
    case "password":
      title = t("sshPassword");
      prompt = `${label.user}@${label.host}`;
      action = t("signIn");
      break;
    case "proxyPassword":
      title = t("proxyPassword");
      prompt = `${label.user}@${label.host}`;
      action = t("signInToProxy");
      break;
    case "challenge":
      title = label.instructions || t("verificationFor", { host: label.host });
      prompt = r.prompt;
      action = t("sendCode");
      break;
  }
  return (
    <Modal title={title} onCancel={() => answer(false)} footer={
      <DialogFooter>
        <button onClick={() => answer(false)}>{t("cancel")}</button>
        <button className="primary" onClick={() => answer(true)}>
          {action}
        </button>
      </DialogFooter>
    }>
      <p className="mono small">{prompt}</p>
      <input
        autoFocus
        type={r.echo ? "text" : "password"}
        value={value}
        onChange={(e) => setValue(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") answer(true);
        }}
        autoComplete="off"
        aria-label={prompt}
      />
      {canRemember && (
        <label className="check">
          <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
          {t("rememberPassphrase")}
        </label>
      )}
      {canRemember && <KeychainNote keychain={keychain} saving />}
    </Modal>
  );
}
