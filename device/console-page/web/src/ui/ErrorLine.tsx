import type { ReactNode } from "react";

export type ErrorLineProps = {
  children: ReactNode;
  /** The raw evidence sentence, kept as a tooltip rather than the visible line. */
  title?: string;
};

/**
 * One refusal, said once: the page's `.error` line, announced assertively.
 * The atom is a paragraph, so a call site keeps whatever it puts inside it (a sentence, a code,
 * a machine's own name) and any next step stays a sibling control, not a child.
 */
export function ErrorLine({ children, title }: ErrorLineProps) {
  return (
    <p className="error" role="alert" title={title}>
      {children}
    </p>
  );
}
