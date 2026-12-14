import type { ReactNode } from "react";

export type PageHeadingProps = {
  title: ReactNode;
  description?: ReactNode;
  kicker?: ReactNode;
  actions?: ReactNode;
  level?: 1 | 2 | 3;
  /** The page skeleton's name for this segment (`header`), when the page declares slots. */
  slot?: string;
};

/** A page's title and primary action, independent of its reading or working area. */
export function PageHeading({ title, description, kicker, actions, level = 1, slot }: PageHeadingProps) {
  const Heading = level === 1 ? "h1" : level === 2 ? "h2" : "h3";
  return (
    <header className="page-head" data-heading-level={level} data-slot={slot ?? (level === 1 ? "header" : undefined)}>
      <div className="page-heading-copy">
        {kicker && <p className="page-kicker">{kicker}</p>}
        <Heading className="page-title">{title}</Heading>
        {description && <p className="page-description">{description}</p>}
      </div>
      {actions && <div className="page-actions" data-slot="primary">{actions}</div>}
    </header>
  );
}
