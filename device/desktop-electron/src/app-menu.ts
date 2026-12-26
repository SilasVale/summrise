// THE DESKTOP CHROME'S SHORTCUT MENU (G8-A), AS DATA.
//
// ONE TABLE FOR THE APPLICATION MENU, and the tray's New ▸ submenu mirrors its four Session
// labels/actions (`tray-menu.js`; `test/tray-menu.test.mjs` pins the two equal). The Session/Window
// rows are the established desktop shortcut table verbatim — ids, labels, chords and the one action
// each row performs — because the operator already knows those chords. The old wasm `appMenuJson`
// command ids are NOT revived: these row ids are this table's ids.
//
// BREAK-GLASS AI ROWS (hardening A1, 2026-12-27): the AI section carries Stop AI Work / Resume AI
// Work, the desktop's outside-the-workbench control of all AI work. They call the local operator
// routes (`POST /api/local/operator/stop` and `POST /api/local/operator/pause {scope:"all",
// paused:false}`) and carry no accelerator: stopping AI work is a deliberate click, not a chord
// that can be pressed by accident. The read-only workbench renders no pause/resume control.
//
// HELP/ABOUT (local-first architecture, 2026-12-17 §7): the tray is minimal (Open Summrise · New ▸ ·
// Stop AI Work · Resume AI Work · Check for updates… · Quit Summrise). About/version, diagnostics
// and the desktop data folder live here in the application menu's Help section instead of as tray
// rows. The version is in the About dialog; diagnostics copies the desktop facts; the data folder
// is opened, never written by this host.
//
// THE SHORTCUTS ARE APPLICATION ACCELERATORS, NOT SYSTEM-WIDE HOTKEYS. `main.ts` installs these as
// `Menu.setApplicationMenu(Menu.buildFromTemplate(...))`, and each window hides the menu bar until
// Alt asks for it (`window-chrome.ts`'s `autoHideMenuBar`). System-wide hotkey registration is
// deliberately absent: such a chord steals the keys from every other application on the machine. A
// press reaches the app only while one of its windows is focused, and `main.ts`'s `dispatchMenu`
// refuses to target a browser-session window (an AI-driven arbitrary web page is not an operator surface).
//
// THIS FILE IMPORTS ELECTRON TYPES ONLY, so `node --test` can require the compiled `.js` twin — the
// menu table, the template and the zoom stepping are pure data/functions without Electron.
import type { MenuItemConstructorOptions } from "electron";

/** The four Session rows (G8-B delivers each as a deep-link fragment to the main window). */
export type SessionAction = "new-pty" | "new-ssh" | "new-serial" | "new-browser";

/** The Help rows moved out of the tray: About (with the version), diagnostics copy, data folder. */
export type HelpAction = "about" | "diagnostics" | "logs";

/** The break-glass AI rows (hardening A1): stop all AI work / resume it through the local operator
 *  routes. No accelerator: these are deliberate clicks, not chords. */
export type AiAction = "stop-ai" | "resume-ai";

/** Every action a menu row performs. One row → one action; `dispatchMenu` is exhaustive over this. */
export type MenuAction =
  | SessionAction
  | AiAction
  | "close-window"
  | "reload"
  | "zoom-in"
  | "zoom-out"
  | "zoom-reset"
  | "toggle-devtools"
  | HelpAction;

/** One menu row: the stable id, the label the operator sees, an optional chord and the action. */
export interface MenuRow {
  id: MenuAction;
  label: string;
  accelerator?: string;
  action: MenuAction;
}

/** A named group of rows. In the application menu these are submenus; in the tray the Session rows
 *  render as the New ▸ submenu. */
export interface MenuSection {
  label: string;
  rows: readonly MenuRow[];
}

