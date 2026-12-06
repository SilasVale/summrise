// The classification the guard exists for: a run that printed pass counts but could not start
// every worker must never be reported green, and a run with no summary must not look like "no news".
import assert from "node:assert/strict";
import { test } from "node:test";
import { classify } from "./test-guard.mjs";

const SUMMARY = `
 Test Files  104 passed (105)
      Tests  1600 passed (1601)
   Duration  184.29s
`;

const WORKER_TIMEOUT = `
⎯⎯⎯⎯⎯⎯ Unhandled Error ⎯⎯⎯⎯⎯⎯⎯
Error: [vitest-pool]: Failed to start forks worker for test files /repo/src/App.test.tsx.
 ❯ node_modules/vitest/dist/chunks/index.1TqnEahn.js:5921:94

Caused by: Error: [vitest-pool-runner]: Timeout waiting for worker to respond
 ❯ Timeout.<anonymous> node_modules/vitest/dist/chunks/index.1TqnEahn.js:5418:58
`;

test("a worker start timeout is red even though the pass summary printed", () => {
  const verdict = classify(WORKER_TIMEOUT + SUMMARY, 1);
  assert.equal(verdict.ok, false);
  assert.equal(verdict.exit, 1);
  assert.match(verdict.reason, /never ran/i);
  assert.match(verdict.reason, /App\.test\.tsx/);
});

test("a worker start timeout is red even if vitest were to exit 0", () => {
  assert.equal(classify(WORKER_TIMEOUT + SUMMARY, 0).exit, 1);
});

test("the pool-level start timeout is caught without a per-file line", () => {
  const verdict = classify("[vitest-pool]: Timeout starting forks runner.\n" + SUMMARY, 1);
  assert.equal(verdict.ok, false);
  assert.match(verdict.reason, /never ran/i);
});

test("a killed run with no summary keeps its non-zero exit and says why", () => {
  const verdict = classify(" RUN  v5.0.5 /repo\n ✓ src/a.test.ts (2 tests) 4ms\n", 124);
  assert.equal(verdict.ok, false);
  assert.equal(verdict.exit, 124);
  assert.match(verdict.reason, /without a summary/i);
});

test("a run killed by a signal is red", () => {
  const verdict = classify(" RUN  v5.0.5 /repo\n", null, "SIGTERM");
  assert.equal(verdict.ok, false);
  assert.equal(verdict.exit, 1);
});

test("an ordinary failing run passes its exit code through", () => {
  const verdict = classify(" FAIL  src/x.test.ts > x\n Test Files  1 failed (1)\n      Tests  1 failed (1)\n", 1);
  assert.equal(verdict.ok, false);
  assert.equal(verdict.exit, 1);
});

test("a complete green run is green", () => {
  const verdict = classify(" Test Files  105 passed (105)\n      Tests  1601 passed (1601)\n", 0);
  assert.deepEqual(verdict, { ok: true, exit: 0, reason: "" });
});
