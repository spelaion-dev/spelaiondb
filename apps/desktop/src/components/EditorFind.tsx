// The SQL editor's find and replace (Ctrl+F), at its top right (SDB-716). CodeMirror keeps the
// query, the highlights and the commands; this draws its panel with the app's own controls.

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import type { EditorState, Extension } from "@codemirror/state";
import { EditorView, runScopeHandlers } from "@codemirror/view";
import { closeSearchPanel, findNext, findPrevious, getSearchQuery, replaceAll, replaceNext, search, SearchQuery, searchPanelOpen, selectMatches, setSearchQuery } from "@codemirror/search";
import { findMatches, matchNumber, NO_MATCHES } from "../editorFind";
import { keyText } from "../shortcuts";
import { Icon, type IconName } from "./Icons";

/** How long typing rests before the matches are counted. */
const COUNT_DELAY_MS = 100;

/** Joins the editor's CodeMirror panel to the React component that draws it. The panel is always
 *  the same element, already drawn when CodeMirror shows it: CodeMirror looks for its field at
 *  once, and makes its panels again when the language changes. */
export class EditorFindPanel {
  readonly dom = document.createElement("div");
  view: EditorView | null = null;
  onState: (state: EditorState) => void = () => {};
  readonly extension: Extension;

  constructor() {
    this.dom.className = "cm-search editor-find";
    this.extension = [
      search({
        top: true,
        createPanel: (view) => {
          this.view = view;
          return {
            dom: this.dom,
            top: true,
            mount: () => {
              const input = this.dom.querySelector<HTMLInputElement>("[main-field]");
              input?.focus();
              input?.select();
            },
          };
        },
      }),
      EditorView.updateListener.of((update) => {
        if (searchPanelOpen(update.state) || searchPanelOpen(update.startState)) this.onState(update.state);
      }),
      // A match scrolled to is never left under the panel.
      EditorView.scrollMargins.of((view) => (searchPanelOpen(view.state) ? { top: this.dom.offsetTop + this.dom.offsetHeight } : null)),
    ];
  }
}

type Option = "caseSensitive" | "wholeWord" | "regexp";
const OPTIONS: { option: Option; icon: IconName; code: string }[] = [
  { option: "caseSensitive", icon: "matchCase", code: "KeyC" },
  { option: "wholeWord", icon: "wholeWord", code: "KeyW" },
  { option: "regexp", icon: "regexp", code: "KeyR" },
];

function FindButton({ icon, label, disabled, onClick }: { icon: IconName; label: string; disabled?: boolean; onClick(): void }) {
  return (
    <button type="button" className="ghost editor-find-button" aria-label={label} title={label} disabled={disabled} onClick={onClick}>
      <Icon name={icon} />
    </button>
  );
}

