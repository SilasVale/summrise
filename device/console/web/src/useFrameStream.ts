/**
 * React bridge from the T1 frame relay to the T2 viewport. Only a caller that owns a real backend
 * target enables it; otherwise the honest state is `not-wired`, never a fabricated "live" view.
 *
 * The view also carries the connection's own facts - the device's target list, the target the
 * relay says it is bound to, and the last refusal - plus the handle methods the picker needs.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import type { ViewportFrame, ViewportState, ViewportStats } from "./BrowserViewport";
import {
  openFrameStream, type FrameStreamError, type FrameStreamHandle, type FrameTarget
} from "./frame";

export interface FrameStreamView {
  frame?: ViewportFrame;
  state: ViewportState;
  stats: ViewportStats;
  lastFrameAtMs?: number;
  emptyState?: { code?: string; key?: string; detail?: string };
  /** Machine-scope CDP targets the relay listed; empty until it answers. */
  targets: FrameTarget[];
  /** The target the relay says this connection is bound to. */
  currentTarget?: string;
  /** The last refusal or transport failure, with its reason code. */
  error?: FrameStreamError;
}

export interface FrameStreamApi extends FrameStreamView {
  /** Ask the relay for the target list (sent as `{"list_targets":true}`). */
  requestTargets: () => void;
  /** Bind or switch target in band (sent as `{"target":...}`; a switch is takeover-gated). */
  switchTarget: (target: string) => void;
}

const INERT: FrameStreamView = { state: "not-wired", stats: {}, targets: [] };

export function useFrameStream(target?: string, enabled = false): FrameStreamApi {
  const [view, setView] = useState<FrameStreamView>(INERT);
  const handle = useRef<FrameStreamHandle | null>(null);

  useEffect(() => {
    if (!enabled || !target) {
      handle.current = null;
      setView(INERT);
      return;
    }
    // A new target is a new subscription: the old target's frame and generation must not be
    // shown as if they belonged to the new one. The list is kept (same device) and the
    // requested target is the honest current label until the relay's hello/targets answer.
    setView((current) => ({
      state: "connecting", stats: {}, targets: current.targets, currentTarget: target
    }));
    const stream = openFrameStream(target, {
      onFrame: (frame, stats, state) => setView((current) => ({
        ...current, frame, stats, state, lastFrameAtMs: frame.ts
      })),
      onState: (state) => setView((current) => ({ ...current, state })),
      onEmptyState: (emptyState) => setView((current) => ({ ...current, emptyState, state: "no-pack" })),
      onGap: () => setView((current) => ({ ...current })),
      onDegraded: (reason) => setView((current) => ({
        ...current, stats: { ...current.stats, degradedReason: reason }
      })),
      onTargets: (targets) => setView((current) => ({
        ...current,
        targets: targets.available,
        currentTarget: targets.current ?? current.currentTarget,
        error: targets.error ? { code: targets.error } : current.error
      })),
      onError: (error) => setView((current) => ({ ...current, error })),
      onControl: (control) => setView((current) => (
        control.applied && control.target
          ? { ...current, currentTarget: control.target }
          : current
      ))
    });
    handle.current = stream;
    return () => {
      handle.current = null;
      stream.close();
    };
  }, [enabled, target]);

  const requestTargets = useCallback(() => handle.current?.requestTargets(), []);
  const switchTarget = useCallback((next: string) => handle.current?.switchTarget(next), []);
  return { ...view, requestTargets, switchTarget };
}
