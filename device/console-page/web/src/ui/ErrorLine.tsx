import type { ReactNode } from "react";
import { useTr } from "../local/locale";

export type ErrorLineProps = {
  children: ReactNode;
  /**
   * The machine's raw evidence sentence. It stays the paragraph's `title` and is also shown in a
   * visible, collapsible "machine's answer" block, so the real cause is reachable by touch,
   * keyboard and screen readers — never hover-only. When the visible sentence already quotes the
   * same answer, the block is omitted rather than repeating it.
   */
  title?: string;
};

/** The paragraph's text, flattened, so a quoted machine answer is not shown twice. */
function plainText(node: ReactNode): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(plainText).join("");
  if (node !== null && typeof node === "object" && "props" in node) {
    return plainText((node as { props?: { children?: ReactNode } }).props?.children);
  }
  return "";
}

/**
 * One refusal, said once: the page's `.error` line, announced assertively.
 * The atom is a paragraph, so a call site keeps whatever it puts inside it (a sentence, a code,
 * a machine's own name) and any next step stays a sibling control, not a child. A machine's raw
 * answer is rendered visibly under the line in a disclosure, not left in a tooltip.
 */
export function ErrorLine({ children, title }: ErrorLineProps) {
  const tr = useTr();
  const detail = title?.trim() ?? "";
  const quoted = detail !== "" && plainText(children).includes(detail);
  return (
    <>
      <p className="error" role="alert" title={detail === "" ? undefined : detail}>
        {children}
      </p>
      {detail !== "" && !quoted && (
        <details className="error-answer" data-lf-error-answer="true">
          <summary>{tr("机器的原始应答", "The machine's answer")}</summary>
          <p>{detail}</p>
        </details>
      )}
    </>
  );
}
