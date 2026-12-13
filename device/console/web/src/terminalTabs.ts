import { compactAge } from "./age";
import { terminalRenameDecision, terminalTabLabelDecision, terminalTitleFromInputDecision } from "./logic";

/**
 * A terminal tab's identity.
 *
 * A tab is a device session plus a name a person can recognise. The name is console-local: renaming
 * one changes no device session and sends no call. A tab the operator has not renamed carries no
 * title at all — its label derives the kind and the session's age at render time, rather than
 * storing a generated string that would have to be rewritten as the age grows.
 */
export type Tab = {
  key: string;
  session: string;
  kind: string;
  /**
   * The name the operator typed, exactly; `null` means "no name of its own" and the label is
   * generated from `kind` and `startedAtMs`. Keeping this distinct from a generated string is what
   * makes a rename survive the next render and a generated label never overwrite it.
   */
  title: string | null;
  /**
   * When the device created the session, from `terminal.list`; a session this page opened has the
   * page's clock at the moment the device answered. The session card reads it as an age; a tab from
   * a list that did not say keeps it undefined rather than inventing a start.
   */
  startedAtMs?: number;
};

/**
 * What a tab says: the operator's name when there is one, otherwise the kind and the session's age.
 *
 * **THE PAGE DOES NOT TICK FOR THIS LABEL.** It has no interval that re-renders the strip; the age
 * is computed from the clock every time React renders the tab, so any state change (a poll fault, a
 * new tab, a refreshed session list) brings it up to date without a timer whose only job is a label.
 * A session whose start the device did not report says only its kind: a missing start is not a
 * licence to invent an age.
 *
 * The branch choice is Rust's (`terminal_tab_label_json` in device/console-logic, via `./logic`);
 * the age spelling stays the format family's and is computed here from the page clock only when
 * the start is a number, so Rust never invents one.
 */
export function tabLabel(tab: Tab, nowMs: number): string {
  const ageSpelling = typeof tab.startedAtMs === "number" ? compactAge(nowMs - tab.startedAtMs) : null;
  return terminalTabLabelDecision(tab, ageSpelling);
}

/** What the rename field means: trimmed, runs collapsed, empty means "no custom title", at most 60 chars. */
export function titleFromInput(value: string): string | null {
  return terminalTitleFromInputDecision(value);
}

/**
 * Replace one tab's title; `null` clears it and lets the generated label return.
 *
 * Rust decides which tabs the key matches (`terminal_rename_decision_json`); the replacement is
 * applied here to the shell's own tab objects, so untouched tabs keep their identity and an
 * absent key still returns an unchanged copy.
 */
export function renameTab(tabs: readonly Tab[], key: string, title: string | null): Tab[] {
  const replaced = terminalRenameDecision(tabs, key);
  if (!replaced.some(Boolean)) return [...tabs];
  return tabs.map((tab, index) => (replaced[index] ? { ...tab, title } : tab));
}
