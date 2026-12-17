import { useEffect, useRef, useState, type FormEvent } from "react";
import { copyText } from "./copy";
import { message } from "./format";
import { useRequestGate } from "./requests";
import { callTool, ToolError, type Grant } from "./terminal";
import "./styles/records.css";
import {
  DEFAULT_TIMEOUT_MS,
  MAX_TIMEOUT_MS,
  exitSentence,
  isTerminalRunState,
  runStateSentence,
  spellDuration,
  type RunResult
} from "./runFormat";
import { runLimitDetail } from "./runHonesty";
import { readRunStatus, type StatusRead } from "./runStatus";
import { useFieldError } from "./useFieldError";

/**
 * One command on the machine, and the record of the run it just made.
 *
 * THE FORM MOVED HERE FROM THE RUNS PAGE. Runs is the history now; this is the only place a command
 * is composed, so the page that lists runs cannot become a second way to run one. The fields, the
 * argv/shell split, the device-owned bounds, the refusal sentences and the result panel are the ones
 * the Runs page carried, unchanged: the request is still `runs.exec` with `command`/`args` (or
 * `shell`), an optional `cwd` and a `timeout_ms`, and the Tools tab takes the same grant the history
 * page does.
 *
 * THE PLACEHOLDER NAMES A PROGRAM THE MACHINE HAS, OR NO EXAMPLE AT ALL. It used to read `echo
 * hello` on every machine; `echo` is a builtin of both platform shells, so in argv mode the device
 * looked for a program named `echo` and answered "runs.exec: program not found" (measured on
 * DESKTOP-9VH92BJ, 4 ms). The example now comes from the machine's own OS fact — `cmd.exe` on
 * Windows, `uname` elsewhere — and a machine whose platform the console does not know (offline, or
 * no frame since the console started) gets no example, only the shape of what the field takes. The
 * shell field keeps `echo hello && echo bye` because there `echo` is the shell's own.
 */
