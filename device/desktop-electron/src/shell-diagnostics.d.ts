// The typed twin of `shell-diagnostics.js` (hand-written CJS): the application menu's
// diagnostics/About texts and the desktop data folder. Local-first: the only origin named is this
// machine's local entry.
export interface DesktopFacts {
  version?: string;
  electronVersion?: string;
  health?: string;
  localEntry?: string;
  /** Legacy key kept optional for callers that still pass it; `localEntry` wins. */
  localUrl?: string;
  dataFolder?: string;
}

export function desktopDataFolder(env?: NodeJS.ProcessEnv, userData?: string): string;
export function diagnosticsText(facts: DesktopFacts): string;
export function aboutText(facts: DesktopFacts): string;
