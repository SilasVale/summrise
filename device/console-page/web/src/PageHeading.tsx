import type { ReactNode } from "react";

export type PageHeadingProps = {
  title: ReactNode;
  description?: ReactNode;
  kicker?: ReactNode;
  actions?: ReactNode;
  level?: 1 | 2 | 3;
  /** The page skeleton's name for this segment (`header`), when the page declares slots. */
  slot?: string;
  /** Extra class on the `<header>`, for the surface's own hook. */
  className?: string;
  /** Extra class on the action group, for the surface's own hook. */
  actionsClassName?: string;
  /** A status line between the description and the actions (the skeleton's `status` slot). */
  status?: ReactNode;
};

/** A page's title and primary action, independent of its reading or working area. */
export function PageHeading({ title, description, kicker, actions, level = 1, slot, className, actionsClassName, status }: PageHeadingProps) {
  const Heading = level === 1 ? "h1" : level === 2 ? "h2" : "h3";
  return (
    <header className={className ? `page-head ${className}` : "page-head"} data-heading-level={level} data-slot={slot ?? (level === 1 ? "header" : undefined)}>
      <div className="page-heading-copy">
        {kicker && <p className="page-kicker">{kicker}</p>}
        <Heading className="page-title">{title}</Heading>
        {description && <p className="page-description">{description}</p>}
      </div>
      {status}
      {/* A tool heading's actions belong to the content region they sit in: marking them
          `primary` put a second primary after `content` in the skeleton order (Device's
          Files/Runs/Memory tabs). Only the page-level heading owns that slot. */}
      {actions && <div className={actionsClassName ? `page-actions ${actionsClassName}` : "page-actions"} data-slot={level === 1 ? "primary" : undefined}>{actions}</div>}
    </header>
  );
}