export function RunForm({
  grant,
  deviceOnline,
  osName
}: {
  grant: Grant;
  /** The fleet's reachability, as the history page takes it; `false` is the only fact. */
  deviceOnline?: boolean;
  /** The device's own `host.os.name`, when its last frame carried one. */
  osName?: string | null;
}) {
  const offline = deviceOnline === false;
  const [command, setCommand] = useState("");
  const [shell, setShell] = useState(false);
  const [cwd, setCwd] = useState("");
  const [timeoutMs, setTimeoutMs] = useState(String(DEFAULT_TIMEOUT_MS));
  const [running, setRunning] = useState(false);
  const [runError, setRunError] = useState<string | null>(null);
  // D8: the refusal sentence describes the command field, so the field says it is invalid and
  // points at that sentence instead of leaving it as a paragraph a screen reader meets by chance.
  const commandError = useFieldError(runError);
  const [result, setResult] = useState<RunResult | null>(null);
  const [resultFromAttempt, setResultFromAttempt] = useState(false);
  const [copied, setCopied] = useState<"stdout" | "stderr" | null>(null);
  // One key per submit attempt: a retry after an uncertain send reuses it, a finished attempt starts
  // a new one. The key is an implementation fact, never a form field or a user-visible setting.
  const [attemptKey, setAttemptKey] = useState<string | null>(null);
  // Only a run id the device actually named may be checked. A lost answer names no id, and an
  // idempotency key is not a run id — neither may become a "Check status" target.
  const [uncertainId, setUncertainId] = useState<string | null>(null);
  const [statusRead, setStatusRead] = useState<StatusRead | null>(null);
  const [checkingStatus, setCheckingStatus] = useState(false);

  // The disabled button is the visible guard, but a second submit can arrive before the re-render
  // disables it; `running` in this handler is the value from the render that created it, so the ref
  // is the real gate.
  const runningRef = useRef(false);
  const runGate = useRequestGate();
  // A second gate, owned by the status read alone: a run submit and a status read are different
  // requests, so an old status answer must not be allowed to write into a new draft.
  const statusGate = useRequestGate();
  const statusInFlightRef = useRef(false);

  // A different grant is a different device's draft, and it invalidates a run still waiting: its
  // answer belongs to the device this form has left. The history page's own reset is its business.
  useEffect(() => {
    runGate.begin();
    runningRef.current = false;
    setRunning(false);
    setCommand("");
    setShell(false);
    setCwd("");
    setTimeoutMs(String(DEFAULT_TIMEOUT_MS));
    setResult(null);
    setResultFromAttempt(false);
    setRunError(null);
    setAttemptKey(null);
    statusGate.begin();
    statusInFlightRef.current = false;
    setCheckingStatus(false);
    setUncertainId(null);
    setStatusRead(null);
  }, [grant, runGate, statusGate, offline]);

  const run = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (runningRef.current) return;
    runningRef.current = true;
    const ticket = runGate.begin();
    // A new submit supersedes any status read still waiting: its answer would describe the id from a
    // request the operator has already left behind.
    statusGate.begin();
    statusInFlightRef.current = false;
    setCheckingStatus(false);
    setUncertainId(null);
    setStatusRead(null);
    // Mint only for a fresh attempt. A second delivery of the same attempt (a lost response, a
    // double click that got past the disabled button) must carry the first key so the device can
    // recognise it as the same command rather than start a second run. The key is a random UUID:
    // it carries no command, argument, path or secret.
    const key = attemptKey ?? crypto.randomUUID();
    if (attemptKey === null) setAttemptKey(key);
    const line = command.trim();
    // argv mode splits on whitespace and does no quoting: the first word is the program and the rest
    // are its arguments. A shell line is handed over whole. An empty command is sent as the empty
    // string rather than refused here, so the sentence the operator reads is the device's.
    const words = line.split(/\s+/).filter((word) => word !== "");
    const request: Record<string, unknown> = shell
      ? { command: line, shell: true }
      : { command: words[0] ?? "", args: words.slice(1) };
    if (cwd.trim() !== "") request.cwd = cwd.trim();
    const wantedTimeout = Number(timeoutMs);
    if (timeoutMs.trim() !== "" && Number.isFinite(wantedTimeout)) {
      // A value outside 1..600000 is still sent: the device refuses it in its own words, and a
      // min/max the page enforced would replace that sentence with the browser's.
      request.timeout_ms = wantedTimeout;
    }
    request.idempotency_key = key;

    setRunning(true);
    setRunError(null);
    setResultFromAttempt(false);
    setCopied(null);
    try {
      const finished = JSON.parse(
        await callTool(grant, "runs.exec", request)
      ) as RunResult;
      if (runGate.stale(ticket)) return;
      // The record of the run just made: id, exit, duration and the retained head of each stream.
      setResult(finished);
      setResultFromAttempt(true);
      setAttemptKey(null);
    } catch (cause) {
      if (runGate.stale(ticket)) return;
      const finished = cause instanceof ToolError && cause.fromDevice ? completedRun(cause.resultData) : null;
      if (finished) {
        setResult(finished);
        setResultFromAttempt(true);
        setAttemptKey(null);
      }
      // A refusal without a validated completed-run result says nothing about the previous run.
      setRunError(runFailure(cause, finished !== null));
      // The only legal targets of a status check: a completed run the device confirmed in the
      // refusal's structured facts, or an id in the device's own answer text. An idempotency key,
      // a partial payload or the console's own guess is never a run id.
      setUncertainId(uncertainIdOf(cause));
    } finally {
      if (!runGate.stale(ticket)) {
        runningRef.current = false;
        setRunning(false);
      }
    }
  };

  /** One bounded status read. Manual, at most one in flight, and a stale ticket drops the answer. */
  const checkStatus = async () => {
    if (statusInFlightRef.current || uncertainId === null) return;
    statusInFlightRef.current = true;
    setCheckingStatus(true);
    const ticket = statusGate.begin();
    try {
      const read = await readRunStatus(grant, uncertainId);
      if (statusGate.stale(ticket)) return;
      setStatusRead(read);
    } finally {
      if (!statusGate.stale(ticket)) {
        statusInFlightRef.current = false;
        setCheckingStatus(false);
      }
    }
  };

  const copyStream = async (which: "stdout" | "stderr", text: string) => {
    if (await copyText(text)) setCopied(which);
  };

  return (
    <div className="runs-exec">
      {/*
        `noValidate`: the device owns the bounds. Its refusal — an empty command, a timeout outside
        1..600000 — is the sentence worth showing, and the browser's would replace it.
      */}
      <form className="runs-form" noValidate onSubmit={(event) => void run(event)}>
        <div className="runs-field command">
          <label htmlFor="runs-command">Command</label>
          <input
            id="runs-command"
            {...commandError.props}
            value={command}
            onChange={(event) => setCommand(event.target.value)}
            placeholder={commandPlaceholder(osName, shell)}
            autoComplete="off"
            spellCheck={false}
          />
          <span className="field-help">
            {shell ? "Run through the platform shell." : "Split on whitespace; no quoting."}
          </span>
        </div>
        <div className="runs-field cwd">
          <label htmlFor="runs-cwd">Working directory (optional)</label>
          <input
            id="runs-cwd"
            value={cwd}
            onChange={(event) => setCwd(event.target.value)}
            placeholder="relative to the files root"
            autoComplete="off"
            spellCheck={false}
          />
          <span className="field-help">Relative to the files root; not a jail.</span>
        </div>
        <div className="runs-field timeout">
          <label htmlFor="runs-timeout">Timeout (ms)</label>
          <input
            id="runs-timeout"
            type="number"
            min={1}
            max={MAX_TIMEOUT_MS}
            step={1000}
            value={timeoutMs}
            onChange={(event) => setTimeoutMs(event.target.value)}
          />
          <span className="field-help">1 to {MAX_TIMEOUT_MS} ms; default {DEFAULT_TIMEOUT_MS}.</span>
        </div>
        <div className="runs-submit-row">
        <label className="check runs-shell">
          <input
            type="checkbox"
            checked={shell}
            onChange={(event) => setShell(event.target.checked)}
            aria-label="Through the shell"
          />
          Through the shell
        </label>
        <button
          type="submit"
          className="primary"
          disabled={running || offline}
          title={offline ? "The machine is offline; a command can run when it reconnects" : undefined}
        >
          {running ? "Running…" : "Run"}
        </button>
        </div>
      </form>

      {running && (
        <p className="hint" role="status">
          
          Running on the machine… runs.exec does not return until the command finishes or the timeout
          kills it, and the form stays disabled until it does.
        </p>
      )}
      {runError && <p className="error" role="alert" id={commandError.id}>{runError}</p>}
      {runError && result && !resultFromAttempt && (
        <p className="hint">
          The result below is from the last run that finished; this attempt did not replace it.
        </p>
      )}

      {/*
        A lost answer is not a reason to run again: read the run the device named, once, and say only
        what the status answer confirmed. A terminal state closes the search; accepted, running and
        unknown stay open but never borrow the result panel's exit, duration or output box.
      */}
      {uncertainId !== null && !resultFromAttempt &&
        (statusRead === null || !isTerminalRunState(statusRead.state)) && (
        <button
          type="button"
          className="mini"
          onClick={() => void checkStatus()}
          disabled={checkingStatus}
        >
          {checkingStatus ? "Checking…" : "Check status"}
        </button>
      )}
      {statusRead && (
        <section className="card runs-status" role="status">
          <header>
            <strong>Status</strong>
            <span className="mono muted" title="run id">{statusRead.id}</span>
          </header>
          <p>{runStateSentence(statusRead.state)}</p>
          {statusRead.next_action && <p className="hint">{statusRead.next_action}</p>}
          {/* The short state sentence stays; the whole fixed caveat belongs to a state that still
              carries one. An observed terminal result closes it — no second output channel. */}
          {!isTerminalRunState(statusRead.state) && (
            <p className="hint" data-run-limit="form">{runLimitDetail(statusRead.state)}</p>
          )}
        </section>
      )}

      {result && (
        <section className="card runs-result">
          <header>
            <strong>Result</strong>
            <span className="mono muted" title="run id">
              {result.id}
            </span>
          </header>
          <dl className="facts">
            <div>
              <dt>Exit</dt>
              <dd>{exitSentence(result)}</dd>
            </div>
            <div>
              <dt>Duration</dt>
              <dd>{spellDuration(result.duration_ms)}</dd>
            </div>
            <div>
              <dt>Output</dt>
              <dd>{result.truncated ? "truncated" : "complete"}</dd>
            </div>
            <div>
              <dt>History</dt>
              <dd>{result.history_recorded ? "recorded" : "not recorded"}</dd>
            </div>
          </dl>
          {result.truncated && (
            <p className="hint">
              
              The machine kept the head of each stream (1 MiB) and drained the rest, so the output
              below is cut, not complete.
            </p>
          )}
          {!result.history_recorded && (
            <p className="hint">
              
              The command ran and its output is below, but its history row could not be written; the
              machine's events log carries the failure.
            </p>
          )}
          <div className="runs-streams">
            <div className="runs-stream">
              <div className="runs-stream-head">
                <h3>stdout</h3>
                {result.stdout !== "" && (
                  <button
                    type="button"
                    className="mini"
                    onClick={() => void copyStream("stdout", result.stdout)}
                  >
                    {copied === "stdout" ? "Copied" : "Copy stdout"}
                  </button>
                )}
              </div>
              {result.stdout === "" ? (
                <p className="hint">(no stdout)</p>
              ) : (
                <pre>{result.stdout}</pre>
              )}
            </div>
            <div className="runs-stream">
              <div className="runs-stream-head">
                <h3>stderr</h3>
                {result.stderr !== "" && (
                  <button
                    type="button"
                    className="mini"
                    onClick={() => void copyStream("stderr", result.stderr)}
                  >
                    {copied === "stderr" ? "Copied" : "Copy stderr"}
                  </button>
                )}
              </div>
              {result.stderr === "" ? (
                <p className="hint">(no stderr)</p>
              ) : (
                <pre>{result.stderr}</pre>
              )}
            </div>
          </div>
        </section>
      )}
    </div>
  );
}

