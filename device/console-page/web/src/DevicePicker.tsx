import { useState } from "react";
import type { Device } from "./api";
import { lastHeardMs, seenAgo, shortId } from "./format";
import type { FleetRead } from "./HomePage";
import { Notice } from "./ui/Notice";
import "./styles/fleet-overview.css";

/** How many of a machine's service names a row shows before the `+N` door. */
const SERVICES_SHOWN = 3;

/** The console's own bound on a refusal list: name at most this many machines, then count. */
const REFUSAL_DEVICES = 10;

function machineLabel(device: Device): string {
  return device.name ?? shortId(device.id);
}

/**
 * A refusal list bounded the way the console bounds its own (`mcp::device_list_bounded`): the
 * first few machines by name, then how many were left out, so a long fleet cannot become a wall.
 */
function boundedMachines(devices: Device[]): string {
  const list = devices.slice(0, REFUSAL_DEVICES).map(machineLabel).join(", ");
  return devices.length > REFUSAL_DEVICES
    ? `${list}, and ${devices.length - REFUSAL_DEVICES} more`
    : list;
}

/**
 * A device list for a page that needs one: the rail can be the first thing an operator clicks, and
 * "no device selected" is a dead end when the list is one panel away.
 *
 * **AN EMPTY LIST IS NOT AN EMPTY FLEET.** `/fleet` can be on the wire for fifteen seconds or fail,
 * and the page held an empty list in both states; it said `No devices are enrolled yet.` for all of
 * them (audit-43 F4). The read's state is what separates "none enrolled" from "not read yet" and
 * "could not be read", so it is a prop here and only a confirmed empty read draws the enrollment
 * sentence. A list already in hand stays useful while a reread is pending or failed: it is the last
 * thing the console knew, and the shell's banner owns the failure.
 *
 * **A MACHINE CAN ALSO BE NAMED BY ITS SERVICES.** `/fleet` carries each live channel's registered
 * service names, and an aggregate call's `device` argument accepts one where a single machine
 * offers it. The row keeps the machine's name primary and draws the services under it as secondary
 * chips: a service is a way to reach the machine, never a machine of its own. Three states are
 * stated honestly rather than decorated: no services says nothing (no empty chip); many are bounded
 * (the first few, then `+N` opens the rest); and a name two machines offer is refused in the
 * console's own words instead of being resolved to whichever row came first.
 */
