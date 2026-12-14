import type { KeyboardEvent } from "react";
import type { Device } from "./api";
import { clockTime, exactMoment, lastHeardMs, shortId } from "./format";
import type { FleetRead } from "./HomePage";
import type { LiveLine } from "./liveActivity";
import { DEVICE_TABS, DEVICE_TAB_LABELS, type DeviceTab } from "./Rail";
import { DevicePicker } from "./DevicePicker";
import { OfflineNotice } from "./OfflineNotice";
import { PageHeading } from "./PageHeading";
import type { Grant } from "./terminal";

/** A persistent machine context with independent section navigation and working area. */
export function DevicePageShell({
  tab,
  onTab,
  devices,
  chosen,
  onChoose,
  onConnect,
  onAddMachine,
  fleetRead,
  onRetryFleet,
  journalLines,
  hidden = false,
  children
}: {
  hidden?: boolean;
  tab: DeviceTab;
  onTab: (tab: DeviceTab) => void;
  devices: Device[];
  chosen: Device | null;
  onChoose: (id: string) => void;
  onConnect: () => void;
  /** Open the enrollment panel on Overview, for the picker's empty state. */
  onAddMachine?: () => void;
  /** The fleet read's state, so the picker can tell reading, failed and empty apart. */
  fleetRead?: FleetRead;
  /** The page's one fleet Retry, shared with Home's notice. */
  onRetryFleet?: () => void;
  /**
   * The live feed, or this machine's slice of it. The strip keeps only watched session rows for the
   * chosen machine, so a caller cannot put another machine's journal on this page.
   */
  journalLines?: readonly LiveLine[];
  children: (grant: Grant) => React.ReactNode;
}) {
  const grant = grantFor(chosen);
  const journal = chosen ? deviceJournal(journalLines ?? [], chosen.id) : [];
  // **THE STRIP IS A TAB BAR TO THE EYE, SO THE ARROW KEYS MOVE ALONG IT (audit: keyboard).**
  // It is a nav of buttons, not an ARIA tablist (the sections share one content region, not one
  // panel each), so Tab remains the way through it and Enter/Space remains the way to choose.
  // But at 390 the six tabs are six Tab stops before the page's content, and a keyboard user
  // who can see the strip expects Left/Right to move within it. Focus only: moving must not
  // navigate, or arrowing past a tab would fire its reads. Home/End reach the two ends.
  const onTabKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    const keys = ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"];
    if (!keys.includes(event.key)) return;
    const buttons = Array.from(
      event.currentTarget.querySelectorAll<HTMLButtonElement>(".device-tab:not([disabled])")
    );
    const current = buttons.indexOf(event.target as HTMLButtonElement);
    if (current < 0) return;
    event.preventDefault();
    const next =
      event.key === "Home"
        ? 0
        : event.key === "End"
          ? buttons.length - 1
          : (current +
              (event.key === "ArrowRight" || event.key === "ArrowDown" ? 1 : -1) +
              buttons.length) %
            buttons.length;
    buttons[next]?.focus();
  };
  return (
    <div className="page device-page" hidden={hidden}>
      <PageHeading
        kicker="Machine workspace"
        title={chosen ? "Machine" : "Choose a machine"}
        description={chosen
          ? "Run work on this machine and read what it has done."
          : "Pick the machine this workspace should open."}
        actions={chosen && <button type="button" onClick={onConnect}>Connect a client</button>}
        className="device-heading"
        actionsClassName="device-connect"
        slot="header"
        status={chosen && (
          <p className="page-sub device-status" data-slot="status">
            <span className={"chip " + (chosen.online ? "chip-ok" : "chip-off")}>
              {chosen.online ? "Online" : "Offline"}
            </span>{" "}
            <strong className="device-status-name">{chosen.name ?? shortId(chosen.id)}</strong>{" "}
            <span className="mono">{shortId(chosen.id)}</span>
          </p>
        )}
      />
      {chosen && grant ? (
        <div className="device-layout">
          <div className="device-tabs-wrap">
            <div className="device-tab-strip">
              <nav className="device-tabs device-nav" aria-label="Machine sections" onKeyDown={onTabKeyDown}>
                {DEVICE_TABS.map((entry) => (
                  <button key={entry} type="button" className="device-tab" data-destination={`device/${entry}`} aria-current={entry === tab ? "page" : undefined}
                    onClick={() => onTab(entry)}>
                    {DEVICE_TAB_LABELS[entry]}
                  </button>
                ))}
              </nav>
            </div>
            <section className="device-events" aria-labelledby="device-events-title">
              <details>
                <summary><strong id="device-events-title">Events</strong>{journal.length > 0 && <> <span className="chip chip-ok">Live</span></>}</summary>
                {journal.length === 0 ? (
                  <div className="hint">
                    <p>No sessions or plugin events yet on this machine.</p>
                    <button type="button" onClick={() => onTab("terminal")}>
                      Open a terminal
                    </button>
                  </div>
                ) : (
                  <ol className="device-events-list">
                    {journal.map((line) => <li className="device-event" key={`${line.device_id ?? ""}:${line.ts_ms}:${line.sentence}`}>
                      <time className="device-event-time" dateTime={new Date(line.ts_ms).toISOString()} title={exactMoment(line.ts_ms)}>{clockTime(line.ts_ms)}</time>
                      <span className="device-event-sentence">{line.sentence}</span>
                      {!sentenceNamesKind(line.sentence, line.kind) && <span className="device-event-kind">{line.kind}</span>}
                    </li>)}
                  </ol>
                )}
              </details>
            </section>
          </div>
          <div className="device-content" data-slot="content">
            {!chosen.online && tab !== "terminal" && <OfflineNotice
              lastSeenMs={lastHeardMs(chosen)} detail="Nothing on this page can reach it until it reconnects; the console keeps trying on its own." onRetry={onRetryFleet} />}
            {children(grant)}
          </div>
        </div>
      ) : <section className="card device-picker-card" data-slot="content">
        <DevicePicker devices={devices} onChoose={onChoose} fleetRead={fleetRead} onRetry={onRetryFleet} onAddMachine={onAddMachine} />
      </section>}
    </div>
  );
}

/**
 * The machine's own journal: how many watched session rows the strip keeps.
 *
 * The live feed holds two hundred lines, most of them calls; a Device strip is a glance, not the
 * record. Twenty rows is the newest work on this machine, and the list scrolls rather than growing.
 */
const JOURNAL_LIMIT = 20;

/**
 * This machine's watched journal rows, newest first.
 *
 * `useLiveActivity` records a device event as a `session` line with `live: true`; a snapshot line
 * was read back from the audit and has no `live`, so it belongs to the record, not this strip. A
 * call is a line too, and an `mcp` one — the machine's own call is Activity's row, not a session
 * this strip watches — which is why the kind matters as much as the machine.
 */
export function deviceJournal(
  lines: readonly LiveLine[],
  deviceId: string | null | undefined
): LiveLine[] {
  if (!deviceId) return [];
  return lines
    .filter(
      (line) => line.live === true && line.kind === "session" && line.device_id === deviceId
    )
    .sort((a, b) => b.ts_ms - a.ts_ms)
    .slice(0, JOURNAL_LIMIT);
}

/** Whether the console's sentence already names the row's kind (`session.idle on …`). */
function sentenceNamesKind(sentence: string, kind: string): boolean {
  return sentence.toLowerCase().includes(kind.toLowerCase());
}

function grantFor(chosen: Device | null): Grant | null {
  return chosen ? { deviceId: chosen.id, envelope: null } : null;
}
