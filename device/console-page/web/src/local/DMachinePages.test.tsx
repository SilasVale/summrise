import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Device, HostFacts } from "../api";
import type { Grant } from "../terminal";
import type { ToolCatalogueState } from "../useToolCatalogue";
import { DMachineSystemPage, DMachineToolsPage } from "./DMachinePages";

const mocks = vi.hoisted(() => ({
  callTool: vi.fn(),
  listPlugins: vi.fn(),
  addPlugin: vi.fn(),
  removePlugin: vi.fn(),
  restartPlugin: vi.fn(),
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
    restartPlugin: mocks.restartPlugin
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

beforeEach(() => {
  vi.clearAllMocks();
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

describe("remote machine notice", () => {
  it("renders one read-only notice on both pages and calls no API", () => {
    const onBack = vi.fn();
    const onAccess = vi.fn();
    const view = render(
      <DMachineToolsPage
        device={device}
        grant={GRANT}
        remote
        onBack={onBack}
        onAccess={onAccess}
      />
    );
    expect(byAttr('[data-lf-machine-remote-notice="true"]')).not.toBeNull();
    expect(byAttr('[data-lf-machine-tools="true"]')).toBeNull();
    expect(document.body.textContent).toContain("远端机器");
    click('[data-lf-machine-remote-back="true"]');
    click('[data-lf-machine-remote-access="true"]');
    expect(onBack).toHaveBeenCalledTimes(1);
    expect(onAccess).toHaveBeenCalledTimes(1);
    expect(mocks.listPlugins).not.toHaveBeenCalled();
    expect(mocks.readMemory).not.toHaveBeenCalled();
    expect(mocks.callTool).not.toHaveBeenCalled();
    expect(mocks.readHostFacts).not.toHaveBeenCalled();

    view.rerender(
      <DMachineSystemPage
        device={device}
        grant={GRANT}
        remote
        version="2.2.7"
        snapshotVersion={null}
        joined={false}
        groupName={null}
        onBack={onBack}
        onAccess={onAccess}
      />
    );
    expect(byAttr('[data-lf-machine-remote-notice="true"]')).not.toBeNull();
    expect(byAttr('[data-lf-machine-system="true"]')).toBeNull();
    expect(mocks.listPlugins).not.toHaveBeenCalled();
    expect(mocks.readMemory).not.toHaveBeenCalled();
    expect(mocks.readHostFacts).not.toHaveBeenCalled();
    expect(mocks.callTool).not.toHaveBeenCalled();
  });
});

describe("DMachineToolsPage", () => {
  it("groups by capability, defaults browser and files open, and searches across groups with restore", async () => {
    render(toolsPage());
    await screen.findByText("browser.open");

    // browser and files are open by default; terminal and unknown groups are closed.
    expect(byAttr('[data-lf-tool-row="files.list"]')).not.toBeNull();
    expect(byAttr('[data-lf-tool-row="terminal.write"]')).toBeNull();
    expect(byAttr('[data-lf-tool-row="custom.act"]')).toBeNull();
    // host and state share one group labelled 状态与主机.
    const hostState = byAttr('[data-lf-tool-group="host+state"]');
    expect(hostState?.textContent).toContain("状态与主机");
    expect(hostState?.textContent).toContain("State & Host");
    expect(hostState?.textContent).toContain("2");

    // Default-policy tags plus the Chinese description dictionary.
    const askRow = byAttr('[data-lf-tool-row="terminal.write"]');
    click('[data-lf-tool-group-toggle="terminal"]');
    const ask = byAttr('[data-lf-tool-row="terminal.write"]');
    expect(askRow).toBeNull();
    expect(ask?.textContent).toContain("向终端写入命令或输入");
    expect(ask?.textContent).toContain("需确认");
    expect(byAttr('[data-lf-tool-row="browser.navigate"]')?.textContent).toContain("修改");
    expect(byAttr('[data-lf-tool-row="browser.open"]')?.textContent).toContain("只读");
    click('[data-lf-tool-group-toggle="custom"]');
    expect(byAttr('[data-lf-tool-row="custom.act"]')?.textContent).toContain("未标注");
    expect(byAttr('[data-lf-tool-group="custom"]')?.textContent).toContain("custom");

    // Collapse browser, then search: matching groups auto-expand across the whole catalogue.
    click('[data-lf-tool-group-toggle="browser"]');
    expect(byAttr('[data-lf-tool-row="browser.open"]')).toBeNull();
    const search = byAttr('[data-lf-tools-search="true"]') as HTMLInputElement;
    fireEvent.change(search, { target: { value: "终端" } });
    expect(byAttr('[data-lf-tool-row="terminal.write"]')).not.toBeNull();
    expect(byAttr('[data-lf-tool-row="terminal.read"]')).not.toBeNull();
    expect(byAttr('[data-lf-tool-group="browser"]')).toBeNull();
    expect(byAttr('[data-lf-tool-group="custom"]')).toBeNull();

    // Clearing the search restores the expansion state from before the search.
    fireEvent.change(search, { target: { value: "" } });
    expect(byAttr('[data-lf-tool-row="browser.open"]')).toBeNull();
    expect(byAttr('[data-lf-tool-row="terminal.write"]')).not.toBeNull();
    expect(byAttr('[data-lf-tool-row="custom.act"]')).not.toBeNull();

    // A query with no match offers a clear control; clearing restores the list.
    fireEvent.change(search, { target: { value: "zzzz-no-such-tool" } });
    expect(document.body.textContent).toContain("没有匹配的工具");
    click('[data-lf-tools-clear="true"]');
    expect((byAttr('[data-lf-tools-search="true"]') as HTMLInputElement).value).toBe("");
    expect(byAttr('[data-lf-tool-row="terminal.write"]')).not.toBeNull();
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
    mocks.addPlugin.mockResolvedValue({ plugin: { ...plugin, namespace: "demo", name: "demo" }, tools: 1 });
    mocks.restartPlugin.mockResolvedValue(plugin);
    mocks.removePlugin.mockResolvedValue(undefined);
    render(toolsPage());

    await screen.findByText("git-tools");
    const row = byAttr('[data-lf-plugin-row="git-tools"]');
    expect(row?.textContent).toContain("v0.4.2 · 已启用 · 2 个工具");
    const listCallsBefore = mocks.listPlugins.mock.calls.length;

    // Restart reloads the list and reports the outcome.
    click('[data-lf-plugin-restart="true"]');
    await waitFor(() => expect(mocks.restartPlugin).toHaveBeenCalledWith("dev-1", "git-tools"));
    await waitFor(() => expect(mocks.listPlugins.mock.calls.length).toBeGreaterThan(listCallsBefore));
    await waitFor(() => expect(byAttr('[data-lf-plugins-notice="true"]')?.textContent).toContain("已重启插件 git-tools"));

    // Remove needs the inline confirm; cancel keeps the plugin.
    click('[data-lf-plugin-remove="true"]');
    expect(byAttr('[data-lf-plugin-remove-panel="true"]')).not.toBeNull();
    click('[data-lf-plugin-remove-cancel="true"]');
    expect(byAttr('[data-lf-plugin-remove-panel="true"]')).toBeNull();
    expect(mocks.removePlugin).not.toHaveBeenCalled();
    click('[data-lf-plugin-remove="true"]');
    click('[data-lf-plugin-remove-confirm="true"]');
    await waitFor(() => expect(mocks.removePlugin).toHaveBeenCalledWith("dev-1", "git-tools"));
    await waitFor(() => expect(byAttr('[data-lf-plugins-notice="true"]')?.textContent).toContain("已移除插件 git-tools"));

    // Add opens the form, calls addPlugin with the trimmed path and closes on success.
    click('[data-lf-plugin-add="true"]');
    expect(byAttr('[data-lf-plugin-add-warning="true"]')?.textContent).toContain(
      "安装插件会在本机运行它的代码；添加前会说明来源与工具。"
    );
    const input = byAttr('[data-lf-plugin-add-input="true"]') as HTMLInputElement;
    fireEvent.change(input, { target: { value: "  /opt/plugins/demo  " } });
    const form = input.closest("form");
    expect(form).not.toBeNull();
    fireEvent.submit(form!);
    await waitFor(() => expect(mocks.addPlugin).toHaveBeenCalledWith("dev-1", "/opt/plugins/demo"));
    await waitFor(() => expect(byAttr('[data-lf-plugin-add-form="true"]')).toBeNull());
    await waitFor(() => expect(byAttr('[data-lf-plugins-notice="true"]')?.textContent).toContain("已添加插件 demo"));
  });

  it("shows plugin add and action failures inline", async () => {
    mocks.listPlugins.mockResolvedValue([plugin]);
    mocks.restartPlugin.mockRejectedValue(new Error("插件没有响应"));
    mocks.addPlugin.mockRejectedValue(
      new Error(JSON.stringify({ code: "bad_plugin", message: "不是插件目录", action: "检查路径" }))
    );
    render(toolsPage());
    await screen.findByText("git-tools");

    click('[data-lf-plugin-restart="true"]');
    await waitFor(() =>
      expect(byAttr('[data-lf-plugin-row-error="true"]')?.textContent).toContain("插件没有响应")
    );

    click('[data-lf-plugin-add="true"]');
    const input = byAttr('[data-lf-plugin-add-input="true"]') as HTMLInputElement;
    fireEvent.change(input, { target: { value: "/tmp/not-a-plugin" } });
    fireEvent.submit(input.closest("form")!);
    await waitFor(() =>
      expect(byAttr('[data-lf-plugin-add-error="true"]')?.textContent).toContain("不是插件目录")
    );
    // The form stays open so the path can be corrected.
    expect(byAttr('[data-lf-plugin-add-form="true"]')).not.toBeNull();
  });

  it("reads and searches memory read-only, and shows the offline notice while still attempting the read", async () => {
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
      "记忆只保存在本机；写入由 AI 在任务中完成，这里只读。"
    );
    // No edit or delete controls are invented for memory.
    expect(document.querySelector('[data-lf-memory-row="mem-1"] button')).toBeNull();

    const search = byAttr('[data-lf-memory-search="true"]') as HTMLInputElement;
    fireEvent.change(search, { target: { value: "zzz" } });
    fireEvent.submit(search.closest("form")!);
    await screen.findByText("没有匹配的记忆");
    expect(mocks.readMemory).toHaveBeenLastCalledWith(GRANT, "zzz");
    click('[data-lf-memory-clear="true"]');
    await screen.findByText("构建命令");
    expect(mocks.readMemory).toHaveBeenLastCalledWith(GRANT, "");
    first.unmount();

    // Offline: the notice is shown inside the memory card, the read is still attempted, and a
    // successful load gives way to the normal empty state.
    mocks.readMemory.mockClear();
    mocks.readMemory.mockResolvedValue({ entries: [], ok: true, error: null });
    render(toolsPage({ device: { ...device, online: false }, deviceOnline: false }));
    await screen.findByText("还没有保存的长期记忆");
    expect(byAttr('[data-lf-machine-offline-notice="true"]')?.textContent).toContain(
      "这台机器当前离线；记忆与插件操作可能不可用。"
    );
    expect(mocks.readMemory).toHaveBeenCalledWith(GRANT, "");
  });

  it("shows a memory read failure with retry", async () => {
    mocks.readMemory.mockResolvedValue({ entries: [], ok: false, error: "store locked" });
    render(toolsPage());
    await waitFor(() => expect(byAttr('[data-lf-memory-error="true"]')?.textContent).toContain("store locked"));
    expect(byAttr('[data-lf-memory-retry="true"]')).not.toBeNull();
    click('[data-lf-memory-retry="true"]');
    await waitFor(() => expect(mocks.readMemory.mock.calls.length).toBeGreaterThanOrEqual(2));
  });
});

describe("DMachineSystemPage", () => {
  function mockSystemTool() {
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string, args?: Record<string, unknown>) => {
      if (name === "system.process_list") return JSON.stringify(processes);
      if (name === "system.process_kill") return JSON.stringify({ killed: [args?.pid], failed: [] });
      if (name === "host.restart") return JSON.stringify({ restarting: true });
      throw new Error(`unexpected tool ${name}`);
    });
  }

  it("renders status, facts, protected processes and the restart/kill confirmations", async () => {
    mockSystemTool();
    render(systemPage());
    await screen.findByText("chrome.exe");
    await waitFor(() => expect(byAttr('[data-lf-fact="hostname"]')).not.toBeNull());

    // Status row.
    const service = byAttr('[data-lf-system-stat="service"]')?.textContent ?? "";
    expect(service).toContain("运行中");
    expect(service).toContain("v2.2.7");
    expect(service).toContain("群组内直连");
    const appVersion = byAttr('[data-lf-system-stat="app-version"]')?.textContent ?? "";
    expect(appVersion).toContain("2.2.7");
    expect(appVersion).toContain("来自当前机器");
    const host = byAttr('[data-lf-system-stat="host"]')?.textContent ?? "";
    expect(host).toContain("Windows 11");
    expect(host).toContain("6 核 · 16 GB 内存");
    const group = byAttr('[data-lf-system-stat="group"]')?.textContent ?? "";
    expect(group).toContain("已连接 home");
    expect(group).toContain("本机角色见接入与策略");

    // Machine facts.
    const fact = (key: string) => byAttr(`[data-lf-fact-value="${key}"]`)?.textContent ?? "";
    expect(fact("hostname")).toBe("DEV-1");
    expect(fact("system")).toBe("Windows 11 · 10.0.26100");
    expect(fact("arch")).toBe("x86_64");
    expect(fact("cpu")).toBe("6 核");
    expect(fact("memory")).toBe("16 GB · 可用 8 GB");
    expect(fact("disks")).toBe("C: · 48 GB / 128 GB");
    expect(fact("helper")).toBe("已注册 · PID 4760");
    expect(fact("restart")).toContain("2026-12-21");
    expect(fact("restart")).toContain("v2.2.7");

    // Processes: protected rows have no kill action; memory is rendered from memory_kb.
    expect(byAttr('[data-lf-process-protected="4812"]')).not.toBeNull();
    expect(byAttr('[data-lf-process-kill="4812"]')).toBeNull();
    expect(byAttr('[data-lf-process-protected="0"]')).not.toBeNull();
    expect(byAttr('[data-lf-process-row="9312"]')?.textContent).toContain("612 MB");
    expect(byAttr('[data-lf-process-row="11840"]')?.textContent).toContain("0 MB");

    // Kill: inline confirm, then the kill call, a refreshed list and a status sentence.
    click('[data-lf-process-kill="9312"]');
    const confirm = byAttr('[data-lf-process-confirm="9312"]');
    expect(confirm?.textContent).toContain("chrome.exe (PID 9312)");
    click('[data-lf-process-confirm-button="9312"]');
    await waitFor(() =>
      expect(byAttr('[data-lf-process-notice="true"]')?.textContent).toContain("已结束 chrome.exe (PID 9312)")
    );
    expect(mocks.callTool).toHaveBeenCalledWith(GRANT, "system.process_kill", { pid: 9312 });
    await waitFor(() =>
      expect(mocks.callTool.mock.calls.filter((call) => call[1] === "system.process_list").length).toBe(2)
    );

    // Restart: inline warning panel, then confirmation, then a disabled button and honest status.
    click('[data-lf-machine-restart="true"]');
    expect(byAttr('[data-lf-machine-restart-panel="true"]')?.textContent).toContain(
      "重启会中断这台机器上的终端、浏览器页面和进行中的 AI 任务"
    );
    click('[data-lf-machine-restart-confirm="true"]');
    await waitFor(() => expect(byAttr('[data-lf-machine-restart-status="true"]')).not.toBeNull());
    expect(byAttr('[data-lf-machine-restart-status="true"]')?.textContent).toContain(
      "已请求重启；应用恢复后需要刷新页面。"
    );
    expect(mocks.callTool).toHaveBeenCalledWith(GRANT, "host.restart", {});
    expect((byAttr('[data-lf-machine-restart="true"]') as HTMLButtonElement).disabled).toBe(true);
  });

  it("shows a snapshot difference and an empty process list", async () => {
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string) => {
      if (name === "system.process_list") return "[]";
      throw new Error(`unexpected tool ${name}`);
    });
    render(systemPage({ snapshotVersion: "2.2.6" }));
    await waitFor(() =>
      expect(byAttr('[data-lf-system-stat="app-version"]')?.textContent).toContain("页面快照 2.2.6")
    );
    await screen.findByText("没有可显示的进程");
    expect(byAttr('[data-lf-processes-empty="true"]')).not.toBeNull();
  });

  it("does not claim a restart when the call fails, and leaves the confirmation open for retry", async () => {
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string) => {
      if (name === "system.process_list") return "[]";
      if (name === "host.restart") throw new Error("connection dropped");
      throw new Error(`unexpected tool ${name}`);
    });
    render(systemPage());
    await screen.findByText("没有可显示的进程");
    click('[data-lf-machine-restart="true"]');
    click('[data-lf-machine-restart-confirm="true"]');
    await waitFor(() =>
      expect(byAttr('[data-lf-machine-restart-error="true"]')?.textContent).toContain("没有确认到重启：connection dropped")
    );
    expect(byAttr('[data-lf-machine-restart-status="true"]')).toBeNull();
    expect((byAttr('[data-lf-machine-restart-confirm="true"]') as HTMLButtonElement).disabled).toBe(false);
    expect((byAttr('[data-lf-machine-restart="true"]') as HTMLButtonElement).disabled).toBe(true);
  });

  it("renders the offline state and does not list processes", async () => {
    mocks.callTool.mockImplementation(async (_grant: unknown, name: string) => {
      throw new Error(`unexpected tool ${name}`);
    });
    render(
      systemPage({
        device: { ...device, online: false },
        deviceOnline: false,
        version: null,
        snapshotVersion: null,
        joined: false,
        groupName: null
      })
    );
    await waitFor(() => expect(byAttr('[data-lf-fact="hostname"]')).not.toBeNull());
    expect(mocks.callTool).not.toHaveBeenCalled();
    expect(byAttr('[data-lf-system-stat="service"]')?.textContent).toContain("离线");
    expect(byAttr('[data-lf-system-stat="service"]')?.textContent).toContain("本机页面");
    expect(byAttr('[data-lf-system-stat="app-version"]')?.textContent).toContain("—");
    expect(byAttr('[data-lf-system-stat="group"]')?.textContent).toContain("未加入群组");
    expect(byAttr('[data-lf-processes-offline="true"]')?.textContent).toContain("这台机器当前离线");
    expect((byAttr('[data-lf-machine-restart="true"]') as HTMLButtonElement).disabled).toBe(true);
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
    render(systemPage());
    await waitFor(() =>
      expect(byAttr('[data-lf-processes-error="true"]')?.textContent).toContain("process list unavailable")
    );
    click('[data-lf-processes-retry="true"]');
    await screen.findByText("summrise-launch.exe");
    expect(byAttr('[data-lf-process-protected="77"]')?.getAttribute("title")).toContain("Summrise 服务进程受保护");
  });
});
