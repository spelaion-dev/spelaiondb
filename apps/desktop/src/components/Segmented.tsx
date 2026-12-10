// A choice among a few exclusive options, drawn as the result tabs' segmented control (ADR-099,
// ADR-100 point 4): a track on the quiet surface, the chosen option on --panel lifted by
// --shadow-segment. It is a radio group: only the chosen option is in the Tab order, and the
// arrow keys (Home and End too) move the choice, as native radios do.

import { useRef } from "react";

export function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
  className,
}: {
  /** The group's accessible name ("Format"). */
  label: string;
  value: T;
  options: readonly { value: T; label: string; title?: string }[];
  onChange(value: T): void;
  className?: string;
}) {
  const group = useRef<HTMLDivElement>(null);
  const chosen = options.findIndex((o) => o.value === value);

  function move(to: number) {
    const option = options[(to + options.length) % options.length];
    if (!option) return;
    onChange(option.value);
    // The radio of the new choice takes the focus, as with native radios.
    group.current?.querySelector<HTMLButtonElement>(`[data-value="${CSS.escape(option.value)}"]`)?.focus();
  }

  return (
    <div
      ref={group}
      className={className ? `segment-control ${className}` : "segment-control"}
      role="radiogroup"
      aria-label={label}
      onKeyDown={(e) => {
        const at = chosen < 0 ? 0 : chosen;
        switch (e.key) {
          case "ArrowRight":
          case "ArrowDown":
            e.preventDefault();
            move(at + 1);
            break;
          case "ArrowLeft":
          case "ArrowUp":
            e.preventDefault();
            move(at - 1);
            break;
          case "Home":
            e.preventDefault();
            move(0);
            break;
          case "End":
            e.preventDefault();
            move(options.length - 1);
            break;
        }
      }}
    >
      {options.map((option, i) => {
        const checked = option.value === value;
        return (
          <button
            key={option.value}
            type="button"
            role="radio"
            aria-checked={checked}
            data-value={option.value}
            className={checked ? "segment active" : "segment"}
            tabIndex={checked || (chosen < 0 && i === 0) ? 0 : -1}
            title={option.title}
            onClick={() => onChange(option.value)}
          >
            {option.label}
          </button>
        );
      })}
    </div>
  );
}
