/**
 * Pure observation-stream state (design/page.md §3.4; operator.md §4): latest-wins frames per
 * session, bounded text (80 lines / 16 KiB), validated image frames (jpeg/png, ≤ max bytes),
 * session-end and end states, lag counts. No React, no DOM, no timers — the hook in
 * `useTaskObserve.ts` owns the one EventSource and feeds these reducers.
 *
 * Read-only by construction: the state carries text and validated image/data facts only, never
 * input handlers or controls. Frames are never persisted or replayed; a reconnect starts from a
 * fresh `observe.ready`.
 */
import type {
  ObserveApproval,
  ObserveEnd,
  ObserveFrame,
  ObserveFrameBody,
  ObserveLagged,
  ObserveReady,
  ObserveSession,
  ObserveSessionEnd
} from "./observeApi";

export const OBSERVE_TEXT_MAX_LINES = 80;
export const OBSERVE_TEXT_MAX_BYTES = 16_384;
export const OBSERVE_IMAGE_MAX_BYTES = 512 * 1024;

export type ObserveFrameProblem = "too_large" | "malformed" | null;

export type ObservedFrame = {
  sessionId: string;
  kind: string;
  tool: string;
  call: string | null;
  state: string;
  seq: number;
  atMs: number | null;
  /**
   * The earliest `atMs` observed for this session: the first frame's time, kept through
   * latest-wins updates (a first frame without a timestamp is filled by the first timed frame).
   * Used for "first line output" latency; null when no frame carried a timestamp.
   */
  firstAtMs?: number | null;
  /** The normalized frame body; null when the frame was rejected (see `problem`). */
  frame: ObserveFrameBody | null;
  problem: ObserveFrameProblem;
  /** Monotonic arrival counter for this session (latest-wins). */
  revision: number;
};

export type ObserveState = {
  phase: "idle" | "connecting" | "reconnecting" | "live" | "ended" | "unavailable";
  ready: ObserveReady | null;
  frames: Record<string, ObservedFrame>;
  /** Sessions that ended via `observe.session_end`: session_id → reason. */
  endedSessions: Record<string, string>;
  endedReason: string | null;
  lagged: number;
  error: string | null;
  attempt: number;
  /** Last time any frame arrived (ms), for the honest `更新于 HH:MM:SS` line. */
  updatedAtMs: number | null;
  approver?: ObserveApproval | null;
};

export function emptyObserveState(): ObserveState {
  return {
    phase: "idle",
    ready: null,
    frames: {},
    endedSessions: {},
    endedReason: null,
    lagged: 0,
    error: null,
    attempt: 0,
    updatedAtMs: null,
    approver: null
  };
}

export function observeConnectingState(): ObserveState {
  return { ...emptyObserveState(), phase: "connecting" };
}

export function observeApplyReady(state: ObserveState, ready: ObserveReady): ObserveState {
  return {
    ...state,
    phase: "live",
    ready,
    error: null,
    endedReason: null,
    lagged: state.lagged,
    attempt: 0
  };
}

/** Clamp displayed text: at most `maxLines` lines and `maxBytes` bytes (char-boundary safe). */
export function clampObserveText(text: string, maxLines = OBSERVE_TEXT_MAX_LINES, maxBytes = OBSERVE_TEXT_MAX_BYTES): { text: string; truncated: boolean } {
  const lines = text.split(/\r?\n/);
  let out = lines.slice(0, maxLines).join("\n");
  let truncated = lines.length > maxLines;
  if (out.length > maxBytes) {
    out = out.slice(0, maxBytes);
    truncated = true;
  }
  if (truncated) out = out.replace(/\s+$/, "") + "\n…";
  return { text: out, truncated };
}

const BASE64_RE = /^[A-Za-z0-9+/]+={0,2}$/;

/**
 * Validate and normalize one frame body. Image frames must be jpeg/png base64 within the cap;
 * text/run frames are clamped to 80 lines / 16 KiB. Never throws.
 */
