import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { call, commands } from "../api";
import type { AssistantText } from "../bindings";
import { DialogFooter, DialogFrame } from "./DialogFrame";
import { formatBytes } from "./ServerObservation";

/** "Copy for an assistant" (docs/execution-plans.md): the plan as compact text the core builds,
 *  shown before anything is copied, with its size. Literals are replaced unless the person keeps
 *  them. The app sends nothing anywhere: the person copies the text or closes. */
export function PlanAssistantDialog({ plan, onClose }: { plan: number; onClose(): void }) {
  const { t, i18n } = useTranslation("editor");
  const [keepLiterals, setKeepLiterals] = useState(false);
  const [text, setText] = useState<AssistantText | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    let live = true;
    setText(null); setError(null); setCopied(false);
    call(commands.planAssistantText(plan, keepLiterals))
      .then((built) => { if (live) setText(built); })
      .catch((e: unknown) => { if (live) setError(e instanceof Error ? e.message : String(e)); });
    return () => { live = false; };
  }, [plan, keepLiterals]);

  async function copy() {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text.text);
      setCopied(true);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <DialogFrame
      title={t("plan.assistant.title")}
      description={t("plan.assistant.hint")}
      className="plan-assistant"
      onClose={onClose}
      onKeyDown={(e) => { if (e.key === "Escape") { e.stopPropagation(); onClose(); } }}
      footer={
        <DialogFooter>
          <button type="button" onClick={onClose}>{t("plan.assistant.close")}</button>
          <button type="button" className="primary" autoFocus disabled={!text} onClick={() => void copy()}>
            {t(copied ? "plan.assistant.copied" : "plan.assistant.copy")}
          </button>
        </DialogFooter>
      }
    >
      <div className="plan-assistant-bar">
        <label className="check">
          <input type="checkbox" checked={keepLiterals} onChange={(e) => setKeepLiterals(e.target.checked)} />
          {t("plan.assistant.keepLiterals")}
        </label>
        <span className="muted small" role="status">
          {text ? t("plan.assistant.size", { size: formatBytes(text.bytes, i18n.language), steps: text.steps }) : t("plan.loading")}
        </span>
      </div>
      {text && (text.stepsLeftOut > 0 || text.conditionsLeftOut > 0) && (
        <ul className="plan-assistant-notes muted small">
          {text.stepsLeftOut > 0 && <li>{t("plan.assistant.stepsLeftOut", { count: text.stepsLeftOut })}</li>}
          {text.conditionsLeftOut > 0 && <li>{t("plan.assistant.conditionsLeftOut", { count: text.conditionsLeftOut })}</li>}
        </ul>
      )}
      {text && <pre className="plan-assistant-text" aria-label={t("plan.assistant.textLabel")} tabIndex={0}>{text.text}</pre>}
      {error && <p className="error" role="alert">{t("plan.assistant.failed", { reason: error })}</p>}
    </DialogFrame>
  );
}