// THE WINDOW ZOOM RANGE IS THE WINDOW'S OWN, NOT THE EMBEDDED VIEW'S. Ten-percent steps clamped to
// 50–200%, matching menu rows that already promised that range. The embedded browser/dsh views keep
// their policy wasm's own 0.3–3.0 range; `test/app-menu.test.mjs` pins the two apart so nobody
// "unifies" them.
export const ZOOM_MIN = 0.5;
export const ZOOM_MAX = 2.0;
export const ZOOM_STEP = 0.1;

const SECTIONS: readonly MenuSection[] = [
  {
    label: "Session",
    rows: [
      { id: "new-pty", label: "New Terminal", accelerator: "CmdOrCtrl+Shift+T", action: "new-pty" },
      { id: "new-ssh", label: "New SSH Connection\u2026", accelerator: "CmdOrCtrl+Shift+S", action: "new-ssh" },
      { id: "new-serial", label: "New Serial Connection\u2026", accelerator: "CmdOrCtrl+Shift+P", action: "new-serial" },
      { id: "new-browser", label: "New Browser Session\u2026", accelerator: "CmdOrCtrl+Shift+B", action: "new-browser" },
    ],
  },
  {
    label: "Window",
    rows: [
      { id: "close-window", label: "Close Window", accelerator: "Ctrl+W", action: "close-window" },
      { id: "reload", label: "Reload Window", accelerator: "Ctrl+R", action: "reload" },
      { id: "zoom-in", label: "Zoom In", accelerator: "CmdOrCtrl+=", action: "zoom-in" },
      { id: "zoom-out", label: "Zoom Out", accelerator: "CmdOrCtrl+-", action: "zoom-out" },
      { id: "zoom-reset", label: "Reset Zoom to 100%", accelerator: "CmdOrCtrl+0", action: "zoom-reset" },
      { id: "toggle-devtools", label: "Open Developer Tools", accelerator: "CmdOrCtrl+Shift+I", action: "toggle-devtools" },
    ],
  },
  {
    label: "AI",
    rows: [
      { id: "stop-ai", label: "Stop AI Work", action: "stop-ai" },
      { id: "resume-ai", label: "Resume AI Work", action: "resume-ai" },
    ],
  },
  {
    label: "Help",
    rows: [
      { id: "about", label: "About Summrise", action: "about" },
      { id: "diagnostics", label: "Copy Shell Diagnostics", action: "diagnostics" },
      { id: "logs", label: "Open Desktop Data Folder", action: "logs" },
    ],
  },
];

/** The four sections, Session then Window then AI then Help, in display order. */
export function sections(): readonly MenuSection[] {
  return SECTIONS;
}

/** Every row, flattened in display order. */
export function rows(): readonly MenuRow[] {
  return SECTIONS.flatMap((section) => section.rows);
}

/** The next window zoom factor: whole ten-percent steps, rounded to the nearest tenth and clamped to
 *  ZOOM_MIN..ZOOM_MAX. `0.55 + 0.1` rounds to `0.7`, not `0.6` (`((current + delta) * 10).round()/10`). */
export function steppedZoom(current: number, delta: number): number {
  const base = Number.isFinite(current) ? current : 1;
  const step = Number.isFinite(delta) ? delta : 0;
  const next = Math.round((base + step) * 10) / 10;
  return Math.min(Math.max(next, ZOOM_MIN), ZOOM_MAX);
}

/** The Electron menu template: the four sections as submenus whose rows dispatch their action once.
 *  `click` calls `dispatch(action)` with no arguments, so the caller owns what each action DOES (and
 *  `test/app-menu.test.mjs` can click every row without Electron). AI and Help rows carry no
 *  accelerator. */
export function buildAppMenu(dispatch: (action: MenuAction) => void): MenuItemConstructorOptions[] {
  return SECTIONS.map((section) => ({
    label: section.label,
    submenu: section.rows.map((row) => ({
      id: row.id,
      label: row.label,
      ...(row.accelerator ? { accelerator: row.accelerator } : {}),
      click: () => dispatch(row.action),
    })),
  }));
}