export function normalizeObserveFrame(
  frame: ObserveFrame,
  maxBytes = OBSERVE_IMAGE_MAX_BYTES
): { body: ObserveFrameBody | null; problem: ObserveFrameProblem } {
  const body = frame.frame;
  if (body === null) return { body: null, problem: "malformed" };
  if (body.format === "image" || frame.kind === "browser") {
    if (body.format !== "image") return { body: null, problem: "malformed" };
    const mime = (body.mime ?? "").toLowerCase();
    const data = body.data ?? "";
    if ((mime !== "image/jpeg" && mime !== "image/png") || data === "" || !BASE64_RE.test(data)) {
      return { body: null, problem: "malformed" };
    }
    const size = Math.floor((data.length * 3) / 4);
    const cap = typeof maxBytes === "number" && maxBytes > 0 ? maxBytes : OBSERVE_IMAGE_MAX_BYTES;
    if (size > cap || (typeof body.bytes === "number" && body.bytes > cap)) {
      return { body: null, problem: "too_large" };
    }
    return { body: { format: "image", mime, data, bytes: size, width: body.width, height: body.height, stream: body.stream }, problem: null };
  }
  // text / run / unknown text-like frames
  const raw = body.text ?? body.tail ?? "";
  const clamped = clampObserveText(raw);
  const format = body.format === "run" ? "run" : "text";
  return {
    body: {
      format,
      text: format === "text" ? clamped.text : undefined,
      tail: format === "run" ? clamped.text : undefined,
      runId: body.runId,
      runState: body.runState,
      lines: clamped.text === "" ? 0 : clamped.text.split(/\r?\n/).length,
      bytes: clamped.text.length,
      truncated: clamped.truncated || body.truncated === true
    },
    problem: null
  };
}

/** Apply one `observe.frame`: latest-wins per session; never queues or replays. */
export function observeApplyFrame(state: ObserveState, frame: ObserveFrame, nowMs: number, maxBytes = OBSERVE_IMAGE_MAX_BYTES): ObserveState {
  if (state.phase === "ended" || state.phase === "idle") return state;
  const { body, problem } = normalizeObserveFrame(frame, maxBytes);
  const previous = state.frames[frame.sessionId];
  // The session's first observed frame time survives latest-wins updates: once set, later frames
  // only move `atMs`. A first frame with no timestamp lets the first timed frame fill it in.
  const firstAtMs = previous?.firstAtMs ?? previous?.atMs ?? frame.atMs ?? null;
  const observed: ObservedFrame = {
    sessionId: frame.sessionId,
    kind: frame.kind,
    tool: frame.tool,
    call: frame.call,
    state: frame.state,
    seq: frame.seq,
    atMs: frame.atMs,
    firstAtMs,
    frame: body,
    problem,
    revision: (previous?.revision ?? 0) + 1
  };
  return {
    ...state,
    frames: { ...state.frames, [frame.sessionId]: observed },
    updatedAtMs: frame.atMs ?? nowMs
  };
}

export function observeApplySessionEnd(state: ObserveState, end: ObserveSessionEnd): ObserveState {
  const endedSessions = { ...state.endedSessions, [end.sessionId]: end.reason || "closed" };
  return { ...state, endedSessions };
}

export function observeApplyLagged(state: ObserveState, lagged: ObserveLagged): ObserveState {
  return { ...state, lagged: state.lagged + Math.max(0, lagged.dropped) };
}

export function observeApplyEnd(state: ObserveState, end: ObserveEnd): ObserveState {
  return { ...state, phase: "ended", endedReason: end.reason || "unknown" };
}

export function observeApplyError(state: ObserveState, attempt: number): ObserveState {
  return { ...state, phase: state.ready === null ? "reconnecting" : "live", error: "disconnected", attempt };
}

export function observeApplyReconnect(state: ObserveState, attempt: number): ObserveState {
  return { ...state, phase: "reconnecting", attempt, error: "disconnected" };
}

