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
  STATE_VERSION, WINDOW_DEFAULT, WINDOW_MIN, ZOOM_MIN, ZOOM_MAX, ZOOM_ORIGIN_CAP,
  SAVE_DEBOUNCE_MS, STATE_NAME, STATE_DIR,
  windowStatePath, zoomOriginOf, readWindowState, restoreWindowRecord, recordWindow,
  zoomForOrigin, recordZoom, saveWindowRecord,
} from "../src/window-state.js";

const ROOT = new URL("../", import.meta.url);
const read = (p) => readFileSync(new URL(p, ROOT), "utf8");
/** The body of a top-level `function …` declaration, by brace matching (the pin helper the other
 *  source-check suites use). */
function functionBody(code, declaration) {
  const at = code.indexOf(declaration);
  assert.ok(at > -1, `main.ts must declare ${declaration}`);
  const open = code.indexOf("{", at);
  let depth = 0;
  for (let i = open; i < code.length; i++) {
    if (code[i] === "{") depth += 1;
    else if (code[i] === "}") {
      depth -= 1;
      if (depth === 0) return code.slice(open + 1, i);
    }
  }
  assert.fail(`${declaration} must have a body`);
}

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
    "a fresh install opens 1200x800, centred on the primary display instead of the retired 1280x840",
  );
  assert.equal(WINDOW_DEFAULT.width, 1200, "the first-run size stays the desktop host's, not the retired shell's");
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

