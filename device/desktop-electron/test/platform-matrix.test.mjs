// Platform-matrix verification harness for the C1 window chrome (task-324 / R10-77).
//
// C1 shipped the DECISIONS (src/window-chrome.{js,ts}) and the host titlebar glue (src/host.js).
// This suite injects platform / os.release() / env instead of trusting the host OS, and checks every
// platform × Windows build × env × window role against the decision memo
// (`.superpowers/sdd/round36-release/shell-chrome-feasibility.md`, §2.1-2.3):
//   darwin            -> hiddenInset + inset traffic lights, OS draws the controls
//   win32 >= 22000    -> hidden + WCO in S5 sheet colours, 36px, native system menu preserved
//   win32 < 22000 or SUMMRISE_CUSTOM_CAPTION=1 -> frameless HOST only, our 36px caption cluster
//   linux / other     -> native Chromium frame, no chrome option applied
//
// Both twins are EVALUATED, not string-matched: the .ts source is transpiled in memory and must
// return the same options as the .js Electron actually runs for every matrix cell.
//
// The front-end caption logic is exercised by executing the real window-chrome block of host.js
// against a small DOM stub. jsdom is NOT a declared dependency of this package (and is not installed
// locally), so a deterministic stub keeps `npm test` offline; the stub only supplies getElementById,
// querySelectorAll, classList, dir and addEventListener — the logic under test is verbatim host.js.
//
// KNOWN LIMITATION (see `.superpowers/sdd/round36-release/implement-shell-c2.md`): this machine can
// verify decisions and DOM wiring, not PLATFORM APPEARANCE. Real Win11 WCO pixels, the Win10
// frameless caption, macOS traffic lights and the OS-owned Alt+Space system menu cannot be observed
// locally; screenshot capture on the actual devices remains a later (C4/C5) step.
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

/** Evaluate a CommonJS chrome twin under an injected platform / os.release() / env. */
function loadChrome(source, { platform, release = "10.0.22631", env = {} }) {
  const exports = {};
  const requireStub = (id) => {
    if (id === "os") return { release: () => release };
    throw new Error(`unexpected require(${id})`);
  };
  new Function("require", "process", "exports", "module", source)(
    requireStub, { platform, env }, exports, { exports },
  );
  return exports;
}