/**
 * What the command field shows before anything is typed: an example the machine can run, chosen
 * from the device's own OS fact, or the field's shape when the console does not know the platform.
 *
 * A shell builtin is not a program in argv mode. `echo hello` sent command `echo`, and the device
 * answered "runs.exec: program not found"; `cmd.exe` is in System32 on every Windows machine, and
 * `uname` is a program on every Unix-like one. Both take their arguments without quoting, which is
 * the only shape argv mode can express — `sh -c 'echo hello'` cannot be typed in this field, because
 * the split is on whitespace and the quotes would be passed through literally. A machine whose
 * platform the fleet does not know gets no example at all: a plausible one is the bug this replaces.
 */
function commandPlaceholder(osName: string | null | undefined, shell: boolean): string {
  // The shell runs `echo` itself, so this example is a command line the platform shell can execute.
  if (shell) return "echo hello && echo bye";
  const name = typeof osName === "string" ? osName.trim().toLowerCase() : "";
  if (name.includes("windows")) return "cmd.exe /c echo hello";
  if (name !== "") return "uname -a";
  return "program and arguments";
}

/** A tool failure may carry completed-run facts; unrelated or partial payloads are not a result. */
function completedRun(value: unknown): RunResult | null {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return null;
  const run = value as Record<string, unknown>;
  if (
    typeof run.id !== "string" || run.id === "" ||
    !(run.exit_code === null || (typeof run.exit_code === "number" && Number.isInteger(run.exit_code))) ||
    typeof run.timed_out !== "boolean" ||
    typeof run.duration_ms !== "number" || !Number.isFinite(run.duration_ms) || run.duration_ms < 0 ||
    typeof run.stdout !== "string" || typeof run.stderr !== "string" ||
    typeof run.truncated !== "boolean" || typeof run.history_recorded !== "boolean"
  ) return null;
  return {
    id: run.id, exit_code: run.exit_code, timed_out: run.timed_out, duration_ms: run.duration_ms,
    stdout: run.stdout, stderr: run.stderr, truncated: run.truncated, history_recorded: run.history_recorded
  };
}

