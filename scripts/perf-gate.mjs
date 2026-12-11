#!/usr/bin/env node
// Real-browser performance gate for the panel and console surfaces.
//
// Usage (direct):
//   node scripts/perf-gate.mjs [--iterations 3] [--surface Overview] [-w 390]
//                              [--json <file>] [--out <dir>] [--config <file>]
//                              [--lock <name>] [--settle-ms 1200] [--trace-panel]
//
// Usage (serialized with the other gates, preferred on a loaded host):
//   bash scripts/gate-resource-guard.sh --lock browser -- \
//     node scripts/perf-gate.mjs --iterations 3 --out .superpowers/sdd/round36-release/perf-gate-artifacts
// `--lock <name>` on this script itself takes the same /tmp/summrise-gate-<name>.lock
// slot (an atomic create + retry, released on exit); it is a convenience for callers
// that do not wrap the command in gate-resource-guard.sh.
//
// The byte budget counts HTML+assets (CSS/JS/font/image), not application/json
// API responses; see ux-perf-budget.md §1/§3 for the same grouping.
// Configurable thresholds (documented in .superpowers/sdd/round36-release/perf-gate.md):
//   clsMax=0.1, longTaskMaxMs=200, consoleLayoutMaxMs=100,
//   consoleBringLayoutMaxMs=50, panelBundleGzipKiB=150, consoleBundleGzipKiB=350
// Override with PERF_GATE_<NAME> env vars or --config <json> (flat object).
//
// One failing cell still produces a screenshot, the CDP trace and metrics.json under
// --out; `--surface`/`-w` narrow the run to one cell for debugging. Exit 0 = all pass,
// 1 = at least one assertion failed, 2 = bad args / no browser / unreachable target.
import { createRequire } from "node:module";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, unlinkSync, writeFileSync, readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { join, dirname } from "node:path";
import { pathToFileURL } from "node:url";
import { resolveChrome } from "./chrome-path.mjs";

const requireTools = createRequire(new URL("../tools/playwright/package.json", import.meta.url));

// ---------------------------------------------------------------------------
// Thresholds configuration
// ---------------------------------------------------------------------------
export const DEFAULT_THRESHOLDS = Object.freeze({
  clsMax: 0.1,
  longTaskMaxMs: 200,
  consoleLayoutMaxMs: 100,
  consoleBringLayoutMaxMs: 50,
  panelBundleGzipKiB: 150,
  consoleBundleGzipKiB: 350
});

const ENV_KEYS = {
  clsMax: "PERF_GATE_CLS_MAX",
  longTaskMaxMs: "PERF_GATE_LONG_TASK_MAX_MS",
  consoleLayoutMaxMs: "PERF_GATE_CONSOLE_LAYOUT_MAX_MS",
  consoleBringLayoutMaxMs: "PERF_GATE_BRING_LAYOUT_MAX_MS",
  panelBundleGzipKiB: "PERF_GATE_PANEL_BUNDLE_KIB",
  consoleBundleGzipKiB: "PERF_GATE_CONSOLE_BUNDLE_KIB"
};

export function resolveThresholds(overrides = {}, env = process.env) {
  const out = { ...DEFAULT_THRESHOLDS };
  for (const [key, envKey] of Object.entries(ENV_KEYS)) {
    if (env[envKey] !== undefined) {
      const n = Number(env[envKey]);
      if (!Number.isFinite(n) || n < 0) throw new Error(`${envKey} must be a non-negative number`);
      out[key] = n;
    }
  }
  for (const [key, value] of Object.entries(overrides || {})) {
    if (!(key in DEFAULT_THRESHOLDS)) throw new Error(`unknown threshold: ${key}`);
    const n = Number(value);
    if (!Number.isFinite(n) || n < 0) throw new Error(`threshold ${key} must be a non-negative number`);
    out[key] = n;
  }
  return out;
}

// ---------------------------------------------------------------------------
// Surfaces. Panel views mirror the audited build; console routes mirror Home /
// Activity / Device-Terminal (the surfaces the root-cause record calls out).
// ---------------------------------------------------------------------------
const panelBase = process.env.PANEL_BASE_URL || "http://127.0.0.1:18092";
const consoleBase = process.env.CONSOLE_BASE_URL || "http://127.0.0.1:18197";
export const SURFACES = Object.freeze([
  { lane: "panel", name: "Overview", url: `${panelBase}/panel`, landing: true },
  { lane: "panel", name: "Work", url: `${panelBase}/panel?view=work` },
  { lane: "panel", name: "Live", url: `${panelBase}/panel?view=live` },
  { lane: "panel", name: "Machine", url: `${panelBase}/panel?view=machine` },
  { lane: "panel", name: "Activity", url: `${panelBase}/activity` },
  { lane: "console", name: "Home", url: `${consoleBase}/#home`, home: true },
  { lane: "console", name: "Activity", url: `${consoleBase}/#activity` },
  { lane: "console", name: "Device/Terminal", url: `${consoleBase}/#device/terminal` }
]);
export const DEFAULT_WIDTHS = Object.freeze([390, 1280]);

