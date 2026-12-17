// Platform-matrix verification for the native window frame (local-first architecture, 2026-12-17 §7).
//
// Every shell window — main/device, host and browser-session — uses the platform's native frame on
// every platform. Windows and Linux hide the application menu bar until Alt asks for it
// (`autoHideMenuBar`); macOS returns no per-window chrome options. There is no hidden titlebar
// overlay, no inset traffic-light override, no frameless fallback, no custom caption cluster and no
// caption IPC. This suite injects the platform instead of trusting the host OS and checks both twins.
//
// The DOM/CSS shape of the host page is pinned in `window-titlebar.test.mjs` and `host-dom.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import ts from "typescript";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8");
const JS = read("../src/window-chrome.js");
const TS = read("../src/window-chrome.ts");
const HOST_JS = read("../src/host.js");
const HOST_HTML = read("../src/host.html");
const HOST_CSS = read("../src/host.css");

/** Evaluate a CommonJS chrome twin under an injected platform. */
function loadChrome(source, { platform }) {
  const exports = {};
  const requireStub = (id) => {
    if (id === "os") return { release: () => "10.0.22631" };
    throw new Error(`unexpected require(${id})`);
  };
  new Function("require", "process", "exports", "module", source)(
    requireStub, { platform, env: {} }, exports, { exports },
  );
  return exports;
}

/** The typed twin, transpiled to the same CommonJS shape Electron loads. */
const TS_AS_JS = ts.transpileModule(TS, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;

const NATIVE = { autoHideMenuBar: true };
const MAC = {};
const ROLES = ["host", "device", "session"];
const PLATFORMS = ["darwin", "linux", "freebsd", "win32"];
const WINDOWS_BUILDS = ["10.0.22000", "10.0.22631", "10.0.19045", "6.3.9600"];

test("platform matrix: JS and typed twin choose the native frame for every platform × role", () => {
  let cells = 0;
  for (const platform of PLATFORMS) {
    for (const role of ROLES) {
      const expected = platform === "darwin" ? MAC : NATIVE;
      const c = { platform, role };
      const run = loadChrome(JS, c);
      const typed = loadChrome(TS_AS_JS, c);
      assert.deepEqual(run.windowChrome(), expected, `${platform}/${role}: .js chrome`);
      assert.deepEqual(typed.windowChrome(), expected, `${platform}/${role}: .ts twin chrome`);
      assert.deepEqual(typed.windowChrome(), run.windowChrome(), `${platform}/${role}: twins diverge`);
      cells += 1;
    }
  }
  assert.equal(cells, 12, "3 roles × 4 platforms");
});

test("Windows builds all take the same native frame: no WCO, no frameless fallback, no env override", () => {
  for (const release of WINDOWS_BUILDS) {
    const mod = loadChrome(JS, { platform: "win32" });
    for (const role of ROLES) {
      const options = mod.windowChrome();
      assert.deepEqual(options, NATIVE, `win32 ${release}/${role}: native frame + hidden menu bar`);
      assert.equal("titleBarStyle" in options, false, "no hidden titlebar style");
      assert.equal("titleBarOverlay" in options, false, "no WCO overlay over the page");
      assert.equal("frame" in options, false, "no frameless fallback (absence = native frame)");
    }
  }
  // The old SUMMRISE_CUSTOM_CAPTION escape hatch is gone: the module ignores the environment.
  const exports = loadChrome(JS, { platform: "win32" });
  assert.deepEqual(Object.keys(exports).sort(), ["windowChrome"]);
  for (const source of [JS, TS, TS_AS_JS]) {
    assert.doesNotMatch(source, /SUMMRISE_CUSTOM_CAPTION|customCaption|chromeMode/, "no custom-caption escape hatch");
    assert.doesNotMatch(source, /preload\s*:/, "chrome options never inject a preload");
    assert.doesNotMatch(source, /sandbox\s*:\s*false/, "chrome options never relax the sandbox");
    assert.doesNotMatch(source, /titleBarStyle|titleBarOverlay|hiddenInset|trafficLightPosition|frame\s*:\s*false/, "no hidden overlay or frameless window");
  }
});

test("macOS keeps its native frame: no inset traffic-light override", () => {
  const options = loadChrome(JS, { platform: "darwin" }).windowChrome();
  assert.deepEqual(options, {}, "no per-window menu bar or overlay options on macOS");
});

test("all windows use the native frame and the host page carries no custom caption", () => {
  for (const [file, source] of [
    ["src/main.ts", read("../src/main.ts")],
    ["src/browser-sessions.ts", read("../src/browser-sessions.ts")],
    ["src/window-chrome.ts", TS],
    ["src/window-chrome.js", JS],
  ]) {
    assert.doesNotMatch(source, /titleBarStyle|titleBarOverlay|titleBarHeight|hiddenInset|trafficLightPosition|frame\s*:\s*false/, `${file}: no custom chrome options`);
    assert.doesNotMatch(source, /customCaption|chromeMode|window-controls:/, `${file}: no custom caption decisions or channels`);
  }
  for (const file of ["src/main.ts", "src/main.js", "src/browser-sessions.ts", "src/browser-sessions.js"]) {
    const source = read(`../${file}`);
    assert.match(source, /windowChrome\)?\s*\(\s*\)/, `${file} applies the native-frame chrome`);
  }
  assert.doesNotMatch(HOST_HTML, /window-titlebar|data-win-action|window-title|caption-button/, "host page has no page-drawn title bar or caption buttons");
  assert.doesNotMatch(HOST_CSS, /window-titlebar|caption-button|app-region|--titlebar-h|\.frameless|native-darwin/, "host sheet has no drag region or caption rules");
  assert.doesNotMatch(HOST_JS, /summriseWindowControls|data-win-action|window-titlebar|frameless|native-darwin|dblclick/, "host script drives no caption");
});
