"use strict";
// THE CHECK-MODE EXIT FLUSH (G2): wait for stdout to drain, then exit once.
//
// WHY THIS EXISTS. `--self-check` and `--check-window` answer on stdout (one JSON document, or named
// `check-window:` lines) and then exit with a code. On Windows stdout is a pipe when the installer CI
// captures it, and writes to a pipe are asynchronous: calling `app.exit(code)` immediately after
// `console.log(...)` can truncate the document before the pipe has taken it. The installer CI then
// reads a partial document / a missing line and reports a false failure.
//
// WHAT IT DOES. `flushThenExit(code, options)` writes the empty string as a flush barrier and exits
// from the write callback; if the stream never calls back (a closed/stuck pipe), a timer (1500 ms,
// unreffed when the host supports it) forces the same single exit. `finish` is idempotent: `exit(code)`
// runs once whether the callback, the timeout or a synchronous throw from `write` arrives first. A
// synchronous throw from `write` is swallowed and still exits with the code.
//
// WHAT IT IS NOT. Not Electron-aware, not a network/eval helper, no timer beyond the one fallback: a
// hand-written CJS module with a `.d.ts` twin, the same pattern as `window-state.js`. Normal launch
// and quit paths are untouched; only the CLI check's exits go through this.
//
// The Windows pipe-truncation proof is the installer CI capturing stdout (P1). A local host can only
// pin the pure contract (`test/cli-exit.test.mjs`).

const DEFAULT_TIMEOUT_MS = 1500;

/** Wait for stdout's flush barrier, then call `exit(code)` exactly once. */
function flushThenExit(code, options) {
  const opts = options || {};
  const exit = typeof opts.exit === "function" ? opts.exit : (c) => process.exit(c);
  const stream = opts.stream || process.stdout;
  const timeoutMs = typeof opts.timeoutMs === "number" && Number.isFinite(opts.timeoutMs) && opts.timeoutMs >= 0
    ? opts.timeoutMs
    : DEFAULT_TIMEOUT_MS;
  let finished = false;
  let timer;
  const finish = () => {
    if (finished) return;
    finished = true;
    if (timer) clearTimeout(timer);
    exit(code);
  };
  timer = setTimeout(finish, timeoutMs);
  if (timer && typeof timer.unref === "function") timer.unref();
  try {
    stream.write("", () => finish());
  } catch {
    finish();
  }
}

module.exports = { flushThenExit, DEFAULT_TIMEOUT_MS };
