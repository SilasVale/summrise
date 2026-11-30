// Native child transport only. Rust owns identity, leases, credentials and helper business logic.
import { spawn, ChildProcessWithoutNullStreams } from "child_process";
import * as path from "path";
export type HelperSpawn = (command: string, argv: string[], options: {
  detached: false; windowsHide: true; stdio: ["pipe", "pipe", "pipe"];
}) => ChildProcessWithoutNullStreams;
export interface HelperHost {
  ready: Promise<"ready" | "unavailable" | "owner-conflict">;
  stop(): Promise<void>;
}
export function startHelperHost(options: {
  execPath: string; platform?: NodeJS.Platform; log?: (line: string) => void; spawn?: HelperSpawn;
}): HelperHost {
  const log = options.log ?? ((line: string) => console.error(`[summrise] ${line}`));
  if ((options.platform ?? process.platform) !== "win32") {
    return { ready: Promise.resolve("unavailable"), stop: () => Promise.resolve() };
  }
  const command = path.win32.resolve(path.win32.dirname(options.execPath), "..", "summrise-helper.exe");
  let resolveReady!: (state: "ready" | "unavailable" | "owner-conflict") => void;
  const ready: HelperHost["ready"] = new Promise(resolve => { resolveReady = resolve; });
  let admitted = false;
  let settled = false;
  let exited = false;
  let child: ChildProcessWithoutNullStreams | undefined;
  let shutdown: Promise<void> | undefined;
  let startup: NodeJS.Timeout | undefined;
  let stopped: (() => void) | undefined;
  const settle = (state: "ready" | "unavailable" | "owner-conflict"): void => {
    if (settled) return;
    settled = true;
    admitted = state === "ready";
    clearTimeout(startup);
    resolveReady(state);
  };
  const stop = (): Promise<void> => {
    if (shutdown) return shutdown;
    if (!child || exited) { settle("unavailable"); return shutdown = Promise.resolve(); }
    shutdown = new Promise(resolve => {
      const force = setTimeout(() => {
        if (!exited) {
          log("summrise-helper.exe: stdin shutdown timed out; terminating retained child");
          try { child?.kill("SIGKILL"); } catch { log("summrise-helper.exe: child termination failed"); }
        }
      }, 4000);
      const deadline = setTimeout(() => { log("summrise-helper.exe: exit not observed within 5 seconds"); finish(); }, 5000);
      const finish = (): void => { clearTimeout(force); clearTimeout(deadline); stopped = undefined; resolve(); };
      stopped = finish;
      // Close this pipe immediately, before waiting for readiness or native registration I/O.
      child!.stdin.on("error", () => {});
      child!.stdin.end();
    });
    settle("unavailable");
    return shutdown;
  };
  const fail = (reason: string, state: "unavailable" | "owner-conflict" = "unavailable"): void => {
    log(`summrise-helper.exe: ${reason}`);
    settle(state);
    void stop();
  };
  try {
    child = (options.spawn ?? spawn)(command, [], { detached: false, windowsHide: true, stdio: ["pipe", "pipe", "pipe"] });
    child.on("error", error => {
      // ENOENT/EACCES may have no PID and no exit event; close still follows the error.
      if (!child?.pid) { exited = true; stopped?.(); }
      fail(`unavailable at ${command}: ${error.message}`);
    });
    child.on("exit", (code, signal) => {
      exited = true;
      if (!settled) settle(code === 73 ? "owner-conflict" : "unavailable");
      if (admitted && !shutdown) log(`summrise-helper.exe: unexpected exit ${code ?? signal}; capability unavailable`);
      else log(`summrise-helper.exe: exit ${code ?? signal}`);
      stopped?.();
    });
    let stdout = Buffer.alloc(0);
    let stderrBytes = 0;
    child.stdout.on("data", (data: Buffer) => {
      if (stdout.length + data.length > 64) { fail("invalid readiness output (over 64 bytes)"); return; }
      stdout = Buffer.concat([stdout, data]);
      if (stdout.includes(10)) {
        if (stdout.equals(Buffer.from("ready\n"))) settle("ready");
        else fail("invalid readiness output");
      }
    });
    child.stderr.on("data", (data: Buffer) => {
      const available = Math.max(0, 8192 - stderrBytes);
      stderrBytes += data.length;
      if (available) log(`summrise-helper.exe: ${data.subarray(0, available).toString("utf8")}`);
    });
    startup = setTimeout(() => fail("readiness timed out after 10 seconds"), 10000);
  } catch (error) {
    exited = true;
    fail(`unavailable at ${command}: ${String(error)}`);
  }
  return { ready, stop };
}
