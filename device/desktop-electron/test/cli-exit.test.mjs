// THE CHECK-MODE STDOUT FLUSH (G2).
//
// `--self-check` and `--check-window` answer on stdout and then exit. On Windows a piped stdout write
// is asynchronous, so exiting immediately can truncate the JSON/lines the installer CI captures.
// `src/cli-exit.js` waits for a flush barrier (empty write) and exits once, with a timeout fallback.
// These are the four pure contract cases plus the source pin that no check-mode exit bypasses it;
// the real Windows pipe-truncation proof is the installer CI's stdout capture (P1).
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { setTimeout as delay } from "node:timers/promises";

const require = createRequire(import.meta.url);
const { flushThenExit, DEFAULT_TIMEOUT_MS } = require("../src/cli-exit.js");
const ROOT = new URL("../", import.meta.url);
const read = (p) => readFileSync(new URL(p, ROOT), "utf8");

test("the check waits for stdout before it exits", () => {
  let callback;
  const writes = [];
  const exited = [];
  const stream = { write(chunk, cb) { writes.push(chunk); callback = cb; } };
  flushThenExit(2, { exit: (code) => exited.push(code), stream, timeoutMs: 50 });
  assert.deepEqual(writes, [""], "the flush barrier is the empty-string write");
  assert.equal(typeof callback, "function", "the stream's write callback is held, not assumed synchronous");
  assert.deepEqual(exited, [], "the process does not exit before stdout reports the barrier drained");
  callback();
  assert.deepEqual(exited, [2], "the exit code arrives unchanged once the write callback fires");
});

test("a stream that never drains still exits once", async () => {
  let late;
  const exited = [];
  const stream = { write(_chunk, cb) { late = cb; } };
  flushThenExit(7, { exit: (code) => exited.push(code), stream, timeoutMs: 5 });
  assert.deepEqual(exited, [], "nothing exits synchronously while the stream owes a callback");
  await delay(30);
  assert.deepEqual(exited, [7], "the timeout fallback exits with the requested code");
  late();
  await delay(10);
  assert.deepEqual(exited, [7], "a late write callback after the timeout does not exit a second time");
});

test("a throwing stream still exits with the code", () => {
  const exited = [];
  const stream = { write() { throw new Error("EPIPE: fixture stdout is gone"); } };
  assert.doesNotThrow(
    () => flushThenExit(3, { exit: (code) => exited.push(code), stream }),
    "a synchronous write failure is swallowed by the flush helper, never thrown at the check",
  );
  assert.deepEqual(exited, [3], "the throwing stream still exits once with the code");
});

test("a slow drain keeps the exit code unchanged", async () => {
  for (const code of [0, 1]) {
    const writes = [];
    const exited = [];
    const stream = { write(chunk, cb) { writes.push(chunk); setTimeout(() => cb(), 1); } };
    flushThenExit(code, { exit: (c) => exited.push(c), stream, timeoutMs: 200 });
    await delay(25);
    assert.deepEqual(exited, [code], `exit(${code}) keeps its code through a slow drain`);
    assert.deepEqual(writes, [""], "the flush barrier is written exactly once, as the empty string");
  }
  assert.equal(DEFAULT_TIMEOUT_MS, 1500, "the fallback budget is 1.5 s");
});

test("no check-mode exit bypasses flushThenExit", () => {
  const main = read("src/main.ts");
  assert.match(main, /import \{ flushThenExit \} from "\.\/cli-exit"/, "main.ts imports the flush helper");
  // Every check-mode exit is `flushThenExit(<code>, { exit: (c) => app.exit(c) })` on one line: the
  // self-check report, the session refusal, the no-window failure and the built/failed final exit.
  const pattern = /flushThenExit\(([^\n]*?), \{ exit: \(c\) => app\.exit\(c\) \}\)/g;
  const calls = [...main.matchAll(pattern)];
  assert.equal(calls.length, 4, "all four check-mode exits go through flushThenExit");
  assert.deepEqual(calls.map((m) => m[1]), ["exitCodeFor(items)", "refusal.code", "1", "exitCodeFor(items)"],
    "self-check report, session refusal, no-window and built/failed exit each pass their own code");
  assert.equal((main.match(/app\.exit\s*\(/g) || []).length, 4, "app.exit appears only in those four callbacks");
  const outside = main.replace(pattern, "");
  assert.doesNotMatch(outside, /app\.exit\s*\(/, "no check-mode app.exit remains outside a flushThenExit callback");
});
