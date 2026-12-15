// Platform-native window chrome, shared by every BrowserWindow the shell creates.
//
// WHY A MODULE OF ITS OWN: `main.ts` owns the host and device windows, `browser-sessions.ts` owns the
// session windows, and neither may import the other (that is the cycle `browser-sessions.ts`'s seam
// exists to avoid). Chrome is a platform fact, not shell state, so both read it here — and `main.ts`
// gets one place to ask whether the host window needs OUR caption buttons.
//
// THREE RULES, ALL FROM THE DECISION MEMO (`.superpowers/sdd/round36-release/shell-chrome-feasibility.md`):
//   1. macOS: `hiddenInset` — the OS draws traffic lights and the page extends into the title bar.
//   2. Windows 11 (22H2+, build >= 22000): `hidden` + WCO, colours from the LIGHT token sheet, so the
//      OS draws caption buttons and keeps the native system menu (Alt+Space).
//   3. Windows 10 / `SUMMRISE_CUSTOM_CAPTION=1`: frameless HOST window only. The host is the ONE window
//      with the narrow preload, so it is the only one that can drive self-drawn caption buttons through
//      the shell's IPC door. The device page and arbitrary-page session windows KEEP THEIR NATIVE FRAME
//      — they have no bridge and must never be left without a way to close.
// Linux keeps Chromium's native frame: no chrome option is applied there.
import * as os from "os";
import type { BrowserWindowConstructorOptions } from "electron";

export type ChromeKind = "host" | "device" | "session";

const WIN11_BUILD = 22000;
/** S5 canvas/paper and ink — the SAME literals the first-frame contract pins in `main.{ts,js}`. */
const CANVAS = "#f3f0e8";
const INK = "#1d1c1a";

function win11(): boolean {
  const parts = os.release().split(".").map(Number);
  return parts[0] === 10 && (parts[2] ?? 0) >= WIN11_BUILD;
}

/** Whether the host page must draw its own min/max/close buttons in the 36px title bar. */
export function customCaption(kind: ChromeKind): boolean {
  return process.platform === "win32" && kind === "host" &&
    (process.env.SUMMRISE_CUSTOM_CAPTION === "1" || !win11());
}

/** BrowserWindow options for this platform and window role. No preload, sandbox or policy change. */
export function windowChrome(kind: ChromeKind): BrowserWindowConstructorOptions {
  if (process.platform === "darwin") {
    return { titleBarStyle: "hiddenInset", trafficLightPosition: { x: 16, y: 12 } };
  }
  // THE APPLICATION MENU IS THE SHORTCUT TABLE (G8-A). Windows and Linux draw a menu bar per window;
  // `autoHideMenuBar` keeps it out of the chrome until Alt asks for it, in ONE declaration shared by
  // every window role below. macOS has no per-window menu bar to hide, so its inset branch is unchanged.
  const menuBar: BrowserWindowConstructorOptions = { autoHideMenuBar: true };
  if (process.platform === "win32") {
    if (process.env.SUMMRISE_CUSTOM_CAPTION !== "1" && win11()) {
      return {
        ...menuBar,
        titleBarStyle: "hidden",
        titleBarOverlay: { color: CANVAS, symbolColor: INK, height: 36 },
      };
    }
    // Only the preload-bearing host can drive DOM caption buttons. A frameless device page or a page
    // loaded from the internet would have no way to close at all.
    return kind === "host" ? { ...menuBar, frame: false } : menuBar;
  }
  return menuBar;
}

/** What the renderer needs to lay out the header: OS and whether our caption cluster is live. */
export function chromeMode(kind: ChromeKind): { platform: string; frameless: boolean } {
  return { platform: process.platform, frameless: customCaption(kind) };
}
