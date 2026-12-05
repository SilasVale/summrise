import { useEffect, useRef, useState, type ReactNode } from "react";

/**
 * The console's one row-actions disclosure.
 *
 * The fleet table and the process table each used to draw their own `<details class="row-menu">`:
 * one labelled "More actions for <machine>", one "Actions for PID <n> (name)", and neither said
 * whether it was open. Both now use this component, so every row has exactly ONE action entry, the
 * opener carries an explicit `aria-expanded` that matches the panel, and the panel closes on an
 * outside press or Escape the same way in both contexts.
 */
export function RowMenu({
  label,
  title,
  className = "",
  children
}: {
  /** The accessible name of the single opener; names the object it acts on. */
  label: string;
  title?: string;
  className?: string;
  /** Each action appears here exactly once. */
  children: ReactNode;
}) {
  const ref = useRef<HTMLDetailsElement>(null);
  const [open, setOpen] = useState(false);

  // `<details>` does not close itself when the operator clicks elsewhere. Both callers used to
  // implement that separately; this is the one implementation.
  useEffect(() => {
    const onDown = (event: MouseEvent) => {
      if (ref.current && !ref.current.contains(event.target as Node) && ref.current.open) {
        ref.current.open = false;
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, []);

  return (
    <details
      className={`row-menu ${className}`.trim()}
      ref={ref}
      onToggle={(event) => setOpen(event.currentTarget.open)}
      onKeyDown={(event) => {
        if (event.key === "Escape" && ref.current?.open) {
          ref.current.open = false;
          setOpen(false);
          ref.current.querySelector<HTMLElement>("summary")?.focus();
        }
      }}
    >
      <summary
        aria-expanded={open}
        aria-label={label}
        title={title ?? label}
        // jsdom toggles `<details>` without firing `toggle`; the click keeps the mirrored state
        // honest in both the test DOM and the browser (where `onToggle` confirms the real state).
        onClick={() => setOpen((wasOpen) => !wasOpen)}
      >⋯</summary>
      <div className="row-menu-pop">{children}</div>
    </details>
  );
}
