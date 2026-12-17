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
function completeBridges() {
  const state = async () => ({ url: "", title: "", visible: false, canBack: false, canFwd: false, load: null });
  return {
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
  assert.ok(ids.size >= 30, `host.js asks for ${ids.size} ids`);
  for (const id of ids) assert.ok(document.getElementById(id), `host.html has #${id}`);

  // NATIVE FRAME: no in-page title bar or caption buttons; the page's own landmarks remain.
  assert.equal(document.getElementById("window-titlebar"), null);
  assert.equal(document.querySelectorAll('[data-win-action]').length, 0, "no page-drawn caption buttons");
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

test("the sidebar identity carries the light inline SVG brand mark beside the Summrise wordmark", () => {
  const { document } = createDom(HTML);
  const mark = document.querySelector(".identity .brand-mark");
  assert.ok(mark, "the brand mark sits in the sidebar identity");
  assert.equal(mark.localName, "svg");
  assert.equal(mark.getAttribute("viewBox"), "0 0 48 48");
  assert.equal(mark.getAttribute("aria-hidden"), "true");
  assert.equal(document.querySelectorAll(".brand-mark").length, 1, "one brand mark");
  assert.equal(document.querySelector("span.brand-mark"), null, "no old text monogram");
  const rect = mark.querySelector("rect");
  assert.equal(rect.getAttribute("fill"), "#FFFFFF", "white tile ground");
  assert.equal(rect.getAttribute("stroke"), "#121214", "ink tile border");
  const paths = mark.querySelectorAll("path");
  assert.equal(paths.length, 2);
  assert.equal(paths[0].getAttribute("stroke"), "#121214", "ink squared S");
  assert.equal(paths[1].getAttribute("stroke"), "#e8590c", "orange sun arc");
  const word = document.querySelector(".identity-word");
  assert.match(word.textContent, /Summrise/);
  assert.match(word.textContent, /Desktop workspace/);
  assert.doesNotMatch(HTML, /#b4451f|terracotta/i, "no terracotta brand mark remains");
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

  dom.document.getElementById("tab-browser").click();
  await dom.flush();
  assert.equal(dom.document.getElementById("browser-pane").hidden, false);
  assert.equal(dom.document.getElementById("harness-pane").hidden, true);
});