export const RULES = Object.freeze({
  CLS: "cls",
  LONG_TASK: "long-task",
  CONSOLE_LAYOUT: "console-layout",
  CONSOLE_BRING_LAYOUT: "console-bring-layout",
  PANEL_XTERM_BEFORE_DCL: "panel-xterm-before-dcl",
  BUNDLE_GZIP: "bundle-gzip"
});

// ---------------------------------------------------------------------------
// Pure assertion engine (used by the gate and by the fixture tests)
// ---------------------------------------------------------------------------
export function gzipKiB(body) {
  if (typeof body === "string") body = Buffer.from(body, "utf8");
  return gzipSync(body, { level: 6 }).length / 1024;
}

// The byte budget covers HTML + assets (CSS/JS/font/image), not data returned by
// the app's own API calls. Excluding application/json keeps the budget comparable
// with ux-perf-budget.md, which grouped decoded bodies by resource kind.
export function isAssetResponse({ contentType = "", url = "" } = {}) {
  const type = String(contentType).split(";")[0].trim().toLowerCase();
  if (/^(application\/json|application\/xml|application\/protobuf|text\/plain)/.test(type)) return false;
  if (/^(text\/html|text\/css|text\/javascript|application\/javascript|application\/x-javascript|image\/|font\/|application\/font|application\/wasm|application\/octet-stream)/.test(type)) return true;
  return !type && /\.(html?|css|js|mjs|woff2?|ttf|png|jpe?g|gif|svg|webp|ico)(?:\?|$)/i.test(url);
}

export function xtermBeforeDcl(resourceTiming = [], dcl = Infinity) {
  if (!Number.isFinite(dcl)) return false;
  return resourceTiming.some((entry) =>
    /\/xterm(?:\.min)?\.js(?:\?|$)/i.test(entry.name) &&
    Number(entry.responseEnd) < dcl
  );
}

const maxOf = (rows, key) => rows.reduce((max, row) => Math.max(max, Number(row[key]) || 0), 0);

export function evaluateMetrics({ metrics = {}, lane, thresholds = DEFAULT_THRESHOLDS }) {
  const failures = [];
  const add = (rule, value, limit, unit, message) => failures.push({
    rule, lane, surface: metrics.surface ?? null, width: metrics.width ?? null,
    value, limit, unit, message, attribution: lane
  });
  const t = thresholds;
  const cls = Number(metrics.cls) || 0;
  if (cls > t.clsMax) add(RULES.CLS, cls, t.clsMax, "unitless",
    `CLS ${cls.toFixed(4)} exceeds ${t.clsMax}`);

  // Long-task guard is scoped to the two landing surfaces the root-cause record names.
  if ((lane === "panel" && metrics.landing) || (lane === "console" && metrics.home)) {
    const longest = maxOf(metrics.longtasks || [], "dur");
    if (longest > t.longTaskMaxMs) add(RULES.LONG_TASK, longest, t.longTaskMaxMs, "ms",
      `longest long task ${Math.round(longest)} ms exceeds ${t.longTaskMaxMs} ms`);
  }

  if (lane === "console") {
    // Main-thread Layout events come from a CDP trace (devtools.timeline).
    const layout = maxOf(metrics.layoutEvents || [], "durMs");
    if (layout > t.consoleLayoutMaxMs) add(RULES.CONSOLE_LAYOUT, layout, t.consoleLayoutMaxMs, "ms",
      `main-thread Layout ${Math.round(layout)} ms exceeds ${t.consoleLayoutMaxMs} ms`);

    // bring() approximation: the forced layout is measured at the DOM reads that
    // bring() performs (getBoundingClientRect / offsetWidth / scrollWidth/Height /
    // clientWidth). A single read slower than the budget is a forced synchronous
    // layout caused by that read-after-write pattern; a minified build cannot be
    // mapped to the bring() symbol reliably, so this is an explicit approximation.
    const bring = maxOf(metrics.domReads || [], "dur");
    if (bring > t.consoleBringLayoutMaxMs) add(RULES.CONSOLE_BRING_LAYOUT, bring,
      t.consoleBringLayoutMaxMs, "ms",
      `slowest bring-like DOM read ${Math.round(bring)} ms exceeds ${t.consoleBringLayoutMaxMs} ms (marks approximation)`);
  }

  if (lane === "panel" && metrics.landing && metrics.xtermBeforeDcl) {
    add(RULES.PANEL_XTERM_BEFORE_DCL, metrics.xtermBeforeDcl, false, "boolean",
      "xterm.js loaded before DOMContentLoaded on the Overview landing");
  }

  const budget = lane === "panel" ? t.panelBundleGzipKiB : t.consoleBundleGzipKiB;
  const bundle = Number(metrics.bundleGzipKiB) || 0;
  if (bundle > budget) add(RULES.BUNDLE_GZIP, bundle, budget, "KiB",
    `gzip HTML+assets ${bundle.toFixed(1)} KiB exceeds ${budget} KiB`);

  return failures;
}

