"use strict";
// WHERE THE TWO SHELL WINDOWS REMEMBER THEMSELVES (G9): placement, size, maximized/fullscreen
// state and the page zoom factor, one record per window — `main` is the device-local page window,
// `host` is the Browser/Harness window. The Electron wiring lives in `main.ts`; this module is the
// pure contract so the placement rules can be tested without Electron.
//
// THE COORDINATES ARE DIP, ALWAYS. `screen` workAreas and `BrowserWindow` x/y/width/height are
// device-independent pixels, so nothing here multiplies or divides by a display's `scaleFactor`:
// a saved record means the same thing when the operator changes Windows display scaling. (The Rust
// shell's `device/shell/src/app/window.rs` stores physical pixels and clamps against the virtual-
// desktop union; this file is the Electron shell's own contract, not a port of that one.)
//
// NO THIRD-PARTY DEPENDENCY. The package has no runtime dependencies and none is added for window
// state: this is hand-written CJS with a `window-state.d.ts` twin for `main.ts`, the same pattern as
// `device-port.js` / `window-chrome.js`. It requires only node's `fs` and `path`, so the node suite
// can import it without Electron.
//
// THE FILE IS `%LOCALAPPDATA%\Summrise\desktop-window.json` (falling back to
// `<userData>\desktop-window.json` when LOCALAPPDATA is missing or empty, e.g. a non-Windows dev
// box). It sits in the same directory as the Rust shell's `window.json` but is a DIFFERENT file:
// the two shells never read each other's geometry, and neither touches the device data directory.
//
// EVERY ENTRY POINT IS TOTAL. `readWindowState` never throws: a missing, unreadable, malformed,
// wrong-version or half-corrupt file answers the defaults, and one bad window key never discards the
// other. `restoreWindowRecord` never throws: an offscreen or unusable record falls back to the
// centred default or is clamped onto a real workArea. `saveWindowRecord` never throws: a failed
// write reports `false` and leaves what was there; a record below the minimum usable size is refused
// rather than written. `main.ts` additionally wraps the flush so a surprise in Electron's window
// APIs can never block quit.
const fs = require("fs");
const path = require("path");

const STATE_VERSION = 1;
// First-run size = the Electron shell's existing 1200x800 (not the Rust shell's 1280x840): the
// route-A window has always opened at this size, and first launch should not change its look.
const WINDOW_DEFAULT = Object.freeze({ width: 1200, height: 800 });
// The minimum usable window: the host page's narrow breakpoint is 760 px and the device page still
// responds at 390 px, so 800x600 leaves a workable viewport below the 36 px title bar. The Rust
// shell's 960x640 belongs to a different (WebView2 console) window, so it is not copied here.
const WINDOW_MIN = Object.freeze({ width: 800, height: 600 });
const ZOOM_MIN = 0.5;
const ZOOM_MAX = 2.0;
// A restored position must leave at least this many DIP of the window visible on ONE workArea on
// each axis. Per-display intersection (not the virtual-desktop union) is what makes a gap between
// monitors count as offscreen.
const MIN_VISIBLE = 64;
const SAVE_DEBOUNCE_MS = 500;
const STATE_NAME = "desktop-window.json";
const STATE_DIR = "Summrise";

function isPlainObject(value) {
    return typeof value === "object" && value !== null && !Array.isArray(value);
}
function finiteNumber(value) {
    return typeof value === "number" && Number.isFinite(value);
}
function clamp(value, min, max) {
    return Math.min(Math.max(value, min), max);
}
/** A zoom factor in the shell's range; anything non-numeric (or not finite) means 100%. */
function zoomOf(value) {
    if (!finiteNumber(value)) return 1;
    return clamp(value, ZOOM_MIN, ZOOM_MAX);
}
/** Rounded positive integer, or undefined when the value is not a usable positive number. */
function wholePositive(value) {
    if (!finiteNumber(value) || value <= 0) return undefined;
    const rounded = Math.round(value);
    return rounded >= 1 ? rounded : undefined;
}
function normalizedSize(value, fallback) {
    const size = wholePositive(value);
    return size === undefined ? fallback : size;
}
function normalizedCoordinate(value, fallback) {
    return finiteNumber(value) ? Math.round(value) : fallback;
}

/** `%LOCALAPPDATA%\Summrise\desktop-window.json`, or `<userData>\desktop-window.json` without it.
 *  `env` is a parameter so a test can point the answer at a temp directory, like `device-port.js`. */
function windowStatePath(env, userData) {
    const localAppData = env && typeof env.LOCALAPPDATA === "string" ? env.LOCALAPPDATA.trim() : "";
    if (localAppData) return path.join(localAppData, STATE_DIR, STATE_NAME);
    return path.join(userData, STATE_NAME);
}

/** One window key as a complete record, or undefined when the key is not an object at all.
 *  Missing/invalid fields fall back field-by-field: size -> defaults, position -> "no position"
 *  (the caller centres it), booleans -> false, fullscreen wins over maximized, zoom -> 1/clamped. */
