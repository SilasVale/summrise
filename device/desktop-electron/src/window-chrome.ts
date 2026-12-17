// NATIVE WINDOW FRAMES, shared by every BrowserWindow the shell creates.
//
// WHY A MODULE OF ITS OWN: `main.ts` owns the host and device windows, `browser-sessions.ts` owns the
// session windows, and neither may import the other (that is the cycle `browser-sessions.ts`'s seam
// exists to avoid). Chrome is a platform fact, not shell state, so both read it here — and `main.ts`
// gets one place to ask how a shell window is framed.
//
// ONE RULE (local-first architecture, 2026-12-17 §7): every shell window uses the platform's native
// frame. On Windows the OS draws the title bar, drag region, minimise/maximise/close, resize and the
// Alt+Space system menu; the page begins below the caption, so no page content can collide with it.
// Linux and macOS keep their native frames too. There is no hidden titlebar overlay, no frameless
// fallback, no page-drawn caption buttons and no caption IPC. The old overlay/frameless experiment
// is gone with the hub-entry window.
//
// THE APPLICATION MENU IS STILL THE SHORTCUT TABLE (G8-A). Windows and Linux draw a menu bar per
// window; `autoHideMenuBar` keeps it out of the chrome until Alt asks for it, in ONE declaration
// shared by every window role. macOS has no per-window menu bar to hide.
import type { BrowserWindowConstructorOptions } from "electron";

/** BrowserWindow options for this platform. Every window role gets the same native frame. */
export function windowChrome(): BrowserWindowConstructorOptions {
  return process.platform === "darwin" ? {} : { autoHideMenuBar: true };
}
