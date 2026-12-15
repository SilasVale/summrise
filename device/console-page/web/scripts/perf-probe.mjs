#!/usr/bin/env node
// The console page's measured performance, A/B over two builds in one real Chromium session.
//
//   node scripts/perf-probe.mjs \
//     --index baseline=/mnt/build/perf-ab/base-instrumented.html \
//     --index quick-wins=/mnt/build/perf-ab/opt-instrumented.html \
//     --iterations 3 --steady-ms 10000 \
//     --json /mnt/build/page-redesign/perf-probe.json
//
// It answers the questions a static read cannot (perf-audit.md §7.1): FCP, LCP, boot TBT, the
// wasm init cost, the post-GC heap, and the idle 10 s steady state (script time and how many
// times the root render crossed the wasm merge boundary). The page is served by the same
// loopback fixture the browser gate uses (scripts/perf-harness.mjs, extracted from the gate on
// verify/journey-sim), so no console has to be running and no request leaves the machine.
//
// Each `--index` is `label=path` to a built dist/index.html. Rounds alternate the sides, so a
// warmed page cache or a busier machine does not favour one build.
//
// Environment:
//   PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH  the owned Chromium (the gate's own override)
//   PERF_PROBE_ROOT                     where the browser profile goes; default /dev/shm

import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import process from "node:process";

import {
  NOW,
  createFixture,
  findChromium,
  installRoutes,
  launch,
  signIn,
  startServer
} from "./perf-harness.mjs";

// ── options ────────────────────────────────────────────────────────────────────────────────────
const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const index = args.indexOf(`--${name}`);
  return index >= 0 ? args[index + 1] : fallback;
};
const optAll = (name) => {
  const values = [];
  for (let index = 0; index < args.length; index += 1) {
    if (args[index] === `--${name}`) values.push(args[index + 1]);
  }
  return values;
};

const indexes = optAll("index").map((value) => {
  const at = value.indexOf("=");
  if (at <= 0) throw new Error(`--index wants label=path, got ${value}`);
  return { label: value.slice(0, at), path: path.resolve(value.slice(at + 1)) };
});
if (indexes.length === 0) {
  throw new Error("pass at least one --index label=path/to/dist/index.html");
}
const ITERATIONS = Number(opt("iterations", "3"));
const STEADY_MS = Number(opt("steady-ms", "10000"));
const JSON_OUT = opt("json", "");
const ROOT = process.env.PERF_PROBE_ROOT ?? path.join("/dev/shm", `perf-probe-${process.pid}-${Date.now()}`);

// ── the fixture's window ──────────────────────────────────────────────────────────────────────
// A thousand audit lines is the page's own cap (ACTIVITY_LIMIT): the merge carries the whole
// window across the wasm boundary, so its cost is the cost of a real full window, not a toy one.
// Every line is inside today, because the Activity and Overview surfaces cut their day at local
// midnight and a window of yesterday's lines would measure an empty page.
const DAY_START = (() => {
  const at = new Date(NOW);
  at.setHours(0, 0, 0, 0);
  return at.getTime();
})();
const WINDOW_LINES = 1000;
const AUDIT_LINES = Array.from({ length: WINDOW_LINES }, (_, index) => ({
  ts_ms: Math.min(NOW - 1_000, DAY_START + 60_000 + index * 50),
  kind: "mcp",
  device_id: "4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687",
  token_id: index % 3 === 0 ? null : "a".repeat(64),
  tool: index % 7 === 0 ? "terminal.read" : index % 11 === 0 ? "files.read" : "runs.exec",
  detail: index % 5 === 0 ? `run r-${index} exited ${index % 2} in ${index} ms` : null,
  status: index % 17 === 0 ? 500 : 200,
  caller: index % 3 === 0 ? "console" : "client",
  trace: `trace-probe-${index}`
}));

// ── the probe installed before every document ────────────────────────────────────────────────
// It only observes: paint, LCP, long tasks and layout shift are browser entries. `mergeCalls`
// and `wasmInitMs` are filled by the measurement build's counters (see perf-instrument.mjs);
// on a clean build they stay zero/null, and the JSON says which build it measured.
const INIT = () => {
  const probe = {
    fcp: 0,
    lcp: 0,
    cls: 0,
    longtasks: [],
    mergeCalls: 0,
    mergeUs: 0,
    mergeLines: 0,
    wasmInitMs: null
  };
  window.__probe = probe;
  const observe = (type, onEntry) => {
    try {
      new PerformanceObserver((list) => {
        for (const entry of list.getEntries()) onEntry(entry);
      }).observe({ type, buffered: true });
    } catch {
      /* a browser without the entry type simply records nothing */
    }
  };
  observe("paint", (entry) => {
    if (entry.name === "first-contentful-paint") probe.fcp = entry.startTime;
  });
  observe("largest-contentful-paint", (entry) => {
    probe.lcp = entry.startTime;
  });
  observe("layout-shift", (entry) => {
    if (!entry.hadRecentInput) probe.cls += entry.value;
  });
  observe("longtask", (entry) => probe.longtasks.push({ start: entry.startTime, dur: entry.duration }));
};

