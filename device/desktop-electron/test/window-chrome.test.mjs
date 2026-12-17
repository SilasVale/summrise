// Native window frames, asserted on the JS Electron actually RUNS and on its typed twin.
//
// `main.ts` imports electron so this node-only suite cannot import it; the behaviour instead comes
// from `src/window-chrome.js` evaluated with a stubbed `process`, which is the file Electron loads.
// The `.ts` twin is checked for the SAME literals, because a half-edit is the failure mode the
// shell's other twin pairs already guard against.
//
// THE RULE (local-first architecture, 2026-12-17 §7): every shell window uses its platform's native
// frame. No hidden titlebar overlay, no `titleBarStyle: "hiddenInset"`, no `frame: false` fallback and
// no page-drawn caption cluster. Windows/Linux keep `autoHideMenuBar` for the application menu bar;
// macOS has no per-window menu bar to hide.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8");
const JS = read("../src/window-chrome.js");
const TS = read("../src/window-chrome.ts");

/** Evaluate the CommonJS twin under a chosen platform. */
function chrome({ platform }) {
  const exports = {};
  const requireStub = (id) => {
    if (id === "os") return { release: () => "10.0.22631" };
    throw new Error(`unexpected require(${id})`);
  };
  new Function("require", "process", "exports", "module", JS)(
    requireStub, { platform, env: {} }, exports, { exports },
  );
  return exports;
}

const MENU_BAR = { autoHideMenuBar: true };

test("Windows and Linux windows keep the native frame with the menu bar auto-hidden", () => {
  for (const platform of ["win32", "linux", "freebsd"]) {
    const mod = chrome({ platform });
    assert.deepEqual(mod.windowChrome(), MENU_BAR, `${platform} returns the native frame + hidden menu bar`);
  }
});

test("macOS returns the native frame with no per-window menu bar options", () => {
  assert.deepEqual(chrome({ platform: "darwin" }).windowChrome(), {});
});

test("the chrome module no longer exports custom-caption or WCO decisions", () => {
  for (const platform of ["win32", "darwin", "linux"]) {
    const mod = chrome({ platform });
    assert.deepEqual(Object.keys(mod).sort(), ["windowChrome"], `${platform}: windowChrome is the whole API`);
  }
  for (const token of [
    "hiddenInset", "trafficLightPosition", "titleBarStyle", "titleBarOverlay", "titleBarHeight",
    "frame: false", "customCaption", "chromeMode", "SUMMRISE_CUSTOM_CAPTION",
  ]) {
    assert.equal(JS.includes(token), false, `window-chrome.js must not carry ${token}`);
    assert.equal(TS.includes(token), false, `window-chrome.ts must not carry ${token}`);
  }
});

test("the chrome module never injects a preload or relaxes the sandbox", () => {
  for (const source of [TS, JS]) {
    assert.doesNotMatch(source, /preload\s*:/, "chrome options never inject a preload");
    assert.doesNotMatch(source, /sandbox\s*:\s*false/, "chrome options never relax the sandbox");
    assert.doesNotMatch(source, /titleBarStyle|titleBarOverlay|frame\s*:\s*false/, "no hidden overlay or frameless fallback");
  }
});

test("all four BrowserWindow sites apply the native-frame chrome and the device window has no preload", () => {
  // Compiled CommonJS calls the imported helper as `(0, window_chrome_1.windowChrome)()`.
  const applied = /windowChrome\)?\s*\(\s*\)/g;
  for (const [file, count] of [
    // main.ts builds the device window, the hidden host window and the CLI window smoke's window;
    // browser-sessions.ts builds the browser-session windows.
    ["src/main.ts", 3],
    ["src/main.js", 3],
    ["src/browser-sessions.ts", 1],
    ["src/browser-sessions.js", 1],
  ]) {
    const source = read(`../${file}`);
    assert.equal([...source.matchAll(applied)].length, count, `${file} applies native chrome to every window it builds`);
    assert.doesNotMatch(source, /windowChrome\)?\s*\(\s*["']/, `${file} no longer passes a chrome role: all windows are native`);
  }
  for (const file of ["src/main.ts", "src/main.js"]) {
    const source = read(`../${file}`);
    const at = source.indexOf("win = new ");
    const block = source.slice(at, source.indexOf("});", at));
    assert.ok(at > -1 && block.length > 0, `${file} creates the device window`);
    assert.doesNotMatch(block, /preload\s*:/, "the device window still has NO preload");
    assert.match(block, /sandbox:\s*true/, "the device window stays sandboxed");
  }
});
