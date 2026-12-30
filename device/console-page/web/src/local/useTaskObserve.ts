/**
 * One observation stream for the selected local task (page.md §3.4; operator.md §4):
 * `GET /api/local/observe?task=<id>` as a same-origin SSE EventSource. It is opened only while
 * a local streaming task is selected and the page is visible, closed on task end/handover,
 * task switch, hidden tab and unmount, and restarted with a fresh `observe.ready` on retry or
 * reconnect. Frames are latest-wins per session in `observeState.ts`; nothing is polled,
 * replayed or persisted, and no input path exists from frames to the backend. When the selected
 * task ends, the stream closes but the frames already received are kept so the ended card can
 * show the final frame; selecting another task clears them.
 *
 * The connection's automatic reconnect/backoff belongs to `observeApi.openObserve`; this hook
 * only mirrors its state into the D window badges/placeholders.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { openObserve } from "./observeApi";
import {
  emptyObserveState,
  observeApplyApproval,
  observeApplyEnd,
  observeApplyError,
  observeApplyFrame,
  observeApplyLagged,
  observeApplyReady,
  observeApplyReconnect,
  observeApplySessionEnd,
  observeConnectingState,
  type ObserveState
} from "./observeState";
import type { AiTask } from "./localAiModel";

export type TaskObserve = {
  state: ObserveState;
  /** Manual retry after a transport error or placeholder (reopens the one stream). */
  retry: () => void;
};

/** Whether the page should hold a local observation stream for this task right now. */
export function observeWanted(task: AiTask | null, remote: boolean, visible = true): boolean {
  return !remote && visible && task !== null && task.state === "running";
}

function documentVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState !== "hidden";
}

export function useTaskObserve(options: { taskId: string | null; enabled: boolean }): TaskObserve {
  const { taskId, enabled } = options;
  const [visible, setVisible] = useState<boolean>(() => documentVisible());
  const [retryTick, setRetryTick] = useState(0);
  const [state, setState] = useState<ObserveState>(() => emptyObserveState());
  const lastTaskRef = useRef<string | null>(null);

  useEffect(() => {
    if (typeof document === "undefined") return;
    const onVisibility = () => setVisible(documentVisible());
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, []);

  // Reset only when the selected task changes. A disable caused by the task ending keeps the
  // received frames for the terminal card; the old EventSource is closed by the open effect's
  // cleanup below. Frames are never persisted, so a past task opened fresh starts empty.
  useEffect(() => {
    if (taskId === null || taskId === "") {
      lastTaskRef.current = null;
      setState(emptyObserveState());
      return;
    }
    if (lastTaskRef.current === taskId) return;
    lastTaskRef.current = taskId;
    setState(enabled ? observeConnectingState() : emptyObserveState());
  }, [enabled, taskId]);

  useEffect(() => {
    if (!enabled || !visible || taskId === null || taskId === "") return;
    let cancelled = false;
    setState((current) => (current.phase === "live" ? observeConnectingState() : observeConnectingState()));
    const feed = openObserve({
      taskId,
      handlers: {
        onReady: (ready) => {
          if (!cancelled) setState((current) => observeApplyReady(current, ready));
        },
        onFrame: (frame) => {
          if (!cancelled) setState((current) => observeApplyFrame(current, frame, Date.now()));
        },
        onApproval: (approval) => {
          if (!cancelled) setState((current) => observeApplyApproval(current, approval));
        },
        onSessionEnd: (end) => {
          if (!cancelled) setState((current) => observeApplySessionEnd(current, end));
        },
        onLagged: (lagged) => {
          if (!cancelled) setState((current) => observeApplyLagged(current, lagged));
        },
        onEnd: (end) => {
          if (!cancelled) setState((current) => observeApplyEnd(current, end));
        },
        onError: (error) => {
          if (!cancelled) setState((current) => observeApplyError(current, error.attempt));
        },
        onReconnect: (attempt) => {
          if (!cancelled) setState((current) => observeApplyReconnect(current, attempt));
        }
      }
    });
    if (feed === null) {
      setState((current) => ({ ...current, phase: "unavailable", error: "unavailable" }));
      return;
    }
    return () => {
      cancelled = true;
      feed.close();
    };
  }, [enabled, visible, taskId, retryTick]);

  const retry = useCallback(() => setRetryTick((tick) => tick + 1), []);
  return { state, retry };
}
