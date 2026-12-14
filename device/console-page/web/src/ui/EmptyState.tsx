import type { ReactNode } from "react";

export type EmptyStateProps = {
  /** A hairline mark above the sentence, when the state has one. */
  icon?: ReactNode;
  /** The state's name, when it is worth a heading of its own. */
  title?: ReactNode;
  /** The one sentence saying what is empty and what that costs. */
  sentence: ReactNode;
  /** The one next step, when the page can offer it. */
  action?: ReactNode;
};

/**
 * One empty state: what is empty, what it costs, and the one next step (constitution C10).
 * The atom is the page's `.empty-state` block, so a call site keeps its own action markup.
 */
export function EmptyState({ icon, title, sentence, action }: EmptyStateProps) {
  return (
    <section className="empty-state">
      {icon}
      {title && <h3>{title}</h3>}
      <p className="hint">{sentence}</p>
      {action}
    </section>
  );
}
