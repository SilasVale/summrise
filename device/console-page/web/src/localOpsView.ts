/**
 * The runtime guard for the device-local Operations answer.
 *
 * `GET /api/panel/ops` is the device's own bounded projection (`OperationsView` in
 * device/device/src/panel_ops.rs): six root fields, and operation rows of eleven fields. The page
 * consumed it with `as OperationsView`, which trusts the answer and then crashes (or renders
 * nonsense) on a shape it did not expect. This module checks the required fields and their types
 * and answers either the typed view or one sentence naming the first field that did not match. It
 * never projects, re-derives a count, reformats a time or invents a row.
 *
 * Extra fields are ignored on purpose. The endpoint is internal, unversioned JSON; the page and the
 * device ship in the same binary, so an additive Rust field must not turn a readable answer into an
 * error. A *missing* or mistyped field is different: the page would read `undefined` where it
 * promised a value.
 */

/** One operation row, as `OperationSummary` serializes it. */
export interface OperationRow {
  id: number;
  at_ms: number;
  time: string;
  tool: string;
  group: string;
  summary: string;
  status: string;
  session: string | null;
  txn: string | null;
  outcome: string;
  key: string;
}

/** The Operations view, as `OperationsView` serializes it. */
export interface OperationsView {
  schema_version: number;
  session: string | null;
  machine_work: boolean;
  missing_session: boolean;
  operations: OperationRow[];
  truncated: boolean;
}

/** The guard's answer: the typed view, or the sentence saying what did not match. */
export type OperationsViewRead =
  | { ok: true; view: OperationsView }
  | { ok: false; error: string };

function invalid(path: string, expected: string): never {
  throw new TypeError(`Invalid OperationsView at ${path}: expected ${expected}`);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function assertRecord(value: unknown, path: string): asserts value is Record<string, unknown> {
  if (!isRecord(value)) invalid(path, "an object");
}

/** A field the contract requires: absence is named as absence, not as a wrong type. */
function required(record: Record<string, unknown>, key: string, path: string): unknown {
  if (!Object.prototype.hasOwnProperty.call(record, key)) invalid(`${path}.${key}`, "the field to be present");
  return record[key];
}

function readString(record: Record<string, unknown>, key: string, path: string): string {
  const value = required(record, key, path);
  if (typeof value !== "string") invalid(`${path}.${key}`, "a string");
  return value;
}

function readNullableString(record: Record<string, unknown>, key: string, path: string): string | null {
  const value = required(record, key, path);
  if (value !== null && typeof value !== "string") invalid(`${path}.${key}`, "a string or null");
  return value;
}

function readBoolean(record: Record<string, unknown>, key: string, path: string): boolean {
  const value = required(record, key, path);
  if (typeof value !== "boolean") invalid(`${path}.${key}`, "a boolean");
  return value;
}

function readUnsigned(record: Record<string, unknown>, key: string, path: string): number {
  const value = required(record, key, path);
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    invalid(`${path}.${key}`, "a non-negative safe integer");
  }
  return value;
}

function readOperation(value: unknown, path: string): OperationRow {
  assertRecord(value, path);
  return {
    id: readUnsigned(value, "id", path),
    at_ms: readUnsigned(value, "at_ms", path),
    time: readString(value, "time", path),
    tool: readString(value, "tool", path),
    group: readString(value, "group", path),
    summary: readString(value, "summary", path),
    status: readString(value, "status", path),
    session: readNullableString(value, "session", path),
    txn: readNullableString(value, "txn", path),
    outcome: readString(value, "outcome", path),
    key: readString(value, "key", path),
  };
}

function readOperations(record: Record<string, unknown>, path: string): OperationRow[] {
  const value = required(record, "operations", path);
  if (!Array.isArray(value)) invalid(`${path}.operations`, "an array");
  return value.map((row, index) => readOperation(row, `${path}.operations[${index}]`));
}

function read(value: unknown): OperationsView {
  assertRecord(value, "$");
  return {
    schema_version: readUnsigned(value, "schema_version", "$"),
    session: readNullableString(value, "session", "$"),
    machine_work: readBoolean(value, "machine_work", "$"),
    missing_session: readBoolean(value, "missing_session", "$"),
    operations: readOperations(value, "$"),
    truncated: readBoolean(value, "truncated", "$"),
  };
}

/**
 * Validate an untrusted `/api/panel/ops` payload. Returns the answer as a typed view (never a
 * cast), or the first mismatch as a readable sentence; it does not throw.
 */
export function parseOperationsView(value: unknown): OperationsViewRead {
  try {
    return { ok: true, view: read(value) };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
}
