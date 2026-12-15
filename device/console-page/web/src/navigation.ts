import { useSyncExternalStore } from "react";

/**
 * How an address change was asked for. The mode is the whole history policy:
 *
 * - `enter`  a door in the content (a machine row, a run, a chip, a slice): the place it left is
 *            gone from the screen, so it PUSHES and Back is the only way back.
 * - `switch` a persistent control (rail, bottom bar, Device tab strip, machine menu): the control
 *            stays on screen and one click returns, so it REPLACES; repeated switching cannot
 *            pile up a Back stack.
 * - `form`   a change inside the position (sheet, Screen view, Activity range, tool): the position
 *            has not changed, so it REPLACES.
 *
 * ONE RULE: the address records a POSITION, not a FORM.
 */
export type NavMode = "enter" | "switch" | "form";

/** One named entry's policy, or `none` when it does not write the address at all. */
export type AddressPolicy = NavMode | "none";

/**
 * The console's address policy in one table. It is documentation with a type: every entry here is
 * a decision from the navigation strategy, and a new entry that writes the address belongs here.
 */
export const HISTORY_POLICY = {
  /** The rail, the phone bottom bar and the brand: persistent destinations. */
  rail: "switch",
  /** The Device tab strip: a persistent control inside the machine workspace. */
  deviceTab: "switch",
  /** The machine menu and the Device picker: a scope change, not a new position. */
  machineScope: "form",
  /** A machine row, attention row, selected-machine card or Monitor chip: a door into a machine. */
  openMachine: "enter",
  /** A run row: the run is a position with both a machine and a record. */
  openRun: "enter",
  /** A Home slice (now / failed today / failed machine) or Overview's All activity: a door. */
  activitySlice: "enter",
  /** Overview/Tools/Runs doors to a sibling tab: the tab strip stays, so this is a switch. */
  overviewDoor: "switch",
  /** A sheet, modal or drawer: it never owns an entry and closes when the address moves. */
  sheet: "none",
  /** Screen's desktop/browser view. */
  screenView: "form",
  /** The Activity table's time window. */
  activityRange: "form",
  /** A tray one-shot request: consumed, never written back. */
  oneShot: "form",
  /** A legacy alias canonicalised to its surface. */
  alias: "form",
  /** The sign-in panel: an address, but not a place to return to. */
  signInPanel: "form",
  /** A cold-start deep link: the entry already exists, so boot writes nothing. */
  deepLink: "none"
} as const satisfies Record<string, AddressPolicy>;

/**
 * The address epoch: bumped when the page moved to a DIFFERENT POSITION (a push or switch of ours,
 * or a Back/Forward traversal), never for a form write. Overlays listen to it: an address change
 * closes them, while opening a sheet (a form write) does not close the sheet that was just opened.
 */
let epoch = 0;
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Announce that the address moved to another position. Called by the writer and the reader. */
export function noteAddressChange(): void {
  epoch += 1;
  for (const listener of listeners) listener();
}

/** The current epoch, for code that must react to a position change (overlays). */
export function useAddressEpoch(): number {
  return useSyncExternalStore(
    subscribe,
    () => epoch,
    () => epoch
  );
}

/**
 * The only writer of the console's address.
 *
 * `enter` pushes one entry; `switch` and `form` replace the current one. Writing nothing when the
 * address already is the target keeps a state-driven writer from adding a duplicate entry after a
 * traversal (the entry it just applied is already the address).
 */
export function navigate(mode: NavMode, hash: string): void {
  if (typeof window === "undefined") return;
  // R10: the address already is the target. A Back that landed here must not be written again.
  if (window.location.hash === hash) return;
  const url = window.location.pathname + window.location.search + hash;
  if (mode === "enter") {
    window.history.pushState({ summrise: true, hash }, "", url);
    noteAddressChange();
    return;
  }
  window.history.replaceState(
    { ...(window.history.state ?? {}), summrise: true, hash },
    "",
    url
  );
  if (mode === "switch") noteAddressChange();
}
