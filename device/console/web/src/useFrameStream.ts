/**
 * React bridge from the T1 frame relay to the T2 viewport. Only a caller that owns a real backend
 * target enables it; otherwise the honest state is `not-wired`, never a fabricated "live" view.
 */
import { useEffect, useState } from "react";
import type { ViewportFrame, ViewportState, ViewportStats } from "./BrowserViewport";
import { openFrameStream } from "./frame";

export interface FrameStreamView {
  frame?: ViewportFrame;
  state: ViewportState;
  stats: ViewportStats;
  lastFrameAtMs?: number;
  emptyState?: { code?: string; key?: string; detail?: string };
}

const INERT: FrameStreamView = { state: "not-wired", stats: {} };

export function useFrameStream(target?: string, enabled = false): FrameStreamView {
  const [view, setView] = useState<FrameStreamView>(INERT);
  useEffect(() => {
    if (!enabled || !target) {
      setView(INERT);
      return;
    }
    return openFrameStream(target, {
      onFrame: (frame, stats, state) => setView({
        frame, stats, state, lastFrameAtMs: frame.ts
      }),
      onState: (state) => setView((current) => ({ ...current, state })),
      onEmptyState: (emptyState) => setView((current) => ({ ...current, emptyState, state: "no-pack" })),
      onGap: () => setView((current) => ({ ...current })),
      onDegraded: (reason) => setView((current) => ({
        ...current, stats: { ...current.stats, degradedReason: reason }
      }))
    });
  }, [enabled, target]);
  return view;
}
