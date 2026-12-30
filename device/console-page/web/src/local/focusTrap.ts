/**
 * Keyboard containment for the page's modal dialogs (`放大`, screenshot lightbox).
 *
 * The dialog marks itself `aria-modal`; this helper makes that true for keyboard users too:
 * Tab and Shift+Tab wrap inside the dialog instead of moving into the dimmed page behind it.
 * It mirrors the local-tools drawer's filter: disabled, hidden, inert and aria-hidden controls
 * are skipped, as is anything the browser computes as not displayed.
 */
const FOCUSABLE_SELECTOR = [
  "a[href]",
  "button",
  "input",
  "select",
  "textarea",
  "summary",
  "[tabindex]"
].join(", ");

export function focusableIn(root: HTMLElement | null): HTMLElement[] {
  if (root === null) return [];
  const view = root.ownerDocument.defaultView;
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter((element) => {
    if (element.tabIndex < 0) return false;
    if (element.matches(":disabled, [hidden], [aria-hidden='true'], input[type='hidden']")) return false;
    if (element.closest("[hidden], [inert], [aria-hidden='true']")) return false;
    if (view !== null) {
      const style = view.getComputedStyle(element);
      if (style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse") return false;
    }
    return true;
  });
}

/** Keep a Tab keydown inside `root`; a no-op for every other key. */
export function trapTabKey(event: KeyboardEvent, root: HTMLElement | null): void {
  if (event.key !== "Tab") return;
  const items = focusableIn(root);
  if (items.length === 0) {
    event.preventDefault();
    root?.focus();
    return;
  }
  const first = items[0]!;
  const last = items[items.length - 1]!;
  const active = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const inside = root !== null && active !== null && root.contains(active);
  if (event.shiftKey) {
    if (!inside || active === first) {
      event.preventDefault();
      last.focus();
    }
  } else if (!inside || active === last) {
    event.preventDefault();
    first.focus();
  }
}
