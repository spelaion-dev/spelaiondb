// Running an .sql file against a connection (ADR-049): the core reads the file, counts its
// statements and what the guard would ask about, and runs it in a session of its own after the
// user confirms. This dialog shows the plan, asks, and reports the statements done of the total,
// the elapsed time and any failure; the core refuses a read-only connection and an unconfirmed run.

import { useEffect, useMemo, useRef, useState } from "react";
import { Channel } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { useSaveTask } from "./SaveTaskDialog";
import { create } from "zustand";
import { call, commands } from "../api";
import { startJob, type Job } from "../jobs";
import type { BackupEventItem, FailedStatementItem, FilePlanItem, OnErrorItem } from "../bindings";
import { chooseOpenFile, openFilters } from "../dialogs";
import { errorText as message, loadedValue, type Loaded } from "../dialogState";
import { useJobPhase } from "../useDialogState";
import { formatBytes } from "./ServerObservation";
import { DialogFooter, DialogFrame } from "./DialogFrame";

export interface RunFileRequest {
  /** An open session of the connection (the explorer's): the run opens its own from it. */
  session: string;
  connectionName: string;
}

export const useRunFile = create<{ request: RunFileRequest | null; open(request: RunFileRequest): void; close(): void }>((set) => ({
  request: null,
  open: (request) => set({ request }),
  close: () => set({ request: null }),
}));

/** The statements done of the total, while the file runs. */
type Progress = { done: number; total: number };

/** The failure lines kept: the newest. */
const LOG_LINES = 500;


export function RunFileDialog() {
  const request = useRunFile((s) => s.request);
  if (!request) return null;
  return <RunFileForm key={request.session} request={request} />;
}

