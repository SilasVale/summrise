/**
 * Pure model for the workbench's 操作显示 (live operation display): which live frame is showing,
 * what the AI is doing right now, and which plan step that belongs to.
 *
 * The display only reuses facts the page already has — the selected task's call view and the
 * observation stream's latest-wins frames. It never invents a frame, a title or a step: no
 * signal means the caller draws an honest placeholder, and a frame from an earlier call is
 * only a fallback the caller must label as the previous step, never as the current step.
 */
import type { AiCallView, AiStepView, AiTask, AiTaskView } from "./localAiModel";
import type { ObserveState, ObservedFrame } from "./observeState";

export type LiveKind = "browser" | "terminal" | "run";

/** The order the expanded view shows its tabs in. */
export const LIVE_KINDS: readonly LiveKind[] = ["browser", "terminal", "run"];

export type LiveSignal = {
  kind: LiveKind;
  /** Set for image frames (the browser's live page). */
  image: { mime: string; data: string } | null;
  /** Set for text/run frames: the bounded tail text. */
  text: string | null;
  truncated: boolean;
  atMs: number | null;
  revision: number;
  tool: string;
  call: string | null;
  /** The session that emitted the frame; used to attribute call-less frames to a running call. */
  sessionId: string | null;
  ended: boolean;
};

export type LiveStep = { n: number; total: number; title: string };

export type LiveFacts = {
  signals: Partial<Record<LiveKind, LiveSignal>>;
  /** Kinds that have a real frame, in tab order. */
  tabs: LiveKind[];
  /** The kind the display follows right now (current call, else the newest frame). */
  primary: LiveKind | null;
  /** The call that is running now, if any. */
  runningCall: AiCallView | null;
  /** The step the running call belongs to, else the task's current step. */
  step: LiveStep | null;
};

function kindOfFrame(frame: ObservedFrame): LiveKind | null {
  const body = frame.frame;
  if (body === null) return null;
  if (body.format === "image") return "browser";
  if (body.format === "run" || frame.kind === "run") return "run";
  if (body.format === "text" || frame.kind === "terminal" || frame.kind === "text") return "terminal";
  return null;
}

function score(frame: { atMs: number | null; revision: number }): number {
  return (frame.atMs ?? -1) * 1000 + frame.revision;
}

/** Latest-wins frame per kind; the newest (by frame time, then revision) wins within a kind. */
export function liveSignals(observation: ObserveState): Partial<Record<LiveKind, LiveSignal>> {
  const signals: Partial<Record<LiveKind, LiveSignal>> = {};
  for (const [sessionId, frame] of Object.entries(observation.frames)) {
    const kind = kindOfFrame(frame);
    if (kind === null) continue;
    const body = frame.frame!;
    const signal: LiveSignal = {
      kind,
      image: kind === "browser" ? { mime: body.mime === "image/jpeg" ? "image/jpeg" : "image/png", data: body.data ?? "" } : null,
      text: kind === "run" ? body.tail ?? body.text ?? "" : kind === "terminal" ? body.text ?? "" : null,
      truncated: body.truncated === true,
      atMs: frame.atMs,
      revision: frame.revision,
      tool: frame.tool,
      call: frame.call,
      sessionId,
      ended: observation.endedSessions[sessionId] !== undefined
    };
    if (kind === "browser" && (signal.image === null || signal.image.data === "")) continue;
    const previous = signals[kind];
    if (previous === undefined || score(signal) >= score(previous)) signals[kind] = signal;
  }
  return signals;
}

/** Which frame kind a call is about, when its window or tool names one. */
export function liveKindOfCall(call: AiCallView | null): LiveKind | null {
  if (call === null) return null;
  if (call.window === "browser") return "browser";
  if (call.window === "terminal") return "terminal";
  if (call.window === "runs") return "run";
  if (call.tool.startsWith("browser.")) return "browser";
  if (call.tool.startsWith("terminal.")) return "terminal";
  if (call.tool === "runs.exec") return "run";
  return null;
}

