import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Device, HostFacts } from "../api";
import type { FetchLike } from "../localApi";
import type { Grant } from "../terminal";
import type { ToolCatalogueState } from "../useToolCatalogue";
import { resetLocaleForTest } from "./locale";
import { DMachineSystemPage, DMachineToolsPage } from "./DMachinePages";

const mocks = vi.hoisted(() => ({
  callTool: vi.fn(),
  listPlugins: vi.fn(),
  addPlugin: vi.fn(),
  removePlugin: vi.fn(),
  restartPlugin: vi.fn(),
  inspectPlugin: vi.fn(),
  pluginLogs: vi.fn(),
  readMemory: vi.fn(),
  readHostFacts: vi.fn(),
  catalogue: { current: null as unknown }
}));

vi.mock("../useToolCatalogue", () => ({
  useToolCatalogue: () => mocks.catalogue.current
}));

vi.mock("../terminal", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../terminal")>();
  return { ...actual, callTool: mocks.callTool };
});

vi.mock("../pluginApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../pluginApi")>();
  return {
    ...actual,
    listPlugins: mocks.listPlugins,
    addPlugin: mocks.addPlugin,
    removePlugin: mocks.removePlugin,
    restartPlugin: mocks.restartPlugin,
    inspectPlugin: mocks.inspectPlugin,
    pluginLogs: mocks.pluginLogs
  };
});

vi.mock("../memoryApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../memoryApi")>();
  return { ...actual, readMemory: mocks.readMemory };
});

vi.mock("../hostFactsApi", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../hostFactsApi")>();
  return { ...actual, readHostFacts: mocks.readHostFacts };
});

const GRANT: Grant = { deviceId: "dev-1", envelope: null };
const device: Device = { id: "dev-1", name: "DEV-1", online: true, version: "2.2.7", last_seen_ms: 1 };

function catalogueState(overrides: Partial<ToolCatalogueState> = {}): ToolCatalogueState {
  return {
    tools: [
      { name: "browser.open", destructive: false, capability: "browser", source: "builtin", description: "Open a page" },
      { name: "browser.navigate", destructive: true, capability: "browser", source: "builtin" },
      { name: "files.list", destructive: false, capability: "files", source: "builtin" },
      { name: "files.write", destructive: true, capability: "files", source: "builtin" },
      { name: "terminal.read", destructive: false, capability: "terminal", source: "builtin" },
      { name: "terminal.write", destructive: true, capability: "terminal", source: "builtin" },
      { name: "runs.exec", destructive: true, capability: "runs", source: "builtin" },
      { name: "host.facts", destructive: false, capability: "host", source: "builtin" },
      { name: "state.get", destructive: false, capability: "state", source: "builtin" },
      { name: "custom.act", destructive: null, capability: "custom", source: "builtin" }
    ],
    source: "registry",
    loading: false,
    error: null,
    retry: vi.fn(),
    ...overrides
  };
}

const plugin = {
  id: "pl-1",
  namespace: "git-tools",
  name: "git-tools",
  version: "0.4.2",
  description: "Git helpers",
  state: "running" as const,
  tools: 2,
  path: "/opt/git-tools",
  last_error: null
};

const inspected = {
  id: "pl-1",
  namespace: "git-tools",
  name: "git-tools",
  version: "0.4.2",
  description: "Git helpers"
};

const memory = {
  id: "mem-1",
  title: "构建命令",
  content: "构建命令：npm run build，产物输出到 dist/。",
  tags: ["project", "build"],
  namespace: "core",
  source: "task",
  runId: null,
  createdAt: 1_765_000_000,
  updatedAt: 1_765_100_000,
  deleted: false
};

const editedMemory = {
  ...memory,
  title: "新内容",
  content: "",
  tags: ["ops", "release"],
  updatedAt: 1_765_200_000
};

const hostFacts: HostFacts = {
  os: { name: "Windows", release: "Windows 11", version: "10.0.26100", arch: "x86_64" },
  machine: "DEV-1",
  cpu: { cores: 6 },
  memory: { total_bytes: 16 * 1024 ** 3, available_bytes: 8 * 1024 ** 3 },
  disks: [{ name: "C:", total_bytes: 128 * 1024 ** 3, free_bytes: 48 * 1024 ** 3 }],
  helper: { registered: true, pid: 4760 },
  restarts: [{ at_ms: new Date(2026, 11, 21, 15, 39).getTime(), version: "2.2.7" }]
};

const processes = [
  { pid: 0, name: "System Idle Process", memory_kb: 0 },
  { pid: 4812, name: "summrise-device.exe", memory_kb: 84 * 1024 },
  { pid: 9312, name: "chrome.exe", memory_kb: 612 * 1024 },
  { pid: 11840, name: "node.exe", memory_kb: 0 }
];

function toolsPage(overrides: Partial<Parameters<typeof DMachineToolsPage>[0]> = {}) {
  return (
    <DMachineToolsPage
      device={device}
      grant={GRANT}
      remote={false}
      onBack={vi.fn()}
      onAccess={vi.fn()}
      {...overrides}
    />
  );
}

function systemPage(overrides: Partial<Parameters<typeof DMachineSystemPage>[0]> = {}) {
  return (
    <DMachineSystemPage
      device={device}
      grant={GRANT}
      remote={false}
      version="2.2.7"
      snapshotVersion="2.2.7"
      joined
      groupName="home"
      onBack={vi.fn()}
      onAccess={vi.fn()}
      onGroup={vi.fn()}
      {...overrides}
    />
  );
}

function byAttr(selector: string): HTMLElement | null {
  return document.querySelector(selector);
}

function click(selector: string): void {
  const element = byAttr(selector);
  if (element === null) throw new Error(`missing element for ${selector}`);
  fireEvent.click(element);
}

// ── Fake local backend for the Machine page ──────────────────────────────────────────────────

type ServerOptions = {
  panel?: () => Record<string, unknown>;
  update?: { status: number; body?: string } | "redirect" | "throw";
  onPost?: () => void;
  groupStatus?: () => Record<string, unknown> | null;
  groupFleet?: () => Record<string, unknown> | null;
};

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
}

function checkEvent(tsMs: number, from = "2.2.7", to = "2.2.7") {
  return { event: "update.check", ts_ms: tsMs, from, to, sha256: null, outcome: "checked", reason_kind: "none", run_id: null };
}

function panelBody(overrides: Record<string, unknown> = {}) {
  const now = Date.now();
  const state = {
    install: { version: "2.2.7", channel: "stable", dir: "C:\\Program Files\\Summrise" },
    service: { state: "running", pid: 4760, startedAt: new Date(now - (3 * 3600_000 + 12 * 60_000)).toISOString() },
    update: { phase: "idle", to: null, outcome: null, lastResultAtMs: null, lastCheck: null },
    lastVerdict: { ts: new Date(now - 3 * 3600_000).toISOString(), outcome: "ok", detail: "started 2.2.7" }
  };
  return {
    version: "2.2.7",
    channel: "stable",
    pid: 4760,
    data_dir: "C:\\ProgramData\\Summrise\\data",
    mcp_endpoint: "http://127.0.0.1:7738/mcp",
    token_file: "/home/op/.summrise/install-token",
    token_command: "cat /home/op/.summrise/install-token",
    state,
    events: [],
    updateEvents: [],
    forwardEvents: [],
    ...overrides
  };
}

function groupStatusBody(overrides: Record<string, unknown> = {}) {
  return {
    joined: true,
    reachable: true,
    group: { id: "grp-1", name: "home", role: "admin" },
    role: "admin",
    this_device_id: "dev-1",
    members: [
      { id: "dev-1", name: "DEV-1", role: "admin" },
      { id: "dev-2", name: "OTHER", role: "member" }
    ],
    ...overrides
  };
}

function groupFleetBody(online = true) {
  return {
    machines: [
      { id: "dev-1", name: "DEV-1", presence: "online", version: "2.2.7", role: "admin" },
      { id: "dev-2", name: "OTHER", presence: online ? "online" : "offline", version: "2.2.7", role: "member" }
    ]
  };
}

function makeServer(options: ServerOptions = {}) {
  const calls: { url: string; method: string; init?: RequestInit }[] = [];
  const fetchFn = vi.fn(async (url: string, init?: RequestInit) => {
    const method = (init?.method ?? "GET").toUpperCase();
    calls.push({ url, method, init });
    if (url === "/api/panel") {
      return jsonResponse(options.panel ? options.panel() : panelBody());
    }
    if (url === "/api/panel/update") {
      options.onPost?.();
      const answer = options.update ?? "redirect";
      if (answer === "throw") throw new Error("connection dropped");
      if (answer === "redirect") return { type: "opaqueredirect", status: 0 } as unknown as Response;
      return new Response(answer.body ?? "", {
        status: answer.status,
        headers: { "content-type": "text/html" }
      });
    }
    if (url === "/api/group/status") {
      const body = options.groupStatus ? options.groupStatus() : groupStatusBody();
      return body === null ? new Response("{}", { status: 404 }) : jsonResponse(body);
    }
    if (url === "/api/group/fleet") {
      const body = options.groupFleet ? options.groupFleet() : groupFleetBody();
      return body === null ? new Response("{}", { status: 404 }) : jsonResponse(body);
    }
    return new Response("{}", { status: 404 });
  });
  const getCalls = (path: string) => calls.filter((call) => call.url === path && call.method === "GET").length;
  return { fetchFn: fetchFn as unknown as FetchLike, calls, getCalls };
}

