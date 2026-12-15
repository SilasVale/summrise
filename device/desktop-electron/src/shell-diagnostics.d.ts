// The typed twin of `shell-diagnostics.js` (hand-written CJS): the tray diagnostics/About texts and
// the desktop data folder. G7 replaced the remote-console probe with the configured hub origin and
// the local entry; there is no console URL/file source in this host.
export interface DesktopFacts {
  version?: string;
  electronVersion?: string;
  health?: string;
  hubOrigin?: string | null;
  hubSource?: string;
  localEntry?: string;
  /** Legacy key kept optional for callers that still pass it; `localEntry` wins. */
  localUrl?: string;
  dataFolder?: string;
}

export function hubOriginLabel(hubOrigin: string | null | undefined): string;
export function desktopDataFolder(env?: NodeJS.ProcessEnv, userData?: string): string;
export function diagnosticsText(facts: DesktopFacts): string;
export function aboutText(facts: DesktopFacts): string;
