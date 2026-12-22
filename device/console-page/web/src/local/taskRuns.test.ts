import { describe, expect, it } from "vitest";
import { emptyObserveState } from "./observeState";
import { defaultTaskRun, runIdFromSessionId, taskRunEntries } from "./taskRuns";
import { AI_TASK_SESSION_LIMIT, type AiCall, type AiTask } from "./localAiModel";
import type { ObserveState } from "./observeState";

function call(over: Partial<AiCall>): AiCall {
  return {
    trace: "tr",
    taskId: "task-1",
    tool: "runs.exec",
    planStep: null,
    stepTitle: null,
    title: null,
    argsSummary: "",
    rawState: "running",
    reason: null,
    errorKind: null,
    outcome: null,
    startedAtMs: null,
    endedAtMs: null,
    ms: null,
    sessionId: null,
    runId: null,
    window: null,
    approvalId: null,
    client: null,
    ...over
  };
}

function task(over: Partial<AiTask>): AiTask {
  return {
    id: "task-1",
    title: "Task",
    state: "running",
    origin: "api",
    paused: false,
    plan: null,
    startedAtMs: 1_000,
    updatedAtMs: 2_000,
    endedAtMs: null,
    handedOverAtMs: null,
    reason: null,
    aiDetached: false,
    detachedAtMs: null,
    lastActivityMs: null,
    idleExpiresAtMs: null,
    calls: [],
    sessions: [],
    sessionLimit: AI_TASK_SESSION_LIMIT,
    client: null,
    ...over
  };
}

function observation(over: Partial<ObserveState>): ObserveState {
  return { ...emptyObserveState(), phase: "live", ...over };
}