// ── browser-side reads ──────────────────────────────────────────────────────────────────────
const cdpMetrics = async (session) =>
  Object.fromEntries(
    (await session.send("Performance.getMetrics")).metrics.map((metric) => [metric.name, metric.value])
  );

const bootSnapshot = (page) =>
  page.evaluate(() => {
    const paint = Object.fromEntries(performance.getEntriesByType("paint").map((entry) => [entry.name, entry.startTime]));
    const probe = window.__probe;
    return {
      fcp: paint["first-contentful-paint"] ?? probe.fcp,
      lcp: probe.lcp,
      cls: probe.cls,
      wasmInitMs: probe.wasmInitMs,
      mergeCalls: probe.mergeCalls,
      now: performance.now(),
      longtasks: probe.longtasks.slice(),
      nodes: document.getElementsByTagName("*").length
    };
  });

const probeSnapshot = (page) =>
  page.evaluate(() => {
    const probe = window.__probe;
    return {
      now: performance.now(),
      mergeCalls: probe.mergeCalls,
      mergeUs: probe.mergeUs,
      mergeLines: probe.mergeLines,
      longtasks: probe.longtasks.length
    };
  });

/** Total Blocking Time: the main-thread time over 50 ms per long task, after first paint. */
const blockingTime = (longtasks, after) =>
  longtasks
    .filter((task) => task.start + task.dur > after)
    .reduce((sum, task) => sum + Math.max(0, task.dur - 50), 0);

// ── one measured run ────────────────────────────────────────────────────────────────────────
async function oneRun({ label, indexPath, iteration, executablePath }) {
  const indexHtml = await readFile(indexPath, "utf8");
  const fixture = createFixture();
  fixture.state.auditLines = AUDIT_LINES.map((line) => ({ ...line }));
  let auditReads = 0;
  const reply = (request, url) => {
    if (request.method() === "GET" && url.pathname === "/audit") auditReads += 1;
    return fixture.reply(request, url);
  };
  const { server, base } = await startServer({
    indexHtml,
    state: fixture.state,
    streamRoute: /^\/terminal\/[^/]+\/[^/]+\/stream$/
  });
  const outDir = path.join(ROOT, `${label}-${iteration}`);
  let context;
  try {
    const launched = await launch({ outDir, executablePath });
    context = launched.context;
    const { page, errors } = launched;
    await installRoutes(page, base, reply);
    await page.addInitScript(INIT);

    const startedAt = Date.now();
    await signIn(page, base);
    const signInMs = Date.now() - startedAt;
    await page.evaluate(() => {
      window.location.hash = "#activity";
    });
    await page.locator(".timeline-row").first().waitFor({ state: "visible", timeout: 30_000 });
    // Let the first Activity window settle: the steady number is the page's idle cost, not the
    // tail of the first draw.
    await page.waitForTimeout(1_000);

    const boot = await bootSnapshot(page);
    const session = await context.newCDPSession(page);
    await session.send("Performance.enable");
    await session.send("HeapProfiler.enable");

    const before = await cdpMetrics(session);
    const probeBefore = await probeSnapshot(page);
    const auditBefore = auditReads;
    await page.waitForTimeout(STEADY_MS);
    const after = await cdpMetrics(session);
    const probeAfter = await probeSnapshot(page);

    const steady = {
      ms: STEADY_MS,
      scriptMs: (after.ScriptDuration - before.ScriptDuration) * 1000,
      layoutMs: (after.LayoutDuration - before.LayoutDuration) * 1000,
      recalcMs: (after.RecalcStyleDuration - before.RecalcStyleDuration) * 1000,
      taskMs: (after.TaskDuration - before.TaskDuration) * 1000,
      mergeCalls: probeAfter.mergeCalls - probeBefore.mergeCalls,
      mergeMs: (probeAfter.mergeUs - probeBefore.mergeUs) / 1000,
      mergeLines: probeAfter.mergeLines - probeBefore.mergeLines,
      auditReads: auditReads - auditBefore,
      longTasks: probeAfter.longtasks - probeBefore.longtasks,
      tbtMs: blockingTime(
        boot.longtasks.filter((task) => task.start >= probeBefore.now),
        probeBefore.now
      )
    };

    await session.send("HeapProfiler.collectGarbage");
    const heap = await cdpMetrics(session);
    const dom = await session.send("Memory.getDOMCounters").catch(() => null);

    return {
      label,
      iteration,
      indexPath,
      ok: true,
      signInMs,
      boot: {
        fcpMs: boot.fcp,
        lcpMs: boot.lcp,
        cls: boot.cls,
        nodes: boot.nodes,
        mergeCalls: boot.mergeCalls,
        wasmInitMs: boot.wasmInitMs,
        tbtMs: blockingTime(boot.longtasks, boot.fcp),
        longestTaskMs: Math.max(0, ...boot.longtasks.map((task) => task.dur))
      },
      steady,
      heap: { used: heap.JSHeapUsedSize ?? 0, total: heap.JSHeapTotalSize ?? 0 },
      dom: dom ? { documents: dom.documents, nodes: dom.nodes, listeners: dom.jsEventListeners } : null,
      pageErrors: errors.slice(0, 5),
      fixtureUnhandled: [...new Set(fixture.state.unhandled)].slice(0, 5)
    };
  } finally {
    await context?.close().catch(() => {});
    await new Promise((resolve) => server.close(resolve));
  }
}

