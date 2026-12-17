// NATIVE TITLE BAR (local-first architecture, 2026-12-17 §7): the OS owns the title bar on every
// shell window. There is no page-drawn drag strip, no caption cluster, no hidden overlay and no
// caption IPC; the host page's content begins below the native frame.
//
// Source checks, like the shell's other structural pins — `host.html` is the document Electron loads
// and `host.css` is the sheet it uses, so the absent custom-caption machinery is asserted where it
// would otherwise be declared.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8");
const html = read("../src/host.html");
const css = read("../src/host.css");
const hostJs = read("../src/host.js");
const mainTs = read("../src/main.ts");
const mainJs = read("../src/main.js");
const preloadTs = read("../src/preload.ts");
const preloadJs = read("../src/preload.js");

const CAPTION_CHANNELS = ["mode", "minimize", "toggle-maximize", "close"];

test("the host page draws no title bar and no caption buttons: the OS frame is the title bar", () => {
  assert.doesNotMatch(html, /id="window-titlebar"/, "no in-page title strip");
  assert.doesNotMatch(html, /data-win-action=/, "no page-drawn caption buttons");
  assert.doesNotMatch(html, /window-title/, "no in-page window title (the OS title bar carries it)");
  assert.doesNotMatch(html, /caption-buttons|caption-button/, "no caption cluster");
  assert.equal(html.split('<svg class="brand-mark" viewBox="0 0 48 48" aria-hidden="true" focusable="false">').length - 1, 1,
    "the inline light brand mark appears once, in the sidebar identity");
  // The page's own landmarks are still there, in order.
  assert.ok(html.indexOf('class="workspace-shell"') < html.indexOf('class="utility-header"'));
  assert.ok(html.indexOf('class="utility-header"') < html.indexOf('id="browser-pane"'));
});

test("host.css carries no drag region, caption cluster or overlay-era classes", () => {
  for (const gone of [
    ".window-titlebar", ".window-title", ".window-drag-space", ".caption-buttons", ".caption-button",
    "-webkit-app-region", ".frameless", ".native-darwin", "--titlebar-h",
  ]) {
    assert.equal(css.includes(gone), false, `host.css must not carry ${gone}`);
  }
  assert.doesNotMatch(css, /app-region/, "no page region is a drag region");
});

test("host.js drives its two view bridges only: no caption logic and no raw IPC", () => {
  for (const gone of [
    "summriseWindowControls", "[data-win-action]", "toggleMaximize", "dblclick",
    "window-title", "window-titlebar", "frameless", "native-darwin", "ipcRenderer",
  ]) {
    assert.equal(hostJs.includes(gone), false, `host.js must not carry ${gone}`);
  }
  assert.match(hostJs, /window\.summriseBrowser/, "the browser bridge is still driven");
  assert.match(hostJs, /window\.summriseHarness/, "the harness bridge is still driven");
});

test("preload exposes two bridges and no window-controls commands", () => {
  for (const [file, source] of [["preload.ts", preloadTs], ["preload.js", preloadJs]]) {
    assert.doesNotMatch(source, /summriseWindowControls/, `${file} exposes no caption bridge`);
    for (const channel of CAPTION_CHANNELS) {
      assert.doesNotMatch(source, new RegExp(`window-controls:${channel}`), `${file} invokes no window-controls:${channel}`);
    }
    assert.match(source, /exposeInMainWorld\("summriseBrowser"/, `${file} still exposes the browser bridge`);
    assert.match(source, /exposeInMainWorld\("summriseHarness"/, `${file} still exposes the harness bridge`);
  }
});

test("the shell registers no caption channels and no overlay-mode handshake", () => {
  for (const [file, source] of [["main.ts", mainTs], ["main.js", mainJs]]) {
    for (const channel of CAPTION_CHANNELS) {
      assert.doesNotMatch(source, new RegExp(`ipcHandle\\("window-controls:${channel}"`), `${file} registers no window-controls:${channel}`);
    }
    assert.doesNotMatch(source, /window-controls:/, `${file} carries no window-controls channel`);
    assert.doesNotMatch(source, /chromeMode|customCaption/, `${file} asks no custom-caption decision`);
    assert.equal((source.match(/ipcMain\.handle\s*\(/g) || []).length, 1, `${file} still has ONE raw handler site`);
  }
});

test("native frames are the only chrome: no hidden titlebar overlay or frameless fallback", () => {
  for (const [file, source] of [
    ["src/main.ts", mainTs], ["src/window-chrome.ts", read("../src/window-chrome.ts")],
    ["src/window-chrome.js", read("../src/window-chrome.js")],
    ["src/browser-sessions.ts", read("../src/browser-sessions.ts")],
  ]) {
    assert.doesNotMatch(source, /titleBarStyle|titleBarOverlay|titleBarHeight|frame\s*:\s*false/, `${file} has no hidden overlay or frameless window`);
    assert.doesNotMatch(source, /trafficLightPosition|hiddenInset/, `${file} has no inset traffic-light overlay`);
  }
});
