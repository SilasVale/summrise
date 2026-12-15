import { describe, expect, it } from "vitest";
import { parseOperationsView, type OperationsView } from "./localOpsView";

// The wire shape panel_ops.rs serializes: six root fields, eleven per operation row.
const row = {
  id: 3,
  at_ms: 3000,
  time: "14:05:02",
  tool: "runs.exec",
  group: "runs",
  summary: "`cargo test` finished",
  status: "ok",
  session: "s1",
  txn: "t1",
  outcome: "exit 0",
  key: "boot-a:3",
};

const view: OperationsView = {
  schema_version: 1,
  session: null,
  machine_work: true,
  missing_session: false,
  operations: [row],
  truncated: true,
};

function parsed(value: unknown) {
  const read = parseOperationsView(value);
  if (!read.ok) throw new Error(`expected a valid view, got: ${read.error}`);
  return read.view;
}

function rejected(value: unknown): string {
  const read = parseOperationsView(value);
  if (read.ok) throw new Error("expected the guard to reject this payload");
  return read.error;
}

describe("parseOperationsView", () => {
  it("accepts the full wire shape the device serializes", () => {
    expect(parsed(view)).toEqual(view);
  });

  it("accepts an empty page, a null Session and a machine-work answer", () => {
    expect(parsed({ ...view, session: null, operations: [], truncated: false })).toEqual({
      ...view,
      session: null,
      operations: [],
      truncated: false,
    });
    expect(parsed({ ...view, session: "s1", operations: [] }).session).toBe("s1");
  });

  it("accepts a row whose optional attribution is null", () => {
    expect(parsed({ ...view, operations: [{ ...row, session: null, txn: null }] }).operations[0]).toEqual({
      ...row,
      session: null,
      txn: null,
    });
  });

  it("ignores additive fields instead of rejecting the answer", () => {
    expect(parsed({ ...view, future_field: 1, operations: [{ ...row, future_row: true }] })).toEqual(view);
  });

  it.each(["schema_version", "session", "machine_work", "missing_session", "operations", "truncated"])(
    "rejects a root without %s and names the missing field",
    (field) => {
      const { [field]: _dropped, ...rest } = view as unknown as Record<string, unknown>;
      expect(rejected(rest)).toBe(`Invalid OperationsView at $.${field}: expected the field to be present`);
    }
  );

  it.each(["id", "at_ms", "time", "tool", "group", "summary", "status", "session", "txn", "outcome", "key"])(
    "rejects an operation row without %s and names its path",
    (field) => {
      const { [field]: _dropped, ...rest } = row as unknown as Record<string, unknown>;
      expect(rejected({ ...view, operations: [rest] })).toBe(
        `Invalid OperationsView at $.operations[0].${field}: expected the field to be present`
      );
    }
  );

  it.each([
    [{ schema_version: "1" }, "$.schema_version: expected a non-negative safe integer"],
    [{ schema_version: -1 }, "$.schema_version: expected a non-negative safe integer"],
    [{ session: 3 }, "$.session: expected a string or null"],
    [{ machine_work: "true" }, "$.machine_work: expected a boolean"],
    [{ missing_session: null }, "$.missing_session: expected a boolean"],
    [{ operations: {} }, "$.operations: expected an array"],
    [{ operations: [null] }, "$.operations[0]: expected an object"],
    [{ operations: [{ ...row, status: 42 }] }, "$.operations[0].status: expected a string"],
    [{ operations: [{ ...row, session: 5 }] }, "$.operations[0].session: expected a string or null"],
    [{ operations: [{ ...row, id: 1.5 }] }, "$.operations[0].id: expected a non-negative safe integer"],
    [{ operations: [{ ...row, at_ms: -2 }] }, "$.operations[0].at_ms: expected a non-negative safe integer"],
    [{ truncated: 0 }, "$.truncated: expected a boolean"],
  ])("rejects %j with a readable sentence", (patch, sentence) => {
    expect(rejected({ ...view, ...patch })).toBe(`Invalid OperationsView at ${sentence}`);
  });

  it.each([null, undefined, [], "view", 7])("rejects a non-object answer (%j)", (value) => {
    expect(rejected(value)).toBe("Invalid OperationsView at $: expected an object");
  });

  it("reports the first mismatch, not a later one", () => {
    expect(rejected({ ...view, machine_work: "yes", truncated: "no" })).toBe(
      "Invalid OperationsView at $.machine_work: expected a boolean"
    );
  });
});
