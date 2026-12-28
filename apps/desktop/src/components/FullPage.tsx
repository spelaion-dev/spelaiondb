// The full page archetype (ADR-100, point 5): what the activity bar opens in place of the
// workspace (the MCP page, Tasks). It draws only: a header with the title, one sentence of what
// the page is for (then the link to its page of the guide, when it has one) and the page's state
// at the right when it has one; soft banners; and `--line` panels without shadow, each with a
// 40px header holding its title and at most one action.

import type { ReactNode } from "react";
import type { DocsPageItem } from "../bindings";
import { DocsLink } from "./DocsLink";
import { Icon } from "./Icons";

export function PageHeader({ titleId, title, description, docs, state }: { titleId: string; title: string; description: string; docs?: DocsPageItem; state?: ReactNode }) {
  return (
    <header className="page-header">
      <div className="page-heading">
        <h1 id={titleId}>{title}</h1>
        <p className="page-description">
          {description}
          {docs && <> <DocsLink page={docs} /></>}
        </p>
      </div>
      {state && <div className="page-state">{state}</div>}
    </header>
  );
}

/** A state of the whole page until it is resolved: a risk (`warning`) or a failure (`danger`),
 *  with its icon, its sentence and its action as a text button. */
export function PageBanner({ tone, role, children, action }: { tone: "warning" | "danger"; role: "status" | "alert"; children: ReactNode; action?: { label: string; run(): void } }) {
  return (
    <div className={`page-banner page-banner-${tone}`} role={role}>
      <Icon name="warning" />
      <p className="page-banner-text">{children}</p>
      {action && (
        <button className="ghost page-banner-action" onClick={action.run}>
          {action.label}
        </button>
      )}
    </div>
  );
}

/** A `--line` panel with its header: the title (an `h2`) and at most one action at the right.
 *  `as` keeps a landmark's meaning (an `aside`, a `nav`); its title names it. */
export function PagePanel({
  title,
  titleId,
  action,
  as: Tag = "section",
  className,
  children,
}: {
  title: string;
  titleId: string;
  action?: ReactNode;
  as?: "section" | "aside" | "nav";
  className?: string;
  children: ReactNode;
}) {
  return (
    <Tag className={className ? `page-panel ${className}` : "page-panel"} aria-labelledby={titleId}>
      <div className="page-panel-header">
        <h2 id={titleId}>{title}</h2>
        {action}
      </div>
      {children}
    </Tag>
  );
}