function renderSystem(options: ServerOptions = {}, overrides: Partial<Parameters<typeof DMachineSystemPage>[0]> = {}) {
  const server = makeServer(options);
  const view = render(systemPage({ fetchFn: server.fetchFn, ...overrides }));
  return { server, view };
}

beforeEach(() => {
  // `resetAllMocks` (not `clearAllMocks`) also drops any `*Once` queue a previous test left behind.
  vi.resetAllMocks();
  mocks.catalogue.current = catalogueState();
  mocks.listPlugins.mockResolvedValue([]);
  mocks.readMemory.mockResolvedValue({ entries: [], ok: true, error: null });
  mocks.readHostFacts.mockResolvedValue(hostFacts);
  mocks.callTool.mockImplementation(async (_grant: unknown, name: string) => {
    if (name === "system.process_list") return "[]";
    throw new Error(`unexpected tool ${name}`);
  });
});

afterEach(() => {
  cleanup();
});

// ── Remote notice ────────────────────────────────────────────────────────────────────────────

describe("remote machine notice", () => {
  it("renders one read-only notice on both pages, calls no API and keeps only the Access cross-link", () => {
    const onAccess = vi.fn();
    const onToolCount = vi.fn();
    const fetchFn = vi.fn();
    const view = render(
      <DMachineToolsPage
        device={device}
        grant={GRANT}
        remote
        onBack={vi.fn()}
        onAccess={onAccess}
        onToolCount={onToolCount}
        fetchFn={fetchFn as unknown as FetchLike}
      />
    );
    expect(byAttr('[data-lf-machine-remote-notice="true"]')).not.toBeNull();
    expect(byAttr('[data-lf-machine-tools="true"]')).toBeNull();
    expect(document.body.textContent).toContain("远端机器");
    expect(byAttr('[data-lf-machine-remote-back="true"]')).toBeNull();
    expect(document.querySelectorAll('[data-lf-machine-remote-access="true"]')).toHaveLength(1);
    click('[data-lf-machine-remote-access="true"]');
    expect(onAccess).toHaveBeenCalledTimes(1);
    expect(onToolCount).toHaveBeenCalledWith(null);
    expect(mocks.listPlugins).not.toHaveBeenCalled();
    expect(mocks.readMemory).not.toHaveBeenCalled();
    expect(mocks.callTool).not.toHaveBeenCalled();
    expect(mocks.readHostFacts).not.toHaveBeenCalled();
    expect(fetchFn).not.toHaveBeenCalled();

    view.rerender(
      <DMachineSystemPage
        device={device}
        grant={GRANT}
        remote
        version="2.2.7"
        snapshotVersion={null}
        joined={false}
        groupName={null}
        onBack={vi.fn()}
        onAccess={onAccess}
        fetchFn={fetchFn as unknown as FetchLike}
      />
    );
    expect(byAttr('[data-lf-machine-remote-notice="true"]')).not.toBeNull();
    expect(byAttr('[data-lf-machine-system="true"]')).toBeNull();
    expect(byAttr('[data-lf-machine-remote-back="true"]')).toBeNull();
    expect(fetchFn).not.toHaveBeenCalled();
    expect(mocks.readHostFacts).not.toHaveBeenCalled();
    expect(mocks.callTool).not.toHaveBeenCalled();
  });
});

// ── 本机 · 工具 ──────────────────────────────────────────────────────────────────────────────

