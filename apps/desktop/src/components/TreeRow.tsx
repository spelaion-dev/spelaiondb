// A row of the explorer's tree (SDB-731): the keys every row has, whatever it shows. Enter and
// Space open and close it, or open what it is when it holds nothing; Right and Left open and
// close it before they move (`treeKeys.ts`); Ctrl+Enter does what a double click does. Its other
// keys (F2, Delete, Ctrl+C…) come in `onKeyDown`, which goes first.

import { createContext, useContext, type HTMLAttributes, type KeyboardEvent, type ReactNode, type Ref } from "react";

/** How deep a row is, from 1. */
const TreeLevel = createContext(1);

/** What a row holds, one level deeper. */
export function TreeChildren({ className = "children", hidden, children }: { className?: string; hidden?: boolean; children: ReactNode }) {
  const level = useContext(TreeLevel);
  return (
    <div className={className} role="group" hidden={hidden}>
      <TreeLevel.Provider value={level + 1}>{children}</TreeLevel.Provider>
    </div>
  );
}

export function TreeRow({ name, className, expanded, chosen, onToggle, onOpen, onChoose, onKeyDown, children, ...row }: Omit<HTMLAttributes<HTMLDivElement>, "role" | "tabIndex" | "onToggle"> & {
  ref?: Ref<HTMLDivElement>;
  /** Its accessible name; `aria-description` and the title say the rest. */
  name: string;
  /** Whether it shows what it holds; absent when it holds nothing. */
  expanded?: boolean;
  /** Whether it is one of the rows chosen with Ctrl+click; absent when it cannot be. */
  chosen?: boolean;
  /** Opens and closes it; absent while something else keeps it open (the quick filter). */
  onToggle?: () => void;
  /** What a double click does. */
  onOpen?: () => void;
  /** What Ctrl+click does. */
  onChoose?: () => void;
  "data-row"?: string;
}) {
  const level = useContext(TreeLevel);
  /** What a key does on this row; undefined for the keys that are not its own. */
  const action = (e: KeyboardEvent): (() => void) | undefined => {
    const ctrl = e.ctrlKey || e.metaKey;
    switch (e.key) {
      case "Enter":
        return ctrl ? onOpen : (onToggle ?? onOpen);
      case " ":
        return ctrl ? onChoose : (onToggle ?? (() => {}));
      case "ArrowRight":
        return !ctrl && expanded === false ? onToggle : undefined;
      case "ArrowLeft":
        return !ctrl && expanded === true ? onToggle : undefined;
      default:
        return undefined;
    }
  };
  return (
    <div
      {...row}
      className={["row", onToggle || onOpen ? "opens" : "", className ?? ""].filter(Boolean).join(" ")}
      role="treeitem"
      // The tree gives one row its Tab stop (`useTreeKeys`).
      tabIndex={-1}
      aria-label={name}
      aria-level={level}
      aria-expanded={expanded}
      aria-selected={chosen}
      onKeyDown={(e) => {
        onKeyDown?.(e);
        if (e.defaultPrevented || e.altKey || e.shiftKey || e.target !== e.currentTarget) return;
        const act = action(e);
        if (!act) return;
        e.preventDefault();
        e.stopPropagation();
        act();
      }}
    >
      {children}
    </div>
  );
}
