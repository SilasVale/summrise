import type { ReactNode } from "react";

export type PageHeadingProps = {
  title: ReactNode;
  description?: ReactNode;
  kicker?: ReactNode;
  actions?: ReactNode;
  level?: 1 | 2;
  /** Extra class on the `<header>`, for the surface's own hook. */
  className?: string;
  /** Extra class on the action group, for the surface's own hook. */
  actionsClassName?: string;
};

/** A page's title and primary action, independent of its reading or working area. */
export function PageHeading({ title, description, kicker, actions, level = 1, className, actionsClassName }: PageHeadingProps) {
  const Heading = level === 1 ? "h1" : "h2";
  return (
    <header className={className ? `page-head ${className}` : "page-head"} data-heading-level={level}>
      <div className="page-heading-copy">
        {kicker && <p className="page-kicker">{kicker}</p>}
        <Heading className="page-title">{title}</Heading>
        {description && <p className="page-description">{description}</p>}
      </div>
      {actions && <div className={actionsClassName ? `page-actions ${actionsClassName}` : "page-actions"}>{actions}</div>}
    </header>
  );
}