function normalizeRecord(raw, defaults) {
    if (!isPlainObject(raw)) return undefined;
    const fallbackWidth = normalizedSize(defaults && defaults.width, WINDOW_DEFAULT.width);
    const fallbackHeight = normalizedSize(defaults && defaults.height, WINDOW_DEFAULT.height);
    const fullscreen = raw.fullscreen === true;
    const record = {
        width: normalizedSize(raw.width, fallbackWidth),
        height: normalizedSize(raw.height, fallbackHeight),
        maximized: fullscreen ? false : raw.maximized === true,
        fullscreen,
        zoomFactor: zoomOf(raw.zoomFactor),
    };
    if (finiteNumber(raw.x) && finiteNumber(raw.y)) {
        record.x = Math.round(raw.x);
        record.y = Math.round(raw.y);
    }
    return record;
}

/** The versioned state document. Never throws: a missing/unreadable/malformed/wrong-version file
 *  answers `{ version: 1 }`, and a corrupt key is dropped without touching a healthy sibling key.
 *  A bad file is not deleted — the next save naturally overwrites it. */
function readWindowState(file) {
    let raw;
    try {
        raw = JSON.parse(fs.readFileSync(file, "utf8"));
    } catch {
        return { version: STATE_VERSION };
    }
    if (!isPlainObject(raw) || raw.version !== STATE_VERSION) return { version: STATE_VERSION };
    const state = { version: STATE_VERSION };
    for (const key of ["main", "host"]) {
        const record = normalizeRecord(raw[key], WINDOW_DEFAULT);
        if (record) state[key] = record;
    }
    return state;
}

/** A display's workArea in DIP as usable integers; anything malformed is skipped. `scaleFactor` is
 *  deliberately not read: geometry is already DIP and the algorithm never rescales it. */
function usableArea(area) {
    if (!isPlainObject(area)) return undefined;
    if (!finiteNumber(area.x) || !finiteNumber(area.y)) return undefined;
    const width = wholePositive(area.width);
    const height = wholePositive(area.height);
    if (width === undefined || height === undefined) return undefined;
    return { x: Math.round(area.x), y: Math.round(area.y), width, height };
}

function clampPlacedSize(width, height, area) {
    const minWidth = Math.min(WINDOW_MIN.width, area.width);
    const minHeight = Math.min(WINDOW_MIN.height, area.height);
    return {
        width: clamp(Math.round(width), minWidth, area.width),
        height: clamp(Math.round(height), minHeight, area.height),
    };
}

function centeredIn(area, width, height) {
    return {
        x: area.x + Math.round((area.width - width) / 2),
        y: area.y + Math.round((area.height - height) / 2),
        width,
        height,
    };
}

/** Where a window with this record should open. `displays` are the screen workAreas in DIP, the
 *  primary display first. Returns `{ bounds, maximized, fullscreen, zoomFactor }`.
 *
 *  Rules (per the taskbook): no record (or no position) -> default size, centred on displays[0];
 *  otherwise pick the workArea with the largest intersection with the RECORD-size rectangle and
 *  require at least MIN_VISIBLE DIP on each axis, else fall back to the centred default; clamp the
 *  size to [WINDOW_MIN, workArea] (a workArea smaller than the minimum wins) and shift a partly
 *  offscreen position back onto the chosen workArea. `maximized`/`fullscreen`/`zoomFactor` are
 *  returned unchanged (normalized), so an offscreen placement still restores maximized/zoom. */
function restoreWindowRecord(record, displays, defaults) {
    const fallback = isPlainObject(defaults) ? defaults : WINDOW_DEFAULT;
    const areas = [];
    if (Array.isArray(displays)) {
        for (const candidate of displays) {
            const area = usableArea(candidate);
            if (area) areas.push(area);
        }
    }
    const normalized = normalizeRecord(record, fallback);
    const defaultWidth = normalizedSize(fallback.width, WINDOW_DEFAULT.width);
    const defaultHeight = normalizedSize(fallback.height, WINDOW_DEFAULT.height);
    const flags = normalized
        ? { maximized: normalized.maximized, fullscreen: normalized.fullscreen, zoomFactor: normalized.zoomFactor }
        : { maximized: false, fullscreen: false, zoomFactor: 1 };

    const placeDefault = () => {
        if (areas.length === 0) return { x: 0, y: 0, width: defaultWidth, height: defaultHeight };
        const area = areas[0];
        const size = clampPlacedSize(defaultWidth, defaultHeight, area);
        return centeredIn(area, size.width, size.height);
    };

    // No record at all: the default placement (defaults size, centred on the primary display).
    if (!normalized) return { bounds: placeDefault(), ...flags };

    // A record with no usable position: keep its (clamped) size and centre it on displays[0].
    if (normalized.x === undefined || normalized.y === undefined) {
        if (areas.length === 0) {
            return { bounds: { x: 0, y: 0, width: normalized.width, height: normalized.height }, ...flags };
        }
        const area = areas[0];
        const size = clampPlacedSize(normalized.width, normalized.height, area);
        return { bounds: centeredIn(area, size.width, size.height), ...flags };
    }

    // Choose the workArea the remembered rectangle overlaps most. Ties keep the earlier (primary)
    // display. Only WORKAREA overlap counts: the space between two monitors is not visible.
    const rect = { x: normalized.x, y: normalized.y, width: normalized.width, height: normalized.height };
    let best = null;
    for (const zone of areas) {
        const overlapWidth = Math.max(0, Math.min(rect.x + rect.width, zone.x + zone.width) - Math.max(rect.x, zone.x));
        const overlapHeight = Math.max(0, Math.min(rect.y + rect.height, zone.y + zone.height) - Math.max(rect.y, zone.y));
        const overlapArea = overlapWidth * overlapHeight;
        if (!best || overlapArea > best.overlapArea) best = { zone, overlapWidth, overlapHeight, overlapArea };
    }
    if (!best || best.overlapWidth < MIN_VISIBLE || best.overlapHeight < MIN_VISIBLE) {
        return { bounds: placeDefault(), ...flags };
    }

    // Clamp the size to the chosen workArea, then SHIFT a partly offscreen position back inside it
    // rather than discarding the remembered position.
    const size = clampPlacedSize(rect.width, rect.height, best.zone);
    return {
        bounds: {
            x: clamp(rect.x, best.zone.x, best.zone.x + best.zone.width - size.width),
            y: clamp(rect.y, best.zone.y, best.zone.y + best.zone.height - size.height),
            width: size.width,
            height: size.height,
        },
        ...flags,
    };
}

