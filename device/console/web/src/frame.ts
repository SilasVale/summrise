/**
 * M1 integration seam: T1 `WSS /ops/frames` messages -> T2 `BrowserViewport` adapter.
 *
 * Nothing here invents pixels, statistics, receipts or a live state. A frame is accepted only when
 * T2's adapter recognises the wire shape AND `isCurrentGeneration` passes for the target generation
 * (the review finding on e986c2ea was that the guard existed but was never called). An <img> src is
 * created only from real encoded `data` bytes the server actually sent, and only for a codec the
 * browser can decode without a decoder module (jpeg). h264 stays pixel-less rather than faked.
 */
import {
  adaptFrameMessage,
  isCurrentGeneration,
  type ViewportFrame,
  type ViewportState,
  type ViewportStats
} from "./BrowserViewport";

export interface FrameEnvelope {
  hello?: Record<string, unknown>;
  frame?: Record<string, unknown>;
  transport?: string;
  label?: string;
  gap?: { count?: number; from_seq?: number; to_seq?: number; reason?: string };
  degraded?: { reason?: string; transport?: string };
  empty_state?: { code?: string; key?: string; detail?: string };
  redacted?: string[];
}

export function parseFrameEnvelope(raw: unknown): FrameEnvelope | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  return raw as FrameEnvelope;
}

/**
 * The single place T1 frames enter T2. `isCurrentGeneration` is CALLED here: a late frame from an
 * older target generation is dropped before it can paint over the current generation.
 */
export function acceptFrameMessage(raw: unknown, expectedGen?: number | string): ViewportFrame | null {
  const frame = adaptFrameMessage(raw);
  if (!frame) return null;
  if (!isCurrentGeneration(frame, expectedGen)) return null;
  return frame;
}

/** Only real wire bytes become an object URL; a blank/redacted frame never produces an <img>. */
export function objectUrlFromFrameData(frame: ViewportFrame, data: unknown): string | undefined {
  if (typeof data !== "string" || data.length === 0) return undefined;
  if (frame.codec !== "jpeg") return undefined;
  if (typeof atob !== "function" || typeof URL === "undefined" || typeof URL.createObjectURL !== "function") {
    return undefined;
  }
  try {
    const binary = atob(data);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
    if (bytes.length === 0) return undefined;
    return URL.createObjectURL(new Blob([bytes], { type: "image/jpeg" }));
  } catch {
    return undefined;
  }
}

export interface FrameStreamCallbacks {
  onFrame: (frame: ViewportFrame, stats: ViewportStats, state: ViewportState) => void;
  onState: (state: ViewportState) => void;
  onEmptyState: (empty: { code?: string; key?: string; detail?: string }) => void;
  onGap?: (gap: NonNullable<FrameEnvelope["gap"]>) => void;
  onDegraded?: (reason: string) => void;
}

function frameSuffix(target: string): string {
  return `/ops/frames?target=${encodeURIComponent(target)}&mode=live&codec=h264`;
}

/**
 * Open the documented T1 relay. Returns a close function that also revokes its own object URL.
 * With no target or no WebSocket the caller is told "not-wired" — never "live".
 */
export function openFrameStream(
  target: string,
  callbacks: FrameStreamCallbacks,
  origin?: string
): () => void {
  const base = origin ?? (typeof location !== "undefined" ? location.origin : "");
  if (!base || !target || typeof WebSocket === "undefined") {
    callbacks.onState("not-wired");
    return () => { /* nothing was opened */ };
  }
  const url = `${base.replace(/^http/, "ws")}${frameSuffix(target)}`;
  const socket = new WebSocket(url, "ops.frames.v1");
  let currentGen: number | string | undefined;
  let objectUrl: string | undefined;
  let arrivals: { at: number; bytes: number }[] = [];

  callbacks.onState("connecting");
  socket.onmessage = (event: MessageEvent) => {
    let envelope: FrameEnvelope | null;
    try {
      envelope = parseFrameEnvelope(JSON.parse(String(event.data)));
    } catch {
      return; // malformed wire data is ignored, never rendered
    }
    if (!envelope) return;
    if (envelope.empty_state) {
      callbacks.onEmptyState(envelope.empty_state);
      callbacks.onState("no-pack");
      return;
    }
    if (envelope.gap) callbacks.onGap?.(envelope.gap);
    if (envelope.degraded?.reason) callbacks.onDegraded?.(envelope.degraded.reason);

    // T1 message -> T2 adapter, with the generation guard actually enforced at use time.
    const frame = acceptFrameMessage(envelope, currentGen);
    if (!frame) return;
    if (frame.gen !== undefined) currentGen = frame.gen;

    const rawBytes = envelope.frame?.bytes;
    const src = objectUrlFromFrameData(frame, envelope.frame?.data);
    if (src) {
      if (objectUrl && typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
        URL.revokeObjectURL(objectUrl);
      }
      objectUrl = src;
      frame.src = src;
    }

    const now = Date.now();
    arrivals.push({ at: now, bytes: typeof rawBytes === "number" ? rawBytes : 0 });
    arrivals = arrivals.filter((row) => now - row.at <= 2000);
    const span = arrivals.length >= 2 ? (now - arrivals[0].at) / 1000 : 0;
    const stats: ViewportStats = {
      fps: span > 0 ? arrivals.length / span : undefined,
      bytesPerSecond: span > 0 ? arrivals.reduce((sum, row) => sum + row.bytes, 0) / span : undefined,
      degradedReason: envelope.degraded?.reason
    };
    const state: ViewportState = envelope.transport === "poll-1500" ? "polling" : "live";
    callbacks.onFrame(frame, stats, state);
    callbacks.onState(state);
  };
  socket.onerror = () => callbacks.onState("stalled");
  socket.onclose = () => { /* never promote a closed socket to live */ };

  return () => {
    if (objectUrl && typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
      URL.revokeObjectURL(objectUrl);
    }
    socket.close();
  };
}