describe("DMachineToolsPage", () => {
  it("groups by capability, defaults browser and files open, searches across groups and restores", async () => {
    render(toolsPage());
    await screen.findByText("browser.open");

    expect(byAttr('[data-lf-tool-row="files.list"]')).not.toBeNull();
    expect(byAttr('[data-lf-tool-row="terminal.write"]')).toBeNull();
    expect(byAttr('[data-lf-tool-row="custom.act"]')).toBeNull();
    const hostState = byAttr('[data-lf-tool-group="host+state"]');
    expect(hostState?.textContent).toContain("状态与主机");
    expect(hostState?.textContent).toContain("State & Host");
    expect(hostState?.textContent).toContain("2");

    const askRow = byAttr('[data-lf-tool-row="terminal.write"]');
    click('[data-lf-tool-group-toggle="terminal"]');
    const ask = byAttr('[data-lf-tool-row="terminal.write"]');
    expect(askRow).toBeNull();
    expect(ask?.textContent).toContain("向终端写入命令或输入");
    // The tag is the action class only: the default policy asks for nothing and the page has no
    // approval surface, so "需确认" must not appear anywhere in the catalogue.
    expect(ask?.textContent).toContain("修改");
    expect(document.body.textContent).not.toContain("需确认");
    expect(document.body.textContent).not.toContain("默认询问");
    const footnote = byAttr('[data-lf-tools-footnote="true"]')?.textContent ?? "";
    expect(footnote).toContain("不是审批要求");
    expect(footnote).toContain("不要求逐次确认");
    expect(footnote).toContain("Stop AI Work");
    expect(byAttr('[data-lf-tool-row="browser.navigate"]')?.textContent).toContain("修改");
    expect(byAttr('[data-lf-tool-row="browser.open"]')?.textContent).toContain("只读");
    click('[data-lf-tool-group-toggle="custom"]');
    expect(byAttr('[data-lf-tool-row="custom.act"]')?.textContent).toContain("未标注");
    expect(byAttr('[data-lf-tool-group="custom"]')?.textContent).toContain("custom");

    click('[data-lf-tool-group-toggle="browser"]');
    expect(byAttr('[data-lf-tool-row="browser.open"]')).toBeNull();
    const search = byAttr('[data-lf-tools-search="true"]') as HTMLInputElement;
    fireEvent.change(search, { target: { value: "终端" } });
    expect(byAttr('[data-lf-tool-row="terminal.write"]')).not.toBeNull();
    expect(byAttr('[data-lf-tool-row="terminal.read"]')).not.toBeNull();
    expect(byAttr('[data-lf-tool-group="browser"]')).toBeNull();
    expect(byAttr('[data-lf-tool-group="custom"]')).toBeNull();

    fireEvent.change(search, { target: { value: "" } });
    expect(byAttr('[data-lf-tool-row="browser.open"]')).toBeNull();
    expect(byAttr('[data-lf-tool-row="terminal.write"]')).not.toBeNull();
    expect(byAttr('[data-lf-tool-row="custom.act"]')).not.toBeNull();

    fireEvent.change(search, { target: { value: "zzzz-no-such-tool" } });
    expect(document.body.textContent).toContain("没有匹配的工具");
    click('[data-lf-tools-clear="true"]');
    expect((byAttr('[data-lf-tools-search="true"]') as HTMLInputElement).value).toBe("");
    expect(byAttr('[data-lf-tool-row="terminal.write"]')).not.toBeNull();
  });

  it("uses the policy subtitle (core 49 + full 19 = 68 advertised) instead of a fake loaded composition, and reports the real count", async () => {
    const onToolCount = vi.fn();
    const view = render(toolsPage({ onToolCount }));
    await screen.findByText("browser.open");
    expect(byAttr('[data-lf-tools-subtitle="true"]')?.textContent).toBe(
      "这台机器向 AI 客户端提供的工具；core 49 个默认下发，full 另加 19 个管理工具，共 68 个对外公布。"
    );
    // The real loaded list has 10 rows, not 68: the subtitle must not claim a loaded total.
    expect(byAttr('[data-lf-tools-subtitle="true"]')?.textContent).not.toContain("共 10");
    expect(byAttr('[data-lf-tools-footnote="true"]')?.textContent).toContain("core 49 个默认下发，full 另加 19 个管理工具，共 68 个对外公布");
    expect(byAttr('[data-lf-tool-group="browser"]')?.textContent).toContain("2");
    await waitFor(() => expect(onToolCount).toHaveBeenLastCalledWith(10));

    // Loading and failure (the fallback list) report null, never a stale or invented count.
    mocks.catalogue.current = catalogueState({ loading: true });
    view.rerender(toolsPage({ onToolCount }));
    await waitFor(() => expect(onToolCount).toHaveBeenLastCalledWith(null));
    mocks.catalogue.current = catalogueState({ error: "door closed", source: "fallback", retry: vi.fn() });
    view.rerender(toolsPage({ onToolCount }));
    await waitFor(() => expect(onToolCount).toHaveBeenLastCalledWith(null));
  });

  it("shows loading, error with retry, and empty catalogue states", () => {
    mocks.catalogue.current = catalogueState({ tools: [], loading: true, error: null });
    const view = render(toolsPage());
    expect(byAttr('[data-lf-tools-loading="true"]')?.textContent).toContain("正在读取工具列表…");

    const retry = vi.fn();
    mocks.catalogue.current = catalogueState({ error: "door closed", source: "fallback", retry });
    view.rerender(toolsPage());
    expect(byAttr('[data-lf-tools-error="true"]')?.textContent).toContain("door closed");
    expect(byAttr('[data-lf-tools-error="true"]')?.textContent).toContain("内置回退列表");
    click('[data-lf-tools-retry="true"]');
    expect(retry).toHaveBeenCalledTimes(1);

    mocks.catalogue.current = catalogueState({ tools: [], error: null, retry });
    view.rerender(toolsPage());
    expect(document.body.textContent).toContain("没有可显示的工具");
  });

  it("adds, restarts and confirmed-removes plugins", async () => {
    mocks.listPlugins.mockResolvedValue([plugin]);
    mocks.inspectPlugin.mockResolvedValue(inspected);
    mocks.addPlugin.mockResolvedValue({ plugin: { ...plugin, namespace: "demo", name: "demo" }, tools: 1 });
    mocks.restartPlugin.mockResolvedValue(plugin);
    mocks.removePlugin.mockResolvedValue(undefined);
    render(toolsPage());

    await screen.findByText("git-tools");
    const row = byAttr('[data-lf-plugin-row="git-tools"]');
    expect(row?.textContent).toContain("v0.4.2 · 已启用 · 2 个工具");
    const listCallsBefore = mocks.listPlugins.mock.calls.length;

    click('[data-lf-plugin-restart="true"]');
    await waitFor(() => expect(mocks.restartPlugin).toHaveBeenCalledWith("dev-1", "git-tools"));
    await waitFor(() => expect(mocks.listPlugins.mock.calls.length).toBeGreaterThan(listCallsBefore));
    await waitFor(() => expect(byAttr('[data-lf-plugins-notice="true"]')?.textContent).toContain("已重启插件 git-tools"));

    click('[data-lf-plugin-remove="true"]');
    expect(byAttr('[data-lf-plugin-remove-panel="true"]')).not.toBeNull();
    click('[data-lf-plugin-remove-cancel="true"]');
    expect(byAttr('[data-lf-plugin-remove-panel="true"]')).toBeNull();
    expect(mocks.removePlugin).not.toHaveBeenCalled();
    click('[data-lf-plugin-remove="true"]');
    click('[data-lf-plugin-remove-confirm="true"]');
    await waitFor(() => expect(mocks.removePlugin).toHaveBeenCalledWith("dev-1", "git-tools"));
    await waitFor(() => expect(byAttr('[data-lf-plugins-notice="true"]')?.textContent).toContain("已移除插件 git-tools"));

    click('[data-lf-plugin-add="true"]');
    expect(byAttr('[data-lf-plugin-add-warning="true"]')?.textContent).toContain(
      "插件以设备用户身份运行未沙箱代码（服务以 SYSTEM 运行时即 SYSTEM）；只从你信任的目录安装"
    );
    const input = byAttr('[data-lf-plugin-add-input="true"]') as HTMLInputElement;
    fireEvent.change(input, { target: { value: "  /opt/plugins/demo  " } });
    fireEvent.submit(input.closest("form")!);
    await waitFor(() => expect(mocks.inspectPlugin).toHaveBeenCalledWith("dev-1", "/opt/plugins/demo"));
    // Nothing runs before the preview is confirmed: the manifest is read first.
    expect(mocks.addPlugin).not.toHaveBeenCalled();
    await waitFor(() => expect(byAttr('[data-lf-plugin-add-preview="true"]')).not.toBeNull());
    expect(byAttr('[data-lf-plugin-add-preview-name="true"]')?.textContent).toBe("git-tools");
    expect(byAttr('[data-lf-plugin-add-preview-description="true"]')?.textContent).toBe("Git helpers");
    expect(byAttr('[data-lf-plugin-add-preview-source="true"]')?.textContent).toContain("/opt/plugins/demo");
    expect(byAttr('[data-lf-plugin-add-submit="true"]')?.textContent).toBe("确认安装");
    fireEvent.submit(input.closest("form")!);
    await waitFor(() => expect(mocks.addPlugin).toHaveBeenCalledWith("dev-1", "/opt/plugins/demo"));
    await waitFor(() => expect(byAttr('[data-lf-plugin-add-form="true"]')).toBeNull());
    await waitFor(() => expect(byAttr('[data-lf-plugins-notice="true"]')?.textContent).toContain("已添加插件 demo"));
  });

  it("shows plugin add and action failures inline", async () => {
    mocks.listPlugins.mockResolvedValue([plugin]);
    mocks.restartPlugin.mockRejectedValue(new Error("插件没有响应"));
    mocks.inspectPlugin.mockRejectedValue(
      new Error(JSON.stringify({ code: "bad_plugin", message: "不是插件目录", action: "检查路径" }))
    );
    render(toolsPage());
    await screen.findByText("git-tools");

    click('[data-lf-plugin-restart="true"]');
    await waitFor(() =>
      expect(byAttr('[data-lf-plugin-row-error="true"]')?.textContent).toContain("插件没有响应")
    );
    expect(byAttr('[data-lf-plugin-row-action="true"]')).toBeNull();

    click('[data-lf-plugin-add="true"]');
    const input = byAttr('[data-lf-plugin-add-input="true"]') as HTMLInputElement;
    fireEvent.change(input, { target: { value: "/tmp/not-a-plugin" } });
    fireEvent.submit(input.closest("form")!);
    await waitFor(() =>
      expect(byAttr('[data-lf-plugin-add-error="true"]')?.textContent).toContain("不是插件目录")
    );
    expect(byAttr('[data-lf-plugin-add-action="true"]')?.textContent).toContain("下一步：检查路径");
    expect(byAttr('[data-lf-plugin-add-form="true"]')).not.toBeNull();
    expect(byAttr('[data-lf-plugin-add-preview="true"]')).toBeNull();
    expect(mocks.addPlugin).not.toHaveBeenCalled();

    // A manifest that reads fine can still fail to install; the error stays next to the form and
    // the preview remains so the operator can retry.
    mocks.inspectPlugin.mockResolvedValueOnce(inspected);
    mocks.addPlugin.mockRejectedValueOnce(
      new Error(JSON.stringify({ code: "plugin_start_failed", message: "插件启动失败", action: "查看日志" }))
    );
    fireEvent.change(input, { target: { value: "/opt/plugins/demo" } });
    fireEvent.submit(input.closest("form")!);
    await waitFor(() => expect(byAttr('[data-lf-plugin-add-preview="true"]')).not.toBeNull());
    fireEvent.submit(input.closest("form")!);
    await waitFor(() =>
      expect(byAttr('[data-lf-plugin-add-error="true"]')?.textContent).toContain("插件启动失败")
    );
    expect(byAttr('[data-lf-plugin-add-action="true"]')?.textContent).toContain("下一步：查看日志");
    expect(byAttr('[data-lf-plugin-add-preview="true"]')).not.toBeNull();
    expect(byAttr('[data-lf-plugin-add-form="true"]')).not.toBeNull();
  });

  it("renders the plugin next action from a canonical backend refusal and localizes known actions", async () => {
    mocks.listPlugins.mockResolvedValue([plugin]);
    mocks.inspectPlugin.mockRejectedValue(
      new Error(
        JSON.stringify({
          code: "PLUGIN_NO_MANIFEST",
          message: "no plugin.json in /tmp/empty",
          action: "add a plugin.json, then plugins.add"
        })
      )
    );
    render(toolsPage());
    await screen.findByText("git-tools");
    click('[data-lf-plugin-add="true"]');
    const input = byAttr('[data-lf-plugin-add-input="true"]') as HTMLInputElement;
    fireEvent.change(input, { target: { value: "/tmp/empty" } });
    fireEvent.submit(input.closest("form")!);
    await waitFor(() =>
      expect(byAttr('[data-lf-plugin-add-error="true"]')?.textContent).toContain("no plugin.json in /tmp/empty")
    );
    expect(byAttr('[data-lf-plugin-add-action="true"]')?.textContent).toBe(
      "在目录中添加 plugin.json，然后重新添加。"
    );
  });

  it("shows the next action for a plugin list failure too", async () => {
    mocks.listPlugins.mockRejectedValue(
      new Error(JSON.stringify({ code: "PLUGIN_NOT_FOUND", message: "plugin list failed", action: "plugins.list" }))
    );
    render(toolsPage());
    await waitFor(() => expect(byAttr("[data-lf-plugins-error]")).not.toBeNull());
    expect(byAttr('[data-lf-plugins-error-action="true"]')?.textContent).toBe("刷新插件列表。");
  });

  it("localizes plugin client fallbacks and folds the original English into details", async () => {
    mocks.listPlugins.mockRejectedValue(new Error("the machine answered plugins.list without a list"));
    render(toolsPage());
    await waitFor(() => expect(byAttr("[data-lf-plugins-error]")).not.toBeNull());
    expect(byAttr("[data-lf-plugins-error] span")?.textContent).toContain("机器返回的内容里没有插件列表");
    const raw = byAttr('[data-lf-raw="plugin-load"]');
    expect(raw).not.toBeNull();
    expect(raw?.textContent).toContain("the machine answered plugins.list without a list");
  });

  it("inspects and reads plugin logs inline with loading, error, retry and empty states", async () => {
    mocks.listPlugins.mockResolvedValue([plugin]);
    let resolveInspect: ((value: typeof inspected) => void) | null = null;
    mocks.inspectPlugin.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveInspect = resolve;
        })
    );
    mocks.pluginLogs.mockResolvedValueOnce(["plugin started", "listening on 9000"]);
    render(toolsPage());
    await screen.findByText("git-tools");

    click('[data-lf-plugin-inspect="git-tools"]');
    expect(byAttr('[data-lf-plugin-inspect-loading="git-tools"]')?.textContent).toContain("正在读取插件清单");
    expect(mocks.inspectPlugin).toHaveBeenCalledWith("dev-1", "/opt/git-tools");
    resolveInspect!(inspected);
    await waitFor(() => expect(byAttr('[data-lf-plugin-inspect-result="git-tools"]')).not.toBeNull());
    expect(byAttr('[data-lf-plugin-inspect-result="git-tools"]')?.textContent).toContain("git-tools");
    expect(byAttr('[data-lf-plugin-inspect-result="git-tools"]')?.textContent).toContain("0.4.2");
    expect(byAttr('[data-lf-plugin-inspect="git-tools"]')?.getAttribute("aria-expanded")).toBe("true");

    // Switching to 日志 replaces the panel and calls plugins.logs with the namespace and bound.
    click('[data-lf-plugin-logs="git-tools"]');
    await waitFor(() => expect(byAttr('[data-lf-plugin-logs-lines="git-tools"]')).not.toBeNull());
    expect(mocks.pluginLogs).toHaveBeenCalledWith("dev-1", "git-tools", 100);
    expect(byAttr('[data-lf-plugin-logs-lines="git-tools"]')?.textContent).toContain("listening on 9000");
    click('[data-lf-plugin-logs="git-tools"]');
    expect(byAttr('[data-lf-plugin-detail="git-tools"]')).toBeNull();

    // An inspect failure is inline and retryable; an empty log list says so instead of faking lines.
    mocks.inspectPlugin.mockRejectedValueOnce(new Error("manifest missing"));
    mocks.inspectPlugin.mockResolvedValueOnce(inspected);
    click('[data-lf-plugin-inspect="git-tools"]');
    await waitFor(() =>
      expect(byAttr('[data-lf-plugin-inspect-error="git-tools"]')?.textContent).toContain("manifest missing")
    );
    click('[data-lf-plugin-inspect-retry="git-tools"]');
    await waitFor(() => expect(byAttr('[data-lf-plugin-inspect-result="git-tools"]')).not.toBeNull());

    mocks.pluginLogs.mockResolvedValueOnce([]);
    click('[data-lf-plugin-logs="git-tools"]');
    await waitFor(() => expect(byAttr('[data-lf-plugin-logs-empty="git-tools"]')).not.toBeNull());
    expect(byAttr('[data-lf-plugin-logs-empty="git-tools"]')?.textContent).toContain("插件还没有日志输出");
    click('[data-lf-plugin-detail-close="git-tools"]');
    expect(byAttr('[data-lf-plugin-detail="git-tools"]')).toBeNull();
  });

  it("reads and searches memory, offers real edit/delete controls and keeps the offline notice", async () => {
    mocks.readMemory.mockImplementation(async (_grant: unknown, query: string) =>
      query.trim() === ""
        ? { entries: [memory], ok: true, error: null }
        : { entries: [], ok: true, error: null }
    );
    const first = render(toolsPage());
    await screen.findByText("构建命令");
    expect(byAttr('[data-lf-memory-row="mem-1"]')?.textContent).toContain("构建命令：npm run build");
    expect(byAttr('[data-lf-memory-row="mem-1"]')?.textContent).toContain("project");
    expect(byAttr('[data-lf-memory-date="true"]')?.textContent ?? "").toMatch(/\d{4}-\d{2}-\d{2}/);
    expect(byAttr('[data-lf-memory-note="true"]')?.textContent).toBe(
      "记忆只保存在本机；AI 在任务中可检索已保存的内容。"
    );
    expect(byAttr('[data-lf-memory-edit="mem-1"]')).not.toBeNull();
    expect(byAttr('[data-lf-memory-delete="mem-1"]')).not.toBeNull();
    expect(byAttr('[data-lf-memory-add="true"]')).not.toBeNull();

    const search = byAttr('[data-lf-memory-search="true"]') as HTMLInputElement;
    fireEvent.change(search, { target: { value: "zzz" } });
    fireEvent.submit(search.closest("form")!);
    await screen.findByText("没有匹配的记忆");
    expect(mocks.readMemory).toHaveBeenLastCalledWith(GRANT, "zzz");
    click('[data-lf-memory-clear="true"]');
    await screen.findByText("构建命令");
    expect(mocks.readMemory).toHaveBeenLastCalledWith(GRANT, "");
    first.unmount();

    mocks.readMemory.mockClear();
    mocks.readMemory.mockResolvedValue({ entries: [], ok: true, error: null });
    render(toolsPage({ device: { ...device, online: false }, deviceOnline: false }));
    await screen.findByText("还没有保存的长期记忆");
    expect(byAttr('[data-lf-machine-offline-notice="true"]')?.textContent).toContain(
      "这台机器当前离线；记忆与插件操作可能不可用。"
    );
    expect(mocks.readMemory).toHaveBeenCalledWith(GRANT, "");
  });

  it("edits a memory through memory.update, re-reads the real list and keeps failures inline", async () => {
    mocks.readMemory.mockResolvedValueOnce({ entries: [memory], ok: true, error: null });
    mocks.readMemory.mockResolvedValueOnce({ entries: [editedMemory], ok: true, error: null });
    mocks.readMemory.mockResolvedValueOnce({ entries: [memory], ok: true, error: null });
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string) => {
      if (name === "memory.update") return JSON.stringify({ id: "mem-1", text: "新内容", tags: ["ops", "release"] });
      throw new Error(`unexpected tool ${name}`);
    });
    render(toolsPage());
    await screen.findByText("构建命令");

    click('[data-lf-memory-edit="mem-1"]');
    const form = byAttr('[data-lf-memory-edit-form="mem-1"]');
    expect(form).not.toBeNull();
    const text = byAttr('[data-lf-memory-edit-text="mem-1"]') as HTMLTextAreaElement;
    const tags = byAttr('[data-lf-memory-edit-tags="mem-1"]') as HTMLInputElement;
    expect(text.value).toBe("构建命令\n构建命令：npm run build，产物输出到 dist/。");
    expect(tags.value).toBe("project, build");

    fireEvent.change(text, { target: { value: "新内容" } });
    fireEvent.change(tags, { target: { value: "ops，release, ops" } });
    fireEvent.submit(form!);
    await waitFor(() =>
      expect(mocks.callTool).toHaveBeenCalledWith(GRANT, "memory.update", {
        id: "mem-1",
        text: "新内容",
        tags: ["ops", "release"]
      })
    );
    await waitFor(() => expect(byAttr('[data-lf-memory-row="mem-1"]')?.textContent).toContain("新内容"));
    expect(mocks.readMemory).toHaveBeenLastCalledWith(GRANT, "");
    expect(byAttr('[data-lf-memory-notice="true"]')?.textContent).toBe("已保存记忆。");
    expect(byAttr('[data-lf-memory-edit-form="mem-1"]')).toBeNull();

    // A failed update shows the device's sentence inline and keeps the form for retry.
    mocks.callTool.mockRejectedValueOnce(new Error(JSON.stringify({ code: "memory_locked", message: "记忆库被锁定" })));
    click('[data-lf-memory-edit="mem-1"]');
    const secondText = byAttr('[data-lf-memory-edit-text="mem-1"]') as HTMLTextAreaElement;
    fireEvent.change(secondText, { target: { value: "再来一次" } });
    fireEvent.submit(byAttr('[data-lf-memory-edit-form="mem-1"]')!);
    await waitFor(() =>
      expect(byAttr('[data-lf-memory-row-error="mem-1"]')?.textContent).toContain("记忆库被锁定")
    );
    expect(byAttr('[data-lf-memory-edit-form="mem-1"]')).not.toBeNull();
    expect((byAttr('[data-lf-memory-edit-save="mem-1"]') as HTMLButtonElement).disabled).toBe(false);
  });

  it("deletes a memory only after confirmation, and adds a new note through memory.* tools", async () => {
    mocks.readMemory.mockResolvedValueOnce({ entries: [memory], ok: true, error: null });
    mocks.readMemory.mockResolvedValueOnce({ entries: [], ok: true, error: null });
    mocks.readMemory.mockResolvedValueOnce({ entries: [editedMemory], ok: true, error: null });
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string) => {
      if (name === "memory.delete") return JSON.stringify({ deleted: true, id: "mem-1" });
      if (name === "memory.append") return JSON.stringify({ appended: true, id: "mem-2" });
      throw new Error(`unexpected tool ${name}`);
    });
    render(toolsPage());
    await screen.findByText("构建命令");

    click('[data-lf-memory-delete="mem-1"]');
    expect(byAttr('[data-lf-memory-delete-panel="mem-1"]')?.textContent).toContain("确认删除记忆「构建命令」");
    click('[data-lf-memory-delete-cancel="mem-1"]');
    expect(byAttr('[data-lf-memory-delete-panel="mem-1"]')).toBeNull();
    expect(mocks.callTool).not.toHaveBeenCalled();

    // A delete the machine does not confirm stays inline and does not claim success.
    mocks.callTool.mockRejectedValueOnce(new Error("delete refused"));
    click('[data-lf-memory-delete="mem-1"]');
    click('[data-lf-memory-delete-confirm="mem-1"]');
    await waitFor(() =>
      expect(byAttr('[data-lf-memory-row-error="mem-1"]')?.textContent).toContain("delete refused")
    );
    expect(byAttr('[data-lf-memory-notice="true"]')).toBeNull();

    mocks.callTool.mockImplementationOnce(async () => JSON.stringify({ deleted: true, id: "mem-1" }));
    click('[data-lf-memory-delete-confirm="mem-1"]');
    await waitFor(() => expect(mocks.callTool).toHaveBeenLastCalledWith(GRANT, "memory.delete", { id: "mem-1" }));
    await screen.findByText("还没有保存的长期记忆");
    expect(byAttr('[data-lf-memory-notice="true"]')?.textContent).toBe("已删除记忆。");

    // Add opens the form, sends text + parsed tags, re-reads the list and clears the search.
    click('[data-lf-memory-add="true"]');
    const addForm = byAttr('[data-lf-memory-add-form="true"]');
    expect(addForm).not.toBeNull();
    fireEvent.change(byAttr('[data-lf-memory-add-text="true"]') as HTMLTextAreaElement, {
      target: { value: "  发布前先跑门禁  " }
    });
    fireEvent.change(byAttr('[data-lf-memory-add-tags="true"]') as HTMLInputElement, {
      target: { value: "release, ops" }
    });
    fireEvent.submit(addForm!);
    await waitFor(() =>
      expect(mocks.callTool).toHaveBeenLastCalledWith(GRANT, "memory.append", {
        text: "发布前先跑门禁",
        tags: ["release", "ops"]
      })
    );
    await screen.findByText("新内容");
    expect(byAttr('[data-lf-memory-add-form="true"]')).toBeNull();
    expect(byAttr('[data-lf-memory-notice="true"]')?.textContent).toBe("已添加记忆。");
  });

  it("shows a memory read failure with retry and an empty state", async () => {
    mocks.readMemory.mockResolvedValueOnce({ entries: [], ok: false, error: "store locked" });
    mocks.readMemory.mockResolvedValueOnce({ entries: [], ok: true, error: null });
    render(toolsPage());
    await waitFor(() => expect(byAttr('[data-lf-memory-error="true"]')?.textContent).toContain("store locked"));
    expect(byAttr('[data-lf-memory-retry="true"]')).not.toBeNull();
    click('[data-lf-memory-retry="true"]');
    await screen.findByText("还没有保存的长期记忆");
  });

  it("translates the page's own fixed memory failure sentences and keeps device messages verbatim", async () => {
    mocks.readMemory.mockResolvedValueOnce({
      entries: [],
      ok: false,
      error: "the machine answered with text, not a list"
    });
    render(toolsPage());
    await waitFor(() =>
      expect(byAttr('[data-lf-memory-error="true"] span')?.textContent).toContain("机器返回的是文本，不是记忆列表")
    );
    expect(byAttr('[data-lf-memory-error="true"] span')?.textContent).not.toContain("the machine answered with text");
    const raw = byAttr('[data-lf-raw="memory-load"]');
    expect(raw).not.toBeNull();
    expect(raw?.textContent).toContain("the machine answered with text, not a list");
    cleanup();

    mocks.readMemory.mockResolvedValueOnce({ entries: [memory], ok: true, error: null });
    mocks.callTool.mockRejectedValueOnce(new Error("the machine refused the read"));
    render(toolsPage());
    await screen.findByText("构建命令");
    click('[data-lf-memory-delete="mem-1"]');
    click('[data-lf-memory-delete-confirm="mem-1"]');
    await waitFor(() =>
      expect(byAttr('[data-lf-memory-row-error="mem-1"]')?.textContent).toContain("机器拒绝了这次读取")
    );
    expect(byAttr('[data-lf-memory-row-error="mem-1"]')?.textContent).not.toContain("the machine refused the read");
  });

  it("adds the 回工作台 hint card and removes the duplicate body back button", async () => {
    const onBack = vi.fn();
    render(toolsPage({ onBack }));
    await screen.findByText("browser.open");
    expect(byAttr('[data-lf-machine-back-hint="true"]')?.textContent).toContain("要执行命令或查看文件？");
    expect(byAttr('[data-lf-machine-back-hint="true"]')?.textContent).toContain("本机工具");
    expect(byAttr('[data-lf-machine-tools="true"]')?.textContent).not.toContain("返回 AI 工作台");
    click('[data-lf-machine-back-hint-back="true"]');
    expect(onBack).toHaveBeenCalledTimes(1);
  });

  it("renders English chrome for the tools page", async () => {
    resetLocaleForTest("en");
    render(toolsPage({ onBack: vi.fn() }));
    await screen.findByText("browser.open");
    expect(byAttr('[data-lf-tools-subtitle="true"]')?.textContent).toBe(
      "Tools this machine offers to AI clients; core ships 49 by default, full adds 19 management tools, 68 advertised."
    );
    expect(byAttr('[data-lf-memory-note="true"]')?.textContent).toContain("Memory is stored only on this machine");
    expect(byAttr('[data-lf-machine-back-hint="true"]')?.textContent).toContain("Need to run a command or look at files?");
    expect(byAttr('[data-lf-machine-tools="true"]')?.textContent).not.toContain("长期记忆");
    expect(byAttr('[data-lf-memory-add="true"]')?.textContent).toBe("+ New");
  });
});