export function observeApplyApproval(state: ObserveState, approval: ObserveApproval): ObserveState {
  return { ...state, approver: approval };
}

// ── Selectors (pure; used by the D stage) ────────────────────────────────────────────────────

export function observeSessionKind(ready: ObserveReady | null, sessionId: string): string {
  if (ready === null) return "";
  return ready.sessions.find((session) => session.sessionId === sessionId)?.kind ?? "";
}

/** Sessions of a kind in ready order (terminal / browser / run). */
export function observeSessions(ready: ObserveReady | null, kind: "terminal" | "browser" | "run"): ObserveSession[] {
  if (ready === null) return [];
  return ready.sessions.filter((session) => {
    if (session.kind === kind) return true;
    if (kind === "browser" && session.kind === "browser_session") return true;
    return false;
  });
}

/** Latest observed frame for a session, if any. */
export function observeFrameFor(state: ObserveState, sessionId: string): ObservedFrame | null {
  return state.frames[sessionId] ?? null;
}

/** Latest frame among sessions of a kind (newest arrival/revision wins). */
export function observeLatestForKind(state: ObserveState, kind: "terminal" | "browser" | "run"): { sessionId: string; observed: ObservedFrame } | null {
  let best: { sessionId: string; observed: ObservedFrame } | null = null;
  for (const [sessionId, observed] of Object.entries(state.frames)) {
    const sessionKind = observeSessionKind(state.ready, sessionId) || observed.kind;
    const match =
      sessionKind === kind ||
      (kind === "browser" && (sessionKind === "browser_session" || observed.kind === "browser")) ||
      (kind === "run" && observed.kind === "run") ||
      (kind === "terminal" && observed.kind === "terminal");
    if (!match) continue;
    if (best === null || observed.revision >= best.observed.revision) best = { sessionId, observed };
  }
  return best;
}

/** The terminal displayed in the single Terminal window: first terminal session of the task
 * (ready order), else any session that has a terminal frame. */
export function observePrimaryTerminal(state: ObserveState): { sessionId: string; ordinal: number; session: ObserveSession | null; observed: ObservedFrame | null; ended: string | null } | null {
  const terminals = observeSessions(state.ready, "terminal");
  if (terminals.length > 0) {
    const session = terminals[0]!;
    return {
      sessionId: session.sessionId,
      ordinal: 1,
      session,
      observed: state.frames[session.sessionId] ?? null,
      ended: state.endedSessions[session.sessionId] ?? null
    };
  }
  for (const [sessionId, observed] of Object.entries(state.frames)) {
    if (observed.kind !== "terminal" && observed.kind !== "text") continue;
    return { sessionId, ordinal: 1, session: null, observed, ended: state.endedSessions[sessionId] ?? null };
  }
  return null;
}

/** The browser session shown in the Browser window: first browser session (or one with a frame). */
export function observePrimaryBrowser(state: ObserveState): { sessionId: string; session: ObserveSession | null; observed: ObservedFrame | null; ended: string | null } | null {
  const browsers = observeSessions(state.ready, "browser");
  if (browsers.length > 0) {
    const session = browsers[0]!;
    // Prefer a browser session that already has a frame if several exist.
    const withFrame = browsers.find((entry) => state.frames[entry.sessionId] !== undefined) ?? session;
    return {
      sessionId: withFrame.sessionId,
      session: withFrame,
      observed: state.frames[withFrame.sessionId] ?? null,
      ended: state.endedSessions[withFrame.sessionId] ?? null
    };
  }
  for (const [sessionId, observed] of Object.entries(state.frames)) {
    if (observed.kind !== "browser" && observed.kind !== "image") continue;
    return { sessionId, session: null, observed, ended: state.endedSessions[sessionId] ?? null };
  }
  return null;
}

export function observeNeedsNow(phase: ObserveState["phase"]): boolean {
  return phase === "live" || phase === "reconnecting" || phase === "connecting";
}