function RunFileForm({ request }: { request: RunFileRequest }) {
  const { t, i18n } = useTranslation("editor");
  const { t: ts } = useTranslation("shell");
  const close = useRunFile((s) => s.close);
  const numbers = useMemo(() => new Intl.NumberFormat(i18n.language), [i18n.language]);
  const seconds = useMemo(() => new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 1 }), [i18n.language]);
  const [path, setPath] = useState("");
  const [onError, setOnError] = useState<OnErrorItem>("stop");
  const [planned, setPlanned] = useState<Loaded<FilePlanItem>>({ kind: "idle" });
  const plan = loadedValue(planned);
  const [confirming, setConfirming] = useState(false);
  // A run that went to the end lists the statements that failed, with their lines (SDB-570).
  const job = useJobPhase<Progress, { text: string; failures: FailedStatementItem[]; failed: number }, { text: string }>();
  const { phase, running } = job;
  const [log, setLog] = useState<string[]>([]);
  const [now, setNow] = useState(Date.now());
  const keepRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || running) return;
      if (confirming) setConfirming(false);
      else close();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [running, confirming, close]);

  // The elapsed time, once a second while it runs.
  useEffect(() => {
    if (!running) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [running]);

  useEffect(() => {
    if (confirming) keepRef.current?.focus();
  }, [confirming]);

  // The core reads the file again whenever it changes.
  useEffect(() => {
    if (!path.trim()) {
      setPlanned({ kind: "idle" });
      return;
    }
    setPlanned({ kind: "loading" });
    let current = true;
    const timer = window.setTimeout(() => {
      void call(commands.planSqlFile(request.session, path))
        .then((p) => current && setPlanned({ kind: "ready", value: p }))
        .catch((e: unknown) => current && setPlanned({ kind: "failed", message: message(e) }));
    }, 250);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [path, request.session]);

  async function pick() {
    const chosen = await chooseOpenFile(
      t("runFile.chooseFile"),
      openFilters([
        { name: t("runFile.sqlFiles"), extensions: ["sql"] },
        { name: t("restoreDb.allFiles"), extensions: ["*"] },
      ]) ?? [],
      path || null,
    );
    if (chosen) setPath(chosen);
  }

  function onEvent(id: Job, event: BackupEventItem) {
    switch (event.kind) {
      case "statements":
        job.progress(id, { done: event.done ?? 0, total: event.total ?? 0 });
        break;
      case "log":
        setLog((lines) => [...lines, event.line].slice(-LOG_LINES));
        break;
      case "started":
      case "progress":
        break;
    }
  }

  async function run() {
    setConfirming(false);
    const id = startJob();
    setLog([]);
    job.start(id, { done: 0, total: plan?.statements ?? 0 });
    setNow(Date.now());
    const channel = new Channel<BackupEventItem>();
    channel.onmessage = (event) => onEvent(id, event);
    try {
      const outcome = await call(commands.runSqlFile(request.session, id.channel, path, onError, true, channel));
      switch (outcome.kind) {
        case "done":
        case "stoppedAtLimit": {
          const ran = outcome.result;
          job.done({
            text:
              (ran.failed ?? 0) > 0
                ? t("runFile.doneWithFailures", {
                    done: numbers.format(ran.done ?? 0),
                    failed: numbers.format(ran.failed ?? 0),
                    seconds: seconds.format((ran.millis ?? 0) / 1000),
                  })
                : t("runFile.done", { done: numbers.format(ran.done ?? 0), seconds: seconds.format((ran.millis ?? 0) / 1000) }),
            failures: ran.failures,
            failed: ran.failed ?? 0,
          });
          break;
        }
        case "cancelled":
          job.failed({ text: t("runFile.cancelled") });
          break;
        case "needsConfirmation":
          job.failed({ text: t("runFile.failed", { reason: t("runFile.notConfirmed") }) });
          break;
        case "failed":
        case "notARead":
          job.failed({ text: t("runFile.failed", { reason: outcome.message }) });
          break;
        case "passwordRequired":
          job.failed({ text: t("runFile.failed", { reason: t("backup.passwordRequired") }) });
          break;
        default: {
          const unexpected: never = outcome;
          return unexpected;
        }
      }
    } catch (e) {
      job.failed({ text: t("runFile.failed", { reason: message(e) }) });
    }
  }

  const title = t("runFile.title", { name: request.connectionName });
  const elapsed = phase.kind === "running" ? Math.max(0, (now - phase.started) / 1000) : 0;
  const runningId = phase.kind === "running" ? phase.id : null;
  const fileName = path.split(/[\\/]/).pop() ?? path;

  return (
    <>
      <DialogFrame
        title={title}
        description={t("runFile.intro")}
        className="backup-dialog"
        onClose={close}
        closeDisabled={running}
        footer={
          running ? (
            <DialogFooter>
              <button disabled={runningId === null} onClick={() => runningId?.cancel()}>
                {t("runFile.cancel")}
              </button>
            </DialogFooter>
          ) : (
            <DialogFooter
              secondary={
                <button
                  className="ghost"
                  disabled={!path.trim()}
                  onClick={() =>
                    useSaveTask.getState().open({
                      session: request.session,
                      name: fileName,
                      needsFolder: false,
                      request: () => ({ kind: "runFile", path: path.trim(), onError }),
                    })
                  }
                >
                  {ts("tasks.saveAs")}
                </button>
              }
            >
              <button onClick={close}>{t("backup.close")}</button>
              <button className="primary" disabled={!plan || (plan.statements ?? 0) === 0} onClick={() => setConfirming(true)}>
                {t("runFile.start")}
              </button>
            </DialogFooter>
          )
        }
      >
        <fieldset disabled={running}>
          <legend>{t("runFile.file")}</legend>
          <div className="backup-row">
            <input type="text" aria-label={t("runFile.file")} placeholder={t("runFile.file")} value={path} onChange={(e) => setPath(e.target.value)} />
            <button type="button" onClick={() => void pick()}>
              {t("restoreDb.chooseFileButton")}
            </button>
          </div>
          <label className="field">
            {t("runFile.onError")}
            <select value={onError} onChange={(e) => setOnError(e.target.value as OnErrorItem)}>
              <option value="stop">{t("runFile.onErrorStop")}</option>
              <option value="continue">{t("runFile.onErrorContinue")}</option>
            </select>
          </label>
          {plan && (
            <p className="small" role="status">
              {t("runFile.plan", { count: plan.statements ?? 0, formattedCount: numbers.format(plan.statements ?? 0), size: formatBytes(plan.bytes ?? 0, i18n.language) })}
            </p>
          )}
          {planned.kind === "failed" && (
            <p className="error small" role="alert">
              {t("runFile.cannotRead", { reason: planned.message })}
            </p>
          )}
        </fieldset>

        {(log.length > 0 || running) && (
          <pre className="backup-log" role="log" aria-live="polite" aria-label={t("runFile.log")} tabIndex={0}>
            {log.join("\n")}
          </pre>
        )}
        {phase.kind === "running" && (
          <div className="backup-progress" role="status">
            <progress max={Math.max(1, phase.progress.total)} value={phase.progress.done} aria-label={t("runFile.progressLabel")} />
            <span>
              {t("runFile.progress", { done: numbers.format(phase.progress.done), total: numbers.format(phase.progress.total), seconds: numbers.format(Math.floor(elapsed)) })}
            </span>
          </div>
        )}
        {phase.kind === "done" && (
          <p role="status" className="backup-result">
            {phase.text}
          </p>
        )}
        {phase.kind === "done" && phase.failures.length > 0 && (
          <div className="run-file-failures">
            <p className="error small">{t("messages.failedList")}</p>
            <ul aria-label={t("messages.failedList")}>
              {phase.failures.map((failure) => (
                <li key={failure.index} className="small">
                  {t("messages.failedAt", { index: failure.index + 1, line: failure.line, reason: failure.message })}
                </li>
              ))}
            </ul>
            {phase.failed > phase.failures.length && (
              <p className="muted small">{t("messages.moreFailed", { count: phase.failed - phase.failures.length })}</p>
            )}
          </div>
        )}
        {phase.kind === "failed" && (
          <p role="alert" className="error backup-result">
            {phase.text}
          </p>
        )}
      </DialogFrame>

      {confirming && plan && (
        <DialogFrame
          title={t("runFile.confirmTitle", { file: fileName })}
          className="backup-confirm"
          onClose={() => setConfirming(false)}
          footer={
            <DialogFooter>
              <button ref={keepRef} autoFocus onClick={() => setConfirming(false)}>
                {t("restoreDb.keep")}
              </button>
              <button className="danger" disabled={plan.readOnly} onClick={() => void run()}>
                {t("runFile.confirm")}
              </button>
            </DialogFooter>
          }
        >
          <p>
            {t("runFile.confirmBody", {
              count: plan.statements ?? 0,
              formattedCount: numbers.format(plan.statements ?? 0),
              connection: request.connectionName,
            })}
          </p>
          {plan.risks.length > 0 && (
            <ul className="banner" aria-label={t("runFile.risks")}>
              {plan.risks.map((r) => (
                <li key={r.risk}>{t(`runFile.riskKinds.${r.risk}`, { count: r.count ?? 0, formattedCount: numbers.format(r.count ?? 0) })}</li>
              ))}
            </ul>
          )}
          {plan.readOnly && (
            <p className="error small" role="alert">
              {t("runFile.readOnly")}
            </p>
          )}
        </DialogFrame>
      )}
    </>
  );
}
