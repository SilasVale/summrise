/**
 * The local page's one feed: `/events` lines for the existing Machine rail plus the AI-ops state
 * reduced from the same connection's raw `device` frames (design/page.md §4.1).
 *
 * `useLiveActivity` owns the single `EventSource`, its reconnect snapshot and the line/running
 * bookkeeping the reused Terminal rail reads. This hook only adds the additive `rawDevice` and
 * `aiSnapshot` observers and keeps the reduced `AiState` (tasks, calls, approvals, pause/handover
 * flags); it never opens a second stream and never issues a read. Unknown journal kinds are
 * ignored by the reducer, so a newer device can add rows without breaking the page.
 */
import { useCallback, useEffect, useState } from "react";
import { useLiveActivity } from "../useLiveActivity";
import { aiApplyEvent, aiApplySnapshot, emptyAiState, type AiRawEvent, type AiState } from "./localAiModel";
import type { DeviceEvent } from "../liveActivity";

export type LocalFeedState = ReturnType<typeof useLiveActivity> & {
  /** Reduced AI-ops state from the same `/events` connection (raw journal frames + snapshot). */
  ai: AiState;
  /** Incremented whenever a reconnect snapshot arrives (callers may reread bounded AI reads). */
  aiRecoveries: number;
  /** Monotonic count of event frames applied (raw device events or snapshot frames). A bounded
   * read captures this before it starts and checks it after: if it moved, events are newer than
   * the read and must not be overwritten by it. */
  aiVersion: number;
  /** Apply a bounded read result into the same reducer state (fits the event-derived state). */
  applyAi: (updater: (state: AiState) => AiState) => void;
};

export function useLocalFeed(
  enabled: boolean,
  reread?: () => Promise<unknown>,
  sessionKey: unknown = 0
): LocalFeedState {
  const [ai, setAi] = useState<AiState>(() => emptyAiState());
  const [aiVersion, setAiVersion] = useState(0);
  // A different owner (disabled, or another machine selected) starts from an empty AI state: the
  // previous task's calls are not facts about the new one until a read or event says so.
  useEffect(() => {
    setAi(emptyAiState());
    setAiVersion(0);
  }, [enabled, sessionKey]);

  const rawDevice = useCallback((_device: string, event: DeviceEvent, replay?: boolean) => {
    // The opening `/events` tail is history for the activity list, not a current task fact: a
    // cleared task's replayed task.started must not rebuild a row the task list no longer has.
    if (replay === true) return;
    setAiVersion((value) => value + 1);
    setAi((state) => aiApplyEvent(state, event as unknown as AiRawEvent));
  }, []);
  const aiSnapshot = useCallback((frame: Record<string, unknown>) => {
    setAiVersion((value) => value + 1);
    setAi((state) => aiApplySnapshot(state, frame));
  }, []);
  const applyAi = useCallback((updater: (state: AiState) => AiState) => {
    setAi(updater);
  }, []);

  const feed = useLiveActivity(enabled, reread, sessionKey, { rawDevice, aiSnapshot });
  return { ...feed, ai, aiRecoveries: feed.recoveries, aiVersion, applyAi };
}
