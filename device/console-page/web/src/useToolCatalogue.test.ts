// `useToolCatalogue` is the page's one catalogue read (D1/O21): the console's static registry at
// `GET /tools`, with the embedded fallback when the registry cannot answer. One module-level cache
// and one in-flight read are shared by every surface; a failed or empty answer keeps the fallback
// names with `error` set, and a retry reads again.
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  FALLBACK_CATALOGUE,
  TOOL_NAMES,
  resetToolCatalogueCache,
  useToolCatalogue
} from "./useToolCatalogue";

const mocks = vi.hoisted(() => ({ tools: vi.fn() }));

vi.mock("./api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./api")>();
  return {
    ...actual,
    api: { ...actual.api, tools: mocks.tools }
  };
});

// The served registry: descriptions and destructive flags the fallback cannot invent.
const SERVED = [
  { name: "files.read", destructive: false, description: "Read a file" },
  { name: "terminal.create", destructive: true, description: "Open a shell" },
  { name: "journal.get", destructive: false, description: "Read one journal row" }
];

const EXPECTED_SERVED = [
  { name: "files.read", destructive: false, description: "Read a file", capability: "files", source: "builtin" },
  { name: "terminal.create", destructive: true, description: "Open a shell", capability: "terminal", source: "builtin" },
  { name: "journal.get", destructive: false, description: "Read one journal row", capability: "journal", source: "builtin" }
];

describe("useToolCatalogue", () => {
  beforeEach(() => {
    resetToolCatalogueCache();
    mocks.tools.mockReset();
    mocks.tools.mockResolvedValue(SERVED);
  });

  it("keeps the embedded fallback while reading, then serves the registry with descriptions and flags", async () => {
    let release!: (value: typeof SERVED) => void;
    const pending = new Promise<typeof SERVED>((resolve) => { release = resolve; });
    mocks.tools.mockReturnValue(pending);

    const { result } = renderHook(() => useToolCatalogue());

    // Nothing has answered yet: no fabricated list, names or destructive count.
    expect(result.current).toMatchObject({ tools: [], source: "fallback", loading: true, error: null });
    expect(mocks.tools).toHaveBeenCalledTimes(1);

    await act(async () => { release(SERVED); });
    await waitFor(() => expect(result.current.loading).toBe(false));
    expect(result.current).toEqual({
      tools: EXPECTED_SERVED,
      source: "registry",
      loading: false,
      error: null,
      retry: expect.any(Function)
    });
  });

  it("reads /tools once for concurrent surfaces and serves later mounts from the module cache", async () => {
    let release!: (value: typeof SERVED) => void;
    const pending = new Promise<typeof SERVED>((resolve) => { release = resolve; });
    mocks.tools.mockReturnValue(pending);

    const first = renderHook(() => useToolCatalogue());
    const second = renderHook(() => useToolCatalogue());
    expect(mocks.tools).toHaveBeenCalledTimes(1);

    await act(async () => { release(SERVED); });
    await waitFor(() => expect(first.result.current.source).toBe("registry"));
    expect(second.result.current.tools).toEqual(EXPECTED_SERVED);
    first.unmount();
    second.unmount();

    // A new mount paints the cached registry at once and asks nothing.
    const third = renderHook(() => useToolCatalogue());
    expect(third.result.current).toMatchObject({
      tools: EXPECTED_SERVED,
      source: "registry",
      loading: false,
      error: null
    });
    expect(mocks.tools).toHaveBeenCalledTimes(1);
  });

  it("keeps the fallback names and sets error when the registry answers empty", async () => {
    mocks.tools.mockResolvedValue([]);

    const { result } = renderHook(() => useToolCatalogue());
    await waitFor(() => expect(result.current.error).not.toBeNull());

    expect(result.current.source).toBe("fallback");
    expect(result.current.loading).toBe(false);
    expect(result.current.tools).toEqual(FALLBACK_CATALOGUE);
    expect(result.current.error).toMatch(/no tools/i);
  });

  it("keeps the fallback names and sets error when the registry request fails", async () => {
    mocks.tools.mockRejectedValue(new Error("Failed to fetch"));

    const { result } = renderHook(() => useToolCatalogue());
    await waitFor(() => expect(result.current.error).not.toBeNull());

    expect(result.current.source).toBe("fallback");
    expect(result.current.loading).toBe(false);
    expect(result.current.tools).toEqual(FALLBACK_CATALOGUE);
    expect(result.current.error).toBe("Failed to fetch");
  });

  it("re-reads on retry, replacing the fallback with the served registry", async () => {
    mocks.tools.mockRejectedValueOnce(new Error("registry unreachable"));
    mocks.tools.mockResolvedValue(SERVED);

    const { result } = renderHook(() => useToolCatalogue());
    await waitFor(() => expect(result.current.error).toBe("registry unreachable"));
    expect(result.current.source).toBe("fallback");

    act(() => { result.current.retry(); });
    // The press is shown as a read at once: the fallback names give way to the reading state.
    expect(result.current).toMatchObject({ tools: [], loading: true, error: null, source: "fallback" });

    await waitFor(() => expect(result.current.source).toBe("registry"));
    expect(result.current.tools).toEqual(EXPECTED_SERVED);
    expect(result.current.error).toBeNull();
    expect(mocks.tools).toHaveBeenCalledTimes(2);
  });

  it("never turns an unread destructive flag into false, and keeps a description the registry sent", async () => {
    mocks.tools.mockResolvedValue([
      { name: "files.read", description: "Read a file" },
      { name: "terminal.write", destructive: "yes" },
      { name: "host.facts", destructive: true }
    ]);

    const { result } = renderHook(() => useToolCatalogue());
    await waitFor(() => expect(result.current.source).toBe("registry"));

    expect(result.current.tools).toEqual([
      { name: "files.read", destructive: null, description: "Read a file", capability: "files", source: "builtin" },
      { name: "terminal.write", destructive: null, capability: "terminal", source: "builtin" },
      { name: "host.facts", destructive: true, capability: "host", source: "builtin" }
    ]);
  });

  it("resets the shared cache for a clean console", async () => {
    const { result, unmount } = renderHook(() => useToolCatalogue());
    await waitFor(() => expect(result.current.source).toBe("registry"));
    unmount();

    resetToolCatalogueCache();
    mocks.tools.mockClear();
    mocks.tools.mockResolvedValue([{ name: "files.list", destructive: false }]);
    const fresh = renderHook(() => useToolCatalogue());
    expect(fresh.result.current.loading).toBe(true);
    await waitFor(() => expect(fresh.result.current.source).toBe("registry"));
    expect(mocks.tools).toHaveBeenCalledTimes(1);
    expect(fresh.result.current.tools.map((tool) => tool.name)).toEqual(["files.list"]);
  });

  it("keeps the fallback names aligned with the registry vocabulary: names, unread flags, no descriptions", () => {
    expect(TOOL_NAMES).toHaveLength(40);
    expect(new Set(TOOL_NAMES).size).toBe(TOOL_NAMES.length);
    expect(FALLBACK_CATALOGUE).toHaveLength(TOOL_NAMES.length);
    expect(FALLBACK_CATALOGUE.every((tool) => tool.destructive === null)).toBe(true);
    expect(FALLBACK_CATALOGUE.every((tool) => tool.source === "builtin")).toBe(true);
    expect(FALLBACK_CATALOGUE.every((tool) => tool.description === undefined)).toBe(true);
    expect(FALLBACK_CATALOGUE.every((tool) => tool.capability === tool.name.split(".")[0])).toBe(true);
  });
});
