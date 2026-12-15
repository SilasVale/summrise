import type { KeyboardEvent } from "react";
import type { Device } from "./api";
import { deviceJournalIndexes, sentenceNamesKind } from "./logic";
import { ConnectionState } from "./ConnectionState";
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
  /** Add a machine: the same verb Home's fleet panel owns. The empty picker offers it. */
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
            <ConnectionState machine={chosen.online ? "online" : "offline"} about="machine" compact />{" "}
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
              {journal.length === 0 ? (
                // **A DISCLOSURE WITH NOTHING TO DISCLOSE IS NOT DRAWN.** The strip is a glance at
                // this machine's newest sessions and plugin events; before it has any, the closed
                // `details` was a control whose only content was the sentence that there is nothing
                // inside. The sentence stays, the control does not.
                <div className="device-events-empty">
                  <strong id="device-events-title">Events</strong>
                  <p className="hint">No sessions or plugin events yet on this machine.</p>
                </div>
              ) : (
                <details>
                  <summary><strong id="device-events-title">Events</strong> <span className="chip chip-ok">Live</span></summary>
                  <ol className="device-events-list">
                    {journal.map((line) => <li className="device-event" key={`${line.device_id ?? ""}:${line.ts_ms}:${line.sentence}`}>
                      <time className="device-event-time" dateTime={new Date(line.ts_ms).toISOString()} title={exactMoment(line.ts_ms)}>{clockTime(line.ts_ms)}</time>
                      <span className="device-event-sentence">{line.sentence}</span>
                      {!sentenceNamesKind(line.sentence, line.kind) && <span className="device-event-kind">{line.kind}</span>}
                    </li>)}
                  </ol>
                </details>
              )}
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
 * This machine's watched journal rows, newest first, at most twenty.
 *
 * The filter, the order and the bound are the wasm decision (`device_journal_indexes_json`);
 * this maps its indexes back so the caller keeps its own row objects.
 */
export function deviceJournal(
  lines: readonly LiveLine[],
  deviceId: string | null | undefined
): LiveLine[] {
  return deviceJournalIndexes(lines, deviceId).map((index) => lines[index]);
}

function grantFor(chosen: Device | null): Grant | null {
  return chosen ? { deviceId: chosen.id, envelope: null } : null;
}