/** The record for a live window. Takes the small structural shape it needs (not a BrowserWindow) so
 *  the node suite can call it directly. `getNormalBounds()` — never `getBounds()` — is the restore
 *  target: a maximized window's `getBounds()` is the maximized rectangle. Fullscreen wins over
 *  maximized here too, and the zoom factor is clamped to the shell range. */
function recordWindow(win, zoomFactor) {
    let bounds = { x: 0, y: 0, width: WINDOW_DEFAULT.width, height: WINDOW_DEFAULT.height };
    try {
        const normal = win.getNormalBounds();
        if (normal && typeof normal === "object") {
            bounds = {
                x: normalizedCoordinate(normal.x, 0),
                y: normalizedCoordinate(normal.y, 0),
                width: normalizedSize(normal.width, WINDOW_DEFAULT.width),
                height: normalizedSize(normal.height, WINDOW_DEFAULT.height),
            };
        }
    } catch { /* a window going away records the fallback rectangle; flush is best-effort */ }
    let fullscreen = false;
    try { fullscreen = win.isFullScreen() === true; } catch { fullscreen = false; }
    let maximized = false;
    try { maximized = !fullscreen && win.isMaximized() === true; } catch { maximized = false; }
    return {
        x: bounds.x,
        y: bounds.y,
        width: bounds.width,
        height: bounds.height,
        maximized,
        fullscreen,
        zoomFactor: zoomOf(zoomFactor),
    };
}

/** Merge one window's record into the state file and write it atomically. The other window's
 *  record is preserved. Returns true on success and false on any failure — never throws, never
 *  blocks exit. An unusable width/height (< WINDOW_MIN or non-finite) is refused before touching
 *  the disk, so a transient bad value cannot overwrite a good record. Writes go to `file + ".tmp"`
 *  then rename over `file`; if that fails, a direct write is attempted. */
function saveWindowRecord(file, key, record) {
    try {
        if (key !== "main" && key !== "host") return false;
        if (!isPlainObject(record)) return false;
        const width = wholePositive(record.width);
        const height = wholePositive(record.height);
        if (width === undefined || height === undefined) return false;
        if (width < WINDOW_MIN.width || height < WINDOW_MIN.height) return false;
        const fullscreen = record.fullscreen === true;
        const clean = {
            x: normalizedCoordinate(record.x, 0),
            y: normalizedCoordinate(record.y, 0),
            width,
            height,
            maximized: fullscreen ? false : record.maximized === true,
            fullscreen,
            zoomFactor: zoomOf(record.zoomFactor),
        };
        const current = readWindowState(file);
        const next = { version: STATE_VERSION, main: current.main, host: current.host };
        next[key] = clean;
        const text = `${JSON.stringify(next, null, 2)}\n`;
        const temp = `${file}.tmp`;
        let tempWritten = false;
        try {
            fs.mkdirSync(path.dirname(file), { recursive: true });
            fs.writeFileSync(temp, text, "utf8");
            tempWritten = true;
            fs.renameSync(temp, file);
            return true;
        } catch {
            if (tempWritten) {
                try { fs.unlinkSync(temp); } catch { /* best effort: the direct write may still work */ }
            }
            try {
                fs.writeFileSync(file, text, "utf8");
                return true;
            } catch {
                return false;
            }
        }
    } catch {
        return false;
    }
}

module.exports = {
    STATE_VERSION,
    WINDOW_DEFAULT,
    WINDOW_MIN,
    ZOOM_MIN,
    ZOOM_MAX,
    MIN_VISIBLE,
    SAVE_DEBOUNCE_MS,
    STATE_NAME,
    STATE_DIR,
    windowStatePath,
    readWindowState,
    restoreWindowRecord,
    recordWindow,
    saveWindowRecord,
};
