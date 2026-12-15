// WINDOW STATE AS A PURE MODULE AND THE WIRING PINS THAT KEEP IT HONEST (G9).
//
// `main.ts` imports electron, so this node-only suite cannot import it. Placement, validation,
// recording and the merge-write are asserted on `src/window-state.js` — the file Electron actually
// loads — while `test/main-lifecycle.test.mjs` exercises the real BrowserWindow wiring through the
// fork fixture. The source pins at the bottom keep both windows restoring before they show.
//
// Every geometry literal here is DIP, exactly as `screen` and `BrowserWindow` speak it. The state
// file is `%LOCALAPPDATA%\Summrise\desktop-window.json`, beside — and distinct from — the Rust
// shell's `window.json`; nothing in this suite touches the real `%LOCALAPPDATA%`.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { readFileSync } from "node:fs";

import {
  STATE_VERSION, WINDOW_DEFAULT, WINDOW_MIN, ZOOM_MIN, ZOOM_MAX,
  SAVE_DEBOUNCE_MS, STATE_NAME, STATE_DIR,
  windowStatePath, readWindowState, restoreWindowRecord, recordWindow, saveWindowRecord,
} from "../src/window-state.js";

const ROOT = new URL("../", import.meta.url);
const read = (p) => readFileSync(new URL(p, ROOT), "utf8");

// A normal primary display and a record fully inside it. `scaleFactor` rides along only so the DPI
// test can prove it is ignored: `screen` workAreas and `BrowserWindow` bounds are both DIP.
const PRIMARY = { x: 0, y: 0, width: 1920, height: 1040, scaleFactor: 1 };
const RECORD = {
  x: 100, y: 100, width: 1000, height: 700,
  maximized: false, fullscreen: false, zoomFactor: 1,
};
const defaultBounds = (area = PRIMARY) => ({
  x: area.x + Math.round((area.width - WINDOW_DEFAULT.width) / 2),
  y: area.y + Math.round((area.height - WINDOW_DEFAULT.height) / 2),
  width: WINDOW_DEFAULT.width,
  height: WINDOW_DEFAULT.height,
});

/** A temp directory plus the state-file path inside it, removed when the test ends. */
function tempState(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "summrise-window-state-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return { dir, file: path.join(dir, STATE_DIR, STATE_NAME) };
}
function writeRaw(file, text) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text, "utf8");
}

test("a missing file answers the defaults", (t) => {
  const { file } = tempState(t);
  assert.deepEqual(readWindowState(file), { version: STATE_VERSION }, "no file is an empty versioned document");
  assert.deepEqual(
    restoreWindowRecord(undefined, [PRIMARY], WINDOW_DEFAULT),
    {
      bounds: defaultBounds(),
      maximized: false,
      fullscreen: false,
      zoomFactor: 1,
    },
    "a fresh install opens 1200x800, centred on the primary display instead of Rust's 1280x840",
  );
  assert.equal(WINDOW_DEFAULT.width, 1200, "the first-run size stays the Electron shell's, not the Rust shell's");
  assert.equal(WINDOW_DEFAULT.height, 800);
});

test("a corrupt file falls back instead of throwing", (t) => {
  const { file } = tempState(t);
  for (const text of ["", "{", "[]", "null", '{"version":2}', '{"version":1,"main":null}', '{"version":1,"main":[]}']) {
    writeRaw(file, text);
    let state;
    assert.doesNotThrow(() => { state = readWindowState(file); }, `reading ${JSON.stringify(text)} must never throw`);
    assert.equal(state.version, STATE_VERSION, `${JSON.stringify(text)} answers the current version`);
    assert.equal(state.main, undefined, `${JSON.stringify(text)} has no usable main record`);
    assert.equal(state.host, undefined, `${JSON.stringify(text)} has no usable host record`);
    assert.equal(fs.existsSync(file), true, `${JSON.stringify(text)} is left on disk for the next save to overwrite`);
  }
  // A well-formed document whose `main` is not an object keeps `version` and drops only that key.
  writeRaw(file, '{"version":1,"main":"x"}');
  assert.deepEqual(readWindowState(file), { version: STATE_VERSION });
});