/**
 * Whether a signal belongs to the call that is running now. A frame that names its call must
 * match that exact trace; a call-less frame matches only by the call's session. A frame from an
 * earlier call in the same session still names that earlier call, so it is not current.
 */
export function liveSignalBelongsToCall(signal: LiveSignal, call: AiCallView | null): boolean {
  if (call === null) return true;
  if (signal.call !== null) return signal.call === call.trace;
  const session = call.call.sessionId;
  return session !== null && signal.sessionId !== null && signal.sessionId === session;
}

/** The running call, if one is in flight now. */
export function liveRunningCall(view: AiTaskView | null): AiCallView | null {
  if (view === null) return null;
  return view.cards.find((call) => call.state === "running") ?? null;
}

function newestKind(signals: Partial<Record<LiveKind, LiveSignal>>): LiveKind | null {
  let best: LiveKind | null = null;
  let bestScore = -Infinity;
  for (const kind of LIVE_KINDS) {
    const signal = signals[kind];
    if (signal === undefined) continue;
    if (score(signal) > bestScore) {
      bestScore = score(signal);
      best = kind;
    }
  }
  return best;
}

/**
 * Follow the running call's own frame when it has one; else the newest frame of any kind that
 * belongs to this call; else the newest real frame (which the caller marks as the previous step).
 */
export function livePrimaryKind(
  signals: Partial<Record<LiveKind, LiveSignal>>,
  runningCall: AiCallView | null
): LiveKind | null {
  if (runningCall !== null) {
    const wanted = liveKindOfCall(runningCall);
    if (wanted !== null) {
      const own = signals[wanted];
      if (own !== undefined && liveSignalBelongsToCall(own, runningCall)) return wanted;
    }
    const matching = LIVE_KINDS.find((kind) => {
      const signal = signals[kind];
      return signal !== undefined && liveSignalBelongsToCall(signal, runningCall);
    });
    if (matching !== undefined) return matching;
    if (wanted !== null && signals[wanted] !== undefined) return wanted;
  }
  return newestKind(signals);
}

/** The one-based step of the running call (or the current step) for plan context. */
export function liveStep(view: AiTaskView | null, runningCall: AiCallView | null): LiveStep | null {
  if (view === null || view.steps.length === 0) return null;
  let step: AiStepView | null = null;
  const planned = runningCall?.call.planStep ?? null;
  if (planned !== null && planned >= 0 && planned < view.steps.length) step = view.steps[planned] ?? null;
  if (step === null) {
    const current = view.currentStep;
    const candidate = current !== null && current >= 0 && current < view.steps.length ? view.steps[current] : null;
    // A failed or finished step is not "what the AI is doing now": only an active/waiting step
    // gives the card plan context when no call is running.
    if (candidate !== null && (candidate.state === "active" || candidate.state === "waiting")) step = candidate;
  }
  if (step === null) return null;
  return { n: step.index + 1, total: view.steps.length, title: step.title };
}

export function liveFacts(task: AiTask | null, view: AiTaskView | null, observation: ObserveState): LiveFacts {
  void task;
  const signals = liveSignals(observation);
  const runningCall = liveRunningCall(view);
  const tabs = LIVE_KINDS.filter((kind) => signals[kind] !== undefined);
  return {
    signals,
    tabs,
    primary: livePrimaryKind(signals, runningCall),
    runningCall,
    step: liveStep(view, runningCall)
  };
}

/** The last `count` lines of a tail, with a flag when earlier lines were left out. */
export function tailLines(text: string, count: number): { shown: string; clipped: boolean } {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const end = lines.length > 0 && lines[lines.length - 1] === "" ? lines.length - 1 : lines.length;
  const body = lines.slice(0, end);
  if (body.length <= count) return { shown: body.join("\n"), clipped: false };
  return { shown: body.slice(-count).join("\n"), clipped: true };
}
