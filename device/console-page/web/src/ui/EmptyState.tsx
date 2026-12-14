import type { ReactNode } from "react";

export type EmptyStateProps = {
  /** A hairline mark above the sentence, when the state has one. */
  icon?: ReactNode;
  /** The state's name, when it is worth a heading of its own. */
  title?: ReactNode;
  /** The one sentence saying what is empty and what that costs. */
  sentence?: ReactNode;
  /** More of the block's body, after the sentence: a second hint paragraph, a filtered list's line. */
  children?: ReactNode;
  /** The one next step, when the page can offer it. */
  action?: ReactNode;
  /** The block sits inside a card, so it takes the shape with no surface of its own. */
  inCard?: boolean;
  /** Extra classes the block's shape carries beyond the atom (`timeline-empty`, ...). */
  className?: string;
  /** The element to draw: a section unless the call site's layout is a div. */
  as?: "section" | "div";
};

/**
 * One empty state: what is empty, what it costs, and the one next step (constitution C10).
 * The atom is the page's `.empty-state` block, so a call site keeps its own action markup.
 */
export function EmptyState({
  icon,
  title,
  sentence,
  children,
  action,
  inCard,
  className,
  as = "section"
}: EmptyStateProps) {
  const Element = as;
  return (
    <Element className={["empty-state", inCard && "in-card", className].filter(Boolean).join(" ")}>
      {icon}
      {title && <h3>{title}</h3>}
      {sentence !== undefined && <p className="hint">{sentence}</p>}
      {children}
      {action}
    </Element>
  );
}
