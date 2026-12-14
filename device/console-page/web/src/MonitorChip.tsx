import { useEffect, useRef, useState } from "react";
import {
  browserNotifyPermission,
  notifyIfAllowed,
  readNotifyPref,
  requestBrowserNotifyPermission,
  writeNotifyPref,
  type NotifyPermissionState
} from "./browserNotify";
import { readMonitors, type MonitorTarget } from "./monitorApi";
import type { Grant } from "./terminal";

/**
 * **THE GLOBAL MONITOR CHIP (L3043).**
 *
 * One chip in the topbar, on every page, aggregating the sources that already exist: the chosen
 * machine's `monitor.list` watches (via `monitorApi.readMonitors`, polled on the console's own
 * 30 s cadence) and the live activity's running calls for that machine (handed in by the caller).
 * No new backend, no new tool: a machine with nothing to watch and a machine whose read failed
 * are drawn as different words, and a failed re-read keeps the last counts rather than blanking.
 *
 * Browser notifications are the chip's second, optional half: default off, permission asked only
 * from the Alerts toggle's click, and fired only for a watch that newly goes down after the
 * first successful read (a service already down at page load is drawn on the chip, not re-alerted).
 */
export const MONITOR_CHIP_POLL_MS = 30_000;

export type MonitorAggregate = { total: number; up: number; down: number; unknown: number };

/** Count by the newest probe's verdict. `upNow: null` (never probed) is its own bucket, never down. */
export function aggregateMonitors(targets: readonly MonitorTarget[]): MonitorAggregate {
  const aggregate: MonitorAggregate = { total: targets.length, up: 0, down: 0, unknown: 0 };
  for (const target of targets) {
    if (target.summary.upNow === true) aggregate.up += 1;
    else if (target.summary.upNow === false) aggregate.down += 1;
    else aggregate.unknown += 1;
  }
  return aggregate;
}

const targetName = (target: MonitorTarget): string =>
  `${target.host}:${target.port}${target.path ?? ""}`;

const downIds = (targets: readonly MonitorTarget[]): Set<string> =>
  new Set(targets.filter((target) => target.summary.upNow === false).map((target) => target.id));

