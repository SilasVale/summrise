// The typed twin of `cli-exit.js` (hand-written CJS, like `device-page`/`window-state`).
// `main.ts` imports the runtime from the `.js` file and typechecks against this declaration; the node
// suite imports the `.js` directly, so both halves describe the same contract.
export interface FlushExitOptions {
  /** Called exactly once with the unchanged exit code. Defaults to `process.exit`. */
  exit?: (code: number) => void;
  /** The stream whose empty-string flush barrier is awaited. Defaults to `process.stdout`. */
  stream?: { write(chunk: string, callback?: () => void): unknown };
  /** Fallback when the stream never drains. Defaults to `DEFAULT_TIMEOUT_MS` (1500 ms). */
  timeoutMs?: number;
}
/** Wait for stdout's flush barrier, then call `exit(code)` exactly once. Never throws. */
export function flushThenExit(code: number, options?: FlushExitOptions): void;
export const DEFAULT_TIMEOUT_MS: number;
