// A context menu opened on an object (an explorer row, a table in the ER diagram): where it was
// opened when it fits, otherwise moved up or left to stay inside the window (SDB-246, SDB-255).
// Its keys are those of every menu (`menuKeys.ts`, SDB-732).
import { useRef, type ReactNode } from "react";
import { useMenuKeys } from "../menuKeys";
import { useMenuInWindow } from "../menuPlacement";

export function ObjectMenu({ at, className, label, onClose, children }: { at: { x: number; y: number }; className?: string; label?: string; onClose(): void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  useMenuInWindow(ref, at.x, at.y);
  const keys = useMenuKeys(ref, onClose);
  return (
    <div ref={ref} className={className ? `grid-menu object-menu ${className}` : "grid-menu object-menu"} role="menu" aria-label={label} style={{ position: "fixed", left: at.x, top: at.y }} {...keys}>
      {children}
    </div>
  );
}

/** The menu of a button, drawn beside it by its own styles. */
export function ButtonMenu({ className, label, onClose, children }: { className: string; label: string; onClose(): void; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const keys = useMenuKeys(ref, onClose);
  return (
    <div ref={ref} className={`grid-menu object-menu ${className}`} role="menu" aria-label={label} {...keys}>
      {children}
    </div>
  );
}
