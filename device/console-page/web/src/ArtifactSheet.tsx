/**
 * 390 carrier for the same artifact content: a bottom sheet, not a permanent occlusion.
 *
 * The sheet is a dialog only while it is open, and it borrows the console's one dialog
 * implementation instead of inventing a second one: `useTopDialog` gives it the same Escape and
 * aria-modal ownership as Sheet/Modal, `useDialogIsolation` locks the body and inerts the page
 * behind it, and `getSequentialFocusable` drives the same Tab wrap. Opening moves focus to the
 * Close button, Escape and Close both close it, and focus returns to the trigger that opened it.
 */
import { useEffect, useRef, type ReactNode } from "react";
import { ArtifactBody } from "./ArtifactPane";
import { useTopDialog } from "./dialogStack";
import { getSequentialFocusable, useDialogIsolation } from "./Modal";
import type { OpsArtifact } from "./opsTypes";

export function ArtifactSheet({
  artifact,
  open,
  onClose,
  viewport,
  anchor,
  picker
}: {
  artifact?: OpsArtifact;
  open?: boolean;
  onClose?: () => void;
  /** M1 flag-only slots; absent keeps the legacy sheet tree unchanged. */
  viewport?: ReactNode;
  anchor?: ReactNode;
  /** Stage B target picker slot; absent keeps the legacy tree unchanged. */
  picker?: ReactNode;
}) {
  const sheet = useRef<HTMLDivElement>(null);
  const closeButton = useRef<HTMLButtonElement>(null);
  const id = useRef({});
  const openNow = open === true;
  const top = useTopDialog(id.current, openNow);
  const close = useRef(onClose);
  close.current = onClose;
  const topRef = useRef(top);
  topRef.current = top;
  useDialogIsolation(sheet, top, openNow);

  useEffect(() => {
    if (!openNow) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const dialog = sheet.current;
    const items = () => getSequentialFocusable(dialog);
    // The way out is the one control this carrier always has; content controls come after it.
    closeButton.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (!topRef.current) return;
      if (event.key === "Escape") {
        event.preventDefault();
        close.current?.();
        return;
      }
      if (event.key !== "Tab") return;
      const focusable = items();
      if (focusable.length === 0) {
        event.preventDefault();
        dialog?.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (!dialog?.contains(document.activeElement)) {
        event.preventDefault();
        first.focus();
        return;
      }
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
      if (topRef.current && opener?.isConnected) opener.focus();
    };
  }, [openNow]);

  return (
    <div className="ops-artifact-sheet" data-open={open ? "true" : "false"} hidden={!open}>
      <div
        className="ops-sheet-inner"
        role="dialog"
        aria-label="Artifacts"
        aria-modal={top ? "true" : undefined}
        tabIndex={-1}
        ref={sheet}
      >
        <div className="ops-sheet-grip" aria-hidden="true" />
        <button type="button" className="ops-sheet-close" ref={closeButton} onClick={() => onClose?.()}>Close</button>
        {viewport}
        {picker}
        <ArtifactBody artifact={artifact} />
        {anchor}
      </div>
    </div>
  );
}