/**
 * The only ids a status check may target. `completedRun` has already validated every field of a
 * device-confirmed result; a plain answer text is parsed only when it names both a non-empty id and
 * a run state, so a partial payload or a console guess cannot become a run id. Nothing here reads
 * the idempotency key — a key proves the request was reused, not that a run exists.
 */
function uncertainIdOf(cause: unknown): string | null {
  if (!(cause instanceof ToolError)) return null;
  const confirmed = completedRun(cause.resultData);
  if (confirmed) return confirmed.id;
  let answer: unknown;
  try {
    answer = JSON.parse(cause.message);
  } catch {
    return null;
  }
  if (answer === null || typeof answer !== "object" || Array.isArray(answer)) return null;
  const row = answer as Record<string, unknown>;
  if (typeof row.id !== "string" || row.id === "" || typeof row.state !== "string") return null;
  return row.id;
}

/** A completed failure has a result; an unknown transport outcome needs a history check. */
function runFailure(cause: unknown, completed = false): string {
  const sentence = message(cause);
  if (completed) return "The command failed: " + sentence;
  if (cause instanceof ToolError && !cause.fromDevice && cause.delivery === "outcome_unknown") {
    if (cause.status === 502) {
      return (
        "The machine disconnected before the console heard the result: the command may have run. " +
        "Check the history before running it again."
      );
    }
    return (
      "The console could not confirm the command's outcome: it may still be running on the machine. " +
      "Check the history before running it again."
    );
  }
  return "Could not run the command: " + sentence;
}
