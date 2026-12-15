// The runtime half of the payload contract: a shape table is data, and `decode` is the one
// place a wasm JSON answer becomes a typed value. These tests pin the validator's decisions
// (what is accepted, what is reported, what is returned) without pinning the generated table.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { check, decode, decodeMany, type ShapeOf } from "./decode";

interface Row {
  id: string;
  title?: string;
  count: number | null;
  tags: string[];
  extra: Record<string, boolean>;
  loose: unknown;
}

const rowShape: ShapeOf<Row> = {
  kind: "object",
  fields: {
    id: { shape: { kind: "string" } },
    title: { shape: { kind: "string" }, optional: true },
    count: { shape: { kind: "nullable", of: { kind: "number" } } },
    tags: { shape: { kind: "array", of: { kind: "string" } } },
    extra: { shape: { kind: "record", of: { kind: "boolean" } } },
    loose: { shape: { kind: "unknown" } }
  }
};

const good = {
  id: "a",
  count: 2,
  tags: ["x", "y"],
  extra: { one: true },
  loose: { anything: 1 }
};

let errors: string[];

beforeEach(() => {
  errors = [];
  vi.spyOn(console, "error").mockImplementation((...args: unknown[]) => {
    errors.push(args.map(String).join(" "));
  });
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("decode", () => {
  it("accepts a value that matches the shape and returns it typed", () => {
    expect(decode<Row>(rowShape, JSON.stringify(good), "Row")).toEqual(good);
    expect(errors).toEqual([]);
  });

  it("ignores extra object fields (forward compatibility)", () => {
    const value = { ...good, future: "field" };
    expect(decode<Row>(rowShape, JSON.stringify(value), "RowExtra")).toEqual(value);
    expect(errors).toEqual([]);
  });

  it("accepts an explicit null for a nullable field", () => {
    expect(decode<Row>(rowShape, JSON.stringify({ ...good, count: null }), "RowNull")).toEqual({
      ...good,
      count: null
    });
    expect(errors).toEqual([]);
  });

  it("accepts a missing optional field but reports a missing required one", () => {
    const missing = { ...good } as Record<string, unknown>;
    delete missing.id;
    expect(decode<Row>(rowShape, JSON.stringify(missing), "RowMissing")).toBeNull();
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("RowMissing.id: expected field, got undefined");
  });

  it("names the first failing path of a nested value", () => {
    const bad = { ...good, tags: ["x", 7] };
    expect(decode<Row>(rowShape, JSON.stringify(bad), "RowNested")).toBeNull();
    expect(errors).toEqual([
      expect.stringContaining("RowNested.tags[1]: expected string, got 7")
    ]);
  });

  it("reports a wrong field type and returns null", () => {
    expect(decode<Row>(rowShape, JSON.stringify({ ...good, id: 5 }), "RowType")).toBeNull();
    expect(errors[0]).toContain("RowType.id: expected string, got 5");
  });

  it("rejects a non-object where an object is required", () => {
    expect(decode<Row>(rowShape, JSON.stringify([]), "RowArray")).toBeNull();
    expect(errors[0]).toContain("RowArray: expected object, got []");
  });

  it("reports a JSON parse failure once and returns null", () => {
    expect(decode<Row>(rowShape, "{not json", "RowJson")).toBeNull();
    expect(errors).toHaveLength(1);
    expect(errors[0]).toContain("RowJson: expected JSON");
  });

  it("reports each (type, path) once, not on every row", () => {
    decode<Row>(rowShape, JSON.stringify({ ...good, id: 5 }), "RowOnce");
    decode<Row>(rowShape, JSON.stringify({ ...good, id: 6 }), "RowOnce");
    expect(errors).toHaveLength(1);
  });

  it("rejects a number that is not finite", () => {
    // JSON cannot carry NaN, but a shape can be asked to validate a live value via `check`.
    expect(check<number>({ kind: "number" }, Number.NaN, "Finite")).toBe(false);
    expect(errors[0]).toContain("Finite: expected number, got NaN");
  });
});

describe("check", () => {
  it("narrows an unknown value to the shape's type", () => {
    const value: unknown = { not_sent: false };
    expect(check<"not_sent" | "answered">({ kind: "literals", values: ["not_sent", "answered"] }, "answered", "Delivery")).toBe(true);
    expect(check<"not_sent" | "answered">({ kind: "literals", values: ["not_sent", "answered"] }, "other", "Delivery")).toBe(false);
    expect(value).toBeDefined();
  });

  it("accepts anything for the unknown shape", () => {
    for (const value of [null, 1, "x", [], {}]) {
      expect(check<unknown>({ kind: "unknown" }, value, "Loose")).toBe(true);
    }
  });
});

interface Footer {
  error?: string | null;
  olderError: string | null;
}

const footerShape: ShapeOf<Footer> = {
  kind: "object",
  fields: {
    error: { shape: { kind: "nullable", of: { kind: "string" } }, optional: true },
    olderError: { shape: { kind: "nullable", of: { kind: "string" } } }
  }
};

describe("an optional field that is also nullable", () => {
  it("is absent, null or a string, and never a number", () => {
    expect(decode<Footer>(footerShape, JSON.stringify({ olderError: null }), "Footer")).toEqual({
      olderError: null
    });
    expect(
      decode<Footer>(footerShape, JSON.stringify({ error: null, olderError: "x" }), "FooterNull")
    ).toEqual({ error: null, olderError: "x" });
    expect(
      decode<Footer>(footerShape, JSON.stringify({ error: 5, olderError: null }), "FooterBad")
    ).toBeNull();
    expect(errors[0]).toContain("FooterBad.error: expected string, got 5");
  });
});

describe("decodeMany", () => {
  it("validates every element and returns them in order", () => {
    const rows = [good, { ...good, id: "b" }];
    expect(decodeMany<Row>(rowShape, JSON.stringify(rows), "Rows")).toEqual(rows);
    expect(errors).toEqual([]);
  });

  it("rejects a non-array answer", () => {
    expect(decodeMany<Row>(rowShape, JSON.stringify({}), "RowsNotArray")).toBeNull();
    expect(errors[0]).toContain("RowsNotArray: expected array, got {}");
  });

  it("returns null when one element is wrong, naming its index", () => {
    expect(
      decodeMany<Row>(rowShape, JSON.stringify([good, { ...good, id: 5 }]), "RowsBad")
    ).toBeNull();
    expect(errors[0]).toContain("RowsBad[1].id: expected string, got 5");
  });
});
