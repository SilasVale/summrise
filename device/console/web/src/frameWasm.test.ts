// THE ORACLE FOR THE FRAME PARSING MIGRATION.
//
// `frame.ts`'s recognisers now come from wasm (`frame_parse_*` in device/console-logic). This file
// keeps the pre-migration TypeScript verbatim as the oracle and asserts the migrated functions
// answer exactly the same over a matrix of wire shapes. The oracle is a copy on purpose: it must
// not import the code it judges, and it outlives the deleted originals. Values here are plain JSON
// data (the wire's own values); a JS value JSON cannot carry is a typed edge, not a case.
import { describe, expect, it } from "vitest";
import {
  parseControlEnvelope,
  parseErrorEnvelope,
  parseFrameEnvelope,
  parseTargetsMessage
} from "./frame";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

function oracleParseFrameEnvelope(raw: unknown): unknown {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  return raw;
}

function oracleParseTargetsMessage(raw: unknown): unknown {
  const envelope = asRecord(raw);
  if (!envelope) return null;
  const inner = asRecord(envelope.targets) ?? envelope;
  if (typeof inner.error === "string" && inner.error) {
    return { available: [], error: inner.error };
  }
  const rows = Array.isArray(inner.available) ? inner.available : [];
  const available: unknown[] = [];
  for (const row of rows) {
    const entry = asRecord(row);
    if (!entry || typeof entry.id !== "string" || entry.id.length === 0) continue;
    const target: Record<string, unknown> = { id: entry.id };
    if (typeof entry.title === "string") target.title = entry.title;
    if (typeof entry.url === "string") target.url = entry.url;
    available.push(target);
  }
  const current = typeof inner.current === "string" && inner.current ? inner.current : undefined;
  return current === undefined ? { available } : { available, current };
}

function oracleParseErrorEnvelope(raw: unknown): unknown {
  const envelope = asRecord(raw);
  if (!envelope || typeof envelope.error !== "string" || !envelope.error) return null;
  const error: Record<string, unknown> = { code: envelope.error };
  if (typeof envelope.required === "string") error.required = envelope.required;
  return error;
}

function oracleParseControlEnvelope(raw: unknown): unknown {
  const envelope = asRecord(raw);
  if (!envelope || envelope.control !== "target") return null;
  const control: Record<string, unknown> = { applied: envelope.applied === true };
  if (typeof envelope.target === "string") control.target = envelope.target;
  if (typeof envelope.gen === "number") control.gen = envelope.gen;
  if (typeof envelope.reason === "string") control.reason = envelope.reason;
  return control;
}

// ── The matrix ─────────────────────────────────────────────────────────────────────────────

const envelopes: unknown[] = [null, [], "x", 5, true, {}, { frame: { a: 1 } }, [{ a: 1 }], { targets: {} }];

const targets: unknown[] = [
  null,
  [],
  5,
  { targets: { available: [{ id: "a", title: "T", url: "u" }, { id: "" }, { id: 7 }, { title: "only" }], current: "a" } },
  { targets: { error: "boom", available: [{ id: "a" }] } },
  { targets: { error: "", available: [] } },
  { targets: { available: "no", current: 5 } },
  { available: [{ id: "x" }] },
  { targets: null, available: [{ id: "y" }] },
  { targets: { available: [{ id: "a", title: 5, url: null }] } },
  { targets: { current: "" } },
  { targets: { available: [{ id: "a", title: "", url: "" }], current: "b" } }
];

const errors: unknown[] = [
  null,
  {},
  { error: "capability_refused", required: "ops:takeover" },
  { error: "x", required: "" },
  { error: "x", required: 5 },
  { error: "" },
  { error: 5 },
  { error: ["x"] }
];

const controls: unknown[] = [
  null,
  {},
  { control: "target", applied: true, target: "cdp-2", gen: 43, reason: "r" },
  { control: "target" },
  { control: "target", applied: "yes" },
  { control: "other", applied: true },
  { control: 5 },
  { control: "target", gen: "43", target: 5, reason: null }
];

describe("the wasm frame parsing matches the pre-migration TypeScript", () => {
  it.each(envelopes.map((raw, index) => [index, raw]))("parseFrameEnvelope case %s", (_index, raw) => {
    expect(parseFrameEnvelope(raw)).toEqual(oracleParseFrameEnvelope(raw));
  });

  it.each(targets.map((raw, index) => [index, raw]))("parseTargetsMessage case %s", (_index, raw) => {
    expect(parseTargetsMessage(raw)).toEqual(oracleParseTargetsMessage(raw));
  });

  it.each(errors.map((raw, index) => [index, raw]))("parseErrorEnvelope case %s", (_index, raw) => {
    expect(parseErrorEnvelope(raw)).toEqual(oracleParseErrorEnvelope(raw));
  });

  it.each(controls.map((raw, index) => [index, raw]))("parseControlEnvelope case %s", (_index, raw) => {
    expect(parseControlEnvelope(raw)).toEqual(oracleParseControlEnvelope(raw));
  });
});
