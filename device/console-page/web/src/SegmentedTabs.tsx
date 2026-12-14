import { useRef, type KeyboardEvent, type ReactNode } from "react";

/**
 * The console's one segmented control.
 *
 * Visual contract (S5, PR3): a recessed track; the selected option is a white
 * pill with a 1px ink border. Both the tab and the filter shapes share this
 * component, this geometry and this keyboard behaviour — only the ARIA role
 * changes, because "which view am I in" is a tab and "which rows do I keep" is
 * a toggle. Keeping the visuals in one place is the point of the unification.
 *
 * - variant="tabs"   -> role=tablist / role=tab / aria-selected (view switches)
 * - variant="filter" -> role=group  / button / aria-pressed  (filters, Live/Pause)
 *
 * Roving tabindex: exactly one option is in the Tab order; ArrowLeft/ArrowRight
 * and Home/End move focus AND activate, matching the pre-existing Connect tabs.
 */
export type Segment<T extends string> = {
  value: T;
  label: ReactNode;
  /** Tabpanel wiring; preserved from the previous hand-rolled tab implementations. */
  id?: string;
  controls?: string;
  title?: string;
  disabled?: boolean;
  /** Independent toggle filters: two options may be pressed at once. */
  pressed?: boolean;
  describedBy?: string;
  /** Keep a component's legacy class (e.g. `is-old`) on its option button. */
  className?: string;
};

export function SegmentedTabs<T extends string>({
  label,
  segments,
  value,
  onChange,
  variant = "tabs",
  className,
  buttonClassName,
}: {
  label: string;
  segments: readonly Segment<T>[];
  value: T;
  onChange: (next: T) => void;
  variant?: "tabs" | "filter";
  className?: string;
  /** Shared class on every option, so existing `.chip` selectors keep naming the control. */
  buttonClassName?: string;
}) {
  const track = useRef<HTMLDivElement>(null);
  const isTabs = variant === "tabs";
  // A filter's value and its segment values need not be the same key: the Activity machine filter
  // holds what the record wrote while its chips hold resolved fleet ids. When no enabled segment
  // matches, park the one Tab stop on the first enabled option rather than making the whole control
  // unreachable from the keyboard (a11y audit P1).
  const tabStop =
    segments.find((segment) => segment.value === value && !segment.disabled)?.value ??
    segments.find((segment) => !segment.disabled)?.value;

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
    const buttons = Array.from(
      track.current?.querySelectorAll<HTMLButtonElement>("button:not([disabled])") ?? [],
    );
    const current = buttons.indexOf(event.target as HTMLButtonElement);
    if (current < 0) return;
    const next = event.key === "Home" ? 0
      : event.key === "End" ? buttons.length - 1
      : (current + (event.key === "ArrowRight" ? 1 : -1) + buttons.length) % buttons.length;
    event.preventDefault();
    buttons[next].focus();
    // With a single enabled option (or a disabled neighbour) there is nowhere to
    // move: focus it, but do not fire a change the operator did not ask for.
    if (buttons[next] !== buttons[current]) buttons[next].click();
  };

  return (
    <div
      ref={track}
      className={className ? `seg ${className}` : "seg"}
      role={isTabs ? "tablist" : "group"}
      aria-label={label}
      onKeyDown={onKeyDown}
    >
      {segments.map((segment) => {
        const current = segment.value === value;
        const selected = segment.pressed ?? current;
        const classes = [selected ? "seg-on" : null, buttonClassName, segment.className].filter(Boolean);
        return (
          <button
            key={segment.value}
            type="button"
            role={isTabs ? "tab" : undefined}
            id={segment.id}
            aria-controls={segment.controls}
            aria-describedby={segment.describedBy}
            aria-selected={isTabs ? selected : undefined}
            aria-pressed={isTabs ? undefined : selected}
            tabIndex={segment.value === tabStop ? 0 : -1}
            title={segment.title}
            disabled={segment.disabled}
            className={classes.length ? classes.join(" ") : undefined}
            onClick={() => onChange(segment.value)}
          >
            {segment.label}
          </button>
        );
      })}
    </div>
  );
}