// ── 本机 · 机器 ──────────────────────────────────────────────────────────────────────────────

describe("DMachineSystemPage", () => {
  function mockSystemTool() {
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string, args?: Record<string, unknown>) => {
      if (name === "system.process_list") return JSON.stringify(processes);
      if (name === "system.process_kill") return JSON.stringify({ killed: [args?.pid], failed: [] });
      if (name === "host.restart") return JSON.stringify({ restarting: true });
      throw new Error(`unexpected tool ${name}`);
    });
  }

  it("shows reading placeholders before the panel answers and never flashes a guessed state", async () => {
    mockSystemTool();
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const base = makeServer();
    const slowFetch: FetchLike = async (url, init) => {
      if (url === "/api/panel") await gate;
      return base.fetchFn(url, init);
    };
    const view = render(systemPage({ fetchFn: slowFetch }));
    await screen.findByText("chrome.exe");
    // The panel read is still in flight: nothing may claim running, checked or up to date.
    expect(byAttr('[data-lf-system-stat-value="service"]')?.textContent).toContain("读取中…");
    expect(byAttr('[data-lf-system-stat-value="service"]')?.textContent).not.toContain("运行中");
    expect(byAttr('[data-lf-system-stat-note="service"]')?.textContent).toBe("正在读取本机状态…");
    expect(byAttr('[data-lf-system-stat-value="update"]')?.textContent).toBe("读取中…");
    expect(byAttr('[data-lf-system-stat="update"]')?.textContent).not.toContain("已是最新");
    expect(byAttr('[data-lf-system-stat="update"]')?.textContent).not.toContain("尚未检查");
    expect(byAttr('[data-lf-app-card="true"]')?.textContent).not.toContain("已是最新");
    expect(byAttr('[data-lf-app-update-hint="true"]')?.textContent).toContain("设置 → 更新");
    expect(byAttr('[data-lf-network-state="mcp"]')?.textContent).toBe("读取中…");
    expect(byAttr('[data-lf-network-mcp-url="true"]')?.textContent).toBe("读取中…");
    expect(byAttr('[data-lf-recent-card="true"]')?.textContent).not.toContain("还没有本机操作记录");
    release();
    await waitFor(() => expect(byAttr('[data-lf-system-stat-value="service"]')?.textContent).toContain("运行中"));
    await waitFor(() => expect(byAttr('[data-lf-system-stat-value="update"]')?.textContent).toBe("尚未检查"));
    expect(byAttr('[data-lf-system-update-kind="never"]')).not.toBeNull();
    expect(byAttr('[data-lf-app-card="true"]')?.textContent).not.toContain("已是最新");
    view.unmount();
  });

  it("renders the four real status cards, versions, processes, network and recent operations", async () => {
    mockSystemTool();
    const now = Date.now();
    const events = [
      { ...checkEvent(now - 120_000), outcome: "checked" },
      // Real audit shape: the row's own `scope` is the audience (`local`); the pause scope is in
      // the payload and a task pause carries `task_id`; approval rows spell the decision `allow_once`.
      { event: "operator.paused", ts_ms: now - 300_000, scope: "local", by: "operator", paused: true, operator_paused: true },
      { event: "approval.decided", ts_ms: now - 280_000, tool: "terminal.write", decision: "allow_once", state: "allowed_once" },
      { id: 7, event: "begin", ts_ms: now - 350_000, tool: "runs.exec", args: "npm run build", holder_kind: "panel" },
      // The end row carries no identity here; its paired begin row names the operator.
      { id: 7, event: "end", ts_ms: now - 349_000, tool: "runs.exec", ok: true, outcome: "exit 0" },
      { event: "custom.unknown", ts_ms: now - 10_000, detail: "not mapped" }
    ];
    const state = panelBody().state as Record<string, unknown>;
    state.update = {
      phase: "idle",
      to: null,
      outcome: null,
      lastResultAtMs: null,
      lastCheck: { atMs: now - 120_000, trigger: "schedule" }
    };
    const panel = panelBody({ events, updateEvents: [checkEvent(now - 120_000)], state });
    const { server } = renderSystem({ panel: () => panel });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-fact="hostname"]')).not.toBeNull());
    await waitFor(() => expect(byAttr('[data-lf-system-update-kind="up-to-date"]')).not.toBeNull());

    // Four status cards, all from real reads.
    const service = byAttr('[data-lf-system-stat="service"]')?.textContent ?? "";
    expect(service).toContain("运行中");
    expect(service).toContain("Summrise v2.2.7");
    expect(service).toContain("已运行 3 小时 12 分");
    expect(service).toContain("群组内直连");
    const updateStat = byAttr('[data-lf-system-stat="update"]')?.textContent ?? "";
    expect(updateStat).toContain("已是最新");
    expect(updateStat).toContain("当前版本 v2.2.7");
    expect(updateStat).toContain("已检查");
    const host = byAttr('[data-lf-system-stat="host"]')?.textContent ?? "";
    expect(host).toContain("Windows 11");
    expect(host).toContain("6 核 · 16 GB 内存");
    expect(host).toContain("DEV-1");
    const group = byAttr('[data-lf-system-stat="group"]')?.textContent ?? "";
    expect(group).toContain("已连接 home");
    expect(group).toContain("2 / 2 台机器在线 · 直连");

    // Versions card: version + page snapshot only; update/restart actions live on the Update tab.
    expect(byAttr('[data-lf-app-version="true"]')?.textContent).toBe("2.2.7");
    expect(byAttr('[data-lf-app-snapshot="true"]')?.textContent).toBe("2.2.7");
    expect(byAttr('[data-lf-app-update-hint="true"]')?.textContent).toContain("设置 → 更新");
    expect(byAttr('[data-lf-update-check="true"]')).toBeNull();
    expect(byAttr('[data-lf-machine-restart="true"]')).toBeNull();
    // No duplicate CTAs: one 查看群组, no body 返回 AI 工作台, no related-links card.
    expect(document.querySelectorAll('[data-lf-system-group="true"]')).toHaveLength(1);
    expect(byAttr('[data-lf-machine-system="true"]')?.textContent).not.toContain("返回 AI 工作台");
    expect(byAttr(".d-machine-link-list")).toBeNull();

    // Machine facts, including the data directory and the page address.
    const fact = (key: string) => byAttr(`[data-lf-fact-value="${key}"]`)?.textContent ?? "";
    expect(fact("hostname")).toBe("DEV-1");
    expect(fact("system")).toBe("Windows 11 · 10.0.26100");
    expect(fact("arch")).toBe("x86_64");
    expect(fact("cpu")).toBe("6 核");
    expect(fact("memory")).toBe("16 GB · 可用 8 GB");
    expect(fact("dataDir")).toBe("C:\\ProgramData\\Summrise\\data");
    expect(fact("disks")).toBe("C: · 48 GB / 128 GB");
    expect(fact("helper")).toBe("已注册 · PID 4760");
    expect(fact("restart")).toContain("2026-12-21");
    expect(fact("restart")).toContain("v2.2.7");
    expect(fact("pageOrigin")).toBe(window.location.origin);

    // Processes: protected rows have no kill action; Summrise service rows name themselves.
    expect(byAttr('[data-lf-process-protected="4812"]')).not.toBeNull();
    expect(byAttr('[data-lf-process-kill="4812"]')).toBeNull();
    expect(byAttr('[data-lf-process-protected="0"]')).not.toBeNull();
    expect(byAttr('[data-lf-process-row="9312"]')?.textContent).toContain("612 MB");
    expect(byAttr('[data-lf-process-sub="4812"]')?.textContent).toBe("Summrise device service");

    // Network card: real origin + MCP endpoint, group online count, measured local read time only.
    expect(byAttr('[data-lf-network-page-url="true"]')?.textContent).toBe(`${window.location.origin}/`);
    expect(byAttr('[data-lf-network-mcp-url="true"]')?.textContent).toBe("http://127.0.0.1:7738/mcp");
    expect(byAttr('[data-lf-network-group-name="true"]')?.textContent).toBe("home");
    expect(byAttr('[data-lf-network-group-meta="true"]')?.textContent).toBe("2 / 2 台机器在线");
    expect(byAttr('[data-lf-network-footnote="true"]')?.textContent ?? "").toMatch(/本机状态读取 \d+ ms/);
    const foot = byAttr('[data-lf-network-footnote="true"]')?.textContent ?? "";
    expect(foot).toContain("群组延迟未报告");
    expect(foot).not.toMatch(/群组[^。]*\d+\s*ms/);

    // Recent operations: newest mapped rows first, unknown rows skipped, no txn rows.
    const ops = [...document.querySelectorAll("[data-lf-recent-op]")].map((node) => node.getAttribute("data-lf-recent-op"));
    expect(ops).toEqual(["update-check", "approval-decided", "operator-paused", "operator-tool"]);
    expect(document.querySelectorAll("[data-lf-recent-op]")).toHaveLength(4);
    const recent = byAttr('[data-lf-recent-card="true"]')?.textContent ?? "";
    expect(recent).toContain("你允许了一次 terminal.write");
    expect(recent).toContain("历史审批 · 非当前页面");
    expect(recent).toContain("当前版本页面没有审批入口；这里的审批记录来自更早版本或旧式查看器。");
    expect(recent).toContain("你暂停了全部 AI 操作");
    expect(recent).toContain("本机命令完成：npm run build");
    expect(recent).toContain("检查了更新（当前版本 v2.2.7）");
    expect(recent).not.toContain("not mapped");
    expect(recent).not.toContain("txn");
    expect(byAttr('[data-lf-recent-time]')?.textContent ?? "").toMatch(/^\d{2}:\d{2}$/);

    // Kill: inline confirm, call, refreshed list and a factual notice.
    click('[data-lf-process-kill="9312"]');
    expect(byAttr('[data-lf-process-confirm="9312"]')?.textContent).toContain("chrome.exe (PID 9312)");
    click('[data-lf-process-confirm-button="9312"]');
    await waitFor(() =>
      expect(byAttr('[data-lf-process-notice="true"]')?.textContent).toContain("已结束 chrome.exe (PID 9312)")
    );
    expect(mocks.callTool).toHaveBeenCalledWith(GRANT, "system.process_kill", { pid: 9312 });

    expect(server.getCalls("/api/panel")).toBeGreaterThanOrEqual(1);
  });

  it("shows real in-flight and result update states without duplicate controls in Advanced", async () => {
    mockSystemTool();
    const now = Date.now();
    const stagedState = panelBody().state as Record<string, unknown>;
    stagedState.update = {
      phase: "staged",
      to: "2.2.8",
      outcome: null,
      lastResultAtMs: null,
      lastCheck: { atMs: now - 10_000, trigger: "schedule" }
    };
    const staged = renderSystem({ panel: () => panelBody({ state: stagedState }) });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-system-update-kind="updating"]')).not.toBeNull());
    expect(byAttr('[data-lf-system-stat-value="update"]')?.textContent).toBe("更新中 → v2.2.8");
    expect(byAttr('[data-lf-update-check="true"]')).toBeNull();
    expect(byAttr('[data-lf-machine-restart="true"]')).toBeNull();
    expect(staged.server.calls.filter((call) => call.url === "/api/panel/update")).toHaveLength(0);
    staged.view.unmount();

    const states: [string, string][] = [
      ["rolled_back", "已回滚"],
      ["refused", "更新被拒绝"]
    ];
    for (const [outcome, short] of states) {
      const state = panelBody().state as Record<string, unknown>;
      state.update = {
        phase: "idle",
        to: "2.2.8",
        outcome,
        lastResultAtMs: now - 30_000,
        lastCheck: { atMs: now - 60_000, trigger: "schedule" }
      };
      const events = [
        checkEvent(now - 60_000),
        {
          event: "update.refused",
          ts_ms: now - 30_000,
          from: "2.2.7",
          to: "2.2.8",
          outcome,
          reason_kind: "unspecified"
        }
      ];
      const rendered = renderSystem({ panel: () => panelBody({ state, events, updateEvents: events }) });
      await screen.findByText("chrome.exe");
      await waitFor(() => expect(byAttr('[data-lf-system-update-kind="up-to-date"]')).toBeNull());
      expect(byAttr('[data-lf-system-stat-value="update"]')?.textContent).toBe(short);
      expect(byAttr('[data-lf-system-stat-note="update"]')?.textContent).toContain("当前版本 v2.2.7");
      expect(byAttr('[data-lf-system-stat-value="update"]')?.textContent).not.toContain("已是最新");
      expect(byAttr('[data-lf-update-detail="true"]')).toBeNull();
      rendered.view.unmount();
    }
  });

  it("never claims 已是最新 from an unknown or differing target state", async () => {
    mockSystemTool();
    const now = Date.now();
    // No state.update and no check record: unknown, not 已是最新.
    const bareState = panelBody().state as Record<string, unknown>;
    delete bareState.update;
    const unknown = renderSystem({ panel: () => panelBody({ state: bareState }) });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-system-update-kind="unknown"]')).not.toBeNull());
    expect(byAttr('[data-lf-system-stat-value="update"]')?.textContent).toBe("未知");
    expect(byAttr('[data-lf-system-stat="update"]')?.textContent).not.toContain("已是最新");
    unknown.view.unmount();

    // A check record without a state.update document cannot prove idle: 已检查, still not 已是最新.
    const stateLost = renderSystem({
      panel: () => panelBody({ state: bareState, events: [checkEvent(now - 60_000)], updateEvents: [checkEvent(now - 60_000)] })
    });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-system-update-kind="checked"]')).not.toBeNull());
    expect(byAttr('[data-lf-system-stat="update"]')?.textContent).not.toContain("已是最新");
    stateLost.view.unmount();

    // A reported target that differs from the running version: 已检查, not 已是最新.
    const targetState = panelBody().state as Record<string, unknown>;
    targetState.update = {
      phase: "idle",
      to: "2.2.8",
      outcome: null,
      lastResultAtMs: null,
      lastCheck: { atMs: now - 60_000, trigger: "schedule" }
    };
    const target = renderSystem({
      panel: () => panelBody({ state: targetState, events: [checkEvent(now - 60_000)], updateEvents: [checkEvent(now - 60_000)] })
    });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-system-update-kind="checked"]')).not.toBeNull());
    expect(byAttr('[data-lf-system-stat-value="update"]')?.textContent).toBe("已检查");
    expect(byAttr('[data-lf-system-stat="update"]')?.textContent).not.toContain("已是最新");
    target.view.unmount();
  });

  it("shows honest empty, partial and unreadable recent-operation states", async () => {
    mockSystemTool();
    const empty = renderSystem({ panel: () => panelBody() });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-recent-empty="true"]')).not.toBeNull());
    expect(byAttr('[data-lf-recent-empty="true"]')?.textContent).toContain("还没有本机操作记录");
    empty.view.unmount();

    const unknownOnly = renderSystem({
      panel: () => panelBody({ events: [{ event: "custom.unknown", ts_ms: Date.now() - 1_000 }] })
    });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-recent-empty="true"]')).not.toBeNull());
    expect(byAttr('[data-lf-recent-card="true"]')?.textContent).not.toContain("custom.unknown");
    unknownOnly.view.unmount();

    const unreadable = renderSystem({ panel: () => panelBody({ events: null, updateEvents: null }) });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-recent-unreadable="true"]')).not.toBeNull());
    expect(byAttr('[data-lf-recent-empty="true"]')).toBeNull();
    unreadable.view.unmount();

    const partial = renderSystem({
      panel: () => panelBody({ events: null, updateEvents: [checkEvent(Date.now() - 60_000)] })
    });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-recent-partial="true"]')).not.toBeNull());
    expect(byAttr('[data-lf-recent-op="update-check"]')).not.toBeNull();
    partial.view.unmount();
  });

  it("opens a bounded, read-only log dialog with focus, Tab trap, Esc and return focus", async () => {
    mockSystemTool();
    const now = Date.now();
    const events: Record<string, unknown>[] = [
      { event: "custom.unknown", ts_ms: now - 1_000, detail: "raw row" },
      { id: 3, event: "begin", ts_ms: now - 2_000, tool: "txn.begin", decision: "allow" },
      { event: "operator.resumed", ts_ms: now - 3_000, scope: "all" }
    ];
    events.push({ event: "operator.paused", ts_ms: now - 10_000, scope: "local", by: "operator", paused: true, task_id: "task-9" });
    for (let index = 1; index < 24; index += 1) {
      events.push({ event: "operator.paused", ts_ms: now - 10_000 - index * 1_000, scope: "local", by: "operator", paused: true, operator_paused: true });
    }
    const server = makeServer({ panel: () => panelBody({ events }) });
    render(systemPage({ fetchFn: server.fetchFn }));
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-recent-logs="true"]')).not.toBeNull());

    const trigger = byAttr('[data-lf-recent-logs="true"]') as HTMLButtonElement;
    fireEvent.click(trigger);
    await waitFor(() => expect(byAttr('[data-lf-log-dialog="true"]')).not.toBeNull());
    // Bounded to at most 20 rows, newest first, unknown rows raw, txn rows omitted.
    const rows = document.querySelectorAll("[data-lf-log-row]");
    expect(rows.length).toBeLessThanOrEqual(20);
    expect(rows.length).toBe(20);
    expect(rows[0].getAttribute("data-lf-log-row")).toBe("custom.unknown");
    expect(byAttr('[data-lf-log-dialog="true"]')?.textContent).toContain("raw row");
    expect(byAttr('[data-lf-log-dialog="true"]')?.textContent).not.toContain("txn");
    expect(byAttr('[data-lf-log-row="operator.resumed"]')).not.toBeNull();
    const dialogText = byAttr('[data-lf-log-dialog="true"]')?.textContent ?? "";
    expect(dialogText).toContain("你暂停了 AI 任务");
    expect(dialogText).toContain("本机页面 · 任务");
    expect(dialogText).toContain("你暂停了全部 AI 操作");
    // Focus lands on the close button; Shift+Tab wraps to the last control and Tab back to the first.
    const close = byAttr('[data-lf-log-close="true"]') as HTMLButtonElement;
    await waitFor(() => expect(document.activeElement).toBe(close));
    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(byAttr('[data-lf-log-close-foot="true"]'));
    fireEvent.keyDown(document, { key: "Tab" });
    expect(document.activeElement).toBe(close);

    // Refresh re-reads /api/panel.
    const before = server.getCalls("/api/panel");
    click('[data-lf-log-refresh="true"]');
    await waitFor(() => expect(server.getCalls("/api/panel")).toBeGreaterThan(before));

    // Escape closes and returns focus to the trigger.
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(byAttr('[data-lf-log-dialog="true"]')).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(trigger));

    // The close button also closes and returns focus.
    fireEvent.click(trigger);
    await waitFor(() => expect(byAttr('[data-lf-log-dialog="true"]')).not.toBeNull());
    click('[data-lf-log-close="true"]');
    await waitFor(() => expect(byAttr('[data-lf-log-dialog="true"]')).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(trigger));
  });

  it("shows the network card honestly: not joined, group unreachable, test re-read, panel failure", async () => {
    mockSystemTool();
    // Not joined: no group row, no group API read, honest local-mode copy.
    const local = renderSystem({}, { joined: false, groupName: null, onGroup: undefined });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-network-row="mcp"]')).not.toBeNull());
    await waitFor(() => expect(byAttr('[data-lf-recent-empty="true"]')).not.toBeNull());
    expect(byAttr('[data-lf-network-row="group"]')).toBeNull();
    expect(byAttr('[data-lf-system-stat="group"]')?.textContent).toContain("未加入");
    expect(byAttr('[data-lf-system-stat="group"]')?.textContent).toContain("本机模式");
    expect(byAttr('[data-lf-system-group="true"]')).toBeNull();
    expect(local.server.calls.filter((call) => call.url.startsWith("/api/group/"))).toHaveLength(0);
    local.view.unmount();

    // Joined and reachable: 测试 re-reads panel + fleet and shows the measured local read.
    let fleetCalls = 0;
    const joined = makeServer({
      groupFleet: () => {
        fleetCalls += 1;
        return groupFleetBody(fleetCalls === 1);
      }
    });
    const joinedView = render(systemPage({ fetchFn: joined.fetchFn }));
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-network-group-meta="true"]')?.textContent).toBe("2 / 2 台机器在线"));
    expect(byAttr('[data-lf-network-footnote="true"]')?.textContent ?? "").toContain("最近一次读取");
    const panelBefore = joined.getCalls("/api/panel");
    click('[data-lf-network-test="true"]');
    await waitFor(() => expect(byAttr('[data-lf-network-footnote="true"]')?.textContent ?? "").toContain("最近一次测试"));
    await waitFor(() => expect(byAttr('[data-lf-network-group-meta="true"]')?.textContent).toBe("1 / 2 台机器在线"));
    expect(joined.getCalls("/api/panel")).toBe(panelBefore + 1);
    expect(fleetCalls).toBe(2);
    const foot = byAttr('[data-lf-network-footnote="true"]')?.textContent ?? "";
    expect(foot).toMatch(/本机状态读取 \d+ ms（实测请求耗时）/);
    expect(foot).toContain("群组直连 1 / 2 在线");
    expect(foot).toContain("群组延迟未报告");
    expect(foot).not.toMatch(/群组[^。]*\d+\s*ms/);
    joinedView.unmount();

    // Group host unreachable: amber state with retry, no invented online count.
    const unreachable = renderSystem({
      groupStatus: () => ({ joined: true, reachable: false, group: { id: "grp-1", name: "home" }, members: [] })
    });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-network-state="group"]')?.textContent).toBe("不可达"));
    expect(byAttr('[data-lf-system-stat="group"]')?.textContent).toContain("群组不可达");
    expect(byAttr('[data-lf-group-retry="true"]')).not.toBeNull();
    expect(byAttr('[data-lf-network-footnote="true"]')?.textContent ?? "").toContain("群组状态不可达");
    unreachable.view.unmount();

    // Panel read failure: explicit error with retry, no fake facts, recovery on retry.
    let failPanel = true;
    const flaky = makeServer({
      panel: () => (failPanel ? { nope: true } : panelBody())
    });
    // 503 is the honest transport failure branch; `{nope:true}` parses with no fields.
    const failedFetch: FetchLike = async (url, init) => {
      if (url === "/api/panel" && failPanel) return new Response("down", { status: 503 });
      return flaky.fetchFn(url, init);
    };
    const failedView = render(systemPage({ fetchFn: failedFetch }));
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-panel-error="true"]')).not.toBeNull());
    expect(byAttr('[data-lf-panel-error="true"]')?.textContent).toContain("HTTP 503");
    expect(byAttr('[data-lf-system-stat="service"]')?.textContent).toContain("本机状态读取失败");
    expect(byAttr('[data-lf-network-state="mcp"]')?.textContent).toBe("读取失败");
    expect(byAttr('[data-lf-network-footnote="true"]')?.textContent ?? "").toContain("群组延迟未报告");
    expect(byAttr('[data-lf-app-card="true"]')?.textContent).not.toContain("已是最新");
    failPanel = false;
    click('[data-lf-panel-retry="true"]');
    await waitFor(() => expect(byAttr('[data-lf-panel-error="true"]')).toBeNull());
    await waitFor(() =>
      expect(byAttr('[data-lf-network-mcp-url="true"]')?.textContent).toBe("http://127.0.0.1:7738/mcp")
    );
    failedView.unmount();
  });

  it("shows missing facts as 未知 and the page snapshot difference without inventing values", async () => {
    mockSystemTool();
    mocks.readHostFacts.mockResolvedValue({
      os: { name: "Ubuntu", release: "24.04", version: "24.04.1 LTS", arch: "x86_64" },
      machine: "DEV-1",
      cpu: { cores: 6 },
      memory: { total_bytes: 16 * 1024 ** 3 },
      restarts: []
    });
    const { view } = renderSystem({ panel: () => panelBody({ data_dir: null }) }, { snapshotVersion: "2.2.6" });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-fact="hostname"]')).not.toBeNull());
    expect(byAttr('[data-lf-system-stat="host"]')?.textContent).toContain("Ubuntu 24.04");
    expect(byAttr('[data-lf-system-stat="host"]')?.textContent).not.toContain("Windows");
    expect(byAttr('[data-lf-fact-value="dataDir"]')?.textContent).toBe("未知");
    expect(byAttr('[data-lf-fact-value="disks"]')?.textContent).toBe("未知");
    expect(byAttr('[data-lf-fact-value="helper"]')?.textContent).toBe("未知");
    expect(byAttr('[data-lf-fact-value="restart"]')?.textContent).toBe("未知");
    expect(byAttr('[data-lf-fact-value="memory"]')?.textContent).toBe("16 GB · 可用 未知");
    expect(byAttr('[data-lf-app-snapshot="true"]')?.textContent).toBe("2.2.6");
    view.unmount();
  });

  it("renders the offline state without listing processes or claiming updates", async () => {
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string) => {
      throw new Error(`unexpected tool ${name}`);
    });
    const offlineServer = makeServer({
      panel: () => {
        throw new Error("offline");
      }
    });
    const offlineFetch: FetchLike = async (url, init) => {
      if (url === "/api/panel") return new Response("down", { status: 503 });
      return offlineServer.fetchFn(url, init);
    };
    renderSystem(
      {},
      {
        fetchFn: offlineFetch,
        device: { ...device, online: false },
        deviceOnline: false,
        version: null,
        snapshotVersion: null,
        joined: false,
        groupName: null,
        onGroup: undefined
      }
    );
    await waitFor(() => expect(byAttr('[data-lf-fact="hostname"]')).not.toBeNull());
    expect(mocks.callTool).not.toHaveBeenCalled();
    expect(offlineServer.calls.filter((call) => call.url.startsWith("/api/group/"))).toHaveLength(0);
    expect(byAttr('[data-lf-system-stat="service"]')?.textContent).toContain("离线");
    expect(byAttr('[data-lf-system-stat="update"]')?.textContent).toContain("未知");
    expect(byAttr('[data-lf-system-stat="group"]')?.textContent).toContain("未加入");
    expect(byAttr('[data-lf-processes-offline="true"]')?.textContent).toContain("这台机器当前离线");
    expect(byAttr('[data-lf-machine-restart="true"]')).toBeNull();
    expect(byAttr('[data-lf-update-check="true"]')).toBeNull();
    expect(byAttr('[data-lf-app-update-hint="true"]')?.textContent).toContain("设置 → 更新");
    expect(byAttr('[data-lf-panel-error="true"]')).not.toBeNull();
  });

  it("shows a process-list failure with retry, and a protected-process title", async () => {
    let fail = true;
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string) => {
      if (name === "system.process_list") {
        if (fail) {
          fail = false;
          throw new Error("process list unavailable");
        }
        return JSON.stringify([{ pid: 77, name: "summrise-launch.exe", memory_kb: 22 * 1024 }]);
      }
      throw new Error(`unexpected tool ${name}`);
    });
    renderSystem();
    await waitFor(() =>
      expect(byAttr('[data-lf-processes-error="true"]')?.textContent).toContain("process list unavailable")
    );
    click('[data-lf-processes-retry="true"]');
    await screen.findByText("summrise-launch.exe");
    expect(byAttr('[data-lf-process-protected="77"]')?.getAttribute("title")).toContain("Summrise 服务进程受保护");
    expect(byAttr('[data-lf-process-sub="77"]')?.textContent).toBe("Launcher / supervisor");
  });

  it("keeps old process rows after a failed refresh and marks them stale with their read time", async () => {
    let lists = 0;
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string) => {
      if (name === "system.process_list") {
        lists += 1;
        if (lists === 1) return JSON.stringify([{ pid: 77, name: "old.exe", memory_kb: 1024 }]);
        throw new Error("process list unavailable");
      }
      throw new Error(`unexpected tool ${name}`);
    });
    renderSystem();
    await screen.findByText("old.exe");
    expect(byAttr('[data-lf-processes-stale="true"]')).toBeNull();

    click('[data-lf-processes-refresh="true"]');
    await waitFor(() => expect(byAttr('[data-lf-processes-stale="true"]')).not.toBeNull());
    const stale = byAttr('[data-lf-processes-stale="true"]')?.textContent ?? "";
    expect(stale).toContain("正在显示上次成功读取的进程");
    expect(stale).toContain("本次刷新失败");
    expect(stale).toMatch(/\d{2}:\d{2}/);
    expect(screen.getByText("old.exe")).toBeInTheDocument();
    expect(byAttr('[data-lf-processes-error="true"]')).not.toBeNull();
  });

  it("keeps the last machine facts and marks them stale after a failed refresh", async () => {
    mocks.readHostFacts.mockResolvedValueOnce(hostFacts);
    mocks.readHostFacts.mockRejectedValueOnce(new Error("host facts unavailable"));
    renderSystem();
    await waitFor(() => expect(byAttr('[data-lf-fact="hostname"]')).not.toBeNull());

    click('[data-lf-facts-refresh="true"]');
    await waitFor(() => expect(byAttr('[data-lf-facts-stale="true"]')).not.toBeNull());
    const stale = byAttr('[data-lf-facts-stale="true"]')?.textContent ?? "";
    expect(stale).toContain("正在显示上次成功读取的机器事实");
    expect(stale).toContain("本次刷新失败");
    expect(stale).toMatch(/\d{2}:\d{2}/);
    expect(byAttr('[data-lf-facts-error="true"]')).not.toBeNull();
    expect(byAttr('[data-lf-fact="hostname"]')).not.toBeNull();
  });

  it("renders English chrome for the Machine page", async () => {
    resetLocaleForTest("en");
    mockSystemTool();
    const now = Date.now();
    const state = panelBody().state as Record<string, unknown>;
    state.update = {
      phase: "idle",
      to: null,
      outcome: null,
      lastResultAtMs: null,
      lastCheck: { atMs: now - 60_000, trigger: "schedule" }
    };
    const events = [checkEvent(now - 60_000), { event: "operator.paused", ts_ms: now - 30_000, scope: "all" }];
    renderSystem({ panel: () => panelBody({ state, events, updateEvents: [checkEvent(now - 60_000)] }) });
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-system-update-kind="up-to-date"]')).not.toBeNull());
    const text = byAttr('[data-lf-machine-system="true"]')?.textContent ?? "";
    expect(text).toContain("Service status");
    expect(text).toContain("Up to date");
    expect(text).toContain("Versions");
    expect(text).toContain("Settings → Update");
    expect(text).toContain("Network & reachability");
    expect(text).toContain("Recent operations");
    expect(text).toContain("You paused all AI operations");
    expect(text).toContain("View local log →");
    expect(text).not.toContain("服务状态");
    expect(text).not.toContain("应用与更新");
    expect(text).not.toContain("最近操作");
  });
});
