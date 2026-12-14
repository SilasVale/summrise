import type { ReactNode } from "react";

export type NoticeTone = "info" | "warn" | "error";

export type NoticeProps = {
  /**
   * How loudly the news is announced. The stylesheet has one notice shell (the warn palette), so
   * the tone decides the live-region role only: error is assertive, info and warn are polite.
   */
  tone?: NoticeTone;
  children: ReactNode;
  /** At most one next step. */
  action?: ReactNode;
  /** The raw evidence sentence, kept as a tooltip rather than the visible line. */
  title?: string;
};

/** One line of news with at most one next step. */
export function Notice({ tone = "info", children, action, title }: NoticeProps) {
  return (
    <div className="notice" role={tone === "error" ? "alert" : "status"} title={title}>
      <span>{children}</span>
      {action}
    </div>
  );
}