export function DevicePicker({
  devices,
  onChoose,
  fleetRead,
  onRetry,
  onAddMachine
}: {
  devices: Device[];
  onChoose: (id: string) => void;
  /** What the latest `/fleet` read answered. Absent is a confirmed answer for the list in hand. */
  fleetRead?: FleetRead;
  /** Read `/fleet` again after a failed read: the page's Retry, not the shell's poll. */
  onRetry?: () => void;
  /**
   * The product's one Add-a-machine verb (Home's fleet panel owns the enrollment code). A confirmed
   * empty fleet is not a dead end: the picker's sentence already says where machines come from,
   * and this is that door.
   */
  onAddMachine?: () => void;
}) {
  // The row whose full service list is open, and the last ambiguous service an operator pressed.
  const [expanded, setExpanded] = useState<string | null>(null);
  const [refusal, setRefusal] = useState<{ service: string; holders: Device[] } | null>(null);
  const holdersOf = (service: string) =>
    devices.filter((device) => device.services?.includes(service));
  const chooseService = (service: string) => {
    const holders = holdersOf(service);
    if (holders.length > 1) {
      // The console refuses this name too (`AmbiguousService`, 403 `device_not_permitted`): the
      // page must not pick a machine the console would refuse.
      setRefusal({ service, holders });
      return;
    }
    setRefusal(null);
    // The v1 namespace spelling: a service is named `mcp://<name>` (ADR `arch-a3-namespace-design.md`
    // N3). The page parses it back for display; a console that does not advertise the capability is
    // handed the bare name instead, decided where the selection is used.
    onChoose(`mcp://${service}`);
  };

  const fleet = fleetRead ?? { state: "ready" as const };
  if (devices.length === 0) {
    if (fleet.state === "reading") {
      // **THE PAGE RESERVES THE SHAPE, NOT A SENTENCE (the ninety-seventh list).** Measured 2026-11-11 with
      // `/fleet` held 90 s: SIX of the seven pages of this product draw the contract's `loading` atom while a
      // read is held, and this page drew `p.hint` — **the same sentence Home's skeleton carries as its
      // `aria-label`, "Reading the machine list…", in a 52 px card where three 60 px rows will arrive.**
      //
      // The panel's own results page had this hole and the eightieth list fixed it there; the console's Device
      // page was never fixed with it, which is what a list that names ONE occurrence always leaves behind.
      //
      // The rows are this page's own: the picker draws `.picker li` at the `row` atom's inset, so the skeleton
      // reserves THEIR shape — a name and one line of facts, at the card's 8 px rhythm — and the page does not
      // jump from a one-line box to a four-row list when the read answers.
      return (
        <div className="skeleton-list picker-skeleton" aria-label="Reading the machine list" role="status">
          {[0, 1, 2].map((row) => (
            <div className="skeleton-row" key={row}>
              <span className="skeleton skeleton-name" />
              <span className="skeleton skeleton-line" />
            </div>
          ))}
        </div>
      );
    }
    if (fleet.state === "failed") {
      return (
        <div className="notice" role="status">
          <span title={fleet.reason}>The machine list could not be read.</span>
          <button type="button" onClick={() => onRetry?.()}>
            Retry
          </button>
        </div>
      );
    }
    // **AN EMPTY LIST IS THE ATOM'S CARD, NOT A BARE LINE (the ninety-eighth list).** Measured with `/fleet`
    // answering `[]`: this branch drew `p.hint`, and the page's own `.card.device-picker-card` around it padded
    // **16** — so the card was **52 px tall for an 18 px line**, a box hugging its sentence like a label, while the
    // contract's `empty` atom says *"A page with nothing to list shows ONE CARD … the card's corner and padding,
    // start-aligned text, no shadow"*. `.empty-state` IS that atom in this stylesheet — 14/16, start-aligned,
    // no shadow — and the page already draws it as its failed and reading states elsewhere.
    // **AND THE ATOM'S BOX IS ALREADY HERE.** `.card.device-picker-card` paints the atom's own 14/16 — so drawing
    // `.empty-state` inside it would be a card inside a card, the shape the thirty-eighth list removed from
    // Settings. What the branch must stop doing is pretending ONE LINE is a page: it says what it is (a heading),
    // then what to do (the sentence), at the atom's gap u2014 which is what the card's 16 px was always waiting for.
    return (
      <div className="picker-empty">
        <h2 className="picker-empty-title">No machines are enrolled yet</h2>
        <p className="hint">Add one from Home, and it appears here with its own address and version.</p>
        {onAddMachine && (
          <button type="button" className="primary" onClick={onAddMachine}>
            Add a machine
          </button>
        )}
        {onRetry && (
          <button type="button" className="link" onClick={onRetry}>
            Refresh the list
          </button>
        )}
      </div>
    );
  }
  return (
    <>
      {refusal && (
        // The console's own sentence shape for `AmbiguousService`, minus its token scope: this page
        // is the operator, and every machine here is in scope. The name is not resolved.
        <Notice tone="error" action={<button type="button" onClick={() => setRefusal(null)}>Dismiss</button>}>
          device {refusal.service} is ambiguous: it names a service offered by more than one
          machine: {boundedMachines(refusal.holders)}; use the machine id instead
        </Notice>
      )}
      <ul className="picker fleet-picker" aria-label="Choose a machine">
        {devices.map((device) => {
          // **THE STATE IS READ, NOT DECODED.** The picker used to be a coloured dot with an
          // `aria-hidden` dot and the words in `.sr-only`: choosing a machine was choosing a colour.
          // The word is visible now, and the age Home spells out is its title. The version keeps its
          // `v` so it reads as the same fact as the fleet table's column.
          const heard = lastHeardMs(device);
          const state = device.online ? "online" : "offline";
          const age =
            heard === null ? state : `${state} · ${device.online ? "seen" : "last seen"} ${seenAgo(heard)}`;
          const name = machineLabel(device);
          // **NO SERVICES SAYS NOTHING.** An older device registers none and `/fleet` omits the
          // field; an empty chip would be a state the read never claimed.
          const services = device.services ?? [];
          const shown = expanded === device.id ? services : services.slice(0, SERVICES_SHOWN);
          const hidden = services.length - shown.length;
          return (
            <li key={device.id}>
              <span className={"dot " + (device.online ? "dot-ok" : "dot-off")} aria-hidden="true" />
              <div className="picker-machine">
                <strong>{name}</strong>
                <div className="picker-details">
                  <span className={"picker-state" + (device.online ? " ok" : "")} title={age}>
                    {state}
                  </span>
                  {device.version && <span className="chip">v{device.version}</span>}
                </div>
                {services.length > 0 && (
                  // Secondary text: the machine's name above stays the row's subject.
                  <div className="picker-services">
                    {shown.map((service) => {
                      const holders = holdersOf(service).length;
                      return (
                        <button
                          key={service}
                          type="button"
                          className="chip chip-action picker-service"
                          title={
                            holders > 1
                              ? `Offered by ${holders} machines; the console refuses an ambiguous name`
                              : `Choose ${service}`
                          }
                          aria-label={
                            holders > 1
                              ? `Service ${service} is offered by ${holders} machines`
                              : `Choose service ${service} on ${name}`
                          }
                          onClick={() => chooseService(service)}
                        >
                          {service}
                        </button>
                      );
                    })}
                    {hidden > 0 && (
                      <button
                        type="button"
                        className="chip chip-action picker-service picker-service-more"
                        aria-label={`Show ${hidden} more services on ${name}`}
                        onClick={() => setExpanded(device.id)}
                      >
                        +{hidden}
                      </button>
                    )}
                    {expanded === device.id && services.length > SERVICES_SHOWN && (
                      <button
                        type="button"
                        className="chip chip-action picker-service picker-service-more"
                        aria-label={`Show fewer services on ${name}`}
                        onClick={() => setExpanded(null)}
                      >
                        Show fewer
                      </button>
                    )}
                  </div>
                )}
              </div>
              <button
                type="button"
                className="mini"
                aria-label={`Open ${name}`}
                onClick={() => onChoose(device.id)}
              >
                Open
              </button>
            </li>
          );
        })}
      </ul>
    </>
  );
}
