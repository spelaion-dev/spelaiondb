// The approval of an agent's write (ADR-071, point 10): one request at a time, oldest first,
// in the main window. It shows the whole statement as it will run, drawn as text with hidden
// characters as escapes, and what the core read of it; the person approves or denies it. The
// focus starts on Deny, Approve is never the default button and has no key of its own, and no
// shortcut answers it: the global shortcuts do nothing while a modal is open. Escape and the
// close button only put the request aside: it keeps waiting in the MCP page's Activity. The
// core decides whether a request still waits and what an answer means.

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { call, commands, type ApprovalEndItem, type ApprovalAnswerItem, type PendingApprovalItem } from "../api";
import { answerApproval, noteOf, useNow, usePendingApprovals } from "../approvals";
import { APPROVAL_FOCUS_START, approvalKey, escapedCount, secondsLeft, statementPieces, timeLeftText, visibleName } from "../approvalText";
import { DialogFooter, DialogFrame } from "./DialogFrame";
import { TypeBadge } from "./TypeBadge";

/** The page's own state of the dialog (ADR-060): a request shown and asked about, one whose
 *  agent stopped waiting (said once, with Close), or an answer that did only half. */
type Shown =
  | { kind: "none" }
  | { kind: "asking"; request: PendingApprovalItem }
  | { kind: "stopped"; request: PendingApprovalItem; end: "expired" | "withdrawn" }
  | { kind: "halfDone"; request: PendingApprovalItem; message: string };

/** The statement as text: never cut (it scrolls), each hidden character as a visible escape. */
export function StatementText({ statement, label, className }: { statement: string; label: string; className?: string }) {
  const { t } = useTranslation("mcp");
  const pieces = useMemo(() => statementPieces(statement), [statement]);
  return (
    <pre className={className ? `approval-statement ${className}` : "approval-statement"} tabIndex={0} aria-label={label}>
      {pieces.map((piece, index) =>
        piece.kind === "text" ? (
          piece.text
        ) : (
          <span key={index} className="approval-escape" title={t("approval.escapeHint", { code: piece.text })}>
            {piece.text}
          </span>
        ),
      )}
    </pre>
  );
}

/** What the core read of the statement: its kind and target, or that it could not read it. */
export function StatementSummary({ request }: { request: PendingApprovalItem }) {
  const { t } = useTranslation("mcp");
  if (request.kind === null) return <span className="muted">{t("approval.unread")}</span>;
  return (
    <span>
      <strong>{request.kind}</strong>
      {request.target !== null && (
        <>
          {" "}
          <code>{visibleName(request.target)}</code>
        </>
      )}
    </span>
  );
}

/** How many rows the write would change, as the database's estimated plan says (ADR-071, point
 *  9's note): computed by the core, labelled as an estimate, and only where the core sent one
 *  (PostgreSQL and SQL Server). Nothing is drawn without it. */
export function EstimatedRows({ request }: { request: PendingApprovalItem }) {
  const { t, i18n } = useTranslation("mcp");
  if (request.estimatedRows === null) return null;
  const count = request.estimatedRows;
  return (
    <>
      <dt>{t("approval.rowsChanged")}</dt>
      <dd>
        <span className="approval-estimate">{t("approval.estimatedRows", { count, formattedCount: count.toLocaleString(i18n.language) })}</span>{" "}
        <span className="muted">{t("approval.estimateNote")}</span>
      </dd>
    </>
  );
}

/** The connection with its type's badge. */
export function ApprovalConnection({ request }: { request: PendingApprovalItem }) {
  return (
    <span className="approval-connection">
      <span>{visibleName(request.connectionName)}</span>
      {request.connectionType ? (
        <TypeBadge type={request.connectionType} small />
      ) : (
        request.connectionTypeName !== "" && <span className="badge type-badge tone-neutral type-badge-small"><span className="type-badge-text">{visibleName(request.connectionTypeName)}</span></span>
      )}
      <code className="muted">{visibleName(request.connectionId)}</code>
    </span>
  );
}

