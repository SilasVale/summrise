#!/usr/bin/env node
// The jsdom suite's honest exit code.
//
// WHAT CAN GO WRONG WITHOUT A RED SUMMARY. vitest starts forked workers with a HARD-CODED 60 s
// startup budget (START_TIMEOUT / WORKER_START_TIMEOUT in vitest 5.0.5; there is no config option).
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
// files that never ran. It adds NO retry and changes NO test, so it cannot hide a real failure:
// every non-zero vitest exit is passed through unchanged; it only adds exits where vitest's own
// output was ambiguous.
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

/**
 * Decide what the run means from its complete output and exit status.
 * Pure on purpose: the failure modes this guards against are hard to reproduce on demand, so the
 * classification is the part worth testing (scripts/test-guard.node.mjs).
 *
 * @param {string} output combined stdout+stderr of the vitest process
 * @param {number|null} code the process exit code, null when it died on a signal
 * @param {string|null} signal the signal that ended it, if any
 * @returns {{ok: boolean, exit: number, reason: string}}
 */
export function classify(output, code, signal = null) {
  const plain = stripAnsi(output);
  const failedWorkers = [...plain.matchAll(/Failed to start (\S+) worker for test files (.+?)\.(?:\s|$)/g)]
    .map((match) => ({ pool: match[1], file: match[2] }));
  const workerTimeout = /Timeout waiting for worker to respond/.test(plain)
    || /Timeout starting \S+ runner/.test(plain);
  const hasSummary = /Test Files\s+/.test(plain) && /^\s*Tests\s+/m.test(plain);

  if (failedWorkers.length > 0 || workerTimeout) {
    const files = failedWorkers.length > 0
      ? `\n  - ${failedWorkers.map((worker) => worker.file).join("\n  - ")}`
      : "";
    return {
      ok: false,
      // A worker that never started means its files never ran: never green, whatever vitest exited.
      exit: typeof code === "number" && code !== 0 ? code : 1,
      reason: `vitest could not start ${failedWorkers.length || "a"} worker(s) within its hard-coded 60 s startup budget `
        + `(host load); the tests in those files NEVER RAN and the pass counts above do not include them.${files}\n`
        + "  Retry with fewer workers, e.g.: npm test -- --maxWorkers=2"
    };
  }

  if (!hasSummary) {
    const how = signal ? `was killed by ${signal}` : `ended with exit ${code}`;
    return {
      ok: false,
      exit: typeof code === "number" && code !== 0 ? code : 1,
      reason: `the run ${how} without a summary line (no "Test Files"/"Tests" counts); it was killed, `
        + "crashed, or ran out of time, so no count can be trusted"
    };
  }

  if (code !== 0) return { ok: false, exit: code ?? 1, reason: `vitest exited ${code} (see the failures above)` };
  return { ok: true, exit: 0, reason: "" };
}

function main() {
  const child = spawn(process.execPath, [VITEST, "run", ...process.argv.slice(2)], {
    cwd: WEB,
    stdio: ["ignore", "pipe", "pipe"],
    env: process.env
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
    process.exit(1);
  });

  child.on("close", (code, signal) => {
    const verdict = classify(output, code, signal);
    if (!verdict.ok) {
      console.error(`\ntest-guard: FAILED RUN, not a green one: ${verdict.reason}`);
    }
    process.exit(verdict.exit);
  });
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