// Borderline failures (within 10% over the limit) are reported as threshold
// issues; larger overshoots are real violations. This is a reporting heuristic,
// not an assertion — every failure still fails the gate.
export function classifyFailure(failure) {
  if (typeof failure.limit !== "number") return "real-violation";
  return failure.value <= failure.limit * 1.1 ? "threshold-issue" : "real-violation";
}

// ---------------------------------------------------------------------------
// Browser measurement
// ---------------------------------------------------------------------------
// Import-time env snapshot via the shared resolver (see chrome-path.mjs):
// re-exported under this name so perf-gate.test.mjs can keep importing
// DEFAULT_CHROME from here. resolveChrome() never throws at load, so the
// pure tests still import cleanly without a browser installed.
export const DEFAULT_CHROME = resolveChrome();

export function launchBrowser() {
  const { chromium } = requireTools("playwright");
  const executablePath = process.env.CHROME || process.env.PERF_GATE_CHROME || DEFAULT_CHROME;
  if (!existsSync(executablePath)) throw new Error(`Chromium not found at ${executablePath} (set CHROME=...)`);
  return chromium.launch({
    executablePath, headless: true,
    args: ["--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage", "--hide-scrollbars"]
  });
}

const INIT_SCRIPT = () => {
  const w = window;
  w.__pg = { cls: 0, shifts: [], lcp: 0, longtasks: [], domReads: [] };
  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) {
        if (e.hadRecentInput) continue;
        w.__pg.cls += e.value;
        if (w.__pg.shifts.length < 50) w.__pg.shifts.push({ t: e.startTime, value: e.value });
      }
    }).observe({ type: "layout-shift", buffered: true });
  } catch {}
  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) {
        if (w.__pg.longtasks.length < 100) w.__pg.longtasks.push({ start: e.startTime, dur: e.duration });
      }
    }).observe({ type: "longtask", buffered: true });
  } catch {}
  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) w.__pg.lcp = e.startTime;
    }).observe({ type: "largest-contentful-paint", buffered: true });
  } catch {}

  // Marks approximation for bring()-induced forced layout: time the DOM reads
  // that the layout effect performs. Only slow reads are retained.
  const record = (label, t0) => {
    const dur = performance.now() - t0;
    if (dur >= 1 && w.__pg.domReads.length < 200) w.__pg.domReads.push({ label, dur, t: t0 });
  };
  const origRect = Element.prototype.getBoundingClientRect;
  Element.prototype.getBoundingClientRect = function (...args) {
    const t0 = performance.now();
    try { return origRect.apply(this, args); } finally { record("getBoundingClientRect", t0); }
  };
  for (const prop of ["offsetWidth", "offsetHeight", "scrollWidth", "clientWidth"]) {
    let owner = Element.prototype;
    let desc = Object.getOwnPropertyDescriptor(owner, prop);
    if (!desc || !desc.get) {
      owner = HTMLElement.prototype;
      desc = Object.getOwnPropertyDescriptor(owner, prop);
    }
    if (!desc || !desc.get) continue;
    const orig = desc.get;
    Object.defineProperty(owner, prop, {
      configurable: true, enumerable: desc.enumerable,
      get() { const t0 = performance.now(); try { return orig.call(this); } finally { record(prop, t0); } }
    });
  }
};

const step = (message) => {
  if (process.env.PERF_GATE_VERBOSE === "1") console.error(`[perf-gate ${new Date().toISOString()}] ${message}`);
};

