// The frame of a modal dialog (ADR-100, point 4; docs/ui-guidelines.md, "Dialogs and
// confirmations"): a header with the title in --text-lg, an optional one-sentence muted
// description and the close button; a body whose groups are divided by a 1px line, never boxed;
// and a footer bar on the quieter surface, with an optional secondary path at the left (a text
// button such as "Save as task…") and Cancel then the action at the right.
//
// The frame only draws. Escape, the focus a dialog gives its safe choice and what each button
// does stay with the dialog: `onKeyDown` is the dialog's own, and the close button does what the
// dialog's Escape does. It comes last in the DOM (drawn at the top right), so the first control
// `modalFocus.ts` focuses and the Tab order of the content are what they were without it.

import { useId } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "./Icons";

export function DialogFrame({
  title,
  description,
  describedBy,
  onClose,
  closeDisabled = false,
  className,
  backdropClassName,
  footer,
  onKeyDown,
  onBackdropClick,
  children,
}: {
  /** The dialog's title, also its accessible name. */
  title: string;
  /** One muted sentence of context under the title. */
  description?: React.ReactNode;
  /** The id of what describes the dialog instead of `description` (a live state in its body). */
  describedBy?: string;
  /** What the close button does: the dialog's safe choice, as its Escape. No button without it. */
  onClose?: () => void;
  /** While the dialog runs, closing it does nothing (as its Escape). */
  closeDisabled?: boolean;
  /** Extra classes of the dialog (its width, its own content's styles). */
  className?: string;
  /** Extra classes of the backdrop (a layer above or below the other dialogs). */
  backdropClassName?: string;
  /** The footer bar: a `DialogFooter`. */
  footer?: React.ReactNode;
  onKeyDown?: React.KeyboardEventHandler<HTMLDivElement>;
  /** What a press on the backdrop outside the dialog does; nothing without it. */
  onBackdropClick?: () => void;
  /** The body. */
  children?: React.ReactNode;
}) {
  const { t } = useTranslation("shell");
  const descriptionId = useId();
  return (
    <div
      className={backdropClassName ? `modal-backdrop ${backdropClassName}` : "modal-backdrop"}
      onMouseDown={onBackdropClick && ((e) => { if (e.target === e.currentTarget) onBackdropClick(); })}
    >
      <div
        className={className ? `modal dialog-frame ${className}` : "modal dialog-frame"}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        aria-describedby={describedBy ?? (description ? descriptionId : undefined)}
        onKeyDown={onKeyDown}
      >
        <header className={onClose ? "dialog-header has-close" : "dialog-header"}>
          <h2>{title}</h2>
          {description && (
            <p className="dialog-description" id={descriptionId}>
              {description}
            </p>
          )}
        </header>
        <div className="dialog-body">{children}</div>
        {footer}
        {onClose && (
          <button type="button" className="ghost dialog-close" aria-label={t("dialogClose")} title={t("dialogClose")} disabled={closeDisabled} onClick={onClose}>
            <Icon name="x" />
          </button>
        )}
      </div>
    </div>
  );
}

/** The footer bar: `secondary` at the left (a text button), the actions at the right in their
 *  order (Cancel first, the action last). The actions keep `.modal-actions`. */
export function DialogFooter({ secondary, children }: { secondary?: React.ReactNode; children?: React.ReactNode }) {
  return (
    <div className="dialog-footer">
      {secondary && <div className="dialog-footer-secondary">{secondary}</div>}
      <div className="modal-actions">{children}</div>
    </div>
  );
}

/** A group of the body: fields that belong together, divided from the next group by a line.
 *  With a `legend` it is a fieldset (its meaning for assistive technology) drawn without a box. */
export function DialogGroup({ legend, className, children }: { legend?: React.ReactNode; className?: string; children?: React.ReactNode }) {
  const classes = className ? `dialog-group ${className}` : "dialog-group";
  if (legend === undefined) return <div className={classes}>{children}</div>;
  return (
    <fieldset className={classes}>
      <legend>{legend}</legend>
      {children}
    </fieldset>
  );
}