test("a remembered size is clamped to the usable range", () => {
  const place = (width, height) => restoreWindowRecord({ width, height }, [PRIMARY], WINDOW_DEFAULT).bounds;
  assert.equal(place(10, 700).width, WINDOW_MIN.width, "a tiny remembered width grows to the 800 DIP floor");
  assert.equal(place(1000, 10).height, WINDOW_MIN.height, "a tiny remembered height grows to the 600 DIP floor");
  assert.equal(place(10000, 700).width, PRIMARY.width, "a huge remembered width shrinks to the display's workArea width");
  assert.equal(place(1000, 10000).height, PRIMARY.height, "a huge remembered height shrinks to the display's workArea height");
  assert.deepEqual(place(10, 10), {
    x: Math.round((PRIMARY.width - WINDOW_MIN.width) / 2),
    y: Math.round((PRIMARY.height - WINDOW_MIN.height) / 2),
    width: WINDOW_MIN.width,
    height: WINDOW_MIN.height,
  }, "a clamped size is still centred in the workArea");
  // A workArea smaller than the minimum wins over the minimum: no window is forced off-screen.
  const tiny = { x: 0, y: 0, width: 640, height: 480 };
  assert.deepEqual(restoreWindowRecord({ width: 1200, height: 800 }, [tiny], WINDOW_DEFAULT).bounds,
    { x: 0, y: 0, width: 640, height: 480 }, "a workArea below the minimum shrinks the window to itself");
});

test("an offscreen position is not restored", () => {
  for (const x of [3000, -5000]) {
    const restored = restoreWindowRecord({ ...RECORD, x, y: 100 }, [PRIMARY], WINDOW_DEFAULT);
    assert.deepEqual(restored.bounds, defaultBounds(), `a position at x=${x} falls back to the centred default`);
    assert.notEqual(restored.bounds.x, x, "the offscreen coordinate is never reused");
  }
  // The fallback still honours the saved flags and zoom: only the placement is reset.
  const flags = restoreWindowRecord({ ...RECORD, x: 3000, maximized: true, zoomFactor: 1.4 }, [PRIMARY], WINDOW_DEFAULT);
  assert.equal(flags.maximized, true);
  assert.equal(flags.zoomFactor, 1.4);
});

test("a partly offscreen position is shifted back onto the display", () => {
  const restored = restoreWindowRecord({ ...RECORD, x: 1500, y: -100, width: 1200, height: 800 }, [PRIMARY], WINDOW_DEFAULT);
  assert.equal(restored.bounds.x, 720, "x=1500 with a 1200 DIP width is shifted to 1920-1200 instead of being discarded");
  assert.equal(restored.bounds.y, 0, "y=-100 is shifted to the top edge of the workArea");
  assert.equal(restored.bounds.width, 1200);
  assert.equal(restored.bounds.height, 800);
});

test("a gap between displays is not a visible position", () => {
  // Two displays with a 280 DIP gap between them. The record pokes 20 DIP into the left display and
  // not at all into the right one: a virtual-desktop union would call it visible, a per-workArea
  // intersection must not (MIN_VISIBLE is 64).
  const displays = [
    { x: 0, y: 0, width: 1920, height: 1040, scaleFactor: 1 },
    { x: 2200, y: 0, width: 1920, height: 1040, scaleFactor: 1 },
  ];
  const restored = restoreWindowRecord({ ...RECORD, x: 1900, y: 100, width: 200, height: 300 }, displays, WINDOW_DEFAULT);
  assert.deepEqual(restored.bounds, defaultBounds(displays[0]), "20 DIP of overlap in a gap is offscreen, so the default placement wins");
  assert.notEqual(restored.bounds.x, 1900);
  // A record that really is on the second display stays there, and one pushed past its right edge is
  // shifted back onto THAT display (not yanked to the primary one).
  assert.deepEqual(restoreWindowRecord({ ...RECORD, x: 2300, y: 100, width: 1000, height: 700 }, displays, WINDOW_DEFAULT).bounds,
    { x: 2300, y: 100, width: 1000, height: 700 }, "a record fully inside the second display restores there unchanged");
  assert.equal(restoreWindowRecord({ ...RECORD, x: 4000, y: 100, width: 1000, height: 700 }, displays, WINDOW_DEFAULT).bounds.x, 3120,
    "x=4000 on the second display is shifted to 2200+1920-1000, keeping the window on the display it was on");
});