const readTrace = (session, sink, done) => new Promise(async (resolveTrace) => {
  const onData = ({ value }) => {
    if (!Array.isArray(value)) return;
    for (const event of value) {
      if (sink.length < 50000) sink.push(event);
    }
  };
  session.on("Tracing.dataCollected", onData);
  session.once("Tracing.tracingComplete", () => {
    session.off("Tracing.dataCollected", onData);
    resolveTrace();
  });
  step("Tracing.start");
  await session.send("Tracing.start", {
    categories: "devtools.timeline",
    transferMode: "ReportEvents"
  });
  step("Tracing.start returned");
  done.started = true;
});

export async function measureOnce({ browser, url, width, height = 844, surface = "", trace = false }) {
  const context = await browser.newContext({
    viewport: { width, height }, deviceScaleFactor: 1, serviceWorkers: "block"
  });
  await context.addInitScript(INIT_SCRIPT);
  const page = await context.newPage();
  const responses = [];
  page.on("response", (response) => {
    response.body().then((body) => {
      if (responses.length < 200) responses.push({
        url: response.url(), status: response.status(),
        contentType: response.headers()["content-type"] || "", body
      });
    }).catch(() => {});
  });

  let session = null;
  const traceEvents = [];
  const traceDone = { started: false };
  if (trace) {
    step("newCDPSession");
    session = await context.newCDPSession(page);
    step("CDP session ready");
    // Starts tracing now; the promise resolves only when Tracing.end fires
    // tracingComplete, after the page has been measured.
    traceDone.promise = readTrace(session, traceEvents, traceDone).catch((error) =>
      step(`trace error: ${error.message}`));
  }

  try {
    step(`goto ${url} (trace=${trace})`);
    await page.goto(url, { waitUntil: "load", timeout: 30000 });
    step("loaded");
    await page.waitForTimeout(Number(process.env.PERF_GATE_SETTLE_MS || 1200));
    step("settled");
    const flush = await page.evaluate(() => {
      const w = window;
      const nav = performance.getEntriesByType("navigation")[0] || {};
      return {
        cls: w.__pg.cls,
        shifts: w.__pg.shifts,
        lcp: w.__pg.lcp,
        longtasks: w.__pg.longtasks,
        domReads: w.__pg.domReads,
        dcl: nav.domContentLoadedEventEnd || 0,
        ttfb: nav.responseStart || 0,
        load: nav.loadEventEnd || 0,
        buildStamp: document.querySelector('meta[name="summrise-panel"]')?.content ||
          document.querySelector('meta[name="console-version"]')?.content || null,
        resourceTiming: performance.getEntriesByType("resource").map((e) => ({
          name: e.name, startTime: e.startTime, responseEnd: e.responseEnd
        })),
        scripts: Array.from(document.scripts).map((s) => s.src).filter(Boolean)
      };
    });

    step("evaluated");
    if (trace && traceDone.started) {
      step("Tracing.end");
      await session.send("Tracing.end");
      step("Tracing.end returned");
      // Wait for tracingComplete so every ReportEvents batch is in the sink.
      await Promise.race([
        traceDone.promise,
        new Promise((r) => setTimeout(r, 10000))
      ]);
      step(`trace drained (${traceEvents.length} events)`);
    }

    const assets = responses.filter(isAssetResponse);
    const api = responses.filter((r) => !isAssetResponse(r));
    const bundleGzipKiB = assets.reduce((sum, r) => sum + gzipKiB(r.body), 0);
    const apiGzipKiB = api.reduce((sum, r) => sum + gzipKiB(r.body), 0);
    const layoutEvents = traceEvents
      .filter((e) => e.name === "Layout" && e.ph === "X")
      .map((e) => ({ durMs: (Number(e.dur) || 0) / 1000, t: Number(e.ts) || 0 }));

    return {
      surface, width, url,
      cls: flush.cls, shifts: flush.shifts, lcp: flush.lcp,
      longtasks: flush.longtasks, domReads: flush.domReads,
      dcl: flush.dcl, ttfb: flush.ttfb, load: flush.load, buildStamp: flush.buildStamp,
      resourceTiming: flush.resourceTiming, scripts: flush.scripts,
      responses: responses.map((r) => ({ url: r.url, status: r.status, contentType: r.contentType,
        kind: isAssetResponse(r) ? "asset" : "api", gzipKiB: gzipKiB(r.body) })),
      bundleGzipKiB, apiGzipKiB,
      xtermBeforeDcl: xtermBeforeDcl(flush.resourceTiming, flush.dcl),
      layoutEvents,
      traceEvents: trace ? traceEvents : []
    };
  } finally {
    step("detaching CDP");
    if (session) await session.detach().catch(() => {});
    step("closing context");
    await context.close();
    step("context closed");
  }
}

