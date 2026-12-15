#!/usr/bin/env node
// Measurement-only instrumentation for the A/B probe: one counter around the wasm merge and one
// timer around the wasm instantiation. It edits the two files in place; restore them with
// `git checkout --` after the build. The counters are read by window.__probe (perf-probe.mjs);
// nothing else about the page changes.
//
//   node scripts/perf-instrument.mjs .
//   npm run build && cp dist/index.html /mnt/build/perf-ab/instrumented.html
//   git checkout -- src/activityMerge.ts src/logic.ts dist/index.html
//
// Run it once per side of the A/B, from that side's worktree, so both builds carry the same
// counters.

import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";

const web = process.argv[2];
if (!web) throw new Error("usage: node instrument.mjs <path to device/console-page/web>");

const patch = (file, from, to) => {
  const at = path.join(web, file);
  const text = readFileSync(at, "utf8");
  if (text.includes(to)) {
    console.log(`${file}: already instrumented`);
    return;
  }
  if (!text.includes(from)) throw new Error(`${file}: anchor not found`);
  writeFileSync(at, text.replace(from, to));
  console.log(`${file}: instrumented`);
};

// The merge is the boundary crossing this measures: count calls, and time them in microseconds.
patch(
  "src/activityMerge.ts",
  `export function mergeActivityWindow(
  audit: AuditLine[],
  live: LiveLine[],
  limit = ACTIVITY_LIMIT
): ActivityWindow {
  return mergeActivityWindowDecision<AuditLine>(audit, live, limit);
}`,
  `export function mergeActivityWindow(
  audit: AuditLine[],
  live: LiveLine[],
  limit = ACTIVITY_LIMIT
): ActivityWindow {
  const startedAt = performance.now();
  const answer = mergeActivityWindowDecision<AuditLine>(audit, live, limit);
  const probe = (globalThis as {
    __probe?: { mergeCalls?: number; mergeUs?: number; mergeLines?: number };
  }).__probe;
  if (probe) {
    probe.mergeCalls = (probe.mergeCalls ?? 0) + 1;
    probe.mergeUs = (probe.mergeUs ?? 0) + (performance.now() - startedAt) * 1000;
    probe.mergeLines = (probe.mergeLines ?? 0) + audit.length + live.length;
  }
  return answer;
}`
);

// Init is a top-level await: the timer spans the base64 decode and the instantiation.
patch(
  "src/logic.ts",
  `await init({ module_or_path: bytes(CONSOLE_LOGIC_WASM_BASE64) });`,
  `const __wasmStartedAt = performance.now();
await init({ module_or_path: bytes(CONSOLE_LOGIC_WASM_BASE64) });
{
  const probe = (globalThis as { __probe?: { wasmInitMs?: number | null } }).__probe;
  if (probe) probe.wasmInitMs = performance.now() - __wasmStartedAt;
}`
);