test("dpi scaled displays are compared in dip", () => {
  const record = { ...RECORD, x: 100, y: 80, width: 1000, height: 700 };
  const results = [1, 1.5, 2].map((scaleFactor) =>
    restoreWindowRecord(record, [{ x: 0, y: 0, width: 1280, height: 720, scaleFactor }], WINDOW_DEFAULT));
  for (const result of results.slice(1)) {
    assert.deepEqual(result, results[0], "the same DIP record on the same workArea restores identically at every scale factor");
  }
  assert.equal(results[0].bounds.width, 1000,
    "a 1000 DIP width must not be multiplied by 1.5 and clamped up to the 1280 DIP workArea");
  assert.equal(results[0].bounds.height, 700);
  assert.equal(results[0].bounds.x, 100);
  assert.equal(results[0].bounds.y, 20, "the 700 DIP height is clamped to the 720 DIP workArea's bottom edge");
});

test("each window has its own record", (t) => {
  const { file } = tempState(t);
  assert.equal(saveWindowRecord(file, "main", RECORD), true);
  const onDisk = JSON.parse(fs.readFileSync(file, "utf8"));
  onDisk.host = "not an object";
  fs.writeFileSync(file, JSON.stringify(onDisk), "utf8");
  const state = readWindowState(file);
  assert.deepEqual(state.main, RECORD, "the healthy main key is untouched by the bad host key");
  assert.equal(state.host, undefined, "the bad host key is dropped, not guessed at");
  assert.deepEqual(restoreWindowRecord(state.host, [PRIMARY], WINDOW_DEFAULT).bounds, defaultBounds(),
    "the host window falls back to the default placement on its own");
});

test("fullscreen wins over maximized on restore", (t) => {
  const { file } = tempState(t);
  const restored = restoreWindowRecord({ ...RECORD, maximized: true, fullscreen: true }, [PRIMARY], WINDOW_DEFAULT);
  assert.equal(restored.maximized, false, "fullscreen and maximized are mutually exclusive: fullscreen wins");
  assert.equal(restored.fullscreen, true);
  writeRaw(file, JSON.stringify({ version: 1, main: { ...RECORD, maximized: true, fullscreen: true } }));
  const state = readWindowState(file);
  assert.equal(state.main.maximized, false, "the reader applies the same exclusivity as the restore");
  assert.equal(state.main.fullscreen, true);
});

test("a zoom factor outside the shell range is clamped", (t) => {
  const { file } = tempState(t);
  assert.equal(ZOOM_MIN, 0.5);
  assert.equal(ZOOM_MAX, 2.0);
  for (const [input, expected] of [[0.1, ZOOM_MIN], [9, ZOOM_MAX], [1.5, 1.5]]) {
    writeRaw(file, JSON.stringify({ version: 1, main: { ...RECORD, zoomFactor: input } }));
    const state = readWindowState(file);
    assert.equal(state.main.zoomFactor, expected, `zoom ${input} is clamped on read`);
    assert.equal(restoreWindowRecord(state.main, [PRIMARY], WINDOW_DEFAULT).zoomFactor, expected, `zoom ${input} is clamped on restore`);
  }
  for (const nonNumber of [Number.NaN, "1.2", null, undefined]) {
    const direct = restoreWindowRecord({ ...RECORD, zoomFactor: nonNumber }, [PRIMARY], WINDOW_DEFAULT);
    assert.equal(direct.zoomFactor, 1, `zoom ${String(nonNumber)} is not a number and restores as 100%`);
    writeRaw(file, JSON.stringify({ version: 1, main: { ...RECORD, zoomFactor: nonNumber } }));
    assert.equal(readWindowState(file).main.zoomFactor, 1, `zoom ${String(nonNumber)} reads back as 100%`);
  }
  assert.equal(restoreWindowRecord(undefined, [PRIMARY], WINDOW_DEFAULT).zoomFactor, 1, "no record means 100%");
});

test("the state file sits beside the rust shell window file", () => {
  assert.equal(STATE_NAME, "desktop-window.json");
  assert.equal(STATE_DIR, "Summrise");
  const statePath = windowStatePath({ LOCALAPPDATA: "/tmp/la" }, "/tmp/ud");
  assert.equal(statePath, path.join("/tmp/la", "Summrise", "desktop-window.json"),
    "the state file lives under %LOCALAPPDATA%\\Summrise");
  assert.notEqual(statePath, path.join("/tmp/la", "Summrise", "window.json"),
    "the Electron shell never reads or writes the Rust shell's window.json");
  assert.equal(statePath.endsWith("window.json"), true, "the filename still names the window record");
  assert.equal(statePath.endsWith("desktop-window.json"), true);
  for (const env of [{}, { LOCALAPPDATA: "" }, { LOCALAPPDATA: "   " }]) {
    assert.equal(windowStatePath(env, "/tmp/ud"), path.join("/tmp/ud", "desktop-window.json"),
      `a missing/empty LOCALAPPDATA falls back to userData (${JSON.stringify(env)})`);
  }
});

