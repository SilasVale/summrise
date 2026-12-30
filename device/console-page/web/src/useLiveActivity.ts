import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  deviceLine,
  openLiveActivity,
  runningAt,
  type LiveHandlers,
  type LiveLine,
  type StartedCall
} from "./liveActivity";
import { sameJson } from "./sameJson";

/** How many lines the page keeps: the hub reads five, Activity filters a few hundred. */
export const LIVE_LIMIT = 200;

/** Additive observers of the same connection (design/page.md §3.1): the raw journal frame and the
 * snapshot frame body. Passing them never opens a second stream and never changes the line list. */
export type LiveExtras = Pick<LiveHandlers, "rawDevice" | "aiSnapshot">;

export type LiveFeedState = {
  /** Newest first. */
  lines: LiveLine[];
  /**
   * Calls the proxy has announced and not cleared, oldest first. Not a line and not in the audit:
   * the band draws it above the last steps and drops it at the proxy's cut.
   */
  running: StartedCall[];
  /** `live` once a snapshot has arrived; `offline` when the connection is down. */
  state: "connecting" | "live" | "offline";
  /**
   * Lines the console's buffer dropped that no reread has covered yet. Cumulative across dropped
   * frames; zero only after `reread` has answered for every one of them.
   */
  lagged: number;
  /**
   * How many snapshots have arrived after the connection dropped. Each one is a reconnect: the
   * snapshot replaces the list, and anything written while the stream was down is a hole the page
   * must reread. The first snapshot opens the stream and does not count.
   */
  recoveries: number;
  /**
   * True once a snapshot or live event has arrived for the current stream. Initial boot shows
   * `connecting` until this flips; only then can a drop honestly be called a lost connection.
   */
  everLive: boolean;
  /** Drop the connection and open it again (each connection opens with a fresh snapshot). */
  retry: () => void;
};

/**
 * Follow the console's activity for as long as this page is open.
 *
 * A snapshot replaces the list — it is the audit's own newest lines — and each later event is put in
 * front of it. The list is capped, because a page left open for a day must not grow without bound;
 * what falls off is older than anything the page draws. A device event is put in front the same way,
 * as a session row: it is not a call, so it never joins `running`.
 *
 * A `lagged` frame means the console's broadcast buffer overflowed under this tab: the lines between
 * the last one drawn and the one the stream resumed with are a hole, not a pause. `reread` is called
 * to fetch the audit window again, and `lagged` holds the count until that answer lands — so a page
 * that shows the count cannot call the record complete while the hole is still there. A normal line
 * arriving in between is only the stream resuming; it does not prove the hole was filled.
 *
 * `reread` is optional because a runtime may have no audit route to read. Without it the count stays
 * up rather than falling back to a silence that would look like completeness.
 *
 * A snapshot after `error` replaces the list and is counted in `recoveries`: the lines written while
 * the stream was down are not in it, so a page that draws a fetched window beside the stream has a
 * hole to reread. The opening snapshot is not a recovery.
 */
