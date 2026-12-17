/**
 * One connection verdict, drawn by every surface that used to invent its own words.
 *
 * The state and the priority are `connectionVerdict.ts`; this file only renders the answer. A caller
 * passes the layers it actually knows (machine reachability, the stream, the logic module) and gets
 * the worst fact back as a label, one sentence, and an optional Retry.
 *
 * **NOT EVERY RENDERING IS A LIVE REGION.** `live` is opt-in: a page-level status is one polite (or
 * assertive) region, while a chip repeated down a fleet table must not announce on every poll. The
 * label is always text and every level has its own icon, so the state never rests on colour alone.
 */
import { connectionVerdict, type ConnectionInput, type ConnectionLevel } from "./connectionVerdict";

/**
 * One glyph per level, so the shape differs before the colour does.
 * `ok` is a filled dot, `notice` a question, `warn` an exclamation, `bad` a cross.
 */
const ICONS: Record<ConnectionLevel, string> = {
  ok: "●",
  notice: "?",
  warn: "!",
  bad: "×"
};

export function ConnectionState(
  props: ConnectionInput & {
    /** Draw this as a live region. Off by default (see the file comment). */
    live?: boolean;
    /** A short chip: the label is visible, the sentence is its title and its screen-reader text. */
    compact?: boolean;
    /** The first answer is still on its way; exposed as `aria-busy` rather than as a silent gap. */
    busy?: boolean;
    /** A control that asks again; drawn only when the verdict is retryable. */
    onRetry?: () => void;
    retryLabel?: string;
    className?: string;
  }
) {
  const verdict = connectionVerdict(props);
  const region = props.live === true;
  const classes = [
    "connection-state",
    `level-${verdict.level}`,
    props.compact === true ? "is-compact" : "",
    props.className ?? ""
  ]
    .filter((part) => part !== "")
    .join(" ");
  return (
    <span
      className={classes}
      data-connection-subject={verdict.subject}
      data-connection-level={verdict.level}
      title={props.compact === true ? verdict.sentence : undefined}
      role={region ? "status" : undefined}
      aria-live={region ? (verdict.assertive ? "assertive" : "polite") : undefined}
      aria-atomic={region ? true : undefined}
      aria-busy={props.busy === true ? true : undefined}
    >
      <span className="connection-state-icon" aria-hidden="true">
        {ICONS[verdict.level]}
      </span>
      <span className="connection-state-label">{verdict.label}</span>
      {props.compact === true ? (
        <span className="sr-only">{verdict.sentence}</span>
      ) : (
        <span className="connection-state-sentence">{verdict.sentence}</span>
      )}
      {props.compact !== true && props.onRetry !== undefined && verdict.retryable && (
        <button type="button" className="connection-state-retry" onClick={props.onRetry}>
          {props.retryLabel ?? "Retry"}
        </button>
      )}
    </span>
  );
}
