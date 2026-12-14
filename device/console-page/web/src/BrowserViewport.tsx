/**
 * Native-resolution live viewport for the artifacts pane (ui-design §4/§8, backend §3, master §10).
 *
 * There is deliberately NO fps or resolution cap in this renderer: fps, bandwidth and the degraded
 * reason are measurements/flags supplied by the frame channel, and an absent measurement is shown
 * as "not measured". Pixel bytes are never fabricated here — an <img> is rendered only when a
 * caller has turned REAL encoded bytes into an object URL. The frame adapter below is the single
 * seam M1-T1's `/ops/frames` implementation plugs into, so integration can align the wire shape
 * without touching the renderer.
 */
import { EmptyStateKit } from "./EmptyStateKit";
import { opsClock } from "./opsTime";
import { StallHint } from "./StallHint";
import type { OpsFrame } from "./opsTypes";

export type ViewportState =
  | "connecting" | "live" | "stalled" | "polling" | "no-pack" | "not-wired"
  /** The socket dropped and a bounded-backoff retry is pending. */
  | "reconnecting"
  /** The relay refused in a way retrying cannot fix (capability, target, limits). */
  | "failed";

/** Normalised frame shape; `src` is a caller-created object URL from real encoded bytes only. */
export interface ViewportFrame {
  frame_id: string;
  ts: number;
  w: number;
  h: number;
  codec: string;
  gen?: number | string;
  keyframe?: boolean;
  src?: string;
}