/** The typed twin, transpiled to the same CommonJS shape Electron loads. */
const TS_AS_JS = ts.transpileModule(TS, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;

// The application menu (G8-A) hides the menu bar on every non-macOS window until Alt asks for it;
// one `autoHideMenuBar: true` declaration in window-chrome.ts covers every role and platform branch.
const MENU_BAR = { autoHideMenuBar: true };
const WCO = {
  ...MENU_BAR,
  titleBarStyle: "hidden",
  titleBarOverlay: { color: "#f3f0e8", symbolColor: "#1d1c1a", height: 36 },
};
const INSET = { titleBarStyle: "hiddenInset", trafficLightPosition: { x: 16, y: 12 } };
const NATIVE = MENU_BAR;
const FRAMELESS_HOST = { ...MENU_BAR, frame: false };
const ROLES = ["host", "device", "session"];

/** Every combination the shell can actually face, with its expected C1 answer. */
const MATRIX = [];
for (const role of ROLES) {
  MATRIX.push({ name: `darwin/${role}`, platform: "darwin", release: "22.6.0", role, env: {},
    expected: INSET, caption: false, frameless: false });
  MATRIX.push({ name: `linux/${role}`, platform: "linux", release: "6.6.0", role, env: {},
    expected: NATIVE, caption: false, frameless: false });
  MATRIX.push({ name: `freebsd/${role}`, platform: "freebsd", release: "13.2", role, env: {},
    expected: NATIVE, caption: false, frameless: false });
}
for (const release of ["10.0.22000", "10.0.22631", "10.0.26100"]) {
  for (const role of ROLES) {
    MATRIX.push({ name: `win11 ${release}/${role}`, platform: "win32", release, role, env: {},
      expected: WCO, caption: false, frameless: false });
  }
}
for (const [label, release, env] of [
  ["win10 10.0.19045", "10.0.19045", {}],
  ["win10 6.3.9600", "6.3.9600", {}],
  ["win11 SUMMRISE_CUSTOM_CAPTION=1", "10.0.22631", { SUMMRISE_CUSTOM_CAPTION: "1" }],
]) {
  for (const role of ROLES) {
    MATRIX.push({ name: `${label}/${role}`, platform: "win32", release, role, env,
      expected: role === "host" ? FRAMELESS_HOST : NATIVE,
      caption: role === "host", frameless: role === "host" });
  }
}

test("platform matrix: JS and typed twin choose identical chrome for every platform × build × env × role", () => {
  assert.equal(MATRIX.length, 27, "3 roles × (darwin/linux/freebsd + 3 Win11 builds + 3 fallback cases)");
  for (const c of MATRIX) {
    const run = loadChrome(JS, c);
    const typed = loadChrome(TS_AS_JS, c);
    assert.deepEqual(run.windowChrome(c.role), c.expected, `${c.name}: .js chrome`);
    assert.deepEqual(typed.windowChrome(c.role), c.expected, `${c.name}: .ts twin chrome`);
    assert.deepEqual(typed.windowChrome(c.role), run.windowChrome(c.role), `${c.name}: twins diverge`);
    assert.equal(run.customCaption(c.role), c.caption, `${c.name}: caption decision`);
    assert.equal(typed.customCaption(c.role), c.caption, `${c.name}: typed caption decision`);
    assert.deepEqual(run.chromeMode(c.role), { platform: c.platform, frameless: c.frameless }, `${c.name}: renderer mode`);
    assert.deepEqual(typed.chromeMode(c.role), run.chromeMode(c.role), `${c.name}: renderer mode twins diverge`);
  }
});

test("Win11 WCO pins the S5 sheet colours and 36px; the frameless fallback is host-only", () => {
  const win11 = loadChrome(JS, { platform: "win32", release: "10.0.22631" });
  assert.equal(win11.windowChrome("host").titleBarStyle, "hidden", "WCO needs hidden, not frame:false");
  assert.deepEqual(win11.windowChrome("host").titleBarOverlay,
    { color: "#f3f0e8", symbolColor: "#1d1c1a", height: 36 }, "first-frame contract + 36px header");
  assert.deepEqual(loadChrome(JS, { platform: "darwin" }).windowChrome("host").trafficLightPosition,
    { x: 16, y: 12 });
  for (const c of MATRIX.filter((m) => m.platform === "win32" && m.expected === FRAMELESS_HOST)) {
    const mod = loadChrome(JS, c);
    assert.deepEqual(mod.windowChrome("device"), NATIVE, `${c.name}: bridgeless device page keeps a native frame (plus the hidden menu bar)`);
    assert.deepEqual(mod.windowChrome("session"), NATIVE, `${c.name}: arbitrary pages stay closable by the OS (plus the hidden menu bar)`);
  }
  for (const source of [JS, TS, TS_AS_JS]) {
    assert.doesNotMatch(source, /preload\s*:/, "chrome options never inject a preload");
    assert.doesNotMatch(source, /sandbox\s*:\s*false/, "chrome options never relax the sandbox");
  }
});

// ── Host titlebar: static DOM/CSS placement, then verbatim front-end logic under a DOM stub ──────

test("host titlebar markup and CSS: drag strip, no-drag buttons, cluster hidden until frameless", () => {
  const header = HOST_HTML.indexOf('id="window-titlebar"');
  assert.ok(header > HOST_HTML.indexOf('class="workspace-shell"') && header < HOST_HTML.indexOf('class="utility-header"'));
  assert.ok(header > HOST_HTML.indexOf("</aside>") && header < HOST_HTML.indexOf('id="browser-pane"'));
  assert.match(HOST_HTML, /<header id="window-titlebar"[^>]*role="toolbar"[^>]*aria-label="Window controls">/);
  const actions = [...HOST_HTML.matchAll(/data-win-action="([^"]+)"/g)].map((m) => m[1]);
  assert.deepEqual(actions, ["minimize", "maximize", "close"]);
  assert.equal(HOST_HTML.split('<span class="brand-mark" aria-hidden="true">S</span>').length - 1, 2);
  assert.match(HOST_CSS, /--titlebar-h:\s*36px/);
  assert.match(HOST_CSS, /\.window-titlebar\s*\{[^}]*-webkit-app-region:\s*drag/);
  assert.match(HOST_CSS, /\.window-titlebar button\s*\{[^}]*-webkit-app-region:\s*no-drag/);
  assert.match(HOST_CSS, /\.caption-buttons\s*\{\s*display:\s*none/);
  assert.match(HOST_CSS, /\.frameless\s*\.caption-buttons\s*\{\s*display:\s*flex/);
  assert.match(HOST_CSS, /\.window-title\s*\{[^}]*text-overflow:\s*ellipsis/);
  assert.doesNotMatch(HOST_CSS, /\.slot\s*\{[^}]*app-region/, "native views are never drag regions");
  assert.match(HOST_CSS, /\[dir="rtl"\]\s*\.caption-buttons\s*\{\s*flex-direction:\s*row-reverse/);
  assert.match(HOST_CSS, /@media \(forced-colors: active\)[\s\S]*\.window-titlebar\s*\{[^}]*Canvas/);
  // Alt+Space is OS-owned: the fallback is documented, never re-implemented in the renderer.
  assert.match(HOST_JS, /Alt\+Space/, "the lost system menu is documented where the caption lives");
  assert.doesNotMatch(HOST_JS, /altKey/, "no fake Alt+Space handler shadows the OS menu");
});

const CHROME_BLOCK = HOST_JS.slice(
  HOST_JS.indexOf("  // ── Window chrome"),
  HOST_JS.indexOf("  // ── State"),
);
assert.ok(CHROME_BLOCK.includes("summriseWindowControls") && CHROME_BLOCK.includes("dblclick"),
  "the real host.js chrome block was located");

/** Execute the verbatim chrome block with an injected mode answer and a minimal DOM. */
function runHostChrome({ mode, language = "en-US", withControls = true, modeFails = false }) {
  function element(extra = {}) {
    return {
      ...extra,
      listeners: {},
      addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); },
      fire(type, event = {}) { for (const fn of this.listeners[type] || []) fn.call(this, event); },
    };
  }
  const classes = new Set();
  const titlebar = element();
  const buttons = ["minimize", "maximize", "close"].map((action) =>
    element({ action, getAttribute(name) { return name === "data-win-action" ? this.action : null; } }));
  const doc = {
    documentElement: {
      dir: "ltr",
      classList: { toggle(name, on) { if (on) classes.add(name); else classes.delete(name); } },
    },
    getElementById: (id) => (id === "window-titlebar" ? titlebar : null),
    querySelectorAll: (sel) => (sel === "[data-win-action]" ? buttons : []),
  };
  const calls = [];
  const controls = withControls ? {
    mode: () => (modeFails ? Promise.reject(new Error("no answer")) : Promise.resolve(mode)),
    minimize: () => { calls.push("minimize"); return Promise.resolve(); },
    toggleMaximize: () => { calls.push("toggleMaximize"); return Promise.resolve(); },
    close: () => { calls.push("close"); return Promise.resolve(); },
  } : null;
  new Function("window", "document", "navigator", "$", CHROME_BLOCK)(
    { summriseWindowControls: controls }, doc, { language }, (id) => doc.getElementById(id),
  );
  return { classes, titlebar, buttons, calls, doc };
}

const flush = async () => { await Promise.resolve(); await Promise.resolve(); };
const dbl = (onButton) => ({ target: { closest: () => (onButton ? {} : null) } });

test("Win10 caption front-end logic: buttons and double-click act ONLY in frameless mode", async () => {
  const frameless = runHostChrome({ mode: { platform: "win32", frameless: true } });
  await flush();
  assert.ok(frameless.classes.has("frameless"), "Win10 fallback turns our caption cluster on");
  assert.ok(!frameless.classes.has("native-darwin"));

  frameless.titlebar.fire("dblclick", dbl(false));
  assert.deepEqual(frameless.calls, ["toggleMaximize"], "drag-header double-click maximizes");
  frameless.titlebar.fire("dblclick", dbl(true));
  assert.deepEqual(frameless.calls, ["toggleMaximize"], "double-click on a caption button does not maximize");

  // The maximize button is deliberately a TOGGLE: it drives the same IPC method as double-click.
  for (const [i, method] of ["minimize", "toggleMaximize", "close"].entries()) {
    frameless.buttons[i].fire("click");
    assert.equal(frameless.calls.at(-1), method, `caption button ${i} drives ${method}`);
  }
  assert.equal(frameless.calls.length, 4);
});

test("macOS / Win11 WCO / Linux front-end keeps OS controls: no caption or double-click actions", async () => {
  for (const mode of [
    { platform: "darwin", frameless: false },
    { platform: "win32", frameless: false },
    { platform: "linux", frameless: false },
  ]) {
    const dom = runHostChrome({ mode });
    await flush();
    assert.ok(!dom.classes.has("frameless"), `${mode.platform}: cluster stays hidden`);
    assert.equal(dom.classes.has("native-darwin"), mode.platform === "darwin", "macOS reserves traffic-light inset");
    dom.titlebar.fire("dblclick", dbl(false));
    for (const button of dom.buttons) button.fire("click");
    assert.deepEqual(dom.calls, [], `${mode.platform}: OS owns the caption and the system menu`);
  }
});

test("front-end degrades safely: no bridge, a rejected mode reply, or an RTL locale", async () => {
  const noControls = runHostChrome({ mode: { platform: "win32", frameless: true }, withControls: false });
  await flush();
  assert.ok(!noControls.classes.has("frameless"));
  noControls.titlebar.fire("dblclick", dbl(false));
  for (const button of noControls.buttons) button.fire("click");
  assert.deepEqual(noControls.calls, [], "without the narrow bridge nothing can drive the caption");

  const rejected = runHostChrome({ mode: null, modeFails: true });
  await flush();
  assert.ok(!rejected.classes.has("frameless"), "a failed mode reply keeps the OS-drawn path");
  rejected.titlebar.fire("dblclick", dbl(false));
  assert.deepEqual(rejected.calls, []);

  const rtl = runHostChrome({ mode: { platform: "win32", frameless: true }, language: "ar" });
  await flush();
  assert.equal(rtl.doc.documentElement.dir, "rtl", "locale mirrors our own caption cluster");
  const ltr = runHostChrome({ mode: { platform: "win32", frameless: true }, language: "en-US" });
  await flush();
  assert.equal(ltr.doc.documentElement.dir, "ltr", "LTR is left untouched");
});
