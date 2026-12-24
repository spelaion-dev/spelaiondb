// The SQL editor's menu (SDB-438): the right click, the Menu key and the menu button open the same
// one. Its groups, their order and its submenus are the registry's (`editorMenu()` in
// `commandRegistry.ts`); each item runs its command as the action column and the shortcuts do.

import { Fragment, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { editorMenu, type CommandId } from "../commandRegistry";
import { commandShortcut } from "../shortcuts";
import { activeContext, commandEnabled, commandLabel, runCommand } from "../commands";
import { moveInMenu } from "../menuKeys";
import { Submenu } from "./Submenu";
import { Icon } from "./Icons";

/** `openAsked`: each new value opens the menu, as the column's "More" menu does when this button
 *  does not fit in it (SDB-744). */
export function EditorActionsButton({ runName, openAsked = 0 }: { runName: string; openAsked?: number }) {
  const { t } = useTranslation("editor");
  const [open, setOpen] = useState<{ x: number; y: number } | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const show = () => {
    const rect = button.current!.getBoundingClientRect();
    setOpen({ x: rect.right, y: rect.top });
  };
  useEffect(() => { if (openAsked > 0) show(); }, [openAsked]);
  const close = () => {
    setOpen(null);
    button.current?.focus();
    // Out of sight, the button cannot take the focus back: "More", which opened the menu, does.
    if (document.activeElement !== button.current) button.current?.closest(".editor-actions")?.querySelector<HTMLButtonElement>(".editor-more")?.focus();
  };
  return <>
    <button ref={button} className="editor-action editor-menu-button" aria-label={t("actions.menu")} title={t("actions.menu")} aria-haspopup="menu" aria-expanded={open !== null} onClick={() => (open ? setOpen(null) : show())}>
      <Icon name="menu" />
    </button>
    {open && <EditorMenu {...open} runName={runName} onClose={close} />}
  </>;
}

/** A menu beside the SQL editor: inside the window, over everything, moved through with the arrows
 *  and closed with Escape, Tab or a press outside it. `trigger` is its button, whose own press
 *  closes it. */
export function EditorMenuFrame({ x, y, label, trigger, onClose, children }: { x: number; y: number; label: string; trigger: string; onClose(): void; children: ReactNode }) {
  const root = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState({ left: x, top: y });
  const close = useRef(onClose); close.current = onClose;
  useLayoutEffect(() => {
    const rect = root.current!.getBoundingClientRect();
    setPosition({ left: Math.max(0, Math.min(x, window.innerWidth - rect.width)), top: Math.max(0, Math.min(y, window.innerHeight - rect.height)) });
    root.current?.querySelector<HTMLButtonElement>(":scope > button:not(:disabled)")?.focus();
  }, [x, y]);
  useEffect(() => {
    const outside = (event: MouseEvent) => { if (!root.current?.contains(event.target as Node) && !(event.target as Element).closest(trigger)) close.current(); };
    const blur = () => close.current();
    window.addEventListener("mousedown", outside); window.addEventListener("blur", blur);
    return () => { window.removeEventListener("mousedown", outside); window.removeEventListener("blur", blur); };
  }, [trigger]);
  return createPortal(<div ref={root} className="grid-menu tab-menu editor-menu" role="menu" aria-label={label} style={{ position: "fixed", ...position }} onKeyDown={(event) => {
    if (event.key === "Escape" || event.key === "Tab") { event.preventDefault(); event.stopPropagation(); onClose(); return; }
    if (moveInMenu(root.current!, event.key)) event.preventDefault();
  }}>
    {children}
  </div>, document.body);
}

/** `runName`: Run named as the action column names it ("Run statement", "Run selection"…). */
export function EditorMenu({ x, y, runName, onClose }: { x: number; y: number; runName: string; onClose(): void }) {
  const { t } = useTranslation("editor");
  const context = activeContext("menu");
  const item = (id: CommandId) => {
    const label = id === "editor.run" ? runName : t(commandLabel(id, context));
    return (
      <button role="menuitem" data-command={id} aria-label={label} key={id} disabled={!commandEnabled(id, context)} onClick={() => { onClose(); runCommand(id, activeContext("menu")); }}>
        <span>{label}</span><span className="menu-shortcut">{commandShortcut(id)}</span>
      </button>
    );
  };
  return <EditorMenuFrame x={x} y={y} label={t("actions.menu")} trigger=".editor-menu-button" onClose={onClose}>
    {editorMenu().map((group, index) => (
      <Fragment key={index}>
        {index > 0 && <hr />}
        {group.map((entry) => entry.kind === "command" ? item(entry.id) : (
          <Submenu key={entry.submenu} label={t(`editorMenu.${entry.submenu}`)} keyboard>
            {entry.items.map(({ id, section }, at) => (
              <Fragment key={id}>
                {section && at > 0 && <hr />}
                {item(id)}
              </Fragment>
            ))}
          </Submenu>
        ))}
      </Fragment>
    ))}
  </EditorMenuFrame>;
}
