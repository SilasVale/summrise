import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});
import { readRunStatus } from "./runStatus";
import { callTool, ToolError, type Grant } from "./terminal";

vi.mock("./terminal", async (importOriginal) => {
  // Keep the real ToolError class so `instanceof` and its delivery facts are genuine.
  const actual = await importOriginal<typeof import("./terminal")>();
  return { ...actual, callTool: vi.fn() };
});

const mocked = vi.mocked(callTool);
const GRANT: Grant = { deviceId: "device-1", envelope: null };
const ID = "r1";

/**
 * The device's tool-level refusal body `{result:{content:[{text}],isError:true}}` with no
 * `structuredContent` (`mcp.rs:835-840`, `runs.rs:3596-3605`), forwarded unchanged by `/mcp`
 * (`http.rs:1066-1078`). `terminal.ts:136-137` turns it into exactly this ToolError: the device
 * sentence is the message, `code` is null, `fromDevice` is true, `delivery` is "answered" and
 * `resultData` is undefined. Nothing here fabricates a code or a name the device never sends.
 */
function deviceRefusal(text: string): ToolError {
  const body = { result: { content: [{ text }], isError: true } };
  return new ToolError(body.result.content[0].text, 200, null, true, "answered", undefined);
}

describe("readRunStatus — one bounded runs.status read", () => {
  it("a live status answer is parsed and bounded", async () => {
    mocked.mockResolvedValue(
      JSON.stringify({
        id: "r1",
        state: "succeeded",
        exit_code: 0,
        output: "Bearer srm_secret",
        cursor: 0,
        next_cursor: null,
        truncated: true,
        pruned: false,
        history_recorded: true
      })
    );

    const read = await readRunStatus(GRANT, ID);

    expect(read.state).toBe("succeeded");
    expect(read.exit_code).toBe(0);
    expect(JSON.stringify(read)).not.toContain("srm_secret");
    expect(mocked.mock.calls).toEqual([[GRANT, "runs.status", { id: ID }, {}]]);
  });

  it("a no_such_run refusal never becomes an empty success", async () => {
    const refusal = deviceRefusal("runs.status: no run has that id");
    // The real shape has no code, no special name and no structured data to key on.
    expect(refusal.code).toBeNull();
    expect(refusal.name).toBe("ToolError");
    expect(refusal.resultData).toBeUndefined();
    mocked.mockImplementation(async () => { throw refusal; });

    const read = await readRunStatus(GRANT, ID);

    expect(read.state).toBe("no_such_run");
    expect(read.next_action).toBe("Check the run history for another id");
    expect(read.exit_code).toBeNull();
    expect(read.truncated).toBe(false);
    expect(JSON.stringify(read)).not.toContain("runs.status:");
  });

  it("a similar-sounding or wrong-tool refusal stays a generic unknown", async () => {
    for (const text of [
      "runs.exec: no run has that id",
      "no run has that id",
      "runs.status: no run has that identifier",
      "runs.status: no run has that id yet; check the connection"
    ]) {
      mocked.mockImplementation(async () => { throw deviceRefusal(text); });
      const read = await readRunStatus(GRANT, ID);
      expect(read.state).toBe("unknown");
      expect(read.next_action).toBe("Check the connection and retry the status read");
    }
  });

  it("the device refusal sentence matches case-insensitively", async () => {
    mocked.mockImplementation(async () => { throw deviceRefusal("RUNS.STATUS:  NO RUN HAS THAT ID"); });
    const read = await readRunStatus(GRANT, ID);
    expect(read.state).toBe("no_such_run");
    expect(read.next_action).toBe("Check the run history for another id");
  });

  it("a transport failure is not a terminal state", async () => {
    for (const [status, delivery] of [
      [502, "outcome_unknown"],
      [504, "outcome_unknown"],
      [0, "outcome_unknown"]
    ] as const) {
      mocked.mockRejectedValueOnce(new ToolError("the call's outcome is unknown", status, null, false, delivery));
      const read = await readRunStatus(GRANT, ID);
      expect(read.state).toBe("unknown");
      expect(read.next_action).toBe("Check again; do not start a new run");
      expect(read.exit_code).toBeNull();
    }
  });

  it("a status answer never renders a command or output body", async () => {
    mocked.mockResolvedValue(
      JSON.stringify({
        id: "r1",
        state: "running",
        exit_code: null,
        output: "line one\nBearer srm_secret\n--token srm_secret --path /srv/secret",
        command: "curl --token srm_secret",
        args: ["--token", "srm_secret"],
        cursor: 0,
        next_cursor: 1,
        truncated: false,
        pruned: false,
        history_recorded: true
      })
    );

    const read = await readRunStatus(GRANT, ID);

    expect(read.state).toBe("running");
    const rendered = JSON.stringify(read);
    expect(rendered).not.toContain("srm_secret");
    expect(rendered).not.toContain("curl");
    expect(rendered).not.toContain("/srv/secret");
    expect(rendered).not.toContain("line one");
  });

  it("any other failure stays an honest unknown with a connection next action", async () => {
    mocked.mockRejectedValueOnce(new ToolError("device busy", 503, null, false, "answered"));
    const refused = await readRunStatus(GRANT, ID);
    expect(refused.state).toBe("unknown");
    expect(refused.next_action).toBe("Check the connection and retry the status read");

    // A malformed answer and a non-ToolError rejection must never escape to the caller.
    mocked.mockResolvedValueOnce("not json");
    const malformed = await readRunStatus(GRANT, ID);
    expect(malformed.state).toBe("unknown");
    expect(malformed.next_action).toBe("Check the connection and retry the status read");

    mocked.mockRejectedValueOnce(new Error("boom"));
    await expect(readRunStatus(GRANT, ID)).resolves.toMatchObject({ state: "unknown", id: ID });
  });
});
