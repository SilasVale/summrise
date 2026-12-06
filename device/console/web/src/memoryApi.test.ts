import { beforeEach, describe, expect, it, vi } from "vitest";
import { memoryFailure, readMemory, type MemoryEntry } from "./memoryApi";
import { callTool, ToolError, type Grant } from "./terminal";

vi.mock("./terminal", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./terminal")>();
  return { ...actual, callTool: vi.fn() };
});

const mocked = vi.mocked(callTool);
const GRANT: Grant = { deviceId: "device-1", envelope: { token: "envelope" } };

beforeEach(() => {
  mocked.mockReset();
});

const list = (results: unknown[]) => JSON.stringify({ ok: true, results });

/// The record the DEVICE sends (`MemoryRecord` in `agent/src/plugins/memory/store.rs`): seconds for
/// the stamps, `source` for the writer, and an optional `run_id` that is ABSENT when the client
/// declared no run.
const RECORD = {
  id: "m-1",
  title: "The build host is DESKTOP-9VH92BJ",
  content: "Regenerate tokens with scripts/generate-tokens.sh before the console build.",
  tags: ["build", "tokens"],
  namespace: "shared",
  source: "unknown",
  run_id: "run-7",
  created_at: 1_761_830_000,
  updated_at: 1_761_830_400,
  deleted: true
};

const PARSED: MemoryEntry = {
  id: "m-1",
  title: "The build host is DESKTOP-9VH92BJ",
  content: "Regenerate tokens with scripts/generate-tokens.sh before the console build.",
  tags: ["build", "tokens"],
  namespace: "shared",
  source: "unknown",
  runId: "run-7",
  createdAt: 1_761_830_000,
  updatedAt: 1_761_830_400,
  deleted: true
};

describe("readMemory — which tool a query picks", () => {
  it("enumerates with memory.list when the query is empty", async () => {
    mocked.mockResolvedValue(list([]));

    await expect(readMemory(GRANT, "")).resolves.toEqual({ entries: [], ok: true, error: null });
    expect(mocked.mock.calls).toEqual([[GRANT, "memory.list", { limit: 50 }]]);
  });

  it("treats a whitespace-only query as empty", async () => {
    mocked.mockResolvedValue(list([]));

    await readMemory(GRANT, "  \n\t ");

    expect(mocked.mock.calls).toEqual([[GRANT, "memory.list", { limit: 50 }]]);
  });

  it("searches with memory.search and the TRIMMED query", async () => {
    mocked.mockResolvedValue(list([]));

    await readMemory(GRANT, "  tokens  ");

    expect(mocked.mock.calls).toEqual([[GRANT, "memory.search", { query: "tokens", limit: 50 }]]);
  });
});

describe("readMemory — the two record shapes the fleet answers with", () => {
  it("reads the source build's {ok, results} answer into the page's entry", async () => {
    mocked.mockResolvedValue(list([RECORD]));

    const read = await readMemory(GRANT, "");

    expect(read).toEqual({ entries: [PARSED], ok: true, error: null });
  });

  it("reads the shipped build's BARE ARRAY of {id, tags, text} records", async () => {
    // Measured on the LIVE fleet 2026-11-12: 0.3.292 answers memory.list with a bare array.
    mocked.mockResolvedValue(JSON.stringify([{ id: "m-2", tags: ["x"], text: "First line\nSecond line" }]));

    const read = await readMemory(GRANT, "");

    expect(read).toEqual({
      entries: [{
        id: "m-2",
        title: "First line",
        content: "Second line",
        tags: ["x"],
        namespace: null,
        source: null,
        runId: null,
        createdAt: null,
        updatedAt: null,
        deleted: false
      }],
      ok: true,
      error: null
    });
  });

  it("derives a title from the first line when the build has no title, and keeps the rest as content", async () => {
    mocked.mockResolvedValue(JSON.stringify([{ id: "m-3", text: "Opening sentence.\nThe rest of the body." }]));

    const [entry] = (await readMemory(GRANT, "")).entries;

    expect(entry.title).toBe("Opening sentence.");
    expect(entry.content).toBe("The rest of the body.");
  });

  it("prefers content over text when both are present", async () => {
    mocked.mockResolvedValue(JSON.stringify([{ id: "m-4", title: "T", content: "from content", text: "from text" }]));

    const [entry] = (await readMemory(GRANT, "")).entries;

    expect(entry.content).toBe("from content");
  });

  it("drops rows it cannot identify instead of inventing one", async () => {
    mocked.mockResolvedValue(list([
      null,
      7,
      "a string",
      { title: "no id" },
      { id: "m-5" }, // no title and no text to derive one from
      { id: "m-6", text: "   \n second" }, // first line is blank after trim
      { id: "m-7", title: "kept" }
    ]));

    const read = await readMemory(GRANT, "");

    expect(read.entries.map((entry) => entry.id)).toEqual(["m-7"]);
  });
});

