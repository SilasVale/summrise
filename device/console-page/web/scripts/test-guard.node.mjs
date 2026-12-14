// The classification the guard exists for: a run that printed pass counts but could not start
// every worker must never be reported green, a run with no summary must not look like "no news",
// and the one bounded retry must apply only to files that never ran and only when no real test
// failure was reported. Everything here is pure/simulated: no browser, no vitest process.
import assert from "node:assert/strict";
import { test } from "node:test";
import { classify, runGuarded } from "./test-guard.mjs";

const SUMMARY = `
 Test Files  104 passed (105)
      Tests  1600 passed (1601)
   Duration  184.29s
`;

// The exact bytes GitHub Actions produced on PR #135 (pr135-triage.md): vitest colors the summary
// because GITHUB_ACTIONS makes std-env report CI, even though the guard pipes the output.
const COLORED_SUMMARY = "\u001b[2m Test Files \u001b[22m \u001b[1m\u001b[32m113 passed\u001b[39m\u001b[22m\u001b[90m (113)\u001b[39m\n"
  + "\u001b[2m      Tests \u001b[22m \u001b[1m\u001b[32m2217 passed\u001b[39m\u001b[22m\u001b[90m (2217)\u001b[39m\n";

const COLORED_FAILED = "\u001b[1m\u001b[31m FAIL \u001b[39m src/x.test.ts > x\n"
  + "\u001b[2m Test Files \u001b[22m \u001b[1m\u001b[31m1 failed\u001b[39m\u001b[22m\u001b[90m (1)\u001b[39m\n"
  + "\u001b[2m      Tests \u001b[22m \u001b[1m\u001b[31m1 failed\u001b[39m\u001b[22m\u001b[90m (1)\u001b[39m\n";

const WORKER_TIMEOUT = `
⎯⎯⎯⎯⎯⎯ Unhandled Error ⎯⎯⎯⎯⎯⎯⎯
Error: [vitest-pool]: Failed to start forks worker for test files /repo/src/App.test.tsx.
 ❯ node_modules/vitest/dist/chunks/index.1TqnEahn.js:5921:94

Caused by: Error: [vitest-pool-runner]: Timeout waiting for worker to respond
 ❯ Timeout.<anonymous> node_modules/vitest/dist/chunks/index.1TqnEahn.js:5418:58
`;