export function EditorFind({ panel }: { panel: EditorFindPanel }) {
  const { t, i18n } = useTranslation("editor");
  const [state, setState] = useState<EditorState | null>(null);
  const [replacing, setReplacing] = useState(false);
  const [matches, setMatches] = useState(NO_MATCHES);
  /** The user changed what is searched: its first match is shown once counted. */
  const reveal = useRef(false);
  const space = useRef(0);

  useLayoutEffect(() => {
    panel.onState = setState;
    return () => { panel.onState = () => {}; };
  }, [panel]);

  const open = state !== null && searchPanelOpen(state);
  const query = state ? getSearchQuery(state) : null;
  const doc = state?.doc;

  // The text starts under the panel while it is open, so it never hides the first lines; what is
  // on screen of a scrolled text stays where it was.
  useLayoutEffect(() => {
    const { view, dom } = panel;
    if (!view) return;
    const next = open ? dom.offsetTop + dom.offsetHeight : 0;
    const change = next - space.current;
    if (change === 0) return;
    space.current = next;
    const scrolled = view.scrollDOM.scrollTop;
    view.dom.parentElement?.style.setProperty("--find-space", `${next}px`);
    if (scrolled > 0) view.scrollDOM.scrollTop = scrolled + change;
    view.requestMeasure();
  }, [panel, open, replacing]);

  useEffect(() => {
    if (!open || !query?.valid) {
      setMatches(NO_MATCHES);
      return;
    }
    const timer = window.setTimeout(() => {
      const view = panel.view;
      if (!view) return;
      const found = findMatches(view.state, query);
      setMatches(found);
      if (!reveal.current) return;
      reveal.current = false;
      // Shown, not selected: a selection is what Run would send.
      const from = view.state.selection.main.from;
      const first = found.ranges.find((range) => range.from >= from) ?? found.ranges[0];
      if (first) view.dispatch({ effects: EditorView.scrollIntoView(first.from) });
    }, COUNT_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [panel, open, query, doc]);

  const change = (part: Partial<Record<Option, boolean> & { search: string; replace: string }>) => {
    if (!panel.view || !query) return;
    const { search: text, replace, caseSensitive, wholeWord, regexp } = query;
    if (!("replace" in part)) reveal.current = true;
    panel.view.dispatch({ effects: setSearchQuery.of(new SearchQuery({ search: text, replace, caseSensitive, wholeWord, regexp, ...part })) });
  };
  const run = (command: (view: EditorView) => boolean) => { if (panel.view) command(panel.view); };

  const selected = state?.selection.main;
  const current = selected ? matchNumber(matches, selected.from, selected.to) : 0;
  const invalid = query !== null && query.search !== "" && !query.valid;
  const total = matches.ranges.length.toLocaleString(i18n.language) + (matches.more ? "+" : "");
  const status = invalid ? t("find.invalid")
    : !query?.search ? ""
    : matches.ranges.length === 0 ? t("results.findNone")
    : current > 0 ? t("results.findOf", { current: current.toLocaleString(i18n.language), total })
    : t("results.findCount", { count: matches.ranges.length, total });
  const canStep = matches.ranges.length > 0;
  const optionLabel: Record<Option, string> = {
    caseSensitive: t("results.findMatchCase", { shortcut: keyText("findMatchCase") }),
    wholeWord: t("find.wholeWord", { shortcut: keyText("findWholeWord") }),
    regexp: t("find.regexp", { shortcut: keyText("findRegexp") }),
  };
  const toggleReplace = t(replacing ? "find.hideReplace" : "find.showReplace");

  return createPortal(
    <div
      className="editor-find-rows"
      role="search"
      aria-label={t("find.title")}
      onKeyDown={(event) => {
        const field = event.target instanceof HTMLInputElement ? event.target.name : null;
        const option = event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey ? OPTIONS.find(({ code }) => code === event.code) : undefined;
        if (option) change({ [option.option]: !query?.[option.option] });
        else if (event.key === "Enter" && !event.nativeEvent.isComposing && field === "search") run(event.shiftKey ? findPrevious : findNext);
        else if (event.key === "Enter" && !event.nativeEvent.isComposing && field === "replace") run(replaceNext);
        else if (!panel.view || !runScopeHandlers(panel.view, event.nativeEvent, "search-panel")) return;
        event.preventDefault();
        event.stopPropagation();
      }}
    >
      <button type="button" className="ghost editor-find-expand" aria-label={toggleReplace} title={toggleReplace} aria-expanded={replacing} onClick={() => setReplacing(!replacing)}>
        <Icon name={replacing ? "chevronDown" : "chevronRight"} />
      </button>
      <div className="editor-find-row">
        <div className={`editor-find-field ${invalid ? "invalid" : ""}`}>
          <input
            name="search"
            main-field="true"
            value={query?.search ?? ""}
            placeholder={t("results.findPlaceholder")}
            aria-label={t("find.find")}
            aria-invalid={invalid}
            autoComplete="off"
            spellCheck={false}
            onChange={(event) => change({ search: event.target.value })}
          />
          {OPTIONS.map(({ option, icon }) => (
            <button
              key={option}
              type="button"
              className={`ghost editor-find-option ${query?.[option] ? "active" : ""}`}
              aria-pressed={query?.[option] ?? false}
              aria-label={optionLabel[option]}
              title={optionLabel[option]}
              onClick={() => change({ [option]: !query?.[option] })}
            >
              <Icon name={icon} />
            </button>
          ))}
        </div>
        <span className={`editor-find-status small ${invalid ? "error" : "muted"}`} role="status" title={status}>{status}</span>
        <FindButton icon="arrowUp" label={t("results.findPrevious", { inBox: keyText("findPreviousInBox"), shortcut: keyText("findPrevious") })} disabled={!canStep} onClick={() => run(findPrevious)} />
        <FindButton icon="arrowDown" label={t("results.findNext", { inBox: keyText("findNextInBox"), shortcut: keyText("findNext") })} disabled={!canStep} onClick={() => run(findNext)} />
        <FindButton icon="selectMatches" label={t("find.selectAll")} disabled={!canStep} onClick={() => { run(selectMatches); panel.view?.focus(); }} />
        <FindButton icon="x" label={t("results.findClose", { shortcut: keyText("close") })} onClick={() => run(closeSearchPanel)} />
      </div>
      {replacing && (
        <div className="editor-find-row">
          <div className="editor-find-field">
            <input
              name="replace"
              value={query?.replace ?? ""}
              placeholder={t("find.replacePlaceholder")}
              aria-label={t("find.replaceWith")}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => change({ replace: event.target.value })}
            />
          </div>
          <FindButton icon="replace" label={t("find.replace", { shortcut: keyText("findNextInBox") })} disabled={!canStep} onClick={() => run(replaceNext)} />
          <FindButton icon="replaceAll" label={t("find.replaceAll")} disabled={!canStep} onClick={() => run(replaceAll)} />
        </div>
      )}
    </div>,
    panel.dom,
  );
}
