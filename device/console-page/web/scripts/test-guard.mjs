#!/usr/bin/env node
// The jsdom suite's honest exit code.
//
// WHAT CAN GO WRONG WITHOUT A RED SUMMARY. vitest starts forked workers with a HARD-CODED 60 s
// worker-start budget (START_TIMEOUT = 6e4; 90 s outer WORKER_START_TIMEOUT = 9e4 backstop,
// vitest 5.1.2, the locked version; there is no config option).
// On a loaded machine a fork can miss it. vitest then prints
//
//   Unhandled Error
//   Error: [vitest-pool]: Failed to start forks worker for test files .../App.test.tsx.
//   Caused by: Error: [vitest-pool-runner]: Timeout waiting for worker to respond
//
// and STILL prints the pass counts of the files that did run ("Tests 1600 passed"). A CI step that
// greps the pass line calls that green, while App.test.tsx and friends never executed a single
// test. A `timeout`-wrapped invocation that is killed prints no summary at all (exit 124), which
// looks like "no news" rather than a red run.
//
// WHAT THIS GUARD DOES. It runs exactly `vitest run` with the arguments it was given, keeps the
// full output, and then refuses to report success for an incomplete run: a worker-start failure
// or a missing summary is always a non-zero exit, with one sentence naming the reason and the
// files that never ran.
//
// THE ONE BOUNDED RETRY. A worker-start timeout is an infrastructure failure, not a test result:
// the files assigned to that worker never executed a single test. For exactly those files the
// guard retries ONCE, serially (`--maxWorkers=1`), and says so in its summary. It never retries a
// file that executed anything (even a failure), never retries when any real test failure was
// reported, and never retries twice: if the serial retry also fails the run is red. So the retry
// cannot hide a real failure; it only distinguishes "the host could not start a worker" from "the
// code is broken".
//
// It is also the reason `npm test` is this script rather than `vitest run`: the honest exit code
// is the default, not something a careful reader has to add.
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";
import process from "node:process";

const WEB = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const VITEST = path.join(WEB, "node_modules", "vitest", "vitest.mjs");

