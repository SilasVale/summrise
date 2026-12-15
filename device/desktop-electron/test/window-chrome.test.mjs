// Window chrome options, asserted on the JS Electron actually RUNS and on its typed twin.
//
// `main.ts` imports electron so this node-only suite cannot import it; the behaviour instead comes
// from `src/window-chrome.js` evaluated with a stubbed `process`/`os`, which is the file Electron
// loads. The `.ts` twin is checked for the SAME literals, because a half-edit is the failure mode the
// shell's other twin pairs already guard against.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8");
const JS = read("../src/window-chrome.js");
const TS = read("../src/window-chrome.ts");

/** Evaluate the CommonJS twin under a chosen platform/OS release/env. */
function chrome({ platform, release = "10.0.22631", env = {} }) {
  const exports = {};
  const requireStub = (id) => {
    if (id === "os") return { release: () => release };
    throw new Error(`unexpected require(${id})`);
  };
  new Function("require", "process", "exports", "module", JS)(
    requireStub, { platform, env }, exports, { exports },
  );
  return exports;
}

// The application menu (G8-A) installs accelerators; every non-macOS window hides the menu bar until
// Alt asks for it. One `autoHideMenuBar: true` declaration in window-chrome.ts covers every role.
const MENU_BAR = { autoHideMenuBar: true };
const WCO = { ...MENU_BAR, titleBarStyle: "hidden", titleBarOverlay: { color: "#f3f0e8", symbolColor: "#1d1c1a", height: 36 } };
const INSET = { titleBarStyle: "hiddenInset", trafficLightPosition: { x: 16, y: 12 } };

test("macOS uses hiddenInset with inset traffic lights on every window", () => {
  const mod = chrome({ platform: "darwin" });
  for (const kind of ["host", "device", "session"]) {
    assert.deepEqual(mod.windowChrome(kind), INSET, `${kind} gets OS traffic lights, not our caption`);
  }
  assert.deepEqual(mod.chromeMode("host"), { platform: "darwin", frameless: false });
});

test("Windows 11 uses hidden + WCO in sheet colours, keeping the native system menu", () => {
  for (const release of ["10.0.22000", "10.0.22631", "10.0.26100"]) {
    const mod = chrome({ platform: "win32", release });
    for (const kind of ["host", "device", "session"]) {
      assert.deepEqual(mod.windowChrome(kind), WCO, `${release}/${kind} keeps OS caption + Alt+Space`);
    }
    assert.equal(mod.customCaption("host"), false);
    assert.deepEqual(mod.chromeMode("host"), { platform: "win32", frameless: false });
  }
});

test("Windows 10 falls back to a frameless HOST only; bridgeless windows keep their native frame", () => {
  for (const release of ["10.0.19045", "6.3.9600"]) {
    const mod = chrome({ platform: "win32", release });
    assert.deepEqual(mod.windowChrome("host"), { ...MENU_BAR, frame: false });
    assert.equal(mod.customCaption("host"), true);
    assert.equal(mod.customCaption("device"), false, "a device page has no preload to drive buttons");
    assert.deepEqual(mod.windowChrome("device"), MENU_BAR);
    assert.deepEqual(mod.windowChrome("session"), MENU_BAR, "arbitrary web pages must be closable by the OS");
    assert.deepEqual(mod.chromeMode("host"), { platform: "win32", frameless: true });
  }
});

test("SUMMRISE_CUSTOM_CAPTION=1 forces the host fallback even on Windows 11", () => {
  const mod = chrome({ platform: "win32", release: "10.0.22631", env: { SUMMRISE_CUSTOM_CAPTION: "1" } });
  assert.deepEqual(mod.windowChrome("host"), { ...MENU_BAR, frame: false });
  assert.deepEqual(mod.windowChrome("session"), MENU_BAR);
});

test("Linux keeps its native frame", () => {
  const mod = chrome({ platform: "linux" });
  for (const kind of ["host", "device", "session"]) assert.deepEqual(mod.windowChrome(kind), MENU_BAR, "the native frame stays; the application menu bar hides until Alt");
  assert.deepEqual(mod.chromeMode("host"), { platform: "linux", frameless: false });
});

test("the typed twin carries the same platform decisions and weakens no security setting", () => {
  for (const token of ["hiddenInset", "trafficLightPosition", "titleBarStyle: \"hidden\"", "titleBarOverlay",
    "color: CANVAS", "symbolColor: INK", "height: 36", "frame: false", "#f3f0e8", "#1d1c1a", "autoHideMenuBar: true"]) {
    assert.ok(TS.includes(token), `window-chrome.ts must carry ${token}`);
  }
  for (const source of [TS, JS]) {
    assert.doesNotMatch(source, /preload\s*:/, "chrome options never inject a preload");
    assert.doesNotMatch(source, /sandbox:\s*false/, "chrome options never relax the sandbox");
  }
});

test("all four BrowserWindow sites apply windowChrome, and the device window has no preload", () => {
  const applied = /windowChrome\)\s*\(\s*"(host|device|session)"\s*\)|windowChrome\(\s*"(host|device|session)"\s*\)/;
  for (const [file, roles] of [
    // main.ts builds the device window, the hidden host window and the CLI window smoke's window;
    // browser-sessions.ts builds the browser-session windows.
    ["src/main.ts", ["host", "device", "device"]],
    ["src/main.js", ["host", "device", "device"]],
    ["src/browser-sessions.ts", ["session"]],
    ["src/browser-sessions.js", ["session"]],
  ]) {
    const source = read(`../${file}`);
    const found = [...source.matchAll(new RegExp(applied, "g"))].map((m) => m[1] ?? m[2]);
    assert.deepEqual(found.sort(), roles.slice().sort(), `${file} applies chrome to ${roles}`);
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