// ── aggregation ────────────────────────────────────────────────────────────────────────────
const median = (values) => {
  const sorted = [...values].sort((left, right) => left - right);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
};
const round = (value) => (typeof value === "number" ? Math.round(value * 100) / 100 : value);
const summarize = (values) => {
  const present = values.filter((value) => typeof value === "number" && Number.isFinite(value));
  if (present.length === 0) return null;
  const med = median(present);
  return {
    n: present.length,
    median: round(med),
    min: round(Math.min(...present)),
    max: round(Math.max(...present)),
    spread: round(Math.max(...present) - Math.min(...present)),
    // Half the runs sit within this of the median; a smaller number is a steadier measurement.
    mad: round(median(present.map((value) => Math.abs(value - med))))
  };
};

const METRICS = {
  fcpMs: (run) => run.boot.fcpMs,
  lcpMs: (run) => run.boot.lcpMs,
  tbtMs: (run) => run.boot.tbtMs,
  bootMergeCalls: (run) => run.boot.mergeCalls,
  wasmInitMs: (run) => run.boot.wasmInitMs,
  heapUsed: (run) => run.heap.used,
  domNodes: (run) => run.dom?.nodes,
  steadyScriptMs: (run) => run.steady.scriptMs,
  steadyTaskMs: (run) => run.steady.taskMs,
  steadyMergeCalls: (run) => run.steady.mergeCalls,
  steadyMergeMs: (run) => run.steady.mergeMs,
  steadyAuditReads: (run) => run.steady.auditReads
};

async function main() {
  const executablePath = findChromium();
  if (!existsSync(executablePath)) {
    throw new Error(`no Chromium at ${executablePath}; set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH`);
  }
  await mkdir(ROOT, { recursive: true });

  const builds = {};
  for (const entry of indexes) {
    builds[entry.label] = {
      path: entry.path,
      sha256: createHash("sha256").update(await readFile(entry.path)).digest("hex")
    };
  }

  const runs = [];
  for (let iteration = 0; iteration < ITERATIONS; iteration += 1) {
    // Alternate the order: an even round runs the sides in the given order, an odd one reverses
    // it, so neither side always pays the cold start.
    const order = iteration % 2 === 0 ? indexes : [...indexes].reverse();
    for (const entry of order) {
      process.stdout.write(`run ${iteration + 1}/${ITERATIONS} ${entry.label} … `);
      try {
        const run = await oneRun({ label: entry.label, indexPath: entry.path, iteration, executablePath });
        runs.push(run);
        process.stdout.write(
          `fcp ${Math.round(run.boot.fcpMs)} ms, tbt ${Math.round(run.boot.tbtMs)} ms, ` +
            `steady script ${Math.round(run.steady.scriptMs)} ms, merges ${run.steady.mergeCalls}\n`
        );
      } catch (cause) {
        runs.push({ label: entry.label, iteration, indexPath: entry.path, ok: false, error: String(cause) });
        process.stdout.write(`FAILED: ${cause}\n`);
      }
    }
  }

  const summary = {};
  for (const entry of indexes) {
    const side = runs.filter((run) => run.label === entry.label && run.ok);
    summary[entry.label] = Object.fromEntries(
      Object.entries(METRICS).map(([name, read]) => [name, summarize(side.map(read))])
    );
  }
  const ab = {};
  if (indexes.length >= 2) {
    const [left, right] = indexes;
    for (const name of Object.keys(METRICS)) {
      const a = summary[left.label][name];
      const b = summary[right.label][name];
      if (!a || !b) continue;
      ab[name] = {
        [left.label]: a.median,
        [right.label]: b.median,
        delta: round(b.median - a.median),
        deltaPct: a.median === 0 ? null : round(((b.median - a.median) / a.median) * 100)
      };
    }
  }

  const report = {
    generatedAt: new Date().toISOString(),
    env: {
      node: process.version,
      chromium: executablePath,
      timezone: process.env.TZ ?? Intl.DateTimeFormat().resolvedOptions().timeZone,
      host: process.env.HOSTNAME ?? ""
    },
    fixture: {
      auditLines: WINDOW_LINES,
      route: "#activity",
      viewport: "1280x900",
      clock: new Date(NOW).toISOString()
    },
    iterations: ITERATIONS,
    steadyMs: STEADY_MS,
    builds,
    runs,
    summary,
    ab
  };

  if (JSON_OUT) {
    await mkdir(path.dirname(JSON_OUT), { recursive: true });
    await writeFile(JSON_OUT, JSON.stringify(report, null, 2) + "\n");
  }
  process.stdout.write("\n" + JSON.stringify({ builds, summary, ab }, null, 2) + "\n");
}

await main();
