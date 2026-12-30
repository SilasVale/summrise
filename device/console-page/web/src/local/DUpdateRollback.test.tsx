/**
 * 设置 → 更新 (DUpdateRollback): current/previous version facts from GET /api/local/update,
 * the confirmed 恢复到上一版 handoff (POST /api/local/update/rollback), the "正在切换，随后刷新"
 * handling of a restart-interrupted network failure, structured refusals, the form-encoded
 * check-update request that waits for the device to record it, and the app restart action.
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

function htmlReply(status: number, html: string): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: "",
    text: async () => html,
    json: async () => {
      throw new Error("not json");
    }
  } as unknown as Response;
}

function redirectReply(status: number, location: string): Response {
  return {
    ok: false,
    status,
    statusText: "",
    type: "default",
    headers: { get: (name: string) => (name.toLowerCase() === "location" ? location : null) },
    text: async () => "",
    json: async () => ({})
  } as unknown as Response;
}

type Call = { url: string; method: string };
type Post = { url: string; contentType: string; body: string };

function makeServer(options: {
  canRollback?: boolean;
  initial?: { version: string; channel: string | null };
  rollback?: "ok" | "network" | "refuse" | "audit" | "launcher" | "loopback" | "unknown";
  afterRollback?: { version: string; channel: string | null };
  /** What the simulated scheduler does after a valid manual check request. */
  updateCheck?: "start" | "downloading" | "none" | "unconfigured" | "error" | "network";
} = {}) {
  const calls: Call[] = [];
  const posts: Post[] = [];
  let current = options.initial ?? { version: "2.2.16", channel: "canary" };
  let panelCheckAt = 1_766_000_000_000;
  let lastResultAtMs: number | null = 1_766_000_000_000;
  let outcome: string | null = "applied";
  let phase = "idle";
  let to: string | null = current.version;
  let pendingCheck: { readsLeft: number } | null = null;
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
      // The scheduler consumes a manual request on a later poll (two reads here) and only then
      // records the check — the same delayed shape as the real five-second request poll.
      if (pendingCheck !== null) {
        pendingCheck.readsLeft -= 1;
        if (pendingCheck.readsLeft <= 0) {
          pendingCheck = null;
          panelCheckAt += 1_000;
          if (options.updateCheck === "downloading") {
            phase = "downloading";
            to = "2.2.17";
          }
        }
      }
      return jsonReply(200, {
        version: current.version,
        state: {
          update: {
            phase,
            to,
            outcome,
            lastResultAtMs,
            lastCheck: { atMs: panelCheckAt, trigger: "schedule" }
          }
        }
      });
    }
    if (url === "/api/panel/update" && method === "POST") {
      const headers = (init?.headers ?? {}) as Record<string, string>;
      const contentType = headers["content-type"] ?? headers["Content-Type"] ?? "";
      posts.push({ url, contentType, body: String(init?.body ?? "") });
      // The real route is an Axum `Form` (urlencoded only): JSON would be refused with 415.
      if (!/^application\/x-www-form-urlencoded/i.test(contentType)) {
        return jsonReply(415, { error: "unsupported_media_type" });
      }
      if (options.updateCheck === "network") throw new Error("network down");
      if (options.updateCheck === "unconfigured") {
        return htmlReply(400, "<html><body><h1>No update source is configured</h1></body></html>");
      }
      if (options.updateCheck === "error") {
        return htmlReply(500, "<html><body><h1>The update source is unreadable</h1></body></html>");
      }
      if (options.updateCheck !== "none") {
        pendingCheck = { readsLeft: 2 };
      }
      return redirectReply(303, "/");
    }
    if (url === "/api/local/update/rollback" && method === "POST") {
      if (options.rollback === "refuse") {
        return jsonReply(409, { error: { code: "no_previous_version", message: "no previous version is recorded" }, code: "no_previous_version", message: "no previous version is recorded" });
      }
      if (options.rollback === "audit") {
        return jsonReply(503, { error: { code: "audit_unavailable", message: "the audit log is not writable; the rollback was not requested and nothing changed" }, code: "audit_unavailable", message: "the audit log is not writable; the rollback was not requested and nothing changed" });
      }
      if (options.rollback === "launcher") {
        return jsonReply(500, { error: { code: "rollback_failed", message: "the launcher refused to restore; nothing was changed" }, code: "rollback_failed", message: "the launcher refused to restore; nothing was changed" });
      }
      if (options.rollback === "loopback") {
        return jsonReply(403, { error: { code: "loopback_only", message: "loopback page only" }, code: "loopback_only", message: "loopback page only" });
      }
      if (options.rollback === "unknown") {
        return jsonReply(500, { error: { code: "brand_new_refusal", message: "internal English detail" }, code: "brand_new_refusal", message: "internal English detail" });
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
  return {
    fetchFn,
    calls,
    posts,
    current: () => current,
    /** Simulate an update state change that arrives after the wait (e.g. download started). */
    setUpdateDuring: (next: { phase: string; outcome: string | null; to: string | null; lastResultAtMs: number | null }) => {
      phase = next.phase;
      outcome = next.outcome;
      to = next.to;
      lastResultAtMs = next.lastResultAtMs;
    }
  };
}

beforeEach(() => {
  localStorage.clear();
});
afterEach(cleanup);

const rollbackButton = () => document.querySelector("[data-lf-update-rollback]") as HTMLButtonElement;
const confirmRollback = () => document.querySelector("[data-lf-update-rollback-confirm]") as HTMLButtonElement;

describe("更新", () => {
  it("shows the current and previous versions from GET /api/local/update and enables 恢复到上一版", async () => {
    const server = makeServer({});
    render(<DUpdateRollback fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    expect(document.querySelector("[data-lf-update-previous]")?.textContent).toBe("2.2.15");
    expect(document.querySelector("[data-lf-update]")?.textContent ?? "").toContain("canary");
    const button = rollbackButton();
    expect(button.textContent).toBe("恢复到上一版");
    expect(button.disabled).toBe(false);
    expect(document.querySelector("[data-lf-update-rollback-version]")?.getAttribute("data-lf-update-rollback-version")).toBe("2.2.15");
    expect(server.calls.filter((call) => call.url === "/api/local/update" && call.method === "GET").length).toBeGreaterThanOrEqual(1);
    // No rollback request before the operator clicks.
    expect(server.calls.some((call) => call.url === "/api/local/update/rollback")).toBe(false);
  });

  it("asks before restoring: the first click only opens the warning, cancel does nothing", async () => {
    const server = makeServer({});
    render(<DUpdateRollback fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(rollbackButton());
    const panel = document.querySelector("[data-lf-update-rollback-panel]");
    expect(panel).toBeTruthy();
    const warning = document.querySelector("[data-lf-update-rollback-warning]")?.textContent ?? "";
    expect(warning).toContain("2.2.16");
    expect(warning).toContain("2.2.15");
    expect(warning).toContain("重启桌面应用");
    expect(warning).toContain("中断这台电脑上的终端、浏览器页面和进行中的 AI 任务");
    expect(warning).toContain("AI 任务不会自动重跑");
    expect(confirmRollback().textContent).toBe("确认恢复到 2.2.15");
    // The safe choice has default focus, and the destructive confirm is not the ink accent.
    expect(document.activeElement).toBe(document.querySelector("[data-lf-update-rollback-cancel]"));
    expect(confirmRollback().className).not.toContain("ink");
    expect(server.calls.some((call) => call.url === "/api/local/update/rollback")).toBe(false);
    fireEvent.click(document.querySelector("[data-lf-update-rollback-cancel]")!);
    expect(document.querySelector("[data-lf-update-rollback-panel]")).toBeNull();
    expect(server.calls.some((call) => call.url === "/api/local/update/rollback")).toBe(false);
    expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16");
  });

  it("hands off the confirmed rollback, says 正在切换到 2.2.15, then re-reads and reports 已切换到 2.2.15", async () => {
    const server = makeServer({});
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={20} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(rollbackButton());
    fireEvent.click(confirmRollback());
    await waitFor(() => expect(server.calls.filter((call) => call.url === "/api/local/update/rollback" && call.method === "POST")).toHaveLength(1));
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.15"), { timeout: 2_000 });
    await waitFor(() => expect(document.querySelector("[data-lf-update-message]")?.getAttribute("data-lf-update-message")).toBe("done"), { timeout: 2_000 });
    const text = document.querySelector("[data-lf-update-message]")?.textContent ?? "";
    expect(text).toContain("已切换到 2.2.15");
    expect(text).toContain("AI 任务不会自动重跑");
    expect(document.querySelector("[data-lf-update-error]")).toBeNull();
    expect(document.querySelector("[data-lf-update-switching]")).toBeNull();
  });

  it("treats a restart-interrupted network failure as 正在切换，随后刷新 and re-checks until the new version appears", async () => {
    const server = makeServer({ rollback: "network" });
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={30} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(rollbackButton());
    fireEvent.click(confirmRollback());
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.15"), { timeout: 2_000 });
    await waitFor(() => expect(document.querySelector("[data-lf-update-message]")?.getAttribute("data-lf-update-message")).toBe("done"), { timeout: 2_000 });
    expect(document.querySelector("[data-lf-update-error]")).toBeNull();
    const messages = server.calls.filter((call) => call.url === "/api/local/update" && call.method === "GET");
    expect(messages.length).toBeGreaterThanOrEqual(2);
  });

  it("shows a structured refusal as an error and leaves the current version unchanged", async () => {
    const server = makeServer({ rollback: "refuse" });
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={3} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(rollbackButton());
    fireEvent.click(confirmRollback());
    await waitFor(() => expect(document.querySelector("[data-lf-update-error]")).toBeTruthy());
    const error = document.querySelector("[data-lf-update-error]")?.textContent ?? "";
    // The visible sentence is the localized reason and next step; the backend's English message
    // and the code stay only in the diagnostic title.
    expect(error).toContain("恢复被拒绝：没有可恢复的上一版，当前版本没有改变");
    expect(error).not.toContain("no previous version is recorded");
    expect(error).not.toContain("no_previous_version");
    expect(document.querySelector("[data-lf-update-error]")?.getAttribute("title")).toBe(
      "no previous version is recorded (no_previous_version)"
    );
    expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16");
    expect(document.querySelector("[data-lf-update-message]")?.getAttribute("data-lf-update-message")).toBe("failed");
    expect(document.querySelector("[data-lf-update-rollback-panel]")).toBeNull();
  });

  it("maps launcher, audit and unknown rollback refusals to plain reasons with their next step", async () => {
    for (const [mode, expected, code, raw] of [
      ["launcher", "恢复被拒绝：启动器没有接受恢复，当前版本没有改变", "rollback_failed", "the launcher refused to restore; nothing was changed"],
      ["audit", "恢复被拒绝：审计日志不可写，没有请求恢复，当前版本没有改变", "audit_unavailable", "the audit log is not writable"],
      ["loopback", "恢复被拒绝：只允许在本机页面执行恢复，当前版本没有改变", "loopback_only", "loopback page only"],
      ["unknown", "恢复被拒绝；当前版本没有改变。请刷新版本信息", "brand_new_refusal", "internal English detail"]
    ] as const) {
      const server = makeServer({ rollback: mode });
      const view = render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={3} />);
      await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
      fireEvent.click(rollbackButton());
      fireEvent.click(confirmRollback());
      await waitFor(() => expect(document.querySelector("[data-lf-update-error]")).toBeTruthy());
      const error = document.querySelector("[data-lf-update-error]") as HTMLElement;
      expect(error.textContent).toContain(expected);
      expect(error.textContent).not.toContain(code);
      expect(error.textContent).not.toContain(raw);
      expect(error.getAttribute("title")).toContain(code);
      expect(error.getAttribute("title")).toContain(raw);
      expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16");
      view.unmount();
    }
  });

  it("folds the restore section to one honest line when there is no previous version", async () => {
    const server = makeServer({ canRollback: false });
    render(<DUpdateRollback fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    expect(document.querySelector("[data-lf-update-previous]")).toBeNull();
    expect(document.querySelector("[data-lf-update-rollback]")).toBeNull();
    expect(document.querySelector("[data-lf-update-reason]")?.getAttribute("data-lf-update-reason")).toBe("no_previous_version");
    const text = document.querySelector('[data-lf-update-section="rollback"]')?.textContent ?? "";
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
      expect(document.querySelector("[data-lf-update-restart-error]")?.textContent).toContain(
        "没有确认到重启：本机服务可能正在重启。请稍等片刻，查看任务栏右下角的 Summrise 图标或应用窗口，恢复后刷新本页。"
      )
    );
    expect(document.querySelector("[data-lf-update-restart-error]")?.textContent).not.toContain("connection dropped");
    expect(document.querySelector("[data-lf-update-restart-error]")?.getAttribute("title")).toBe("connection dropped");
    expect(document.querySelector("[data-lf-update-restart-status]")).toBeNull();
    expect(document.querySelector("[data-lf-update-restart-panel]")).not.toBeNull();
    mode = "false";
    fireEvent.click(document.querySelector("[data-lf-update-restart-confirm]")!);
    await waitFor(() =>
      expect(document.querySelector("[data-lf-update-restart-error]")?.textContent).toContain(
        "重启请求已发送，但本机没有确认重启。请查看任务栏右下角的 Summrise 图标或应用窗口；应用恢复后刷新本页。"
      )
    );
    expect(document.querySelector("[data-lf-update-restart-error]")?.textContent).not.toContain("restarting");
    expect(document.querySelector("[data-lf-update-restart-error]")?.getAttribute("title")).toContain('{"restarting":false}');
    expect(document.querySelector("[data-lf-update-restart-status]")).toBeNull();
    view.unmount();
  });

  it("sends a form-encoded update check (never JSON) and waits for the device to record it", async () => {
    const server = makeServer({});
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={20} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-check]")!);
    await waitFor(() => expect(server.posts).toHaveLength(1));
    // The backend route is Axum Form: a JSON body would be refused with 415 before the handler.
    expect(server.posts[0]!.contentType).toMatch(/^application\/x-www-form-urlencoded/i);
    expect(server.posts[0]!.body).toBe("");
    await waitFor(
      () => expect(document.querySelector("[data-lf-update-check-message]")?.textContent ?? "").toContain("本机已开始检查"),
      { timeout: 2_000 }
    );
    const message = document.querySelector("[data-lf-update-check-message]")?.textContent ?? "";
    expect(message).toContain("当前更新状态：已应用到 2.2.16");
    expect(document.querySelector("[data-lf-update-check-error]")).toBeNull();
    // The page re-read the panel until the check appeared; it did not stop after the POST.
    expect(server.calls.filter((call) => call.url === "/api/panel" && call.method === "GET").length).toBeGreaterThanOrEqual(2);
    expect(document.querySelector("[data-lf-update-check]")?.textContent).not.toContain("正在请求检查");
    expect((document.querySelector("[data-lf-update-check]") as HTMLButtonElement).disabled).toBe(false);
  });

  it("shows an in-flight update that the check starts", async () => {
    const server = makeServer({ updateCheck: "downloading" });
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={20} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-check]")!);
    await waitFor(
      () => expect(document.querySelector("[data-lf-update-check-message]")?.textContent ?? "").toContain("正在下载"),
      { timeout: 2_000 }
    );
    expect(document.querySelector("[data-lf-update-status]")?.textContent ?? "").toContain("正在下载");
  });

  it("names a missing update source and carries the device's reason", async () => {
    const server = makeServer({ updateCheck: "unconfigured" });
    render(<DUpdateRollback fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-check]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-update-check-error]")).toBeTruthy());
    const error = document.querySelector("[data-lf-update-check-error]")?.textContent ?? "";
    expect(error).toContain("没有配置更新源");
    expect(error).toContain("No update source is configured");
    expect(error).toContain("HTTP 400");
    expect(document.querySelector("[data-lf-update-check-message]")).toBeNull();
  });

  it("shows the HTTP status and the device's reason for other check refusals", async () => {
    const server = makeServer({ updateCheck: "error" });
    render(<DUpdateRollback fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-check]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-update-check-error]")).toBeTruthy());
    const error = document.querySelector("[data-lf-update-check-error]")?.textContent ?? "";
    expect(error).toContain("HTTP 500");
    expect(error).toContain("The update source is unreadable");
  });

  it("says the local service did not answer when the check request cannot reach it", async () => {
    const server = makeServer({ updateCheck: "network" });
    render(<DUpdateRollback fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-check]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-update-check-error]")).toBeTruthy());
    const error = document.querySelector("[data-lf-update-check-error]")?.textContent ?? "";
    expect(error).toContain("本机服务没有响应");
    expect(error).not.toContain("检查机器是否在线");
  });

  it("does not claim a check happened when the device recorded none", async () => {
    const server = makeServer({ updateCheck: "none" });
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={4} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-check]")!);
    await waitFor(
      () => expect(document.querySelector("[data-lf-update-check-message]")?.textContent ?? "").toContain("没有记录新的检查"),
      { timeout: 2_000 }
    );
    const message = document.querySelector("[data-lf-update-check-message]")?.textContent ?? "";
    expect(message).toContain("稍后再点一次");
    expect(message).not.toContain("本机已开始检查");
    expect(message).not.toContain("已是最新");
  });

  it("shows a result that arrives after the wait when the window regains focus", async () => {
    const server = makeServer({ updateCheck: "start" });
    render(<DUpdateRollback fetchFn={server.fetchFn} pollMs={5} pollCount={20} />);
    await waitFor(() => expect(document.querySelector("[data-lf-update-current]")?.textContent).toBe("2.2.16"));
    fireEvent.click(document.querySelector("[data-lf-update-check]")!);
    await waitFor(
      () => expect(document.querySelector("[data-lf-update-check-message]")?.textContent ?? "").toContain("本机已开始检查"),
      { timeout: 2_000 }
    );
    expect(document.querySelector("[data-lf-update-status]")?.textContent ?? "").not.toContain("正在下载");
    server.setUpdateDuring({ phase: "downloading", outcome: null, to: "2.2.17", lastResultAtMs: null });
    window.dispatchEvent(new Event("focus"));
    await waitFor(
      () => expect(document.querySelector("[data-lf-update-status]")?.textContent ?? "").toContain("正在下载"),
      { timeout: 2_000 }
    );
  });
});
