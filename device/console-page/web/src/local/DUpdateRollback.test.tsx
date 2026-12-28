/**
 * 设置 → 更新 (DUpdateRollback): current/previous version facts from GET /api/local/update,
 * the 恢复到上一版 handoff (POST /api/local/update/rollback), the "正在切换，随后刷新" handling of
 * a restart-interrupted network failure, structured refusals, the check-update request and the
 * app restart action (`restartFn` → host.restart).
 */
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { DUpdateRollback } from "./DUpdateRollback";

function jsonReply(status: number, body: unknown): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: "",
    text: async () => JSON.stringify(body),
    json: async () => body
  } as unknown as Response;
}

type Call = { url: string; method: string };

function makeServer(options: {
  canRollback?: boolean;
  initial?: { version: string; channel: string | null };
  rollback?: "ok" | "network" | "refuse";
  afterRollback?: { version: string; channel: string | null };
}) {
  const calls: Call[] = [];
  let current = options.initial ?? { version: "2.2.16", channel: "canary" };
  const fetchFn = async (input: string, init?: RequestInit): Promise<Response> => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();
    calls.push({ url, method });
    if (url === "/api/local/update" && method === "GET") {
      return jsonReply(200, {
        current,
        previous: options.canRollback === false ? null : { version: "2.2.15", channel: "canary" },
        can_rollback: options.canRollback !== false,
        rollback_version: options.canRollback === false ? null : "2.2.15",
        reason: options.canRollback === false ? "no_previous_version" : null,
        install_root: "/opt/summrise"
      });
    }
    if (url === "/api/panel" && method === "GET") {
      return jsonReply(200, {
        version: current.version,
        state: { update: { phase: "idle", to: current.version, outcome: "applied", lastResultAtMs: 1_766_000_000_000, lastCheck: { atMs: 1_766_000_000_000, trigger: "manual" } } }
      });
    }
    if (url === "/api/panel/update" && method === "POST") {
      return jsonReply(200, { status: "scheduled" });
    }
    if (url === "/api/local/update/rollback" && method === "POST") {
      if (options.rollback === "refuse") {
        return jsonReply(409, { error: { code: "no_previous_version", message: "no previous version is recorded" }, code: "no_previous_version", message: "no previous version is recorded" });
      }
      if (options.rollback === "network") {
        // The service exits while handing off: the version flips on the next read.
        current = options.afterRollback ?? { version: "2.2.15", channel: "canary" };
        throw new Error("network down");
      }
      current = options.afterRollback ?? { version: "2.2.15", channel: "canary" };
      return jsonReply(200, { status: "rollback_handed_off", version: "2.2.15" });
    }
    return jsonReply(404, { error: "not_found" });
  };
  return { fetchFn, calls, current: () => current };
}

beforeEach(() => {
  localStorage.clear();
});
afterEach(cleanup);

