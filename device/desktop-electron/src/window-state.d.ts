// The typed twin of `window-state.js` (hand-written CJS, like `device-port`/`window-chrome`).
// `main.ts` imports the runtime from the `.js` file and typechecks against this declaration; the
// node suite imports the `.js` directly, so both halves describe the same contract.
export interface WindowBounds { x: number; y: number; width: number; height: number }
export interface WindowRecord extends WindowBounds {
  maximized: boolean;
  fullscreen: boolean;
  zoomFactor: number;
  /** Per-origin zoom (additive on version 1); absent on legacy records. `file://` pages use `"file://"`. */
  zoomByOrigin?: Record<string, number>;
}
export interface WindowDefaults { width: number; height: number }
/** A display workArea in DIP. Any `scaleFactor` a caller passes is ignored: geometry is DIP. */
export interface DisplayArea { x: number; y: number; width: number; height: number }
export interface WindowStateFile { version: number; main?: unknown; host?: unknown }
export interface RestoredWindow {
  bounds: WindowBounds;
  maximized: boolean;
  fullscreen: boolean;
  zoomFactor: number;
  /** Validated per-origin zoom map, present only when the record carried one. */
  zoomByOrigin?: Record<string, number>;
}
export type WindowKey = "main" | "host";

/** `%LOCALAPPDATA%\Summrise\desktop-window.json`, or `<userData>\desktop-window.json` without it. */
export function windowStatePath(env: NodeJS.ProcessEnv, userData: string): string;
/** The persisted zoom key for a loaded URL: http(s) origin, `"file://"` for file pages, `""` otherwise. */
export function zoomOriginOf(url: string): string;
/** Versioned state document; never throws (missing/corrupt/wrong-version -> `{ version: 1 }`). */
export function readWindowState(file: string): WindowStateFile;
/** Place a record on the display workAreas in DIP; never throws. */
export function restoreWindowRecord(
  record: unknown,
  displays: DisplayArea[],
  defaults: WindowDefaults,
): RestoredWindow;
/** The record for a live window: normal bounds, maximized/fullscreen (mutually exclusive) and zoom. */
export function recordWindow(
  win: {
    getNormalBounds(): WindowBounds;
    isMaximized(): boolean;
    isFullScreen(): boolean;
  },
  zoomFactor: number,
): WindowRecord;
/** The factor to apply for a loaded origin: the saved per-origin entry, else the legacy `zoomFactor`. */
export function zoomForOrigin(
  record: { zoomFactor?: number; zoomByOrigin?: Record<string, number> } | null | undefined,
  origin: string,
): number;
/** A copy of `record` with `zoomByOrigin[origin] = zoom` (new origin first, capped) and `zoomFactor = zoom`. */
export function recordZoom(record: WindowRecord, origin: string, zoom: number): WindowRecord;
/** Merge one window's record into the state file; returns whether the write landed. Never throws. */
export function saveWindowRecord(file: string, key: WindowKey, record: WindowRecord): boolean;

export const STATE_VERSION: number;
export const WINDOW_DEFAULT: WindowDefaults;
export const WINDOW_MIN: WindowDefaults;
export const ZOOM_MIN: number;
export const ZOOM_MAX: number;
export const ZOOM_ORIGIN_CAP: number;
export const MIN_VISIBLE: number;
export const SAVE_DEBOUNCE_MS: number;
export const STATE_NAME: string;
export const STATE_DIR: string;
