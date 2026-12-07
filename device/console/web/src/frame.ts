/**
 * M1 integration seam: T1 `WSS /ops/frames` messages -> T2 `BrowserViewport` adapter.
 *
 * Nothing here invents pixels, statistics, receipts or a live state. A frame is accepted only when
 * T2's adapter recognises the wire shape AND `isCurrentGeneration` passes for the target generation
 * (the review finding on e986c2ea was that the guard existed but was never called). An <img> src is
 * created only from real encoded `data` bytes the server actually sent, and only for a codec the
 * browser can decode without a decoder module (jpeg). h264 stays pixel-less rather than faked.
 *
 * The stream is also the connection state machine: a dropped socket is retried with bounded
 * exponential backoff (only while the caller keeps it enabled), a server refusal is surfaced with
 * its reason instead of silently keeping a stale "live" label, and the target list / target switch
 * ride the same socket (`ops.frames.v1` additions, live viewport Stage B).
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
  targets?: unknown;
  error?: unknown;
  control?: unknown;
  target?: unknown;
}

export function parseFrameEnvelope(raw: unknown): FrameEnvelope | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  return raw as FrameEnvelope;
}

/** One selectable CDP target. A redacted viewer gets the id only (the server omits title/url). */
export interface FrameTarget {
  id: string;
  title?: string;
  url?: string;
}

/** `{"targets":{...}}` payload. `error` names a failed device list fetch, never an empty success. */
export interface FrameTargets {
  available: FrameTarget[];
  current?: string;
  error?: string;
}

/** A server refusal or a transport failure, with the code a user can act on. */
export interface FrameStreamError {
  code: string;
  /** Capability the action needed, when the server names one (e.g. `ops:takeover`). */
  required?: string;
}