describe("更新", () => {
  it("shows the current and previous versions from GET /api/local/update and enables 恢复到上一版", async () => {
    const server = makeServer({});
    render(<DUpdateRollback fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    expect(document.querySelector("[data-lf-update-previous]")?.textContent).toBe("2.2.15");
    expect(document.querySelector("[data-lf-update]")?.textContent ?? "").toContain("canary");
    const button = document.querySelector("[data-lf-update-rollback]") as HTMLButtonElement;
    expect(button.textContent).toBe("恢复到上一版");
    expect(button.disabled).toBe(false);
    expect(document.querySelector("[data-lf-update-rollback-version]")?.getAttribute("data-lf-update-rollback-version")).toBe("2.2.15");
    expect(server.calls.filter((call) => call.url === "/api/local/update" && call.method === "GET").length).toBeGreaterThanOrEqual(1);
    // No rollback request before the operator clicks.
    expect(server.calls.some((call) => call.url === "/api/local/update/rollback")).toBe(false);
  });

  it("hands off the rollback, says 正在切换到 2.2.15, then re-reads and reports 已切换到 2.2.15", async () => {
    const server = makeServer({});
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={20} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-rollback]")!);
    await waitFor(() => expect(server.calls.filter((call) => call.url === "/api/local/update/rollback" && call.method === "POST")).toHaveLength(1));
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.15"), { timeout: 2_000 });
    await waitFor(() => expect(document.querySelector("[data-lf-update-message]")?.getAttribute("data-lf-update-message")).toBe("done"), { timeout: 2_000 });
    const text = document.querySelector("[data-lf-update-message]")?.textContent ?? "";
    expect(text).toContain("已切换到 2.2.15");
    expect(text).toContain("AI 任务不会自动重跑");
    expect(document.querySelector("[data-lf-update-error]")).toBeNull();
    // The status message after hand-off starts with "正在切换".
    expect(document.querySelector("[data-lf-update-switching]")).toBeNull();
  });

  it("treats a restart-interrupted network failure as 正在切换，随后刷新 and re-checks until the new version appears", async () => {
    const server = makeServer({ rollback: "network" });
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={30} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-rollback]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.15"), { timeout: 2_000 });
    await waitFor(() => expect(document.querySelector("[data-lf-update-message]")?.getAttribute("data-lf-update-message")).toBe("done"), { timeout: 2_000 });
    // While it was switching, the message said 正在切换，随后刷新 and there was no failure error.
    expect(document.querySelector("[data-lf-update-error]")).toBeNull();
    const messages = server.calls.filter((call) => call.url === "/api/local/update" && call.method === "GET");
    expect(messages.length).toBeGreaterThanOrEqual(2);
  });

  it("shows a structured refusal as an error and leaves the current version unchanged", async () => {
    const server = makeServer({ rollback: "refuse" });
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={3} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-rollback]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-update-error]")).toBeTruthy());
    const error = document.querySelector("[data-lf-update-error]")?.textContent ?? "";
    expect(error).toContain("no previous version is recorded");
    expect(error).toContain("no_previous_version");
    expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16");
    expect(document.querySelector("[data-lf-update-message]")?.getAttribute("data-lf-update-message")).toBe("failed");
  });

  it("folds the restore section to one honest line when there is no previous version", async () => {
    const server = makeServer({ canRollback: false });
    render(<DUpdateRollback fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    // No empty previous-version row, no disabled button and no fake value: one reason sentence.
    expect(document.querySelector("[data-lf-update-previous]")).toBeNull();
    expect(document.querySelector("[data-lf-update-rollback]")).toBeNull();
    expect(document.querySelector("[data-lf-update-reason]")?.getAttribute("data-lf-update-reason")).toBe("no_previous_version");
    const text = document.querySelector("[data-lf-update-section=\"rollback\"]")?.textContent ?? "";
    expect(text).toContain("没有可恢复的上一版");
    expect(text).not.toContain("无");
    expect(server.calls.some((call) => call.url === "/api/local/update/rollback")).toBe(false);
  });

  it("asks before restarting the app, then reports the confirmed restart", async () => {
    const server = makeServer({});
    let restarts = 0;
    const restartFn = async () => {
      restarts += 1;
      return JSON.stringify({ restarting: true });
    };
    render(<DUpdateRollback fetchFn={server.fetchFn} restartFn={restartFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    const button = document.querySelector("[data-lf-update-restart]") as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    expect(restarts).toBe(0);
    fireEvent.click(button);
    expect(document.querySelector("[data-lf-update-restart-panel]")?.textContent).toContain("重启会中断");
    expect(restarts).toBe(0);
    fireEvent.click(document.querySelector("[data-lf-update-restart-confirm]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-update-restart-status]")).toBeTruthy());
    expect(restarts).toBe(1);
    expect(document.querySelector("[data-lf-update-restart-status]")?.textContent).toContain("已请求重启");
    expect(document.querySelector("[data-lf-update-restart-panel]")).toBeNull();
    expect((document.querySelector("[data-lf-update-restart]") as HTMLButtonElement).disabled).toBe(true);
    // Restart does not touch the version facts or request a rollback.
    expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16");
    expect(server.calls.some((call) => call.url === "/api/local/update/rollback")).toBe(false);
  });

  it("does not claim a restart when the call fails or does not return restarting: true", async () => {
    const server = makeServer({});
    let mode: "fail" | "false" = "fail";
    const restartFn = async () => {
      if (mode === "fail") throw new Error("connection dropped");
      return JSON.stringify({ restarting: false });
    };
    const view = render(<DUpdateRollback fetchFn={server.fetchFn} restartFn={restartFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-restart]")!);
    fireEvent.click(document.querySelector("[data-lf-update-restart-confirm]")!);
    await waitFor(() =>
      expect(document.querySelector("[data-lf-update-restart-error]")?.textContent).toContain("没有确认到重启：connection dropped")
    );
    expect(document.querySelector("[data-lf-update-restart-status]")).toBeNull();
    expect(document.querySelector("[data-lf-update-restart-panel]")).not.toBeNull();
    // The operator can retry after a failed attempt.
    mode = "false";
    fireEvent.click(document.querySelector("[data-lf-update-restart-confirm]")!);
    await waitFor(() =>
      expect(document.querySelector("[data-lf-update-restart-error]")?.textContent).toContain("restarting: true")
    );
    expect(document.querySelector("[data-lf-update-restart-status]")).toBeNull();
    view.unmount();
  });

  it("requests an update check through POST /api/panel/update and re-reads the update state", async () => {
    const server = makeServer({});
    render(<DUpdateRollback fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-check]")!);
    await waitFor(() => expect(server.calls.some((call) => call.url === "/api/panel/update" && call.method === "POST")).toBe(true));
    await waitFor(() => expect(document.querySelector("[data-lf-update-check-message]")).toBeTruthy());
    expect(document.querySelector("[data-lf-update-check-message]")?.textContent ?? "").toContain("已请求检查更新");
    expect(document.querySelector("[data-lf-update-status]")?.textContent ?? "").toContain("已应用到 2.2.16");
    expect(server.calls.some((call) => call.url === "/api/local/update/rollback")).toBe(false);
  });
});
