import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FileDiffPane } from "./FileDiffPane";
import { resetDeviceLocalBootstrapForTest } from "./deviceLocal";

type FetchFn = (input: string, init?: RequestInit) => Promise<Response>;

function answer(ok: boolean, body: unknown): Response {
  return {
    ok,
    status: ok ? 200 : 404,
    json: async () => body
  } as Response;
}

/**
 * The loopback door as the pane meets it: bootstrap mint+redeem, then the diff answer
 * the case configures. The diff init is recorded so a case can pin the token header.
 */
function loopbackFetch(diff: () => Response): FetchFn {
  return vi.fn(async (input: string) => {
    if (input === "/api/panel/bootstrap") return answer(true, { ticket: "t-1", local: true });
    if (input === "/api/panel/bootstrap/redeem") {
      return answer(true, { panel_token: "panel-secret", local: true });
    }
    return diff();
  });
}

function diffView(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    schema_version: 1,
    path: "notes.txt",
    session: "w-1",
    baseline: "available",
    new_file: false,
    truncated: false,
    lines: [
      { kind: "context", text: "keep" },
      { kind: "removed", text: "old line" },
      { kind: "added", text: "new line" }
    ],
    ...overrides
  };
}

async function showChange(session: string) {
  const button = await screen.findByRole("button", { name: "Show change" });
  fireEvent.change(screen.getByDisplayValue("machine"), { target: { value: session } });
  fireEvent.click(button);
}

beforeEach(() => {
  resetDeviceLocalBootstrapForTest();
});

afterEach(() => {
  window.history.pushState({}, "", "/");
  resetDeviceLocalBootstrapForTest();
});

describe("FileDiffPane gating", () => {
  it("renders nothing outside device-local context and never asks the loopback door", async () => {
    const fetchFn = loopbackFetch(() => answer(true, diffView()));
    const { container } = render(<FileDiffPane path="notes.txt" fetchFn={fetchFn} />);
    await waitFor(() => expect(container).toBeEmptyDOMElement());
    expect(fetchFn).not.toHaveBeenCalled();
  });
});

describe("FileDiffPane in device-local context", () => {
  beforeEach(() => {
    window.history.pushState({}, "", "/console-app/files");
  });

  it("paints the session's added and removed lines, signed, under the panel token", async () => {
    const fetchFn = loopbackFetch(() => answer(true, diffView()));
    const { container } = render(<FileDiffPane path="notes.txt" fetchFn={fetchFn} />);
    await showChange("w-1");

    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent("Workspace diff ready.")
    );
    expect(container.querySelector(".files-diff-text")?.textContent).toBe(
      "  keep\n- old line\n+ new line"
    );

    const diffCall = vi
      .mocked(fetchFn)
      .mock.calls.find(([input]) => String(input).startsWith("/api/panel/files/diff?"));
    expect(diffCall).toBeDefined();
    expect(String(diffCall?.[0])).toBe("/api/panel/files/diff?path=notes.txt&session=w-1");
    const headers = diffCall?.[1]?.headers as Record<string, string>;
    expect(headers["x-summrise-panel"]).toBe("panel-secret");
  });

  it("says no baseline for a foreign session, in the pane's own sentence (the detail is never echoed)", async () => {
    const detail =
      "there is no baseline for this session in this boot; write the file in this session and retry";
    const fetchFn = loopbackFetch(() => answer(false, { error: "no_baseline", detail }));
    const { container } = render(<FileDiffPane path="notes.txt" fetchFn={fetchFn} />);
    await showChange("someone-else");

    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "Diff refused: no baseline exists for this session in this boot."
      )
    );
    expect(container.querySelector(".files-diff-text")).toBeNull();
    expect(document.body.textContent).not.toContain(detail);
  });

  it("names a truncated window as partial", async () => {
    const fetchFn = loopbackFetch(() => answer(true, diffView({ truncated: true })));
    render(<FileDiffPane path="notes.txt" fetchFn={fetchFn} />);
    await showChange("w-1");

    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent("first 200 diff lines only")
    );
  });

  it("announces a new file, whose lines are all additions", async () => {
    const fetchFn = loopbackFetch(() =>
      answer(
        true,
        diffView({
          new_file: true,
          baseline: "none",
          lines: [{ kind: "added", text: "first line" }]
        })
      )
    );
    const { container } = render(<FileDiffPane path="notes.txt" fetchFn={fetchFn} />);
    await showChange("w-1");

    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "New file in this session — every line was added."
      )
    );
    expect(container.querySelector(".files-diff-text")?.textContent).toBe("+ first line");
  });

  it("refuses a non-UTF-8 side in the endpoint's own vocabulary", async () => {
    const fetchFn = loopbackFetch(() =>
      answer(false, { error: "not_text", detail: "the baseline or current file is not UTF-8 text" })
    );
    render(<FileDiffPane path="notes.txt" fetchFn={fetchFn} />);
    await showChange("w-1");

    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "Diff refused: the file is not UTF-8 text."
      )
    );
  });

  it("rejects an answer that does not echo the asked path and session", async () => {
    const fetchFn = loopbackFetch(() => answer(true, diffView({ session: "w-2" })));
    const { container } = render(<FileDiffPane path="notes.txt" fetchFn={fetchFn} />);
    await showChange("w-1");

    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "Diff could not be loaded: the device returned an invalid answer."
      )
    );
    expect(container.querySelector(".files-diff-text")).toBeNull();
  });
});