/** How a request stopped waiting, for the dialog: only the agent's own endings are said. */
function stoppedEnd(end: ApprovalEndItem): "expired" | "withdrawn" | null {
  switch (end.kind) {
    case "expired":
    case "withdrawn":
      return end.kind;
    case "approved":
    case "denied":
      return null;
    default: {
      const never: never = end;
      return never;
    }
  }
}

export function ApprovalDialog() {
  const { t } = useTranslation("mcp");
  const [shown, setShown] = useState<Shown>({ kind: "none" });
  /** Requests put aside with Escape or the close button: they wait in the Activity tab. */
  const [aside, setAside] = useState<ReadonlySet<number>>(new Set());
  const pending = usePendingApprovals((change, list) => {
    switch (change.kind) {
      case "arrived": {
        const request = list.find((item) => item.id === change.id);
        // The words never carry the statement: only who asks, and where.
        if (request) {
          void call(
            commands.announceApproval(
              t("approval.notificationTitle"),
              t("approval.notificationBody", { client: visibleName(request.clientName), connection: visibleName(request.connectionName) }),
            ),
          ).catch(() => undefined);
        }
        break;
      }
      case "ended": {
        const end = stoppedEnd(change.end);
        setShown((current) =>
          current.kind === "asking" && current.request.id === change.id
            ? end
              ? { kind: "stopped", request: current.request, end }
              : { kind: "none" }
            : current,
        );
        break;
      }
      case "missed":
        break;
      default: {
        const never: never = change;
        return never;
      }
    }
  });

  // The oldest request not put aside is the one asked about, once nothing else is shown. One
  // that left the core's list without its event being heard is asked about again.
  useEffect(() => {
    if (pending === null) return;
    if (shown.kind === "asking" && !pending.some((item) => item.id === shown.request.id)) {
      const request = shown.request;
      void commands.approvalState(request.id).then((state) => {
        const end = state?.kind === "ended" ? stoppedEnd(state.end) : null;
        setShown((current) => (current.kind === "asking" && current.request.id === request.id ? (end ? { kind: "stopped", request, end } : { kind: "none" }) : current));
      });
      return;
    }
    if (shown.kind !== "none") return;
    const next = pending.find((item) => !aside.has(item.id));
    if (next) setShown({ kind: "asking", request: next });
  }, [pending, shown, aside]);

  switch (shown.kind) {
    case "none":
      return null;
    case "asking":
      return (
        <AskingDialog
          key={shown.request.id}
          request={shown.request}
          onLater={() => {
            setAside((current) => new Set(current).add(shown.request.id));
            setShown({ kind: "none" });
          }}
          onAnswered={() => setShown({ kind: "none" })}
          onStopped={(end) => setShown({ kind: "stopped", request: shown.request, end })}
          onHalfDone={(message) => setShown({ kind: "halfDone", request: shown.request, message })}
        />
      );
    case "stopped":
    case "halfDone":
      return <EndedDialog shown={shown} onClose={() => setShown({ kind: "none" })} />;
    default: {
      const never: never = shown;
      return never;
    }
  }
}

