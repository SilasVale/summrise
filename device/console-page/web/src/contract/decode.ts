/**
 * The runtime half of the payload contract.
 *
 * `payload.gen.ts` is generated from the Rust declarations in
 * `device/console-logic/src/payload.rs`: one interface per payload, one shape table
 * (`ShapeOf<T>`) and one decoder per type. This file is the hand-written interpreter those
 * tables run on. It is deliberately tiny and dependency-free.
 *
 * TWO GUARANTEES.
 *
 * - **The shape and the interface cannot disagree.** `ShapeOf<T>` is a type-level mirror of
 *   `Shape`: a shape literal whose fields do not match its interface fails `tsc`. So a Rust
 *   field renamed or retyped regenerates both sides at once, and the page stops compiling
 *   instead of reading a field that no longer exists.
 * - **Decoding never throws.** A wasm answer that is not the declared shape is a bug, and the
 *   page hears about it through `console.error` (once per `(type, path)`) and a `null` return,
 *   never an exception on a render path. Callers that need a value decide their fallback.
 *
 * The validation is exact about what it knows and forward-compatible about what it does not:
 * every declared field is checked, and an object field the contract has never heard of is
 * ignored (the TS type does not have it, so no component can read it).
 */

/** One runtime shape. The generator emits these as literals; `ShapeOf<T>` types them. */
export type Shape =
  | { kind: "string" }
  | { kind: "number" }
  | { kind: "boolean" }
  | { kind: "null" }
  | { kind: "unknown" }
  | { kind: "array"; of: Shape }
  | { kind: "record"; of: Shape }
  | { kind: "literals"; values: readonly string[] }
  | { kind: "nullable"; of: Shape }
  | { kind: "object"; fields: { readonly [name: string]: FieldShape } };

/** One object field: its shape, and whether the wire may omit it (serde's `skip_serializing_if`). */
export interface FieldShape {
  shape: Shape;
  optional?: true;
}

/**
 * The type-level mirror of `Shape` for a TS type `T`. The generator annotates every shape
 * constant with `ShapeOf<TheInterface>`, so the two halves of the contract are checked against
 * each other by `tsc` rather than by a comment.
 */
export type ShapeOf<T> = unknown extends T
  ? { kind: "unknown" }
  : [T] extends [string]
    ? string extends T
      ? { kind: "string" }
      : { kind: "literals"; values: readonly T[] }
    : [T] extends [number]
      ? { kind: "number" }
    : [T] extends [boolean]
      ? { kind: "boolean" }
      : [T] extends [null]
        ? { kind: "null" }
        : null extends T
          ? { kind: "nullable"; of: ShapeOf<Exclude<T, null>> }
          : [T] extends [readonly (infer U)[]]
            ? { kind: "array"; of: ShapeOf<U> }
            : [T] extends [object]
              ? string extends keyof T
                ? { kind: "record"; of: ShapeOf<T[keyof T]> }
                : { kind: "object"; fields: { [K in keyof T]-?: FieldShapeOf<T[K]> } }
              : never;

/** The type-level mirror of `FieldShape` for one field's type. */
export type FieldShapeOf<T> = unknown extends T
  ? { shape: { kind: "unknown" } }
  : undefined extends T
    ? { shape: ShapeOf<Exclude<T, undefined>>; optional: true }
    : null extends T
      ? { shape: { kind: "nullable"; of: ShapeOf<Exclude<T, null>> } }
      : { shape: ShapeOf<T> };

/** The `(type, path)` pairs already reported, so one bad row does not flood the console. */
const reported = new Set<string>();

function report(type: string, path: string, expected: string, got: unknown): void {
  const key = `${type}|${path}`;
  if (reported.has(key)) return;
  reported.add(key);
  console.error(`payload contract: ${type}${path.slice(1)}: expected ${expected}, got ${describe(got)}`);
}

function describe(value: unknown): string {
  if (typeof value === "string") return JSON.stringify(value);
  if (value === undefined) return "undefined";
  if (typeof value === "number") return String(value);
  try {
    const text = JSON.stringify(value);
    if (text === undefined) return String(value);
    return text.length > 60 ? `${text.slice(0, 60)}…` : text;
  } catch {
    return String(value);
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function validate(shape: Shape, value: unknown, type: string, path: string): boolean {
  switch (shape.kind) {
    case "unknown":
      return true;
    case "string":
      if (typeof value === "string") return true;
      report(type, path, "string", value);
      return false;
    case "number":
      if (typeof value === "number" && Number.isFinite(value)) return true;
      report(type, path, "number", value);
      return false;
    case "boolean":
      if (typeof value === "boolean") return true;
      report(type, path, "boolean", value);
      return false;
    case "null":
      if (value === null) return true;
      report(type, path, "null", value);
      return false;
    case "literals":
      if (typeof value === "string" && shape.values.includes(value)) return true;
      report(type, path, shape.values.map((literal) => JSON.stringify(literal)).join(" | "), value);
      return false;
    case "nullable":
      return value === null || validate(shape.of, value, type, path);
    case "array": {
      if (!Array.isArray(value)) {
        report(type, path, "array", value);
        return false;
      }
      let ok = true;
      value.forEach((item, index) => {
        if (!validate(shape.of, item, type, `${path}[${index}]`)) ok = false;
      });
      return ok;
    }
    case "record": {
      if (!isRecord(value)) {
        report(type, path, "object", value);
        return false;
      }
      let ok = true;
      for (const [key, item] of Object.entries(value)) {
        if (!validate(shape.of, item, type, `${path}.${key}`)) ok = false;
      }
      return ok;
    }
    case "object": {
      if (!isRecord(value)) {
        report(type, path, "object", value);
        return false;
      }
      let ok = true;
      for (const [name, field] of Object.entries(shape.fields)) {
        if (!Object.prototype.hasOwnProperty.call(value, name)) {
          if (!field.optional) {
            report(type, `${path}.${name}`, "field", undefined);
            ok = false;
          }
          continue;
        }
        if (!validate(field.shape, value[name], type, `${path}.${name}`)) ok = false;
      }
      return ok;
    }
  }
}

/**
 * Validate an already-parsed value against a shape. This is the one function that asserts the
 * result's type, and it may only do so after `validate` accepted every field.
 */
export function check<T>(
  shape: ShapeOf<T>,
  value: unknown,
  type: string,
  path = "$"
): value is T {
  return validate(shape as Shape, value, type, path);
}

/**
 * Parse and validate one wasm JSON answer. Returns `null` when the text is not JSON or not the
 * declared shape; the failure is reported, never thrown.
 */
export function decode<T>(shape: ShapeOf<T>, text: string, type: string): T | null {
  let value: unknown = undefined;
  try {
    value = JSON.parse(text);
  } catch {
    report(type, "$", "JSON", text);
    return null;
  }
  return check(shape, value, type) ? value : null;
}

/**
 * Parse and validate one wasm JSON answer that is an array of `T`. Returns `null` when the text
 * is not JSON, not an array, or any element fails; every failure is reported, never thrown.
 */
export function decodeMany<T>(shape: ShapeOf<T>, text: string, type: string): T[] | null {
  let value: unknown = undefined;
  try {
    value = JSON.parse(text);
  } catch {
    report(type, "$", "JSON", text);
    return null;
  }
  if (!Array.isArray(value)) {
    report(type, "$", "array", value);
    return null;
  }
  let ok = true;
  const items: T[] = [];
  value.forEach((item, index) => {
    if (check(shape, item, type, `$[${index}]`)) items.push(item);
    else ok = false;
  });
  return ok ? items : null;
}
