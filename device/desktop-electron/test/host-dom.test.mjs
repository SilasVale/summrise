// DOM tests for the host page: the document Electron loads (src/host.html) and the glue it runs
// (src/host.js), evaluated against the deterministic DOM in test/fixtures/dom.mjs.
//
// WHAT THIS COVERS that the source-pin suites (window-titlebar / surfaces) do not: the page actually
// PARSES into the tree host.js expects, every id host.js asks for exists, the bridge-missing fallback
// message appears (and every control is disabled) when the preload is absent, and with a complete
// bridge the page boots, paints and switches tabs.
import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { createDom } from "./fixtures/dom.mjs";

const read = (p) => readFileSync(new URL(p, import.meta.url), "utf8");
const HTML = read("../src/host.html");
const HOST_JS = read("../src/host.js");
const CSS = read("../src/host.css");

/** The preload surface host.js insists on, faked with resolved promises. */
function completeBridges({ frameless = false } = {}) {
  const state = async () => ({ url: "", title: "", visible: false, canBack: false, canFwd: false, load: null });
  const calls = { close: 0, minimize: 0, toggleMaximize: 0 };
  return {
    calls,
    bridges: {
      summriseBrowser: {
        navigate: async (url) => ({ url }),
        back: async () => {}, fwd: async () => {}, reload: async () => {}, zoom: async () => {},
        place: async () => {}, state, recover: async () => {}, onNav() {}, onGone() {},
      },
      summriseHarness: {
        targets: async () => ({ targets: [] }),
        open: async () => {}, go: async () => {}, place: async () => {}, state,
        reload: async () => {}, recover: async () => {}, onGone() {},
      },
      summriseWindowControls: {
        mode: async () => ({ platform: frameless ? "win32" : "linux", frameless }),
        minimize: async () => { calls.minimize += 1; },
        toggleMaximize: async () => { calls.toggleMaximize += 1; },
        close: async () => { calls.close += 1; },
      },
    },
  };
}

test("host.html parses into the document host.js expects", () => {
  const { document } = createDom(HTML);
  assert.equal(document.documentElement.localName, "html");
  assert.equal(document.documentElement.getAttribute("lang"), "en");
  assert.equal(document.querySelector("title").textContent, "Summrise Browser");

  // Every id host.js reaches for is in the document it is loaded with.
  const ids = new Set([...HOST_JS.matchAll(/\$\("([^"]+)"\)|getElementById\("([^"]+)"\)/g)].map((m) => m[1] ?? m[2]));
  assert.ok(ids.size >= 35, `host.js asks for ${ids.size} ids`);
  for (const id of ids) assert.ok(document.getElementById(id), `host.html has #${id}`);

  // The structure the window chrome and the tabs rely on.
  const titlebar = document.getElementById("window-titlebar");
  assert.equal(titlebar.getAttribute("role"), "toolbar");
  assert.equal(titlebar.getAttribute("aria-label"), "Window controls");
  assert.equal(document.querySelectorAll('[data-win-action]').length, 3);
  for (const tab of ["browser", "harness"]) {
    const button = document.getElementById(`tab-${tab}`);
    assert.equal(button.getAttribute("role"), "tab");
    assert.equal(button.getAttribute("aria-controls"), `${tab}-pane`);
    assert.equal(document.getElementById(`${tab}-pane`).getAttribute("role"), "tabpanel");
  }
  assert.equal(document.getElementById("browser-pane").hidden, false);
  assert.equal(document.getElementById("harness-pane").hidden, true);
  assert.equal(document.querySelectorAll(".slot").length, 2);
});

