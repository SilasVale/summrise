// Self-tests for the real-browser performance gate. Runs the pure assertion
// engine against deliberately compliant/violating metric fixtures AND drives
// two local fixture pages through the actual Chromium measurement path so the
// CLS / long-task observers are proven end to end.
import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { existsSync } from "node:fs";
import {
  DEFAULT_THRESHOLDS, RULES, evaluateMetrics, resolveThresholds, gzipKiB, isAssetResponse,
  xtermBeforeDcl, classifyFailure, measureOnce, launchBrowser, DEFAULT_CHROME
} from "./perf-gate.mjs";

const compliantPanel = {
  cls: 0.02, longtasks: [{ start: 10, dur: 12 }], domReads: [{ label: "getBoundingClientRect", dur: 3 }],
  bundleGzipKiB: 90, xtermBeforeDcl: false, dcl: 100
};
const compliantConsole = {
  cls: 0.01, longtasks: [{ start: 20, dur: 40 }],
  domReads: [{ label: "getBoundingClientRect", dur: 4 }],
  layoutEvents: [{ durMs: 12 }], bundleGzipKiB: 330, xtermBeforeDcl: false, dcl: 100
};
const violating = {
  cls: 0.31, longtasks: [{ start: 50, dur: 860 }],
  domReads: [{ label: "getBoundingClientRect", dur: 1550 }],
  layoutEvents: [{ durMs: 1547 }], bundleGzipKiB: 420,
  xtermBeforeDcl: true, dcl: 500
};

const ruleIds = (failures) => failures.map((f) => f.rule).sort();

test("compliant fixture passes every panel and console rule", () => {
  assert.deepEqual(evaluateMetrics({ metrics: { ...compliantPanel, landing: true }, lane: "panel" }), []);
  assert.deepEqual(evaluateMetrics({ metrics: { ...compliantPanel, landing: false }, lane: "panel" }), []);
  assert.deepEqual(evaluateMetrics({ metrics: { ...compliantConsole, home: true }, lane: "console" }), []);
});

test("violating fixture fails and attributes failures to the right lane", () => {
  const panel = evaluateMetrics({ metrics: { ...violating, landing: true }, lane: "panel" });
  const consoleF = evaluateMetrics({ metrics: { ...violating, home: true }, lane: "console" });
  assert.deepEqual(ruleIds(panel), [RULES.BUNDLE_GZIP, RULES.CLS, RULES.LONG_TASK, RULES.PANEL_XTERM_BEFORE_DCL].sort());
  assert.deepEqual(ruleIds(consoleF), [RULES.BUNDLE_GZIP, RULES.CLS, RULES.CONSOLE_BRING_LAYOUT, RULES.CONSOLE_LAYOUT, RULES.LONG_TASK].sort());
  assert.ok(panel.every((f) => f.attribution === "panel"));
  assert.ok(consoleF.every((f) => f.attribution === "console"));
  assert.ok(consoleF.find((f) => f.rule === RULES.CONSOLE_BRING_LAYOUT).message.includes("approximation"));
});

test("thresholds are configurable via config, env, and are otherwise the documented defaults", () => {
  assert.deepEqual(resolveThresholds(), DEFAULT_THRESHOLDS);
  const raised = resolveThresholds({ clsMax: 0.5, longTaskMaxMs: 900, consoleLayoutMaxMs: 1600,
    consoleBringLayoutMaxMs: 1600, panelBundleGzipKiB: 500, consoleBundleGzipKiB: 500 });
  assert.deepEqual(evaluateMetrics({ metrics: { ...violating, landing: true, xtermBeforeDcl: false }, lane: "panel", thresholds: raised }), []);
  assert.deepEqual(evaluateMetrics({ metrics: { ...violating, home: true }, lane: "console", thresholds: raised }), []);
  assert.equal(resolveThresholds({}, { PERF_GATE_CLS_MAX: "0.07" }).clsMax, 0.07);
  assert.throws(() => resolveThresholds({ nope: 1 }), /unknown threshold/);
});

test("xterm-before-DCL is a strict resource-timing check and gzip uses level 6", () => {
  const dcl = 200;
  assert.equal(xtermBeforeDcl([{ name: "http://x/panel/xterm.js", responseEnd: 199 }], dcl), true);
  assert.equal(xtermBeforeDcl([{ name: "http://x/panel/xterm.js", responseEnd: 201 }], dcl), false);
  assert.equal(xtermBeforeDcl([{ name: "http://x/panel/panel-workspace.js", responseEnd: 10 }], dcl), false);
  assert.ok(gzipKiB("a".repeat(4096)) < 1);
  assert.equal(isAssetResponse({ contentType: "text/html", url: "/" }), true);
  assert.equal(isAssetResponse({ contentType: "application/javascript", url: "/app.js" }), true);
  assert.equal(isAssetResponse({ contentType: "application/json", url: "/audit?limit=1000" }), false);
  assert.equal(isAssetResponse({ contentType: "text/plain", url: "/session" }), false);
  assert.equal(classifyFailure({ value: 0.105, limit: 0.1 }), "threshold-issue");
  assert.equal(classifyFailure({ value: 0.31, limit: 0.1 }), "real-violation");
});

test("real Chromium: violating fixture fails CLS/long task, compliant fixture passes", { timeout: 60000 }, async (t) => {
  if (!existsSync(DEFAULT_CHROME)) return t.skip(`Chromium not found at ${DEFAULT_CHROME}`);
  const compliant = "<!doctype html><html><head><title>ok</title></head><body><main><h1>OK</h1><p>stable</p></main></body></html>";
  const violatingPage = `<!doctype html><html><head><title>bad</title></head><body>
    <div id="top" style="height:400px;width:100%;background:#e33">TOP</div><script>
      function shift() {
        const block = document.createElement('div');
        block.style.cssText = 'height:520px;width:100%;background:#bbb';
        document.body.insertBefore(block, document.getElementById('top'));
        document.getElementById('top').getBoundingClientRect();
      }
      // Paint the initial frame first: shifts before first paint are not CLS.
      requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(() => {
        shift();
        const until = performance.now() + 350;
        while (performance.now() < until) {}
      }, 100)));
    </script></body></html>`;
  const server = createServer((req, res) => {
    res.setHeader("content-type", "text/html; charset=utf-8");
    res.end(req.url.startsWith("/bad") ? violatingPage : compliant);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const base = `http://127.0.0.1:${server.address().port}/`;
  let browser;
  try {
    browser = await launchBrowser();
    const good = await measureOnce({ browser, url: base, width: 1280, surface: "compliant-fixture" });
    const bad = await measureOnce({ browser, url: `${base}bad`, width: 1280, surface: "violating-fixture" });
    const goodFailures = evaluateMetrics({ metrics: { ...good, home: true }, lane: "console" });
    const badFailures = evaluateMetrics({ metrics: { ...bad, home: true }, lane: "console" });
    t.diagnostic(JSON.stringify({
      good: { cls: good.cls, longest: Math.max(0, ...good.longtasks.map((x) => x.dur)) },
      bad: { cls: bad.cls, longest: Math.max(0, ...bad.longtasks.map((x) => x.dur)) },
      rules: ruleIds(badFailures)
    }));
    assert.deepEqual(goodFailures, [], "compliant browser fixture must pass");
    assert.ok(ruleIds(badFailures).includes(RULES.CLS), "violating fixture must fail CLS");
    assert.ok(ruleIds(badFailures).includes(RULES.LONG_TASK), "violating fixture must fail long task");
  } finally {
    if (browser) await browser.close();
    server.close();
  }
});
