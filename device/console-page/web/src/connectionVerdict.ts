/**
 * The page's one vocabulary for "can this page reach the machine, and is the stream still alive?".
 *
 * The console used to describe the same fact in a dozen voices: a header chip said `Online`, a
 * fleet row said `online · seen 15s ago`, a live badge said `offline`, a note said `The live
 * activity connection is offline`, and the Now band replaced its activity verdict with
 * `Reconnecting`. A reader could not tell which of those meant "the machine is down" and which
 * meant "the console's stream dropped while the machine is fine" — and the reported bug was a page
 * that looked healthy while nothing could arrive.
 *
 * Three independent layers are named here, and a surface combines them with ONE rule: the worst
 * fact wins, and the sentence names the layers that matter together rather than only the worst one.
 *
 * - machine reachability: `online` / `offline` / `unknown` (the fleet read's fact; `unknown` is the
 *   absence of an answer, never a guess at `offline`)
 * - stream: `live` / `reconnecting` / `stalled` / `closed`
 * - logic (the wasm decision module): `ready` / `failed`
 *
 * `stalled` is a stream that has spent longer not-live than the transport's own longest retry delay
 * (`STALLED_AFTER_MS`): the backoff is no longer the reason nothing has arrived. A stream that is
 * merely between attempts is `reconnecting`; one that will not retry by itself is `closed`.
 *
 * This module is pure: it holds the words and the priority, not the rendering. `ConnectionState.tsx`
 * draws a verdict, and a caller that must not be a live region (a badge inside a band that already
 * owns its announcements) can still use the same words.
 */
import { RECONNECT_MAX_MS } from "./reconnect";

/** What the fleet read says about a machine. `unknown` is no answer, not a negative one. */
export type MachineReachability = "online" | "offline" | "unknown";

/** What the connection carrying this surface's updates is doing. */
export type StreamState = "live" | "reconnecting" | "stalled" | "closed";

/** Whether the wasm decision module is loaded. It initializes at boot, so `failed` is a boot fault. */
export type LogicState = "ready" | "failed";

/** Which layer the verdict is about; `none` when every layer is healthy. */
export type ConnectionSubject = "none" | "machine" | "stream" | "logic";

/** How urgent the verdict is. `bad` is the only level a live region may interrupt for. */
export type ConnectionLevel = "ok" | "notice" | "warn" | "bad";

export type ConnectionVerdict = {
  level: ConnectionLevel;
  subject: ConnectionSubject;
  /** A few words, always visible, never replaced by a colour. */
  label: string;
  /** One sentence: what the reader should understand, not a stack of every layer's status. */
  sentence: string;
  /** True when a live region should use `aria-live="assertive"` rather than `polite`. */
  assertive: boolean;
  /** True when asking again can plausibly change the state, so a Retry is honest. */
  retryable: boolean;
};

export type ConnectionInput = {
  machine?: MachineReachability;
  stream?: StreamState;
  logic?: LogicState;
  /**
   * The stream has never been live in this view. `reconnecting` then reads as "opening", not as a
   * pause that never happened.
   */
  streamInitial?: boolean;
  /**
   * What this surface is about when nothing is wrong, so a healthy machine chip and a healthy
   * activity badge can both say the right one word. A problem always outranks it.
   */
  about?: Exclude<ConnectionSubject, "none">;
  /** The source's own one-line fact, appended after the shared sentence. */
  detail?: string;
};

/**
 * How long a retrying stream may go without becoming live before it is `stalled`.
 *
 * The transport's own longest backoff (`RECONNECT_MAX_MS`, `reconnect.ts`), not a new number: past
 * that delay, waiting longer is not what the retry schedule asked for.
 */
export const STALLED_AFTER_MS = RECONNECT_MAX_MS;

type Candidate = {
  subject: Exclude<ConnectionSubject, "none">;
  level: ConnectionLevel;
  severity: number;
  label: string;
  sentence: string;
  retryable: boolean;
};

function machineCandidate(
  machine: MachineReachability,
  stream: StreamState | undefined
): Candidate | null {
  if (machine === "online") return null;
  if (machine === "unknown") {
    return {
      subject: "machine",
      level: "notice",
      severity: 1,
      label: "Reachability unknown",
      sentence: "The console has no recent answer from the fleet; the last known state is shown.",
      retryable: true
    };
  }
  const streamDown = stream !== undefined && stream !== "live";
  return {
    subject: "machine",
    level: "bad",
    severity: 4,
    label: "Offline",
    sentence: streamDown
      ? "The machine is offline, so live updates are paused until it returns."
      : "The console cannot reach this machine; it keeps trying on its own.",
    retryable: false
  };
}

function streamCandidate(stream: StreamState, initial: boolean): Candidate | null {
  switch (stream) {
    case "live":
      return null;
    case "reconnecting":
      return {
        subject: "stream",
        level: "warn",
        severity: 2,
        label: initial ? "Opening live updates" : "Live updates paused, retrying",
        sentence: initial
          ? "The console is opening the stream; nothing has arrived yet."
          : "The console is reconnecting; live updates are paused until it answers.",
        retryable: true
      };
    case "stalled":
      return {
        subject: "stream",
        level: "warn",
        severity: 3,
        label: "Live updates stalled",
        sentence: "No update has arrived for a while; what is shown may be out of date.",
        retryable: true
      };
    case "closed":
      return {
        subject: "stream",
        level: "bad",
        severity: 4,
        label: "Live updates stopped",
        sentence: "The connection closed and will not retry by itself.",
        retryable: true
      };
  }
}

function logicCandidate(logic: LogicState): Candidate | null {
  if (logic === "ready") return null;
  return {
    subject: "logic",
    level: "bad",
    severity: 5,
    label: "Logic failed",
    sentence: "This page's decisions could not be loaded. Reload to try again.",
    retryable: true
  };
}

/**
 * The one verdict for a combination of layers.
 *
 * Worst first. On a tie the machine wins over the stream, because an offline machine is the cause
 * of a stopped stream; a failed logic module outranks both, because a page that cannot decide
 * cannot honestly report anything else.
 */
export function connectionVerdict(input: ConnectionInput): ConnectionVerdict {
  const about = input.about ?? "stream";
  // Considered in this order and replaced only on a strictly worse severity: that is the tie-break.
  const candidates = [
    logicCandidate(input.logic ?? "ready"),
    machineCandidate(input.machine ?? "online", input.stream),
    input.stream !== undefined ? streamCandidate(input.stream, input.streamInitial ?? false) : null
  ].filter((candidate): candidate is Candidate => candidate !== null);
  let worst: Candidate | null = null;
  for (const candidate of candidates) {
    if (worst === null || candidate.severity > worst.severity) worst = candidate;
  }

  const base: ConnectionVerdict =
    worst === null
      ? {
          level: "ok",
          subject: "none",
          label: about === "machine" ? "Online" : about === "logic" ? "Ready" : "Live",
          sentence:
            about === "machine"
              ? "This machine is reachable."
              : about === "logic"
                ? "This page's decisions are loaded."
                : "Live updates are flowing.",
          assertive: false,
          retryable: false
        }
      : {
          level: worst.level,
          subject: worst.subject,
          label: worst.label,
          sentence: worst.sentence,
          assertive: worst.level === "bad",
          retryable: worst.retryable
        };
  const detail = input.detail?.trim();
  return detail ? { ...base, sentence: `${base.sentence} ${detail}` } : base;
}
