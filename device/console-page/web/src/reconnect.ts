/**
 * The frame stream's retry schedule, as numbers alone.
 *
 * They live here rather than in `frame.ts` because `frame.ts` imports the viewport, and the
 * viewport now draws the shared connection verdict: a module that only needs the timing (the
 * connection vocabulary's stall threshold) must not pull the stream and its viewport into the
 * import graph, which would close a cycle and leave the constant undefined at evaluation time.
 * `frame.ts` re-exports all three, so every existing importer keeps its path.
 */

export const RECONNECT_BASE_MS = 500;
export const RECONNECT_MAX_MS = 8000;
/** Fraction of the delay added as jitter, so many viewers cannot retry in lockstep. */
export const RECONNECT_JITTER = 0.2;