describe("readMemory — a record's fields are read defensively", () => {
  const one = async (record: Record<string, unknown>): Promise<MemoryEntry> => {
    mocked.mockResolvedValue(list([record]));
    const [entry] = (await readMemory(GRANT, "")).entries;
    return entry;
  };

  it("keeps only string tags", async () => {
    const entry = await one({ id: "m", title: "t", tags: ["a", 2, null, { x: 1 }, "b"] });
    expect(entry.tags).toEqual(["a", "b"]);
  });

  it("treats a non-array tags field as no tags", async () => {
    const entry = await one({ id: "m", title: "t", tags: "a,b" });
    expect(entry.tags).toEqual([]);
  });

  it.each([
    ["a whole second", 1_761_830_000, 1_761_830_000],
    ["a fraction rounded to the second", 1_761_830_000.6, 1_761_830_001],
    ["zero (an absent stamp, not 1970)", 0, null],
    ["a negative number", -1, null],
    ["milliseconds (past the year 3000)", 1_761_830_000_000, null],
    ["the limit itself", 32_503_680_000, null],
    ["just below the limit", 32_503_679_999, 32_503_679_999],
    ["a numeric string", "1761830000", null],
    ["null", null, null]
  ])("reads created_at as %s", async (_case, created_at, expected) => {
    const entry = await one({ id: "m", title: "t", created_at });
    expect(entry.createdAt).toBe(expected);
  });

  it("keeps run_id only when it is a non-empty string", async () => {
    expect((await one({ id: "m", title: "t", run_id: "run-1" })).runId).toBe("run-1");
    expect((await one({ id: "m", title: "t", run_id: "" })).runId).toBeNull();
    expect((await one({ id: "m", title: "t", run_id: 3 })).runId).toBeNull();
  });

  it("turns an empty namespace or source into null", async () => {
    const entry = await one({ id: "m", title: "t", namespace: "", source: "" });
    expect(entry.namespace).toBeNull();
    expect(entry.source).toBeNull();
  });

  it("marks a row deleted only for the boolean true", async () => {
    expect((await one({ id: "m", title: "t", deleted: true })).deleted).toBe(true);
    expect((await one({ id: "m", title: "t", deleted: "true" })).deleted).toBe(false);
  });
});

describe("readMemory — a title cut from a long first line", () => {
  const titleOf = async (body: string): Promise<string> => {
    mocked.mockResolvedValue(JSON.stringify([{ id: "m", text: body }]));
    const [entry] = (await readMemory(GRANT, "")).entries;
    return entry.title;
  };

  it("leaves a line of exactly 80 characters alone", async () => {
    expect(await titleOf("a".repeat(80))).toBe("a".repeat(80));
  });

  it("cuts a long line with no space at 80 characters and marks the cut", async () => {
    expect(await titleOf("a".repeat(100))).toBe("a".repeat(80) + "…");
  });

  it("cuts at the last word boundary when it is past the fortieth character", async () => {
    const title = await titleOf("word ".repeat(20));
    expect(title).toBe("word ".repeat(16).slice(0, 79) + "…");
  });

  it("cuts at 80 when the only space is early in the line", async () => {
    const title = await titleOf("short " + "a".repeat(100));
    expect(title).toBe(("short " + "a".repeat(100)).slice(0, 80) + "…");
  });
});

describe("readMemory — answers that are not a list", () => {
  it.each([
    ["text that is not JSON", "not json"],
    ["an empty body", ""],
    ["JSON null", "null"],
    ["a JSON string", '"results"'],
    ["a number", "42"],
    ["an object with no list", "{}"],
    ["an ok answer with no results", '{"ok":true}'],
    ["results that are not an array", '{"ok":true,"results":"none"}']
  ])("reports %s as a failed read with a sentence", async (_case, body) => {
    mocked.mockResolvedValue(body);

    const read = await readMemory(GRANT, "");

    expect(read.ok).toBe(false);
    expect(read.entries).toEqual([]);
    expect(read.error).toBe(
      _case === "text that is not JSON" || _case === "an empty body"
        ? "the machine answered with text, not a list"
        : "the machine answered without a list"
    );
  });

  it.each([
    ['{"ok":false,"error":"  the store is locked  "}', "  the store is locked  "],
    // An empty STRING is still a string: `text` keeps it, so the device's empty sentence passes
    // through rather than being replaced. Pinned as-is; only a non-string falls back.
    ['{"ok":false,"error":""}', ""],
    ['{"ok":false,"error":42}', "the machine refused the read"],
    ['{"ok":false}', "the machine refused the read"]
  ])("keeps the device's own refusal: %s", async (body, sentence) => {
    mocked.mockResolvedValue(body);

    await expect(readMemory(GRANT, "")).resolves.toEqual({ entries: [], ok: false, error: sentence });
  });

  it("propagates a transport failure instead of reporting an empty store", async () => {
    const failure = new ToolError("device offline", 503);
    mocked.mockRejectedValue(failure);

    await expect(readMemory(GRANT, "")).rejects.toBe(failure);
  });
});

describe("memoryFailure — the one sentence a failed read earns", () => {
  it("quotes the device's own trimmed words", () => {
    expect(memoryFailure(new ToolError("  device offline  ", 503))).toBe(
      "The memory list could not be read — device offline"
    );
  });

  it.each([
    ["a blank tool error", new ToolError("   ", 500)],
    ["an empty tool error", new ToolError("", 500)],
    ["a plain error", new Error("boom")],
    ["a string", "boom"],
    ["null", null]
  ])("falls back to the page's sentence for %s", (_case, error) => {
    expect(memoryFailure(error)).toBe("The memory list could not be read.");
  });
});