// ---------------------------------------------------------------------------
// CLI helpers
// ---------------------------------------------------------------------------
function usage(code = 2) {
  console.error([
    "usage: node scripts/perf-gate.mjs [--iterations <n>] [--surface <name>] [-w <width>]",
    "                                  [--config <file>] [--json <file>] [--out <dir>]",
    "                                  [--lock <name>] [--settle-ms <ms>] [--trace-panel]",
    "also: PANEL_BASE_URL, CONSOLE_BASE_URL, CHROME, PERF_GATE_* threshold env vars"
  ].join("\n"));
  process.exit(code);
}

function parseArgs(argv) {
  const opts = { iterations: 3, surfaces: [], widths: [], config: null, json: null,
    out: null, lock: null, settleMs: null, tracePanel: false };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "-w" || a === "--width") {
      const n = Number(argv[++i]);
      if (!Number.isInteger(n) || n <= 0) usage();
      opts.widths.push(n);
    } else if (a === "-s" || a === "--surface") {
      const v = argv[++i];
      if (!v) usage();
      opts.surfaces.push(v);
    } else if (a === "--iterations") {
      const n = Number(argv[++i]);
      if (!Number.isInteger(n) || n < 1) usage();
      opts.iterations = n;
    } else if (a === "--config") {
      opts.config = argv[++i];
      if (!opts.config) usage();
    } else if (a === "--json") {
      opts.json = argv[++i];
      if (!opts.json) usage();
    } else if (a === "--out") {
      opts.out = argv[++i];
      if (!opts.out) usage();
    } else if (a === "--lock") {
      opts.lock = argv[++i];
      if (!opts.lock) usage();
    } else if (a === "--settle-ms") {
      const n = Number(argv[++i]);
      if (!Number.isInteger(n) || n < 0) usage();
      opts.settleMs = n;
    } else if (a === "--trace-panel") {
      opts.tracePanel = true;
    } else if (a === "--help" || a === "-h") {
      usage(0);
    } else {
      usage();
    }
  }
  if (opts.settleMs !== null) process.env.PERF_GATE_SETTLE_MS = String(opts.settleMs);
  return opts;
}

let lockRelease = null;

// `--lock NAME` uses the SAME flock slot as gate-resource-guard.sh
// (/tmp/summrise-gate-NAME.lock), so this gate serialises with sibling browser
// gates whether invoked directly or through the wrapper. A short-lived child
// holds the flock for our lifetime; killing it on exit releases the slot.
function acquireLock(name) {
  const file = name.startsWith("/") ? name : `/tmp/summrise-gate-${name}.lock`;
  const marker = `${file}.${process.pid}.held`;
  try { unlinkSync(marker); } catch {}
  const holder = spawn("flock", ["-x", file, "sh", "-c", `printf ready > ${marker}; exec sleep infinity`], {
    stdio: "ignore", detached: true
  });
  const deadline = Date.now() + 300000;
  const nap = new Int32Array(new SharedArrayBuffer(4));
  while (!existsSync(marker)) {
    if (holder.exitCode !== null) throw new Error(`flock ${file} holder exited (${holder.exitCode})`);
    if (Date.now() >= deadline) { holder.kill("SIGTERM"); throw new Error(`timed out waiting for lock ${file}`); }
    Atomics.wait(nap, 0, 0, 500);
  }
  const release = () => {
    try { process.kill(-holder.pid, "SIGTERM"); } catch { holder.kill("SIGTERM"); }
    try { unlinkSync(marker); } catch {}
  };
  // The holder is a long-lived child; without unref it keeps the Node event
  // loop alive and the gate can never reach its own exit handler.
  holder.unref();
  process.once("exit", release);
  process.once("SIGINT", () => { release(); process.exit(130); });
  process.once("SIGTERM", () => { release(); process.exit(143); });
  lockRelease = release;
  return file;
}

const slug = (s) => String(s).replace(/[^a-zA-Z0-9]+/g, "-").replace(/^-|-$/g, "").toLowerCase();