test("the state file sits in the desktop data folder, not the device window file", () => {
  assert.equal(STATE_NAME, "desktop-window.json");
  assert.equal(STATE_DIR, "Summrise");
  const statePath = windowStatePath({ LOCALAPPDATA: "/tmp/la" }, "/tmp/ud");
  assert.equal(statePath, path.join("/tmp/la", "Summrise", "desktop-window.json"),
    "the state file lives under %LOCALAPPDATA%\\Summrise");
  assert.notEqual(statePath, path.join("/tmp/la", "Summrise", "window.json"),
    "the desktop host never reads or writes the device's window.json");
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

// ── PER-ORIGIN ZOOM (G9 follow-up) ──────────────────────────────────────────────────────────────
// The persisted record keeps the legacy `zoomFactor` as the default and adds an optional
// `zoomByOrigin` map (additive on version 1). The map survives a single-origin flush through a merge,
// is capped at 16 origins, and an unknown/opaque origin falls back to `zoomFactor`.
test("a legacy record restores zoomFactor for an unknown origin", (t) => {
  const { file } = tempState(t);
  writeRaw(file, JSON.stringify({ version: 1, main: { ...RECORD, zoomFactor: 1.25 } }));
  const state = readWindowState(file);
  assert.equal(state.main.zoomFactor, 1.25, "the legacy factor is read as before");
  assert.equal(state.main.zoomByOrigin, undefined, "a legacy record has no per-origin map");
  const restored = restoreWindowRecord(state.main, [PRIMARY], WINDOW_DEFAULT);
  assert.equal(restored.zoomFactor, 1.25, "the legacy zoomFactor is kept as the default");
  assert.equal(restored.zoomByOrigin, undefined, "restore adds no empty map to a legacy record");
  assert.equal(zoomForOrigin(restored, "http://hub.example:7736"), 1.25, "an unknown origin gets the legacy default");
  assert.equal(zoomForOrigin(restored, zoomOriginOf("http://127.0.0.1:18080/")), 1.25);
  assert.equal(zoomForOrigin(restoreWindowRecord(undefined, [PRIMARY], WINDOW_DEFAULT), "http://x.test"), 1,
    "no record defaults to 100% for an unknown origin");
});

test("saved zoomByOrigin[hub/local/file] restores per-origin", (t) => {
  const { file } = tempState(t);
  const map = {
    "http://hub.example:7736": 1.5,
    "http://127.0.0.1:18080": 1.25,
    "file://": 0.9,
  };
  writeRaw(file, JSON.stringify({ version: 1, main: { ...RECORD, zoomFactor: 1.1, zoomByOrigin: map } }));
  const state = readWindowState(file);
  assert.deepEqual(state.main.zoomByOrigin, map);
  const restored = restoreWindowRecord(state.main, [PRIMARY], WINDOW_DEFAULT);
  assert.equal(restored.zoomFactor, 1.1, "the legacy default is still carried for unknown origins");
  assert.deepEqual(restored.zoomByOrigin, map, "the validated map passes through restore");
  const hubUrl = "http://hub.example:7736/";
  const localUrl = "http://127.0.0.1:18080/";
  const offlineUrl = "file:///C:/Users/operator/AppData/Local/Summrise/offline.html";
  assert.equal(zoomForOrigin(restored, zoomOriginOf(hubUrl)), 1.5, "the hub origin gets its saved 150%");
  assert.equal(zoomForOrigin(restored, zoomOriginOf(localUrl)), 1.25, "the local device page gets its saved 125%");
  assert.equal(zoomForOrigin(restored, zoomOriginOf(offlineUrl)), 0.9, "file:// pages share the file:// key");
  assert.equal(zoomForOrigin(restored, zoomOriginOf("http://unknown.example:9999/")), 1.1, "an unknown origin gets zoomFactor");
  assert.equal(zoomForOrigin(restored, zoomOriginOf("about:blank")), 1.1, "about:blank has no origin and gets zoomFactor");
});

test("zoom origins are honest: http(s) origins, file:// for file pages, none for opaque URLs", () => {
  assert.equal(zoomOriginOf("http://127.0.0.1:18080/"), "http://127.0.0.1:18080");
  assert.equal(zoomOriginOf("http://Hub.Example:7736/base?q=1#x"), "http://hub.example:7736",
    "the origin is normalized and ignores path, query and fragment");
  assert.equal(zoomOriginOf("https://hub.example/"), "https://hub.example", "default ports are dropped by the URL origin");
  assert.equal(zoomOriginOf("http://user:pass@hub.example:7736/"), "http://hub.example:7736", "userinfo is not part of the origin key");
  assert.equal(zoomOriginOf("file:///C:/Users/operator/offline.html"), "file://", "file pages use the explicit file:// key, not the opaque null");
  assert.equal(zoomOriginOf("file:///home/operator/offline.html?address=this%20machine"), "file://");
  for (const opaque of ["", "about:blank", "data:text/html,hi", "javascript:alert(1)", "not a url"]) {
    assert.equal(zoomOriginOf(opaque), "", `${JSON.stringify(opaque)} has no zoom origin`);
  }
  assert.equal(zoomForOrigin({ zoomFactor: 1.3, zoomByOrigin: { "file://": 0.8 } }, "file://"), 0.8);
  assert.equal(zoomForOrigin({ zoomFactor: 1.3, zoomByOrigin: { "file://": 0.8 } }, "null"), 1.3,
    "the opaque 'null' origin is never a key the helper writes");
});

test("a flush merges the new map and preserves other origins", (t) => {
  const { file } = tempState(t);
  const seeded = {
    ...RECORD,
    zoomFactor: 1.1,
    zoomByOrigin: { "http://hub.example:7736": 1.5, "http://127.0.0.1:18080": 1.25 },
  };
  assert.equal(saveWindowRecord(file, "main", seeded), true);
  assert.equal(saveWindowRecord(file, "host", { ...RECORD, zoomFactor: 1 }), true, "the other window has its own record");
  // A flush of the local origin after the operator zooms it carries only the current origin's map
  // entry (what `recordZoom` produces); the merge keeps the hub's factor.
  const flushed = recordZoom({ ...RECORD, zoomFactor: 1.25 }, "http://127.0.0.1:18080", 1.4);
  assert.deepEqual(flushed.zoomByOrigin, { "http://127.0.0.1:18080": 1.4 }, "recordZoom carries the current origin");
  assert.equal(saveWindowRecord(file, "main", flushed), true);
  const state = readWindowState(file);
  assert.equal(state.host.zoomFactor, 1, "the other window's record is untouched");
  assert.equal(state.main.zoomFactor, 1.4, "the current origin's factor also becomes the legacy default");
  assert.deepEqual(state.main.zoomByOrigin, { "http://127.0.0.1:18080": 1.4, "http://hub.example:7736": 1.5 },
    "the current origin is written first and the other saved origin is preserved");
  // A legacy-shaped write (no map) preserves the map already on disk.
  assert.equal(saveWindowRecord(file, "main", { ...RECORD, zoomFactor: 1.2 }), true);
  const afterLegacy = readWindowState(file);
  assert.equal(afterLegacy.main.zoomFactor, 1.2);
  assert.deepEqual(afterLegacy.main.zoomByOrigin, { "http://127.0.0.1:18080": 1.4, "http://hub.example:7736": 1.5 },
    "a record without a map does not erase the saved origins");
});

test("the origin map caps at sixteen entries and drops invalid ones", (t) => {
  const { file } = tempState(t);
  assert.equal(ZOOM_ORIGIN_CAP, 16);
  const many = {};
  for (let i = 0; i < 17; i++) many[`http://host${i}.example`] = 1 + i / 100;
  writeRaw(file, JSON.stringify({ version: 1, main: { ...RECORD, zoomByOrigin: many } }));
  const readBack = readWindowState(file);
  assert.equal(Object.keys(readBack.main.zoomByOrigin).length, ZOOM_ORIGIN_CAP, "a 17-entry file keeps 16 origins");
  assert.deepEqual(Object.keys(readBack.main.zoomByOrigin), Object.keys(many).slice(0, 16), "the first sixteen are kept deterministically");
  // Invalid entries are skipped; finite values clamp to the shell range.
  const restored = restoreWindowRecord({
    ...RECORD,
    zoomFactor: 9,
    zoomByOrigin: {
      "": 1.5, "   ": 2, "http://ok.example": 1.25, "http://low.example": 0.1, "http://high.example": 9,
      "http://string.example": "1.5", "http://nan.example": Number.NaN, "http://inf.example": Number.POSITIVE_INFINITY,
    },
  }, [PRIMARY], WINDOW_DEFAULT);
  assert.deepEqual(restored.zoomByOrigin, {
    "http://ok.example": 1.25, "http://low.example": 0.5, "http://high.example": 2,
  }, "empty keys and non-finite/non-number values are skipped; finite values clamp to 0.5-2.0");
  assert.equal(restored.zoomFactor, 2, "the legacy default is clamped too");
  assert.equal(zoomForOrigin(restored, "http://low.example"), ZOOM_MIN);
  assert.equal(zoomForOrigin(restored, "http://high.example"), ZOOM_MAX);
  assert.equal(zoomForOrigin(restored, "http://string.example"), 2, "a non-finite entry is skipped, falling back to zoomFactor");
  assert.equal(recordZoom({ ...RECORD }, "http://clamped.example", 9).zoomByOrigin["http://clamped.example"], ZOOM_MAX,
    "recordZoom clamps the stored factor");
  // Cap on merge: the incoming origin goes first, so it survives while the oldest existing entry drops.
  const full = {};
  for (let i = 0; i < ZOOM_ORIGIN_CAP; i++) full[`http://old${i}.example`] = 1.1;
  writeRaw(file, JSON.stringify({ version: 1, main: { ...RECORD, zoomByOrigin: full } }));
  assert.equal(saveWindowRecord(file, "main", recordZoom({ ...RECORD }, "http://new.example", 1.3)), true);
  const capped = readWindowState(file).main.zoomByOrigin;
  assert.equal(Object.keys(capped).length, ZOOM_ORIGIN_CAP, "the merged map stays capped");
  assert.equal(capped["http://new.example"], 1.3, "the freshly written origin is kept");
  assert.equal(capped["http://old15.example"], undefined, "the oldest existing entry is dropped deterministically");
  assert.equal(capped["http://old14.example"], 1.1);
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
  // PER-ORIGIN ZOOM: each window installs the binder once; the binder runs on every top-level load,
  // resolves the loaded URL's origin and applies zoomByOrigin[origin] ?? saved.zoomFactor.
  assert.equal((main.match(/bindRestoredZoom\(host, saved\)/g) || []).length, 1,
    "the host window installs the per-origin zoom binder once");
  assert.equal((main.match(/bindRestoredZoom\(win, saved\)/g) || []).length, 1,
    "the main window installs the per-origin zoom binder once");
  const binder = functionBody(main, "function bindRestoredZoom");
  assert.match(binder, /webContents\.on\("did-finish-load"/, "the zoom binder runs on every top-level load");
  assert.doesNotMatch(binder, /webContents\.once\("did-finish-load"/, "not once: a later origin switch must re-apply its own factor");
  assert.match(binder, /zoomOriginOf\(target\.webContents\.getURL\(\)\)/, "the binder resolves the loaded URL's origin");
  assert.match(binder, /zoomForOrigin\(saved, origin\)/, "the binder applies zoomByOrigin[origin] ?? saved.zoomFactor");
  assert.match(binder, /setZoomFactor\(factor\)/);
  assert.doesNotMatch(binder, /loadURL|reload\(|loadFile/, "the binder only applies zoom — there is no navigation loop");
  assert.doesNotMatch(main, /setZoomFactor\(saved\.zoomFactor\)/, "the old single-factor restore is gone");
  const flush = functionBody(main, "function bindWindowState");
  assert.match(flush, /getZoomFactor\(\)/, "the flush reads the live zoom");
  assert.match(flush, /zoomOriginOf\(loadedUrl\)/, "the flush resolves the current origin from webContents.getURL()");
  assert.match(flush, /recordZoom\(record, origin, zoom\)/, "the flush stores zoomByOrigin[currentOrigin] = zoom plus zoomFactor = zoom");
  assert.match(flush, /recordWindow\(target, zoom\)/);
  const hostBindAt = main.indexOf('bindWindowState(host, "host")');
  const hostFnAt = main.indexOf("function createHostWindow");
  const openHostAt = main.indexOf("function openHost");
  assert.ok(hostBindAt > hostFnAt && hostBindAt < openHostAt, "the host window binds state inside createHostWindow");
  const mainBindAt = main.indexOf('bindWindowState(win, "main")');
  const mainShowAt = main.indexOf('win.once("ready-to-show", () => { if (phase === "running" && START_VISIBLE)');
  assert.ok(mainBindAt > 0 && mainShowAt > mainBindAt, "the main window binds state before its ready-to-show handler");
});

test("the state file is not the device window json", () => {
  const source = read("src/window-state.js");
  assert.match(source, /desktop-window\.json/, "the module names the desktop state file");
  const statePath = windowStatePath({ LOCALAPPDATA: "/tmp/la" }, "/tmp/ud");
  assert.equal(statePath !== path.join("/tmp/la", "Summrise", "window.json"), true,
    "the desktop state file is not the device's window.json");
  assert.equal(statePath.endsWith("desktop-window.json"), true);
});

test("the device window keeps its one-door security shape", () => {
  const main = read("src/main.ts");
  assert.equal((main.match(/ipcMain\.handle\s*\(/g) || []).length, 1,
    "the window-state change adds no IPC handler: the one raw ipcMain.handle call stays inside the door");
});

test("the check window never reads or writes the window state", () => {
  const main = read("src/main.ts");
  for (const declaration of ["function runCheckWindow", "function runSelfCheck"]) {
    const body = functionBody(main, declaration);
    for (const token of [
      "readWindowState", "restoredWindow", "restoreWindowRecord", "saveWindowRecord",
      "bindWindowState", "bindRestoredZoom", "windowStateFile", "WINDOW_STATE_ENABLED",
      "recordWindow", "recordZoom", "zoomOriginOf", "zoomForOrigin", "zoomByOrigin",
    ]) {
      assert.doesNotMatch(body, new RegExp(token), `${declaration} must not touch window state (${token})`);
    }
  }
});