// vitest colors its output whenever it thinks it is in CI (GitHub Actions sets GITHUB_ACTIONS, and
// std-env treats that as isCI), even though this guard pipes it: the counts arrive as
// "ESC[2m      Tests ESC[22m ...". Strip every ANSI escape once, before any matching, so the
// patterns below see the same text locally and in CI.
const ANSI_ESCAPE = /\u001b\[[0-?]*[ -/]*[@-~]/g;
function stripAnsi(text) {
  return text.replace(ANSI_ESCAPE, "");
}

const TEST_FILE = String.raw`\S+\.(?:test|spec)\.[cm]?[jt]sx?`;

// A file line vitest prints after it has run (or skipped) a file:
//   ✓ src/a.test.tsx (121 tests) 1234ms
//   ❯ src/b.test.tsx (3 tests | 1 failed) 120ms
//   ↓ src/c.test.tsx (2 tests)
// The count is captured so a line that says "(0 tests)" can be told apart from one that ran.
const FILE_LINE = new RegExp(String.raw`^\s*([✓✔❯×✖↓↷])\s+(${TEST_FILE})(?:\s+\((\d+)\s+tests?[^)]*\))?`);
const FAIL_LINE = new RegExp(String.raw`^\s*FAIL\s+(${TEST_FILE})`);

function normalizePath(file) {
  return file.replace(/\\/g, "/").replace(/^\.\//, "");
}

/** True when two spellings name the same test file (vitest prints absolute paths in some messages). */
function sameFile(a, b) {
  const x = normalizePath(a);
  const y = normalizePath(b);
  return x === y || x.endsWith(`/${y}`) || y.endsWith(`/${x}`);
}

/**
 * The files that actually executed something, from vitest's per-file lines.
 * A file listed with "(0 tests)" did NOT execute a test, so it is not counted here.
 */
function executedFiles(plain) {
  const executed = [];
  for (const line of plain.split("\n")) {
    const fail = line.match(FAIL_LINE);
    if (fail) { executed.push(fail[1]); continue; }
    const match = line.match(FILE_LINE);
    if (!match) continue;
    const count = match[3] === undefined ? null : Number(match[3]);
    if (count === null || count > 0) executed.push(match[2]);
  }
  return executed;
}

/** The worker-start failures vitest reported, with the files each one was supposed to run. */
function failedWorkers(plain) {
  return [...plain.matchAll(new RegExp(String.raw`Failed to start (\S+) worker for test files (.+?)\.(?:\s|$)`, "g"))]
    .map((match) => ({
      pool: match[1],
      files: match[2].split(/,\s+/).map((file) => file.trim()).filter(Boolean)
    }));
}

/** True when the output reports a real test failure (not a pool startup error). */
function hasRealFailure(plain) {
  if (/^\s*FAIL\s+\S/m.test(plain)) return true;
  if (/^\s*Tests\s+[^\n]*\b\d+\s+failed\b/m.test(plain)) return true;
  // A file that ran and failed: "❯ src/x.test.tsx (3 tests | 1 failed)". A worker that never
  // started is not reported this way (it has no test counts at all).
  return new RegExp(String.raw`^\s*[❯×✖]\s+${TEST_FILE}[^\n]*\bfailed\b`, "m").test(plain);
}

/**
 * Decide what the run means from its complete output and exit status.
 * Pure on purpose: the failure modes this guards against are hard to reproduce on demand, so the
 * classification (and the retry decision) is the part worth testing (scripts/test-guard.node.mjs).
 *
 * @param {string} output combined stdout+stderr of the vitest process
 * @param {number|null} code the process exit code, null when it died on a signal
 * @param {string|null} signal the signal that ended it, if any
 * @returns {{ok: boolean, exit: number, reason: string, retryFiles: string[]}}
 */
export function classify(output, code, signal = null) {
  const plain = stripAnsi(output);
  const workers = failedWorkers(plain);
  const workerTimeout = /Timeout waiting for worker to respond/.test(plain)
    || /Timeout starting \S+ runner/.test(plain);
  const hasSummary = /Test Files\s+/.test(plain) && /^\s*Tests\s+/m.test(plain);

  if (workers.length > 0 || workerTimeout) {
    // Retry only files that never executed anything, only when no real test failure was
    // reported, and never after the run was killed by a signal (that is not a host-load flake).
    const executed = executedFiles(plain);
    const retryFiles = [];
    if (!signal && !hasRealFailure(plain)) {
      for (const worker of workers) {
        const ran = worker.files.filter((file) => executed.some((other) => sameFile(file, other)));
        if (ran.length === 0) retryFiles.push(...worker.files);
      }
    }
    const unique = [...new Set(retryFiles)];
    const files = workers.length > 0
      ? `\n  - ${workers.flatMap((worker) => worker.files).join("\n  - ")}`
      : "";
    return {
      ok: false,
      // A worker that never started means its files never ran: never green, whatever vitest exited.
      exit: typeof code === "number" && code !== 0 ? code : 1,
      reason: `vitest could not start ${workers.length || "a"} worker(s) within its hard-coded 60 s `
        + `worker-start budget (START_TIMEOUT = 6e4; 90 s outer WORKER_START_TIMEOUT = 9e4 backstop, `
        + `vitest 5.1.2) (host load); the tests in those files NEVER RAN and the pass counts above do not include them.${files}`
        + (unique.length > 0
          ? `\n  ${unique.length} file(s) never ran and will be retried once, serially.`
          : "\n  No file is retried: a real failure was reported, a file from that worker did run, or the run was killed.")
        + "\n  To avoid the startup timeout entirely, run with fewer workers, e.g.: npm test -- --maxWorkers=2",
      retryFiles: unique
    };
  }

  if (!hasSummary) {
    const how = signal ? `was killed by ${signal}` : `ended with exit ${code}`;
    return {
      ok: false,
      exit: typeof code === "number" && code !== 0 ? code : 1,
      reason: `the run ${how} without a summary line (no "Test Files"/"Tests" counts); it was killed, `
        + "crashed, or ran out of time, so no count can be trusted",
      retryFiles: []
    };
  }

  if (code !== 0) {
    return { ok: false, exit: code ?? 1, reason: `vitest exited ${code} (see the failures above)`, retryFiles: [] };
  }
  return { ok: true, exit: 0, reason: "", retryFiles: [] };
}

/** The "Test Files ... / Tests ..." counts of a run, for the retry summary. */
function counts(output) {
  const plain = stripAnsi(output);
  const files = plain.match(/Test Files\s+([^\n]+)/);
  const tests = plain.match(/^\s*Tests\s+([^\n]+)/m);
  return [files && `Test Files ${files[1].trim()}`, tests && `Tests ${tests[1].trim()}`].filter(Boolean).join(", ");
}

/** Drop worker-count flags from the caller's arguments so the retry can impose its own. */
function withoutWorkerFlags(args) {
  const cleaned = [];
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (/^--(?:max|min)Workers(?:=|$)/.test(arg)) {
      if (arg === "--maxWorkers" || arg === "--minWorkers") index += 1;
      continue;
    }
    cleaned.push(arg);
  }
  return cleaned;
}

/**
 * Run the suite and, if a pool startup timeout left files unrun, retry exactly those files once
 * with a single worker. Returns the verdicts so the caller (and the tests) can see what happened.
 *
 * @param {{args?: string[], runVitest: (args: string[]) => Promise<{output: string, code: number|null, signal: string|null}>, log?: {out: (text: string) => void, err: (text: string) => void}}} options
 */
export async function runGuarded({ args = [], runVitest, log = { out: () => {}, err: () => {} } }) {
  const first = await runVitest(args);
  const verdict = classify(first.output, first.code, first.signal);
  if (verdict.ok || verdict.retryFiles.length === 0) {
    return { ok: verdict.ok, exit: verdict.exit, verdict, retry: null, retryVerdict: null };
  }

  const retryArgs = [...withoutWorkerFlags(args), ...verdict.retryFiles, "--maxWorkers=1"];
  log.err(`\ntest-guard: RETRYING ${verdict.retryFiles.length} file(s) that never ran, once, serially (--maxWorkers=1):`
    + `\n  - ${verdict.retryFiles.join("\n  - ")}\n`);
  const retry = await runVitest(retryArgs);
  const retryVerdict = classify(retry.output, retry.code, retry.signal);
  const retried = retryVerdict.ok
    ? `test-guard: the serial retry of ${verdict.retryFiles.length} file(s) PASSED (${counts(retry.output)}). This run is green only with that one bounded retry, reported above.`
    : `test-guard: the serial retry of ${verdict.retryFiles.length} file(s) ALSO FAILED: ${retryVerdict.reason}`;
  if (retryVerdict.ok) log.out(`\n${retried}\n`);
  else log.err(`\n${retried}\n`);
  return {
    ok: retryVerdict.ok,
    exit: retryVerdict.ok ? 0 : retryVerdict.exit,
    verdict,
    retry: { args: retryArgs, output: retry.output, code: retry.code, signal: retry.signal },
    retryVerdict
  };
}

/** Run vitest once, streaming its output, and resolve with the complete output and exit status. */
function spawnVitest(args) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [VITEST, "run", ...args], {
      cwd: WEB,
      stdio: ["ignore", "pipe", "pipe"],
      // The jsdom suite includes local-clock assertions (ActivityTimeline) that are written for
      // UTC; CI runs in UTC, so a developer shell in another zone saw six false reds. Pin the
      // child's zone here so `npm test` means the same thing everywhere, without changing what
      // the tests assert.
      env: { ...process.env, TZ: "UTC" }
    });

    let output = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => { output += chunk; process.stdout.write(chunk); });
    child.stderr.on("data", (chunk) => { output += chunk; process.stderr.write(chunk); });

    // The guard must not outlive the run it guards, and must not orphan the workers when it is
    // stopped: forward the stop and let the child report its own ending below.
    for (const signal of ["SIGINT", "SIGTERM"]) {
      process.on(signal, () => child.kill(signal));
    }

    child.on("error", (error) => {
      console.error(`test-guard: cannot run vitest: ${error.message}`);
      resolve({ output: `${output}\ntest-guard: cannot run vitest: ${error.message}\n`, code: 1, signal: null });
    });

    child.on("close", (code, signal) => resolve({ output, code, signal }));
  });
}

async function main() {
  const result = await runGuarded({ args: process.argv.slice(2), runVitest: spawnVitest, log: { out: (text) => process.stdout.write(text), err: (text) => process.stderr.write(text) } });
  if (!result.ok) {
    const reason = result.retryVerdict ? result.retryVerdict.reason : result.verdict.reason;
    console.error(`\ntest-guard: FAILED RUN, not a green one: ${reason}`);
  }
  process.exit(result.exit);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
