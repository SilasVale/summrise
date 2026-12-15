// SESSION DEEP LINKS (G8-B), AS PURE DATA AND DECISIONS.
//
// The Rust shell's four Session rows open the local console on a fragment: `device/shell/src/app.rs:87-90`.
// Those four strings are character-for-character the constants below; the device's own page
// (`device/console-page/web/src/surface-link.ts`) already reads them.
//
// WHERE A LINK GOES (P0, before G7):
//   * the target is the MAIN window. There is NO console window in this shell and no separate console
//     window code path: the tray's "Open console" row stays the degraded remote probe that opens the
//     system browser, not a BrowserWindow.
//   * on an admitted device page the fragment is delivered with `window.location.hash = <JSON string>`
//     through `executeJavaScript` — the fragment is a JSON literal (data), never interpolated into script.
//   * when the main window is offline, foreign or not loaded yet, the intended entry URL is loaded with
//     the fragment appended instead (`main.ts` owns the URL), and then focused.
//   * delivery never rewrites the hash and never deduplicates: consuming the fragment (canonicalising
//     the hash) is the page's job, so a second click of the same row triggers the form again.
//
// This module imports no Electron runtime and no Node builtin. `main.ts` supplies the window state
// (`mainPageAdmitted`, `offline`) and the URL (`devicePageUrl()` in P0; the hub/local selected entry in
// P1). `test/console-links.test.mjs` runs it under plain Node.
import type { SessionAction } from "./app-menu";

/** The Rust shell's four deep-link fragments, character for character (`device/shell/src/app.rs:87-90`). */
export const SESSION_FRAGMENTS: Readonly<Record<SessionAction, string>> = Object.freeze({
  "new-pty": "#device/terminal/new=local",
  "new-ssh": "#device/terminal/new=ssh",
  "new-serial": "#device/terminal/new=serial",
  "new-browser": "#device/browser/open=about%3Ablank",
});

/** The fragment a Session row delivers. */
export function sessionFragment(action: SessionAction): string {
  return SESSION_FRAGMENTS[action];
}

/** The script that sets the fragment on an admitted page: a JSON literal, so quotes, backslashes,
 *  `</script>` and newlines all stay data inside the string. */
export function hashScript(fragment: string): string {
  return "window.location.hash = " + JSON.stringify(fragment) + ";";
}

/** The inputs `main.ts` reads from the main window; this module only decides. */
export interface DeepLinkState {
  mainPageAdmitted: boolean;
  offline: boolean;
}

/** How a fragment reaches the main window: set the hash on an admitted page, else load the entry URL
 *  plus the fragment. There are no console window or console-reachability branches; an offline,
 *  foreign or unloaded main window takes the load path too. */
export function deepLinkTarget(state: DeepLinkState): "hash" | "load" {
  if (state.offline) return "load";
  return state.mainPageAdmitted ? "hash" : "load";
}
