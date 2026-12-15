// The typed twin of `shell-diagnostics.js` (hand-written CJS): the tray diagnostics/About texts and
// the shell log folder. G7 replaced the remote-console probe with the configured hub origin and
// the local entry; there is no console URL/file source in this host.
export interface ShellFacts {
  version?: string;
  electronVersion?: string;
  health?: string;
  hubOrigin?: string | null;
  hubSource?: string;
  localEntry?: string;
  /** Legacy key kept optional for callers that still pass it; `localEntry` wins. */
  localUrl?: string;
  logFolder?: string;
}

export function hubOriginLabel(hubOrigin: string | null | undefined): string;
export function shellLogFolder(env?: NodeJS.ProcessEnv, userData?: string): string;
export function diagnosticsText(facts: ShellFacts): string;
export function aboutText(facts: ShellFacts): string;