async function runGate(opts) {
  const thresholds = resolveThresholds(opts.config ? JSON.parse(readFileSync(opts.config, "utf8")) : {});
  let cells = SURFACES.flatMap((surface) => {
    const sel = opts.surfaces.length === 0 || opts.surfaces.some((s) =>
      surface.name.toLowerCase().includes(s.toLowerCase()) ||
      `${surface.lane}/${surface.name}`.toLowerCase().includes(s.toLowerCase()));
    if (!sel) return [];
    return (opts.widths.length ? opts.widths : DEFAULT_WIDTHS).map((width) => ({ ...surface, width }));
  });
  if (cells.length === 0) throw new Error(`no surface matches: ${opts.surfaces.join(", ")}`);

  const browser = await launchBrowser();
  const samples = [];
  const failures = new Map(); // one worst failure per lane/surface/width/rule
  const artifacts = [];
  try {
    for (const cell of cells) {
      const trace = cell.lane === "console" || (cell.lane === "panel" && cell.landing && opts.tracePanel);
      let cellHadFailure = false;
      let artifactWritten = false;
      for (let i = 0; i < opts.iterations; i += 1) {
        const measured = await measureOnce({
          browser, url: cell.url, width: cell.width, surface: cell.name, trace
        });
        const metrics = { ...measured, surface: cell.name, width: cell.width,
          landing: !!cell.landing, home: !!cell.home };
        const cellFailures = evaluateMetrics({ metrics, lane: cell.lane, thresholds });
        samples.push({ lane: cell.lane, surface: cell.name, width: cell.width, iteration: i,
          metrics: { ...metrics, traceEvents: undefined, responses: undefined } });
        for (const f of cellFailures) {
          const key = `${cell.lane}|${cell.name}|${cell.width}|${f.rule}`;
          const prev = failures.get(key);
          if (!prev || (typeof f.value === "number" && f.value > prev.value)) failures.set(key, f);
          cellHadFailure = true;
        }
        if (cellFailures.length && opts.out && !artifactWritten) {
          artifactWritten = true;
          const base = join(opts.out, `${cell.lane}-${slug(cell.name)}-${cell.width}`);
          mkdirSync(opts.out, { recursive: true });
          const page = await browser.newPage({ viewport: { width: cell.width, height: 844 } });
          try {
            await page.goto(cell.url, { waitUntil: "domcontentloaded", timeout: 30000 }).catch(() => {});
            await page.screenshot({ path: `${base}.png` }).catch(() => {});
          } finally { await page.close(); }
          writeFileSync(`${base}.trace.json`, JSON.stringify(measured.traceEvents || [], null, 2));
          artifacts.push({ png: `${base}.png`, trace: `${base}.trace.json` });
        }
      }
      const status = cellHadFailure ? "FAIL" : "PASS";
      const cls = samples.filter((s) => s.surface === cell.name && s.width === cell.width)
        .reduce((m, s) => Math.max(m, s.metrics.cls), 0);
      console.log(`${status} ${cell.lane}/${cell.name}@${cell.width} cls=${cls.toFixed(4)}`);
    }
  } finally {
    await browser.close();
  }

  const report = {
    generatedAt: new Date().toISOString(),
    thresholds,
    surfaces: cells.map(({ lane, name, width, url }) => ({ lane, name, width, url })),
    iterations: opts.iterations,
    chrome: process.env.CHROME || DEFAULT_CHROME,
    failures: [...failures.values()].map((f) => ({ ...f, classification: classifyFailure(f) })),
    samples,
    artifacts
  };
  const jsonPath = opts.json || (opts.out && join(opts.out, "metrics.json"));
  if (jsonPath) {
    mkdirSync(dirname(jsonPath), { recursive: true });
    writeFileSync(jsonPath, JSON.stringify(report, null, 2));
    console.log(`metrics: ${jsonPath}`);
  }
  if (failures.size) {
    for (const f of report.failures) {
      console.error(`FAIL ${f.attribution}/${f.surface}@${f.width} ${f.rule} ${f.value} > ${f.limit} [${f.classification}]`);
    }
    return 1;
  }
  console.log(`PASS ${cells.length} cells, ${opts.iterations} iteration(s), no failures`);
  return 0;
}

export async function main(argv = process.argv.slice(2)) {
  const opts = parseArgs(argv);
  if (opts.lock) acquireLock(opts.lock);
  try {
    return await runGate(opts);
  } finally {
    if (lockRelease) lockRelease();
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().then((code) => { process.exitCode = code; }).catch((error) => {
    console.error(`perf-gate: ${error.stack || error.message}`);
    process.exitCode = 2;
  });
}
