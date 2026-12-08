/**
 * The flag-on console mount. It reads L2's `/ops/query` slice and binds the takeover button to the
 * real `/ops/takeover` POST. A failed or disabled read is reported as unwired — never as an empty
 * machine and never as a frame stream that is live.
 */
import { useCallback, useEffect, useState } from "react";
import {
  postOpsTakeover, readOpsHealth, readOpsQuery,
  type OpsHealthResponse, type OpsQueryResponse
} from "./opsApi";
import { OpsWorkspace } from "./OpsWorkspace";
import type { OpsTakeoverRequest } from "./opsTypes";

export function OpsWorkspaceLive({
  machine, deviceId, version
}: {
  machine: string;
  deviceId?: string;
  version?: string;
}) {
  const [state, setState] = useState<"reading" | "ready" | "unavailable">("reading");
  const [slice, setSlice] = useState<OpsQueryResponse>({});
  const [health, setHealth] = useState<OpsHealthResponse>({});
  // O15: Retry must actually re-read. A counter is the whole retry path: the effects below are
  // the reads, so a new attempt is a new dependency value, not a second copy of the request code.
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    let current = true;
    setState("reading");
    readOpsQuery({ device: deviceId, limit: 50 })
      .then((answer) => {
        if (!current) return;
        setSlice(answer);
        setState(answer.rejected_cursor ? "unavailable" : "ready");
      })
      .catch(() => {
        if (!current) return;
        setSlice({});
        setState("unavailable");
      });
    return () => { current = false; };
  }, [deviceId, attempt]);

  // The console's startup configuration is the only honest source of a frame target: the page
  // cannot pick one, and a failed read is no target rather than a guessed one.
  useEffect(() => {
    let current = true;
    readOpsHealth()
      .then((answer) => { if (current) setHealth(answer); })
      .catch(() => { if (current) setHealth({}); });
    return () => { current = false; };
  }, [attempt]);

  const takeover = useCallback(
    (request: OpsTakeoverRequest) => postOpsTakeover(request, true),
    []
  );

  return (
    <OpsWorkspace
      machine={machine}
      deviceId={deviceId}
      version={version}
      wired={state === "ready"}
      connecting={state === "reading"}
      frameTarget={health.frames?.target ?? undefined}
      events={slice.events ?? []}
      counts={slice.counts}
      next={slice.next}
      more={slice.more}
      gaps={slice.gaps}
      sourceStates={slice.source_states}
      takeoverApi={takeover}
      onRetry={() => setAttempt((count) => count + 1)}
    />
  );
}