export function MonitorChip(props: {
  /** The chosen machine's grant, or null when no machine is chosen. */
  grant: Grant | null;
  /** False when the fleet says the machine is away: its watches are not asked. */
  online?: boolean;
  /** Running live calls on the chosen machine, counted by the caller from the existing live feed. */
  runningCount?: number;
  /** Opens the machine page (where the full watch list lives). Absent renders a plain span. */
  onOpen?: () => void;
}) {
  const [targets, setTargets] = useState<MonitorTarget[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [notifyOn, setNotifyOn] = useState<boolean>(() => readNotifyPref());
  const [permission, setPermission] = useState<NotifyPermissionState>(() =>
    browserNotifyPermission()
  );
  const notifyOnRef = useRef(notifyOn);
  const previousDown = useRef<Set<string> | null>(null);
  const generation = useRef(0);

  useEffect(() => {
    generation.current += 1;
    previousDown.current = null;
    setTargets(null);
    setFailed(false);
    if (props.grant === null || props.online === false) return;
    const grant = props.grant;
    let cancelled = false;
    const readOnce = async () => {
      const mine = ++generation.current;
      try {
        const answer = await readMonitors(grant);
        if (cancelled || generation.current !== mine) return;
        const nextDown = downIds(answer.targets);
        // Only a transition observed after a first successful read alerts: the first read sets
        // the baseline, so opening the console onto an already-down service does not fire.
        if (previousDown.current !== null && notifyOnRef.current) {
          const newlyDown = answer.targets.filter(
            (target) => target.summary.upNow === false && !previousDown.current?.has(target.id)
          );
          if (newlyDown.length > 0) {
            notifyIfAllowed({
              enabled: true,
              title: "A watched service went down",
              body: newlyDown.map(targetName).join(", ")
            });
            setPermission(browserNotifyPermission());
          }
        }
        previousDown.current = nextDown;
        setTargets(answer.targets);
        setFailed(false);
      } catch {
        if (cancelled || generation.current !== mine) return;
        // Keep the last counts if there are any; the title says the read failed.
        setFailed(true);
      }
    };
    void readOnce();
    const timer = window.setInterval(() => void readOnce(), MONITOR_CHIP_POLL_MS);
    return () => {
      cancelled = true;
      generation.current += 1;
      window.clearInterval(timer);
    };
  }, [props.grant, props.online]);

  const toggleNotify = async () => {
    if (notifyOnRef.current) {
      notifyOnRef.current = false;
      setNotifyOn(false);
      writeNotifyPref(false);
      return;
    }
    const asked = await requestBrowserNotifyPermission();
    setPermission(asked);
    if (asked !== "granted") return;
    notifyOnRef.current = true;
    setNotifyOn(true);
    writeNotifyPref(true);
  };

  const aggregate = targets === null ? null : aggregateMonitors(targets);
  let state: string;
  let label: string;
  let tone = "";
  if (props.online === false) {
    state = "offline";
    label = "Machine offline";
  } else if (props.grant === null) {
    state = "none";
    label = "No machine";
  } else if (targets === null && failed) {
    state = "unavailable";
    label = "Monitor unavailable";
  } else if (targets === null || aggregate === null) {
    state = "loading";
    label = "Monitor …";
  } else if (aggregate.total === 0) {
    state = "none-watched";
    label = "No watches";
  } else if (aggregate.down > 0) {
    state = "down";
    label = `${aggregate.up} up · ${aggregate.down} down`;
    tone = " chip-bad";
  } else if (aggregate.up === 0) {
    state = "unknown";
    label = "Not probed";
    tone = " chip-warn";
  } else {
    state = "up";
    label = `${aggregate.up} up${aggregate.unknown > 0 ? ` · ${aggregate.unknown} not probed` : ""}`;
    tone = " chip-ok";
  }
  if ((props.runningCount ?? 0) > 0) label += ` · ${props.runningCount} running`;

  const detail =
    targets === null
      ? ""
      : targets
          .map(
            (target) =>
              `${targetName(target)}: ${target.summary.upNow === null ? "not probed" : target.summary.upNow ? "up" : "down"}`
          )
          .join("\n");
  const title = [
    failed && targets !== null ? "Last monitor read failed — showing the previous counts." : "",
    detail,
    props.onOpen !== undefined ? "Open the machine page for the watch list." : ""
  ]
    .filter((line) => line !== "")
    .join("\n");

  const chip =
    props.onOpen !== undefined && props.grant !== null && props.online !== false ? (
      <button
        type="button"
        className={"chip monitor-chip" + tone}
        data-monitor-state={state}
        title={title !== "" ? title : undefined}
        aria-label={title !== "" ? `Monitor status: ${label}. ${title}` : `Monitor status: ${label}`}
        onClick={props.onOpen}
      >
        {label}
      </button>
    ) : (
      <span
        className={"chip monitor-chip" + tone}
        data-monitor-state={state}
        title={title !== "" ? title : undefined}
      >
        {label}
      </span>
    );

  const notifyTitle =
    permission === "unsupported"
      ? "Browser notifications are not available in this browser."
      : permission === "denied"
        ? notifyOn
          ? "Browser notifications are blocked. Turn alerts off here, or allow them in the browser settings."
          : "Browser notifications are blocked for this site. Allow them in the browser settings to turn alerts on."
        : notifyOn
          ? "Browser alerts are on: the chip notifies when a watched service newly goes down. Turn alerts off."
          : "Turn on browser alerts for a watched service that newly goes down. You will be asked for permission.";

  return (
    <span className="monitor-chip-wrap">
      {chip}
      <button
        type="button"
        className="chip monitor-chip-notify"
        aria-pressed={notifyOn}
        disabled={permission === "unsupported"}
        title={notifyTitle}
        onClick={() => void toggleNotify()}
      >
        Alerts {notifyOn ? "on" : "off"}
      </button>
    </span>
  );
}