function AskingDialog({
  request,
  onLater,
  onAnswered,
  onStopped,
  onHalfDone,
}: {
  request: PendingApprovalItem;
  onLater(): void;
  onAnswered(): void;
  onStopped(end: "expired" | "withdrawn"): void;
  onHalfDone(message: string): void;
}) {
  const { t } = useTranslation("mcp");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const deny = useRef<HTMLButtonElement>(null);
  const now = useNow(true);
  const left = secondsLeft(request.deadlineMs, now);
  const hidden = useMemo(() => escapedCount(request.statement), [request.statement]);

  // The focus starts on Deny, before the modal focus would give it to the first control.
  useLayoutEffect(() => {
    if (APPROVAL_FOCUS_START === "deny") deny.current?.focus({ preventScroll: true });
  }, []);

  async function answer(given: ApprovalAnswerItem) {
    setBusy(true);
    setError(null);
    try {
      const done = await answerApproval(request.id, given);
      switch (done.kind) {
        case "answered":
          onAnswered();
          break;
        case "expired":
          onStopped("expired");
          break;
        case "notPending": {
          const state = await commands.approvalState(request.id).catch(() => null);
          const end = state?.kind === "ended" ? stoppedEnd(state.end) : null;
          if (end) onStopped(end);
          else onAnswered();
          break;
        }
        case "readOnlyFailed":
          onHalfDone(done.message);
          break;
        default: {
          const never: never = done;
          return never;
        }
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  }

  return (
    <DialogFrame
      title={t("approval.title")}
      description={t("approval.description", { client: visibleName(request.clientName) })}
      className="approval-dialog"
      backdropClassName="approval-backdrop"
      onClose={onLater}
      closeDisabled={busy}
      onKeyDown={(e) => {
        if (approvalKey(e.key) === "later") {
          e.stopPropagation();
          if (!busy) onLater();
        }
      }}
      footer={
        <DialogFooter
          secondary={
            <button type="button" className="ghost" disabled={busy} onClick={() => void answer({ kind: "denyAndMakeReadOnly", note: noteOf(note) })}>
              {t("approval.denyAndReadOnly")}
            </button>
          }
        >
          <button type="button" ref={deny} className="approval-deny" disabled={busy} onClick={() => void answer({ kind: "deny", note: noteOf(note) })}>
            {t("approval.deny")}
          </button>
          <button type="button" className="approval-approve" disabled={busy} onClick={() => void answer({ kind: "approve" })}>
            {t("approval.approve")}
          </button>
        </DialogFooter>
      }
    >
      <dl className="approval-facts">
        <dt>{t("approval.connection")}</dt>
        <dd>
          <ApprovalConnection request={request} />
        </dd>
        <dt>{t("approval.folder")}</dt>
        <dd>{request.workspace === null ? <span className="muted">{t("approval.noFolder")}</span> : <code>{visibleName(request.workspace)}</code>}</dd>
        <dt>{t("approval.statementKind")}</dt>
        <dd>
          <StatementSummary request={request} />
        </dd>
        <EstimatedRows request={request} />
        <dt>{t("approval.client")}</dt>
        <dd>
          {visibleName(request.clientName)} <span className="muted">{t("approval.clientSays")}</span>
        </dd>
        <dt>{t("approval.timeLeft")}</dt>
        <dd className="approval-time">{timeLeftText(left)}</dd>
      </dl>
      <StatementText statement={request.statement} label={t("approval.statement")} />
      {hidden > 0 && (
        <p className="approval-hidden" role="note">
          {t("approval.hidden", { count: hidden })}
        </p>
      )}
      <label className="approval-note">
        <span>{t("approval.note")}</span>
        <input type="text" value={note} maxLength={500} disabled={busy} onChange={(e) => setNote(e.currentTarget.value)} />
      </label>
      <p className="muted approval-later">{t("approval.later")}</p>
      {error && (
        <p className="error" role="alert">
          {t("approval.couldNotAnswer", { error })}
        </p>
      )}
    </DialogFrame>
  );
}

function EndedDialog({ shown, onClose }: { shown: Extract<Shown, { kind: "stopped" } | { kind: "halfDone" }>; onClose(): void }) {
  const { t } = useTranslation("mcp");
  const close = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => close.current?.focus({ preventScroll: true }), []);
  const connection = visibleName(shown.request.connectionName);
  return (
    <DialogFrame
      title={shown.kind === "stopped" ? t("approval.stoppedTitle") : t("approval.halfDoneTitle")}
      className="approval-dialog approval-ended"
      backdropClassName="approval-backdrop"
      onClose={onClose}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onClose();
        }
      }}
      footer={
        <DialogFooter>
          <button type="button" ref={close} className="primary" onClick={onClose}>
            {t("approval.close")}
          </button>
        </DialogFooter>
      }
    >
      {shown.kind === "stopped" ? (
        <p role="status">{t(shown.end === "expired" ? "approval.stoppedExpired" : "approval.stoppedWithdrawn", { connection })}</p>
      ) : (
        <p className="error" role="alert">
          {t("approval.readOnlyFailed", { error: shown.message })}
        </p>
      )}
    </DialogFrame>
  );
}