test("host.html references only assets that exist next to it", () => {
  const { document } = createDom(HTML);
  const assets = document.querySelectorAll("[src], [href]");
  assert.ok(assets.length >= 2, "the page loads its stylesheet and its script");
  for (const element of assets) {
    const url = element.getAttribute("src") ?? element.getAttribute("href");
    assert.doesNotMatch(url, /^[a-z]+:/i, `${url} is not a remote asset`);
    assert.ok(existsSync(new URL("../src/" + url, import.meta.url)), `src/${url} exists`);
  }
  for (const [, target] of CSS.matchAll(/url\(\s*['"]?([^'")]+)['"]?\s*\)/g)) {
    assert.doesNotMatch(target, /^(https?:|data:)/, `${target} is a local asset`);
    assert.ok(existsSync(new URL("../src/" + target, import.meta.url)), `src/${target} exists`);
  }
});

test("without the preload bridge the page says so and disables every control", () => {
  const dom = createDom(HTML);
  assert.equal(dom.document.getElementById("bridge-missing").hidden, true, "the source document starts hidden");
  dom.run(HOST_JS);
  const notice = dom.document.getElementById("bridge-missing");
  assert.equal(notice.hidden, false, "the notice is shown");
  assert.match(notice.textContent, /host bridge is missing \(summriseBrowser and summriseHarness\)/);
  const controls = dom.document.querySelectorAll("button, input, select");
  assert.ok(controls.length > 15, `${controls.length} controls`);
  for (const control of controls) assert.equal(control.disabled, true, `${control.id || control.localName} is disabled`);
});

test("with a complete bridge the page boots, paints and leaves the notice hidden", async () => {
  const { bridges } = completeBridges();
  const dom = createDom(HTML, { window: bridges });
  dom.run(HOST_JS);
  await dom.flush();

  assert.equal(dom.document.getElementById("bridge-missing").hidden, true, "no missing-bridge notice");
  assert.equal(dom.document.getElementById("browser-status-state").textContent, "hidden");
  assert.equal(dom.document.getElementById("browser-status").dataset.state, "hidden");
  assert.equal(dom.document.getElementById("browser-status-visibility").textContent, "View hidden");
  assert.equal(dom.document.getElementById("browser-toggle").textContent, "Show");
  assert.equal(dom.document.getElementById("browser-retry").disabled, true, "retry needs a failed load");
  assert.equal(dom.document.getElementById("browser-go").disabled, false);
  assert.equal(dom.document.getElementById("harness-go").disabled, true, "no harness door was advertised");
  assert.equal(dom.document.getElementById("harness-target").textContent, "no harness door");
  assert.equal(dom.document.getElementById("window-title").textContent, "Summrise Browser — Browser");
});

test("clicking the Harness tab shows its pane and hides the Browser pane", async () => {
  const { bridges } = completeBridges();
  const dom = createDom(HTML, { window: bridges });
  dom.run(HOST_JS);
  await dom.flush();

  dom.document.getElementById("tab-harness").click();
  await dom.flush();
  assert.equal(dom.document.getElementById("harness-pane").hidden, false);
  assert.equal(dom.document.getElementById("browser-pane").hidden, true);
  assert.equal(dom.document.getElementById("tab-harness").getAttribute("aria-selected"), "true");
  assert.equal(dom.document.getElementById("tab-browser").getAttribute("aria-selected"), "false");
  assert.equal(dom.document.getElementById("window-title").textContent, "Summrise Browser — Harness");

  dom.document.getElementById("tab-browser").click();
  await dom.flush();
  assert.equal(dom.document.getElementById("browser-pane").hidden, false);
  assert.equal(dom.document.getElementById("harness-pane").hidden, true);
});

test("caption buttons ride the window-controls bridge only on a frameless window", async () => {
  const { bridges, calls } = completeBridges({ frameless: true });
  const dom = createDom(HTML, { window: bridges });
  dom.run(HOST_JS);
  await dom.flush();
  assert.equal(dom.document.documentElement.classList.contains("frameless"), true, "the mode answer is painted");

  dom.document.querySelector('[data-win-action="close"]').click();
  dom.document.querySelector('[data-win-action="minimize"]').click();
  await dom.flush();
  assert.equal(calls.close, 1);
  assert.equal(calls.minimize, 1);
});