describe("taskRuns", () => {
  it("recognizes only run-prefixed session ids", () => {
    expect(runIdFromSessionId("run:run-42")).toBe("run-42");
    expect(runIdFromSessionId("run:")).toBeNull();
    expect(runIdFromSessionId("files:abc")).toBeNull();
    expect(runIdFromSessionId("terminal:abc")).toBeNull();
  });

  it("derives only this task's runs from run sessions, run observation and runs.exec calls", () => {
    const observe = observation({
      ready: {
        source: "observe",
        deviceId: "dev",
        taskId: "task-1",
        state: "running",
        paused: false,
        sessions: [
          { sessionId: "run:run-2", kind: "run", tool: "runs.exec", call: "tr-2", client: null, state: "running" },
          { sessionId: "files:files-1", kind: "files", tool: "files.list", call: "tr-files", client: null, state: "open" }
        ],
        pendingApprovals: 0,
        fps: 1,
        maxFrameBytes: 1_000_000
      },
      frames: {
        "run:run-2": {
          sessionId: "run:run-2",
          kind: "run",
          tool: "runs.exec",
          call: "tr-2",
          state: "running",
          seq: 4,
          atMs: 5_000,
          frame: { format: "run", runId: "run-2", runState: "succeeded", tail: "ok" },
          problem: null,
          revision: 2
        },
        "run:run-3": {
          sessionId: "run:run-3",
          kind: "run",
          tool: "runs.exec",
          call: "tr-3",
          state: "closed",
          seq: 2,
          atMs: 4_000,
          frame: { format: "run", runId: "run-3", runState: "failed", tail: "boom" },
          problem: null,
          revision: 1
        },
        "files:files-1": {
          sessionId: "files:files-1",
          kind: "files",
          tool: "files.list",
          call: "tr-files",
          state: "open",
          seq: 1,
          atMs: 6_000,
          frame: { format: "run" },
          problem: null,
          revision: 1
        }
      }
    });
    const entries = taskRunEntries(
      task({
        calls: [
          call({ trace: "tr-1", argsSummary: "command=npm run build", startedAtMs: 1_100, sessionId: "run:run-1" }),
          call({ trace: "tr-2", argsSummary: '{"command":"npm","args":["test"]}', startedAtMs: 2_100 }),
          call({ trace: "tr-files", tool: "files.list", startedAtMs: 2_200, sessionId: "files:files-1" }),
          call({ trace: "tr-4", argsSummary: '{"text":"  npm   run lint  "}', startedAtMs: 5_100 })
        ],
        sessions: [
          { sessionId: "run:run-1", kind: "run", tool: "runs.exec", state: "succeeded", startedAtMs: 1_100 },
          { sessionId: "files:files-1", kind: "files", tool: "files.list", state: "open", startedAtMs: 2_200 }
        ]
      }),
      observe
    );
    expect(entries.map((entry) => entry.runId)).toEqual(["run-1", "run-2", "run-3", null]);
    expect(entries.map((entry) => entry.ordinal)).toEqual([1, 2, 3, 4]);
    expect(entries.every((entry) => entry.runId !== "files-1")).toBe(true);
    expect(entries[0]).toMatchObject({ key: "run:run-1", commandHint: "npm run build", callTrace: "tr-1", callState: "running", stateWord: "succeeded" });
    expect(entries[1]).toMatchObject({ key: "run:run-2", commandHint: "npm test", callTrace: "tr-2", stateWord: "succeeded" });
    expect(entries[1]?.frame?.frame?.tail).toBe("ok");
    expect(entries[2]).toMatchObject({ key: "run:run-3", call: null, callTrace: "tr-3", stateWord: "failed" });
    expect(entries[3]).toMatchObject({ key: "call:tr-4", runId: null, commandHint: "npm run lint", callState: "running" });
    expect(defaultTaskRun(entries)?.key).toBe("call:tr-4");
    expect(defaultTaskRun([])).toBeNull();
  });

  it("keeps an unattributed runs.exec call visible even before a run session exists", () => {
    const entries = taskRunEntries(
      task({ calls: [call({ trace: "tr-only", argsSummary: "echo early", startedAtMs: 500 })] }),
      observation({})
    );
    expect(entries).toHaveLength(1);
    expect(entries[0]).toMatchObject({ key: "call:tr-only", runId: null, ordinal: 1, commandHint: "echo early" });
  });

  it("merges a finished call's run id and task.session call link into one run entry", () => {
    const observe = observation({
      ready: {
        source: "observe",
        deviceId: "dev",
        taskId: "task-1",
        state: "running",
        paused: false,
        sessions: [{ sessionId: "run:run-20", kind: "run", tool: "runs.exec", call: "tr-20", client: null, state: "closed" }],
        pendingApprovals: 0,
        fps: 1,
        maxFrameBytes: 1_000_000
      },
      frames: {
        "run:run-20": {
          sessionId: "run:run-20",
          kind: "run",
          tool: "runs.exec",
          call: "tr-20",
          state: "closed",
          seq: 4,
          atMs: 7_000,
          frame: { format: "run", runId: "run-20", runState: "succeeded", tail: "done" },
          problem: null,
          revision: 2
        }
      }
    });
    const entries = taskRunEntries(
      task({
        calls: [
          call({ trace: "tr-19", title: "Run npm test", argsSummary: "command=npm test", runId: "run-19", startedAtMs: 1_000 }),
          call({ trace: "tr-20", title: "Run powershell.exe", argsSummary: "", runId: "run-20", startedAtMs: 2_000 })
        ],
        sessions: [
          { sessionId: "run:run-19", kind: "run", tool: "runs.exec", state: "closed", startedAtMs: 1_500, target: "run-19", call: "tr-19" },
          { sessionId: "run:run-20", kind: "run", tool: "runs.exec", state: "closed", startedAtMs: 2_500, target: "run-20", call: "tr-20" }
        ]
      }),
      observe
    );
    // One tab per execution: the call, its task session and its observed frame are one run.
    expect(entries.map((entry) => [entry.key, entry.callTrace, entry.ordinal])).toEqual([
      ["run:run-19", "tr-19", 1],
      ["run:run-20", "tr-20", 2]
    ]);
    expect(entries[1]).toMatchObject({ commandHint: "powershell.exe" });
    expect(entries[1]?.frame?.frame?.tail).toBe("done");
    expect(entries[1]?.session?.call).toBe("tr-20");
  });

  it("attributes a call by task.session call when no frame has arrived yet", () => {
    const entries = taskRunEntries(
      task({
        calls: [call({ trace: "tr-30", title: "Run npm run build", runId: "run-30", startedAtMs: 1_000, rawState: "running" })],
        sessions: [{ sessionId: "run:run-30", kind: "run", tool: "runs.exec", state: "open", startedAtMs: 2_000, target: "run-30", call: "tr-30" }]
      }),
      observation({})
    );
    expect(entries).toHaveLength(1);
    expect(entries[0]).toMatchObject({ key: "run:run-30", runId: "run-30", callTrace: "tr-30", commandHint: "npm run build" });
  });
});