/** The answer to an in-band `{target}` bind/switch. */
export interface FrameTargetControl {
  applied: boolean;
  target?: string;
  gen?: number;
  reason?: string;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

/**
 * Parse a target list. Fields the server did not send are simply absent: a redacted viewer's
 * entries keep their id and gain no fabricated title or url.
 */
export function parseTargetsMessage(raw: unknown): FrameTargets | null {
  const envelope = asRecord(raw);
  if (!envelope) return null;
  const inner = asRecord(envelope.targets) ?? envelope;
  if (typeof inner.error === "string" && inner.error) {
    return { available: [], error: inner.error };
  }
  const rows = Array.isArray(inner.available) ? inner.available : [];
  const available: FrameTarget[] = [];
  for (const row of rows) {
    const entry = asRecord(row);
    if (!entry || typeof entry.id !== "string" || entry.id.length === 0) continue;
    const target: FrameTarget = { id: entry.id };
    if (typeof entry.title === "string") target.title = entry.title;
    if (typeof entry.url === "string") target.url = entry.url;
    available.push(target);
  }
  const current = typeof inner.current === "string" && inner.current ? inner.current : undefined;
  return current === undefined ? { available } : { available, current };
}

/** `{"error":"capability_refused","required":"ops:takeover"}` -> a typed refusal. */
export function parseErrorEnvelope(raw: unknown): FrameStreamError | null {
  const envelope = asRecord(raw);
  if (!envelope || typeof envelope.error !== "string" || !envelope.error) return null;
  const error: FrameStreamError = { code: envelope.error };
  if (typeof envelope.required === "string") error.required = envelope.required;
  return error;
}

/** `{"control":"target","applied":true,"target":"cdp-2","gen":43}` -> a typed control ack. */
export function parseControlEnvelope(raw: unknown): FrameTargetControl | null {
  const envelope = asRecord(raw);
  if (!envelope || envelope.control !== "target") return null;
  const control: FrameTargetControl = { applied: envelope.applied === true };
  if (typeof envelope.target === "string") control.target = envelope.target;
  if (typeof envelope.gen === "number") control.gen = envelope.gen;
  if (typeof envelope.reason === "string") control.reason = envelope.reason;
  return control;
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
  /** The device's machine-scope target list, or the failed fetch's reason. */
  onTargets?: (targets: FrameTargets) => void;
  /** A refusal or transport failure worth showing; the state says what the stream is doing. */
  onError?: (error: FrameStreamError) => void;
  /** The answer to an in-band target bind/switch. */
  onControl?: (control: FrameTargetControl) => void;
}

export interface FrameStreamOptions {
  /** Override `location.origin` (tests, embedded hosts). */
  origin?: string;
  /** Retry a dropped socket with bounded exponential backoff. Default true. */
  reconnect?: boolean;
  /** Allow a list-only socket with no target yet (unbound mode). Default false. */
  allowUnbound?: boolean;
  /** Jitter source, injectable so a test can pin the backoff sequence. */
  random?: () => number;
}

export interface FrameStreamHandle {
  /** Stop the stream: cancels any pending reconnect and closes the socket. */
  close: () => void;
  /** Ask the relay for the device's machine-scope target list. */
  requestTargets: () => void;
  /** Bind or switch the target in band (a switch is takeover-gated server-side). */
  switchTarget: (target: string) => void;
}

export const RECONNECT_BASE_MS = 500;
export const RECONNECT_MAX_MS = 8000;
/** Fraction of the delay added as jitter, so many viewers cannot retry in lockstep. */
export const RECONNECT_JITTER = 0.2;

/**
 * Capped exponential backoff: 500 ms * 2^attempt, 8 s cap, up to 20% jitter. Deterministic for a
 * pinned `random` (0 gives 500, 1000, 2000, 4000, 8000, 8000, ...).
 */
export function reconnectDelay(attempt: number, random: () => number = Math.random): number {
  const capped = Math.min(RECONNECT_MAX_MS,
    RECONNECT_BASE_MS * 2 ** Math.max(0, Math.trunc(attempt)));
  const roll = Math.min(1, Math.max(0, random()));
  return Math.min(RECONNECT_MAX_MS, capped + Math.floor(capped * RECONNECT_JITTER * roll));
}

/** Refusals that retrying cannot fix: the stream fails and stays failed. */
const TERMINAL_ERRORS: ReadonlySet<string> = new Set([
  "capability_refused", "target_not_allowed", "target_fixed", "target_invalid",
  "feed_limit", "viewer_limit", "unsupported_mode", "unsupported_codec",
  "upstream_not_allowed", "device_token_not_client_supplied", "upstream_required",
  "device_token_required"
]);

function frameSuffix(target?: string): string {
  const targetPart = target ? `target=${encodeURIComponent(target)}&` : "";
  // jpeg is the only codec the renderer can decode without a WebCodecs path (C3).
  return `/ops/frames?${targetPart}mode=live&codec=jpeg`;
}

/**
 * Open the documented T1 relay. Returns a handle that closes the stream (and revokes its own object
 * URL), requests the target list and switches target in band. With no target (and no explicit
 * unbound mode) or no WebSocket the caller is told "not-wired" - never "live".
 */
export function openFrameStream(
  target: string | undefined,
  callbacks: FrameStreamCallbacks,
  options: FrameStreamOptions = {}
): FrameStreamHandle {
  const inert: FrameStreamHandle = {
    close: () => { /* nothing was opened */ },
    requestTargets: () => { /* nothing was opened */ },
    switchTarget: () => { /* nothing was opened */ }
  };
  const base = options.origin ?? (typeof location !== "undefined" ? location.origin : "");
  if (!base || typeof WebSocket === "undefined" || (!target && !options.allowUnbound)) {
    callbacks.onState("not-wired");
    return inert;
  }
  const random = options.random ?? Math.random;
  const mayReconnect = options.reconnect !== false;
  // The target this connection is bound to. An in-band switch moves it, so a reconnect
  // rebinds the target the viewer actually chose instead of silently reverting to the first.
  let boundTarget = target;

  let socket: WebSocket | undefined;
  let closed = false;
  let terminal = false;
  let connected = false;
  let attempts = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let currentGen: number | string | undefined;
  let objectUrl: string | undefined;
  let arrivals: { at: number; bytes: number }[] = [];
  let wantTargets = true; // every connection asks for the list once; the relay rate-limits it
  let pendingTarget: string | undefined;

  const send = (message: unknown): boolean => {
    if (!socket || !connected) return false;
    try {
      socket.send(JSON.stringify(message));
      return true;
    } catch {
      return false; // a socket closing under us is a reconnect, not an exception
    }
  };

  const revoke = () => {
    if (objectUrl && typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
      URL.revokeObjectURL(objectUrl);
    }
    objectUrl = undefined;
  };

  const scheduleReconnect = (reason: string) => {
    if (closed || terminal || !mayReconnect) return;
    const delay = reconnectDelay(attempts, random);
    attempts += 1;
    callbacks.onError?.({ code: reason });
    callbacks.onState("reconnecting");
    timer = setTimeout(open, delay);
  };

  function open(): void {
    if (closed || terminal) return;
    const ws = new WebSocket(
      `${base.replace(/^http/, "ws")}${frameSuffix(boundTarget)}`,
      "ops.frames.v1"
    );
    socket = ws;
    connected = false;
    // A reconnect (or any new socket) is a new subscription: an old device generation must not
    // judge its frames.
    currentGen = undefined;
    callbacks.onState(attempts > 0 ? "reconnecting" : "connecting");
    ws.onopen = () => {
      connected = true;
      callbacks.onState("connecting"); // connected, waiting for the first real frame
      if (wantTargets) send({ list_targets: true });
      if (pendingTarget !== undefined) {
        send({ target: pendingTarget });
        pendingTarget = undefined;
      }
    };
    ws.onmessage = (event: MessageEvent) => {
      let envelope: FrameEnvelope | null;
      try {
        envelope = parseFrameEnvelope(JSON.parse(String(event.data)));
      } catch {
        return; // malformed wire data is ignored, never rendered
      }
      if (!envelope) return;

      if (envelope.targets !== undefined) {
        const targets = parseTargetsMessage(envelope.targets);
        if (targets) callbacks.onTargets?.(targets);
      }
      const error = parseErrorEnvelope(envelope);
      if (error) {
        callbacks.onError?.(error);
        if (TERMINAL_ERRORS.has(error.code)) {
          terminal = true;
          callbacks.onState("failed");
          try { ws.close(); } catch { /* already closing */ }
          return;
        }
        callbacks.onState("stalled");
      } else {
        // Only a non-error message proves the connection works. An error followed by a
        // close is still a failing server: resetting here retried it at 500 ms forever.
        attempts = 0;
      }
      const control = parseControlEnvelope(envelope);
      if (control) {
        // A target ack starts a new subscription generation. Reset the guard rather than compare
        // the console's `gen` with the device frame's `gen`: they are different namespaces.
        if (control.applied) {
          currentGen = undefined;
          if (control.target) boundTarget = control.target;
        }
        callbacks.onControl?.(control);
      }
      if (envelope.empty_state) {
        callbacks.onEmptyState(envelope.empty_state);
        callbacks.onState("no-pack");
        // E6 is terminal: retrying would only loop on the same permanent absence.
        const code = envelope.empty_state.code ?? "";
        if (envelope.empty_state.key === "E6" || code.startsWith("E6")) terminal = true;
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
        revoke();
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
    ws.onerror = () => {
      if (closed || terminal) return;
      callbacks.onError?.({ code: "socket_error" });
    };
    ws.onclose = () => {
      connected = false;
      if (closed || terminal) return; // never promote a closed socket to live
      scheduleReconnect("connection_closed");
    };
  }

  open();

  return {
    close: () => {
      closed = true;
      if (timer !== undefined) clearTimeout(timer);
      revoke();
      try { socket?.close(); } catch { /* already closed */ }
    },
    requestTargets: () => {
      wantTargets = true;
      send({ list_targets: true });
    },
    switchTarget: (next: string) => {
      if (!send({ target: next })) pendingTarget = next;
    }
  };
}