test("a write merges the other window and round-trips", (t) => {
  const { file } = tempState(t);
  const host = { x: 120, y: 80, width: 900, height: 650, maximized: true, fullscreen: false, zoomFactor: 1.25 };
  assert.equal(saveWindowRecord(file, "main", RECORD), true);
  assert.deepEqual(readWindowState(file), { version: STATE_VERSION, main: RECORD }, "writing main creates a versioned document");
  assert.equal(saveWindowRecord(file, "host", host), true);
  assert.deepEqual(readWindowState(file), { version: STATE_VERSION, main: RECORD, host },
    "writing host keeps the main record");
  assert.deepEqual(readWindowState(file), readWindowState(file), "reading twice yields the same document");
  assert.equal(fs.existsSync(file + ".tmp"), false, "the temp file is renamed into place, never left behind");
  const movedMain = { ...RECORD, x: 55 };
  assert.equal(saveWindowRecord(file, "main", movedMain), true);
  assert.deepEqual(readWindowState(file), { version: STATE_VERSION, main: movedMain, host },
    "rewriting one key preserves the other");
});

test("an unusable size is never written", (t) => {
  const { file } = tempState(t);
  for (const bad of [{ width: 10 }, { width: 799 }, { height: 10 }, { height: 599 }, { width: Number.NaN }, { height: Number.POSITIVE_INFINITY }, { width: 0 }]) {
    assert.equal(saveWindowRecord(file, "main", { ...RECORD, ...bad }), false, `a record with ${JSON.stringify(bad)} is refused`);
    assert.equal(fs.existsSync(file), false, "no state file is created for an unusable record");
  }
  assert.equal(saveWindowRecord(file, "main", RECORD), true);
  const before = fs.readFileSync(file, "utf8");
  assert.equal(saveWindowRecord(file, "main", { ...RECORD, width: 10 }), false);
  assert.equal(fs.readFileSync(file, "utf8"), before, "an unusable record never overwrites a good file");
  assert.equal(saveWindowRecord(file, "main", { ...RECORD, width: WINDOW_MIN.width, height: WINDOW_MIN.height }), true,
    "the exact minimum size is writable");
});

test("a write that cannot reach the disk fails quietly", (t) => {
  const { dir } = tempState(t);
  const blocker = path.join(dir, "not-a-directory");
  fs.writeFileSync(blocker, "x", "utf8");
  const unreachable = path.join(blocker, STATE_DIR, STATE_NAME);
  let result;
  assert.doesNotThrow(() => { result = saveWindowRecord(unreachable, "main", RECORD); }, "a write failure never throws");
  assert.equal(result, false, "a write that cannot be made reports false instead of throwing");
  assert.deepEqual(readWindowState(unreachable), { version: STATE_VERSION }, "an unreadable path reads as no state, never throws");
  // A directory where the file should be is the other half: write fails, read falls back.
  const dirAsFile = path.join(dir, "state-is-a-directory");
  fs.mkdirSync(dirAsFile);
  assert.equal(saveWindowRecord(dirAsFile, "main", RECORD), false);
  assert.deepEqual(readWindowState(dirAsFile), { version: STATE_VERSION });
});

