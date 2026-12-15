/**
 * The loading atom: a reserved SHAPE, not a sentence.
 *
 * A read that is still out must reserve the box its answer will fill, or the page jumps when the
 * answer lands (CLS) and the reader is shown an empty state that is not a fact yet. The atom is
 * one live region (`role="status"`, `aria-busy`) whose accessible name is the read's own label in
 * visually hidden text, around grey shapes that stand for content without pretending to be it:
 * no text, no counts, no rows that look like records.
 *
 * Sizes are fixed by the shape itself (rows at the list's rhythm, a block at the caller's height,
 * text lines at the line height), so the skeleton and the answer occupy the same box.
 *
 * Motion: the bars' light pulse is drawn only under `prefers-reduced-motion: no-preference`
 * (app.css), so a reader who asked for reduced motion gets a still skeleton.
 */
import { useId, type ReactNode } from "react";

type SkeletonProps = {
  /** What is being read, in the page's own words. Announced by the status region. */
  label?: string;
  /** Layout class of the slot this skeleton stands in (the list keeps its own width rules). */
  className?: string;
  children?: ReactNode;
};

function SkeletonRoot({ label = "Loading…", className, children }: SkeletonProps) {
  // The hidden label is the region's NAME, not a second copy of it: aria-labelledby reads the one
  // text node, so a screen reader hears the sentence once and the region keeps its name.
  const labelId = useId();
  return (
    <div
      className={className === undefined ? "skeleton-list" : `skeleton-list ${className}`}
      role="status"
      aria-busy="true"
      aria-labelledby={labelId}
    >
      <span id={labelId} className="sr-only">
        {label}
      </span>
      {children}
    </div>
  );
}

/** One list row: a name bar over a facts bar, at the card's inset. */
function SkeletonRow() {
  return (
    <div className="skeleton-row" aria-hidden="true">
      <span className="skeleton skeleton-name" />
      <span className="skeleton skeleton-line" />
    </div>
  );
}

/** A paragraph's worth of lines; the widths vary by position so it reads as text, not a table. */
function SkeletonText({ lines = 1 }: { lines?: number }) {
  return (
    <div className="skeleton-text" aria-hidden="true">
      {Array.from({ length: Math.max(1, lines) }, (_, line) => (
        <span className="skeleton skeleton-line" key={line} />
      ))}
    </div>
  );
}

/** A fixed-height area for a shape that is not a row: a viewer, a chart, a record card. */
function SkeletonBlock({ height = 48 }: { height?: number }) {
  return <span className="skeleton skeleton-block" style={{ height }} aria-hidden="true" />;
}

/**
 * `Skeleton` is the region; `Skeleton.Row`, `Skeleton.Text` and `Skeleton.Block` are its shapes.
 * One region per slot, never one per shape: three rows are one read, not three announcements.
 *
 *   <Skeleton label="Reading the machine list">
 *     <Skeleton.Row /><Skeleton.Row /><Skeleton.Row />
 *   </Skeleton>
 */
export const Skeleton = Object.assign(SkeletonRoot, {
  Row: SkeletonRow,
  Text: SkeletonText,
  Block: SkeletonBlock
});