const TWO_WORKERS = `
Error: [vitest-pool]: Failed to start forks worker for test files /repo/src/App.test.tsx, /repo/src/TerminalWorkspace.test.tsx.
Caused by: Error: [vitest-pool-runner]: Timeout waiting for worker to respond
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
  // Nothing identifies which files never ran, so nothing can be retried safely.
  assert.deepEqual(verdict.retryFiles, []);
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
  assert.deepEqual(verdict.retryFiles, []);
});

test("a complete green run is green", () => {
  const verdict = classify(" Test Files  105 passed (105)\n      Tests  1601 passed (1601)\n", 0);
  assert.deepEqual(verdict, { ok: true, exit: 0, reason: "", retryFiles: [] });
});

test("the CI-colored summary of a green run is green", () => {
  const verdict = classify(COLORED_SUMMARY, 0);
  assert.deepEqual(verdict, { ok: true, exit: 0, reason: "", retryFiles: [] });
});

test("a colored failed run is still red", () => {
  const verdict = classify(COLORED_FAILED, 1);
  assert.equal(verdict.ok, false);
  assert.equal(verdict.exit, 1);
  assert.match(verdict.reason, /exited 1/);
});

// --- the retry decision: startup timeout vs real failure -----------------------------------------

test("the files of a never-started worker are the retry candidates", () => {
  const verdict = classify(TWO_WORKERS + SUMMARY, 1);
  assert.equal(verdict.ok, false);
  assert.deepEqual(verdict.retryFiles, ["/repo/src/App.test.tsx", "/repo/src/TerminalWorkspace.test.tsx"]);
});

test("a file that executed tests is never retried, even if its worker also reported an error", () => {
  const verdict = classify(WORKER_TIMEOUT + " ✓ src/App.test.tsx (121 tests) 12ms\n" + SUMMARY, 1);
  assert.equal(verdict.ok, false);
  assert.deepEqual(verdict.retryFiles, []);
});

test("a file listed with zero tests still counts as never run and is retried", () => {
  const verdict = classify(WORKER_TIMEOUT + " ❯ src/App.test.tsx (0 tests)\n" + SUMMARY, 1);
  assert.deepEqual(verdict.retryFiles, ["/repo/src/App.test.tsx"]);
});

test("a startup timeout next to a REAL test failure is not retried", () => {
  const realFailure = " FAIL  src/x.test.ts > x\n Test Files  1 failed | 1 passed (2)\n      Tests  1 failed | 1600 passed (1601)\n";
  const verdict = classify(WORKER_TIMEOUT + realFailure, 1);
  assert.equal(verdict.ok, false);
  assert.deepEqual(verdict.retryFiles, []);
  assert.match(verdict.reason, /real failure/i);
});

test("a startup timeout after a signal-kill is not retried", () => {
  assert.deepEqual(classify(WORKER_TIMEOUT + SUMMARY, null, "SIGTERM").retryFiles, []);
});

// --- the bounded retry itself (simulated runner; no vitest, no Chrome) ----------------------------

const GREEN_RETRY = " Test Files  2 passed (2)\n      Tests  235 passed (235)\n";

function fakeRunner(...results) {
  const calls = [];
  return {
    calls,
    runVitest: async (args) => {
      calls.push(args);
      return results[Math.min(calls.length - 1, results.length - 1)];
    }
  };
}

test("a serial retry of never-ran files is attempted once and reported when it passes", async () => {
  const runner = fakeRunner(
    { output: WORKER_TIMEOUT + SUMMARY, code: 1, signal: null },
    { output: GREEN_RETRY, code: 0, signal: null }
  );
  const printed = { out: "", err: "" };
  const result = await runGuarded({
    args: ["--maxWorkers=2"],
    runVitest: runner.runVitest,
    log: { out: (text) => { printed.out += text; }, err: (text) => { printed.err += text; } }
  });

  assert.equal(runner.calls.length, 2, "exactly one retry");
  assert.deepEqual(runner.calls[1], ["/repo/src/App.test.tsx", "--maxWorkers=1"], "retry is serial and drops the caller's worker flag");
  assert.equal(result.ok, true);
  assert.equal(result.exit, 0);
  assert.match(printed.out, /PASSED/);
  assert.match(printed.out, /serial retry/);
  assert.match(printed.out, /2 passed/);
});

test("a real failure is not retried at all", async () => {
  const runner = fakeRunner({
    output: " FAIL  src/x.test.ts > x\n Test Files  1 failed (1)\n      Tests  1 failed (1)\n",
    code: 1,
    signal: null
  });
  const result = await runGuarded({ runVitest: runner.runVitest });
  assert.equal(runner.calls.length, 1);
  assert.equal(result.ok, false);
  assert.equal(result.retry, null);
});

test("the retry is bounded: a second startup timeout stays red", async () => {
  const runner = fakeRunner({ output: WORKER_TIMEOUT + SUMMARY, code: 1, signal: null });
  const result = await runGuarded({ args: [], runVitest: runner.runVitest });
  assert.equal(runner.calls.length, 2, "no second retry");
  assert.equal(result.ok, false);
  assert.equal(result.exit, 1);
  assert.match(result.retryVerdict.reason, /never ran/i);
});

test("a retry that hits a real test failure stays red", async () => {
  const runner = fakeRunner(
    { output: WORKER_TIMEOUT + SUMMARY, code: 1, signal: null },
    { output: " FAIL  src/App.test.tsx > boom\n Test Files  1 failed (1)\n      Tests  1 failed (1)\n", code: 1, signal: null }
  );
  const result = await runGuarded({ runVitest: runner.runVitest });
  assert.equal(runner.calls.length, 2);
  assert.equal(result.ok, false);
  assert.match(result.retryVerdict.reason, /exited 1/);
});