test("a maximized window records its normal bounds", () => {
  const recorded = recordWindow({
    getNormalBounds: () => ({ x: 10, y: 20, width: 900, height: 700 }),
    isMaximized: () => true,
    isFullScreen: () => false,
  }, 1);
  assert.deepEqual(recorded, {
    x: 10, y: 20, width: 900, height: 700,
    maximized: true, fullscreen: false, zoomFactor: 1,
  }, "a maximized window saves the bounds it would restore to, not the maximized rectangle");
  // fullscreen wins over maximized here too, and the recorded zoom is clamped to the shell range.
  const full = recordWindow({
    getNormalBounds: () => ({ x: 10, y: 20, width: 900, height: 700 }),
    isMaximized: () => true,
    isFullScreen: () => true,
  }, 9);
  assert.deepEqual([full.maximized, full.fullscreen, full.zoomFactor], [false, true, ZOOM_MAX]);
  assert.equal(recordWindow({
    getNormalBounds: () => ({ x: 10, y: 20, width: 900, height: 700 }),
    isMaximized: () => false,
    isFullScreen: () => false,
  }, 0.01).zoomFactor, ZOOM_MIN);
  assert.equal(recordWindow({
    getNormalBounds: () => ({ x: 10, y: 20, width: 900, height: 700 }),
    isMaximized: () => false,
    isFullScreen: () => false,
  }, Number.NaN).zoomFactor, 1);
  assert.equal(SAVE_DEBOUNCE_MS, 500, "resize/move writes are debounced by half a second");
});

// ── SOURCE PINS: THE WIRING THE LIFECYCLE TESTS CANNOT SEE ──────────────────────────────────────

test("no new dependency is added for window state", () => {
  const pkg = JSON.parse(read("package.json"));
  assert.deepEqual(Object.keys(pkg.devDependencies || {}).sort(),
    ["@types/node", "electron", "electron-builder", "resedit", "typescript"],
    "the window-state module is hand-written JS plus a .d.ts twin — no package is added");
  assert.deepEqual(Object.keys(pkg.dependencies || {}), [], "the shell still ships no runtime npm dependency");
  for (const file of ["src/window-state.js", "src/window-state.d.ts", "src/main.ts", "package.json", "package-lock.json"]) {
    assert.doesNotMatch(read(file), /electron-window-state/, `${file} imports no window-state package`);
  }
  const requires = [...read("src/window-state.js").matchAll(/require\(\s*"([^"]+)"\s*\)/g)].map((m) => m[1]).sort();
  assert.deepEqual(requires, ["fs", "path"], "the pure module requires only node's fs and path");
});

test("both shell windows restore before they show", () => {
  const main = read("src/main.ts");
  assert.equal((main.match(/\.\.\.saved\.bounds/g) || []).length, 2,
    "both BrowserWindow sites (host and main) restore their remembered bounds");
  assert.equal((main.match(/bindWindowState\(host, "host"\)/g) || []).length, 1,
    "the host window binds its save/restore listeners once");
  assert.equal((main.match(/bindWindowState\(win, "main"\)/g) || []).length, 1,
    "the main window binds its save/restore listeners once");
  assert.equal((main.match(/setZoomFactor\(saved\.zoomFactor\)/g) || []).length, 2,
    "each window applies its remembered zoom factor once");
  const zoomInFinishLoad = /webContents\.once\("did-finish-load",\s*\(\)\s*=>\s*\{[\s\S]{0,140}?setZoomFactor\(saved\.zoomFactor\)/g;
  assert.equal([...main.matchAll(zoomInFinishLoad)].length, 2,
    "the zoom factor is applied in the first did-finish-load callback, not at construction");
  const hostBindAt = main.indexOf('bindWindowState(host, "host")');
  const hostFnAt = main.indexOf("function createHostWindow");
  const openHostAt = main.indexOf("function openHost");
  assert.ok(hostBindAt > hostFnAt && hostBindAt < openHostAt, "the host window binds state inside createHostWindow");
  const mainBindAt = main.indexOf('bindWindowState(win, "main")');
  const mainShowAt = main.indexOf('win.once("ready-to-show", () => { if (phase === "running" && START_VISIBLE)');
  assert.ok(mainBindAt > 0 && mainShowAt > mainBindAt, "the main window binds state before its ready-to-show handler");
});

test("the state file is not the rust shell window json", () => {
  const source = read("src/window-state.js");
  assert.match(source, /desktop-window\.json/, "the module names the Electron state file");
  const statePath = windowStatePath({ LOCALAPPDATA: "/tmp/la" }, "/tmp/ud");
  assert.equal(statePath !== path.join("/tmp/la", "Summrise", "window.json"), true,
    "the Electron state file is not the Rust shell's window.json");
  assert.equal(statePath.endsWith("desktop-window.json"), true);
});

test("the device window keeps its one-door security shape", () => {
  const main = read("src/main.ts");
  assert.equal((main.match(/ipcMain\.handle\s*\(/g) || []).length, 1,
    "the window-state change adds no IPC handler: the one raw ipcMain.handle call stays inside the door");
});
