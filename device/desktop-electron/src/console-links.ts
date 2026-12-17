// SESSION DEEP LINKS (G8-B), AS PURE DATA AND DECISIONS.
//
// The four Session rows open the local console on a fragment; those four strings are
// character-for-character the constants below, and the device's own page
// (`device/console-page/web/src/surface-link.ts`) already reads them.
//
// WHERE A LINK GOES:
//   * the target is the MAIN window. There is NO console window in this host and no separate console
//     window code path. The tray's New ▸ submenu and the application menu's Session section deliver
//     the four links; the main window loads this machine's local entry (or the offline page) and
//     never opens the system browser.
//   * on an admitted device page the fragment is delivered with `window.location.hash = <JSON string>`
//     through `executeJavaScript` — the fragment is a JSON literal (data), never interpolated into script.
//   * when the main window is offline, foreign or not loaded yet, the intended entry URL is loaded with
//     the fragment appended instead (`main.ts` owns the URL), and then focused.
//   * delivery never rewrites the hash and never deduplicates: consuming the fragment (canonicalising
//     the hash) is the page's job, so a second click of the same row triggers the form again.
//
// This module imports no Electron runtime and no Node builtin. `main.ts` supplies the window state
// (`mainPageAdmitted`, `offline`) and the URL (the local entry).
// `test/console-links.test.mjs` runs it under plain Node.
import type { SessionAction } from "./app-menu";

/** The four Session deep-link fragments, character for character. */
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
