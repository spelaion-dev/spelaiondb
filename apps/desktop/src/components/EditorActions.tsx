// The column of actions beside the SQL editor: running, then formatting and saving. What does not
// fit in its height goes into a "More" menu at its end, in the same order (SDB-744), so in a short
// window nothing is out of sight without a sign.

import { Fragment, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { CommandId } from "../commandRegistry";
import { entriesThatFit } from "../editorColumn";
import { commandShortcut } from "../shortcuts";
import { EditorMenuFrame } from "./EditorMenu";
import { Icon, type IconName } from "./Icons";

export type EditorColumnEntry =
  | {
      kind: "action";
      id: string;
      label: string;
      title: string;
      icon: IconName;
      filled?: boolean;
      className?: string;
      /** What Run runs now ("statement", "selection"…), for the button's `data-run-target`. */
      runTarget?: string;
      /** The command whose shortcut the menu shows. */
      command?: CommandId;
      disabled?: boolean;
      run(): void;
    }
  /** A button that opens something of its own beside the column; `run` opens it from the menu. */
  | { kind: "own"; id: string; label: string; disabled?: boolean; button: ReactNode; run(): void }
  | { kind: "divider"; id: string };

export function EditorActions({ entries }: { entries: EditorColumnEntry[] }) {
  const { t } = useTranslation("editor");
  const column = useRef<HTMLDivElement>(null);
  const more = useRef<HTMLButtonElement>(null);
  const [shown, setShown] = useState(entries.length);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  useLayoutEffect(() => {
    const element = column.current;
    if (!element) return;
    const fit = () => {
      // Hidden (the results are maximized): what fits is measured when it is back.
      if (element.clientHeight === 0) return;
      const style = getComputedStyle(element);
      const room = element.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
      const slots = [...element.querySelectorAll<HTMLElement>(":scope > .editor-action-slot")].map((slot) => slot.offsetHeight);
      setShown(entriesThatFit(room, slots, parseFloat(style.rowGap) || 0, slots[0] ?? 0));
    };
    fit();
    const resized = new ResizeObserver(fit);
    resized.observe(element);
    return () => resized.disconnect();
  }, [entries.length]);
  const hidden = entries.slice(shown);
  const inMenu = hidden.filter((entry) => entry.kind !== "divider");
  return (
    <div ref={column} className="editor-actions" role="toolbar" aria-label={t("editorActions")}>
      {entries.map((entry, index) => {
        // A line with nothing after it but More divides nothing.
        const out = index >= shown || (entry.kind === "divider" && index === shown - 1);
        return (
          <div key={entry.id} className={out ? "editor-action-slot out" : "editor-action-slot"}>
            {entry.kind === "divider" ? (
              <span className="editor-actions-divider" aria-hidden="true" />
            ) : entry.kind === "own" ? (
              entry.button
            ) : (
              <button
                className={entry.className ? `editor-action ${entry.className}` : "editor-action"}
                data-run-target={entry.runTarget}
                aria-label={entry.label}
                title={entry.title}
                disabled={entry.disabled}
                onClick={entry.run}
              >
                <Icon name={entry.icon} filled={entry.filled} />
              </button>
            )}
          </div>
        );
      })}
      {inMenu.length > 0 && (
        <button
          ref={more}
          className="editor-action editor-more"
          aria-label={t("moreActions")}
          title={t("moreActions")}
          aria-haspopup="menu"
          aria-expanded={menu !== null}
          onClick={(e) => {
            const rect = e.currentTarget.getBoundingClientRect();
            setMenu(menu ? null : { x: rect.right, y: rect.top });
          }}
        >
          <Icon name="more" />
        </button>
      )}
      {menu && inMenu.length > 0 && (
        <EditorMenuFrame {...menu} label={t("moreActions")} trigger=".editor-more" onClose={() => { setMenu(null); more.current?.focus(); }}>
          {hidden.map((entry, index) => (
            <Fragment key={entry.id}>
              {entry.kind === "divider" ? index > 0 && <hr /> : (
                <button
                  role="menuitem"
                  aria-label={entry.label}
                  title={entry.kind === "action" ? entry.title : undefined}
                  disabled={entry.disabled}
                  onClick={() => { setMenu(null); more.current?.focus(); entry.run(); }}
                >
                  <span>{entry.label}</span>
                  <span className="menu-shortcut">{entry.kind === "action" && entry.command ? commandShortcut(entry.command) : ""}</span>
                </button>
              )}
            </Fragment>
          ))}
        </EditorMenuFrame>
      )}
    </div>
  );
}
