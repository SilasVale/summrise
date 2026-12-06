/**
 * The flag-on console mount. It reads L2's `/ops/query` slice and binds the takeover button to the
 * real `/ops/takeover` POST. A failed or disabled read is reported as unwired — never as an empty
 * machine and never as a frame stream that is live.
 */
import { useCallback, useEffect, useState } from "react";
import { postOpsTakeover, readOpsQuery, type OpsQueryResponse } from "./opsApi";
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
  }, [deviceId]);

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
      events={slice.events ?? []}
      counts={slice.counts}
      next={slice.next}
      more={slice.more}
      gaps={slice.gaps}
      sourceStates={slice.source_states}
      takeoverApi={takeover}
    />
  );
}