export interface ViewportStats {
  /** Measured frames/s. Undefined means not measured, never zero as a stand-in. */
  fps?: number;
  /** Measured encoded bytes/s on the frame channel. */
  bytesPerSecond?: number;
  /** Labelled degradation, e.g. `no-hw-encoder`, `frame-overrun`. */
  degradedReason?: string;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

/** Isolated adapter for the documented `WSS /ops/frames` envelope (backend §3 / master §6). */
export function adaptFrameMessage(message: unknown): ViewportFrame | null {
  if (!isRecord(message)) return null;
  const raw = isRecord(message.frame) ? message.frame : message;
  const ts = typeof raw.ts === "number" ? raw.ts : typeof raw.ts_ms === "number" ? raw.ts_ms : undefined;
  if (typeof raw.frame_id !== "string" || !raw.frame_id || ts === undefined ||
      typeof raw.w !== "number" || typeof raw.h !== "number" || typeof raw.codec !== "string") {
    return null;
  }
  return {
    frame_id: raw.frame_id,
    ts,
    w: raw.w,
    h: raw.h,
    codec: raw.codec,
    gen: typeof raw.gen === "number" || typeof raw.gen === "string" ? raw.gen : undefined,
    keyframe: typeof raw.keyframe === "boolean" ? raw.keyframe : undefined,
    src: typeof raw.src === "string" ? raw.src : undefined
  };
}

/** Project a viewport frame onto the M0 artifact/frame-anchor contract (opsTypes.OpsFrame). */
export function toArtifactFrame(frame: ViewportFrame): OpsFrame {
  return { kind: "viewport", id: frame.frame_id, seq: undefined, ts_ms: frame.ts };
}

/** A frame from an old generation must not paint over the current target (backend §3 `gen`). */
export function isCurrentGeneration(frame: ViewportFrame, expectedGen?: number | string): boolean {
  return expectedGen === undefined || frame.gen === undefined || frame.gen === expectedGen;
}

const VIEWPORT_CSS = `
.m1t2-viewport, .m1t2-viewport * { box-sizing: border-box; }
.m1t2-viewport { min-width: 0; max-width: 100%; overflow: hidden; }
.m1t2-viewport-frame { min-width: 0; max-width: 100%; overflow: hidden; aspect-ratio: 16 / 9;
  display: flex; align-items: center; justify-content: center; background: var(--surface-solid); }
.m1t2-viewport-frame img { display: block; max-width: 100%; max-height: 100%; width: auto; height: auto; object-fit: contain; }
.m1t2-viewport p { min-width: 0; max-width: 100%; overflow-wrap: anywhere; }
.m1t2-stats, .m1t2-degraded { display: flex; flex-wrap: wrap; gap: 0 1ch; margin: 0 0 0.5rem; font-size: 0.75rem; }
.m1t2-degraded { color: var(--ink); }
@media (max-width: 480px) {
  .m1t2-viewport-frame { max-height: 56vh; }
  .m1t2-stats, .m1t2-degraded { font-size: 0.6875rem; }
}
@media (min-width: 1280px) {
  .m1t2-viewport-frame { max-height: 70vh; }
}
`;

export function BrowserViewport({
  state = "connecting",
  frame,
  stats = {},
  lastFrameAtMs,
  pollIntervalMs = 1500,
  stateReason,
  onRefreshFrame,
  onHowToInstall
}: {
  state?: ViewportState;
  frame?: ViewportFrame;
  stats?: ViewportStats;
  lastFrameAtMs?: number;
  pollIntervalMs?: number;
  /** Why the connection is in its current state (a refusal code, a transport reason). */
  stateReason?: string;
  onRefreshFrame?: () => void;
  onHowToInstall?: (key: "E6") => void;
}) {
  const degraded = stats.degradedReason;
  // Deliberately no `ops-artifact-pane` carrier class: app.css hides that at <=480 and swaps in
  // ArtifactSheet. Mount this component in either carrier; both render safely at 390.
  return (
    <section className="ops-artifacts m1t2-viewport" data-viewport-state={state}
      data-state-reason={stateReason ?? ""} data-fps-cap="none" aria-label="Live browser viewport">
      <style data-m1t2-viewport-style>{VIEWPORT_CSS}</style>
      <h2 className="ops-artifacts-heading">Live browser viewport</h2>
      {state === "not-wired" ? (
        <p className="m1t2-not-wired">No live view in this build; the view refreshes on a timer.</p>
      ) : state === "no-pack" ? (
        <EmptyStateKit emptyKey="E6"
          onAction={onHowToInstall ? () => onHowToInstall("E6") : undefined} />
      ) : (
        <>
          <div className="m1t2-viewport-frame" data-frame-id={frame?.frame_id ?? ""}
            data-native-w={frame?.w ?? 0} data-native-h={frame?.h ?? 0}
            data-keyframe={frame?.keyframe === true ? "true" : "false"}>
            {frame?.src ? (
              <img src={frame.src} width={frame.w} height={frame.h} alt={`Frame ${frame.frame_id}`} />
            ) : frame ? (
              <p className="m1t2-frame-meta">frame {frame.w}×{frame.h} · pixels not supplied</p>
            ) : state === "connecting" ? (
              <p className="m1t2-connecting" aria-busy="true">Connecting to this machine…</p>
            ) : state === "reconnecting" ? (
              <p className="m1t2-reconnecting" role="status">
                Reconnecting…{stateReason ? ` (${stateReason})` : ""}
              </p>
            ) : state === "failed" ? (
              <p className="m1t2-failed" role="alert">
                Connection failed{stateReason ? `: ${stateReason}` : ""}
              </p>
            ) : (
              <p className="m1t2-no-frame">No frame captured</p>
            )}
          </div>
          <p className="m1t2-stats" data-fps={stats.fps ?? ""} data-bandwidth-bps={stats.bytesPerSecond ?? ""}>
            <span>fps: {stats.fps === undefined ? "— (not measured)" : `${stats.fps} fps (measured)`}</span>
            <span>{stats.bytesPerSecond === undefined
              ? "bandwidth: — (not measured)"
              : `${(stats.bytesPerSecond / 1_048_576).toFixed(1)} MiB/s (measured)`}</span>
            {stats.fps !== undefined && frame && <span>last frame {opsClock(frame.ts)}</span>}
          </p>
          {degraded && <p className="m1t2-degraded" data-degraded-reason={degraded}>degraded: {degraded}</p>}
          {(state === "stalled" || state === "polling") && (
            <StallHint state={state} lastFrameAtMs={lastFrameAtMs ?? frame?.ts}
              pollIntervalMs={pollIntervalMs} degradedReason={degraded}
              onAction={onRefreshFrame ? () => onRefreshFrame() : undefined} />
          )}
        </>
      )}
    </section>
  );
}