export function useLiveActivity(
  enabled: boolean,
  reread?: () => Promise<unknown>,
  sessionKey: unknown = null,
  extras?: LiveExtras
): LiveFeedState {
  // A replacement can stay enabled. Ownership masks the previous cache on the first render,
  // before cleanup/effects run, and also retires queued callbacks from its old transport.
  const owner = useMemo(() => ({ enabled, sessionKey }), [enabled, sessionKey]);
  const ownerRef = useRef(owner);
  ownerRef.current = owner;
  const [dataOwner, setDataOwner] = useState(owner);
  const [lines, setLines] = useState<LiveLine[]>([]);
  const [running, setRunning] = useState<StartedCall[]>([]);
  const [state, setState] = useState<"connecting" | "live" | "offline">("connecting");
  const [everLive, setEverLive] = useState(false);
  const [lagged, setLagged] = useState(0);
  const [recoveries, setRecoveries] = useState(0);
  const [attempt, setAttempt] = useState(0);
  // The connection effect must not reopen because the caller passed a new closure; the ref lets each
  // lag use the latest reader while the stream stays one connection.
  const rereadRef = useRef(reread);
  rereadRef.current = reread;
  const extrasRef = useRef(extras);
  extrasRef.current = extras;

  const retry = useCallback(() => {
    setState("connecting");
    setAttempt((current) => current + 1);
  }, []);

  useEffect(() => {
    setDataOwner(owner);
    setLines([]);
    setRunning([]);
    setState("connecting");
    setEverLive(false);
    setLagged(0);
    setRecoveries(0);
  }, [owner]);

  useEffect(() => {
    if (!owner.enabled) return;
    let cancelled = false;
    const current = () => !cancelled && ownerRef.current === owner;
    let rereading = false;
    let again = false;

    /**
     * Read the audit window for the hole, and do not lower `lagged` until the read actually answers.
     * A second drop while a read is in flight schedules one more read: the first answer was read
     * before that drop was known, so it cannot be the answer that clears it.
     */
    const catchUp = async () => {
      if (!current()) return;
      if (rereading) {
        again = true;
        return;
      }
      const read = rereadRef.current;
      if (!read) return;
      rereading = true;
      do {
        again = false;
        try {
          await read();
        } catch {
          // No answer landed. The count stays so the page keeps saying the record has a hole.
          rereading = false;
          return;
        }
      } while (again && current());
      rereading = false;
      if (current()) setLagged(0);
    };

    /**
     * Note a hole in the record and ask for the reread that fills it.
     *
     * `lagged` and `reset` are the same fact from two planes: the console's buffer dropped lines, or
     * a device's journal no longer retains them. Both counts are cumulative until a reread answers,
     * so both take this one path.
     */
    const noteGap = (lost: number) => {
      if (!current()) return;
      setLagged((current) => current + lost);
      void catchUp();
    };

    const feed = openLiveActivity({
      // The snapshot is oldest first; the page draws newest first. A reconnect's running list is
      // the console's registry, so it replaces this page's copy rather than adding to it.
      snapshot: (list, inFlight) => {
        if (!current()) return;
        // A reconnect's snapshot can be the list already in hand; the identity is what the page's
        // merge memo reads, so an unchanged snapshot keeps it.
        const next = list.slice(-LIVE_LIMIT).reverse();
        setLines((held) => (sameJson(held, next) ? held : next));
        setRunning(inFlight ?? []);
        setState("live");
        setEverLive(true);
      },
      activity: (line) => {
        if (!current()) return;
        setLines((current) => [line, ...current].slice(0, LIVE_LIMIT));
        // A busy page prunes here as well as in the band: a clear that was dropped costs the entry
        // its place the next time anything arrives, not only when the line above is drawn.
        setRunning((current) => runningAt(current, Date.now()));
        setState("live");
        setEverLive(true);
      },
      started: (call) => {
        if (!current()) return;
        setRunning((current) =>
          runningAt(
            [call, ...current.filter((entry) => entry.id !== call.id)],
            Date.now()
          )
        );
        setState("live");
        setEverLive(true);
      },
      finished: (id) => {
        if (!current()) return;
        setRunning((current) => current.filter((entry) => entry.id !== id));
      },
      // A device event is the machine's own journal reaching the page. The console filters out the
      // calls it proxied itself, so what lands here is a session fact or a call made from the
      // machine's own panel, a mesh peer or loopback — work that would otherwise be invisible. It
      // earns a row so that call is visible as it happens, and stays out of `running`, which is the
      // proxy's in-flight calls and nothing else; a half that earns no row — a call still waiting
      // for its outcome — adds none.
      device: (device, event) => {
        if (!current()) return;
        const row = deviceLine(device, event);
        if (row === null) {
          setState("live");
          setEverLive(true);
          return;
        }
        setLines((current) => [row, ...current].slice(0, LIVE_LIMIT));
        setState("live");
        setEverLive(true);
      },
      lagged: noteGap,
      // A journal reset is a hole the stream cannot refill: the rows between this page's record and
      // the device's snapshot are gone. It takes the lagged path — count the missing rows, reread
      // the record — and leaves `lines` alone, because only the reread's snapshot replaces them.
      reset: (reset) => {
        noteGap(Math.max(0, reset.lost.to - reset.lost.from + 1));
      },
      // A lag is a healthy connection that lost lines, not a lost connection: the state stays
      // `live`, and `lagged` is what tells the page the record has a hole.
      error: () => { if (current()) setState("offline"); },
      // A reconnect's snapshot replaces the list. A page drawing a fetched window and the stream
      // together has a hole between them until the window is reread; `recoveries` is what says a
      // reread is owed.
      recovered: () => { if (current()) setRecoveries((value) => value + 1); },
      // Additive observers ride the same connection; a caller that passes neither sees exactly the
      // old behaviour.
      rawDevice: (device, event, replay) => {
        if (current()) extrasRef.current?.rawDevice?.(device, event, replay);
      },
      aiSnapshot: (frame) => {
        if (current()) extrasRef.current?.aiSnapshot?.(frame);
      }
    });
    if (!feed) {
      setState("offline");
      return;
    }
    return () => {
      cancelled = true;
      feed.close();
    };
  }, [owner, attempt]);

  return enabled && dataOwner === owner
    ? { lines, running, state, lagged, recoveries, everLive, retry }
    : { lines: [], running: [], state: "connecting", lagged: 0, recoveries: 0, everLive: false, retry };
}
