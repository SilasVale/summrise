/**
 * Machine pages for the local navigation redesign: 本机 · 工具 (tool catalogue, installed plugins,
 * long-term memory) and 本机 · 机器 (service status, app restart, machine facts, background
 * processes).
 *
 * Scope: the page shell (`DNavPages.tsx`) owns the page header and the `工具 / 机器` tabs; these
 * components render ONLY the page body. Every read is bounded and explicit — the page loads on
 * mount and again on an operator press (刷新 / 重试 / 搜索), never polls. A remote group machine
 * renders one read-only notice and makes no API call at all: its local settings and system
 * actions can only be changed on that machine's own local page.
 *
 * The page voice is Option D: white ground, ink #121318 functional, orange #c2410c for explicit
 * confirmation, amber #a45f00 / #fff8ec for waiting and offline, green #178a57 for success.
 * Copy is Chinese by default and English through `useTr`; technical nouns (tool names, PID, MCP,
 * Terminal, Files, Runs) stay as they are.
 */
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type JSX,
  type ReactNode
} from "react";
import type { Device, HostFacts } from "../api";
import { callTool, type Grant } from "../terminal";
import { useToolCatalogue, type CatalogueTool } from "../useToolCatalogue";
import {
  addPlugin,
  listPlugins,
  pluginFailure,
  removePlugin,
  restartPlugin,
  type PluginRecord
} from "../pluginApi";
import { readMemory, type MemoryEntry } from "../memoryApi";
import { hostFactsFailure, readHostFacts } from "../hostFactsApi";
import { useLocale, useTr } from "./locale";
import "./dMachinePages.css";

// ── Shared API types and helpers ──────────────────────────────────────────────────────────────

type Tr = (zh: string, en: string) => string;

/** The selected machine and page-level navigation the shell hands to both pages. */
export type DMachinePageCommonProps = {
  device: Device;
  /** `selected.online`; only an explicit `false` draws the offline state. */
  deviceOnline?: boolean;
  /** The page's own session grant for the selected machine. */
  grant: Grant;
  /** True when the topbar's current machine is a remote group machine. */
  remote: boolean;
  /** Go to the AI workbench. */
  onBack: () => void;
  /** Go to the Access & policy page. */
  onAccess: () => void;
};

export type DMachineToolsPageProps = DMachinePageCommonProps;

export type DMachineSystemPageProps = DMachinePageCommonProps & {
  /** The selected machine's version, when the fleet read carries one. */
  version: string | null;
  /** The version the page snapshot was built from, when it differs from the selected machine. */
  snapshotVersion: string | null;
  joined: boolean;
  groupName: string | null;
  /** Go to the group overview; only present when the machine has joined a group. */
  onGroup?: () => void;
};

/** Some sentence for a thrown error: the Error's message, or the value as text. */
function errorText(cause: unknown): string {
  if (cause instanceof Error && cause.message.trim() !== "") return cause.message.trim();
  const text = String(cause ?? "").trim();
  return text;
}

function errorDetail(cause: unknown, tr: Tr): string {
  return errorText(cause) || tr("机器没有说明原因。", "The machine gave no reason.");
}

/** `v2.2.7` from `2.2.7`; an already prefixed value is kept as it is. */
function withV(version: string | null): string | null {
  if (version === null) return null;
  const trimmed = version.trim();
  if (trimmed === "") return null;
  return /^v/i.test(trimmed) ? trimmed : `v${trimmed}`;
}

const pad2 = (value: number): string => String(value).padStart(2, "0");

/** Local calendar date, `YYYY-MM-DD` (a deterministic rendering of a reported moment). */
function formatLocalDate(ms: number): string {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

/** Local date and minute, `YYYY-MM-DD HH:mm`. */
function formatLocalMoment(ms: number): string {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  return `${formatLocalDate(ms)} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

/** Bytes in the largest binary unit that keeps the number readable (`16 GB`, `7.5 GB`, `512 MB`). */
function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const rounded = value >= 100 || unit === 0 ? Math.round(value) : Math.round(value * 10) / 10;
  return `${rounded} ${units[unit]}`;
}

// ── Remote machine notice (shared by both pages) ─────────────────────────────────────────────

function MachineRemoteNotice(props: {
  device: Device;
  onBack: () => void;
  onAccess: () => void;
}) {
  const tr = useTr();
  const name = props.device.name?.trim() || props.device.id;
  return (
    <div className="d-machine-page d-machine-remote" data-lf-machine-remote-notice="true">
      <section className="d-machine-card d-machine-remote-card" role="note">
        <span className="d-machine-tag is-amber">{tr("远端机器 · 只读", "Remote machine · read-only")}</span>
        <h2>{tr("这是群组里的远端机器", "This is a remote group machine")}</h2>
        <p>
          {tr(
            `${name} 是群组里的远端机器。这台机器的本机设置、工具、插件与系统操作只能在它自己的本机页面上修改；当前页面只读，不提供这些操作。`,
            `${name} is a remote machine in the group. This machine's local settings, tools, plugins and system actions can only be changed on its own local page; this page is read-only and offers none of those actions.`
          )}
        </p>
        <div className="d-machine-actions">
          <button
            type="button"
            className="d-machine-btn primary"
            data-lf-machine-remote-back="true"
            onClick={props.onBack}
          >
            {tr("回 AI 工作台", "Back to AI workbench")}
          </button>
          <button
            type="button"
            className="d-machine-btn"
            data-lf-machine-remote-access="true"
            onClick={props.onAccess}
          >
            {tr("查看接入与策略", "View access & policy")}
          </button>
        </div>
      </section>
    </div>
  );
}

// ── Tool catalogue metadata ──────────────────────────────────────────────────────────────────

/** The tools whose default policy asks before the call (the same set as `DAccess.tsx`). */
const DEFAULT_ASK_TOOLS: ReadonlySet<string> = new Set([
  "terminal.write",
  "runs.exec",
  "files.write",
  "files.mkdir",
  "host.restart"
]);

type CapabilityMeta = { key: string; zh: string; en: string };

/** Capability group order and bilingual labels on the 工具 page. */
const CAPABILITY_GROUPS: readonly CapabilityMeta[] = [
  { key: "browser", zh: "浏览器", en: "Browser" },
  { key: "files", zh: "文件", en: "Files" },
  { key: "terminal", zh: "终端", en: "Terminal" },
  { key: "runs", zh: "运行", en: "Runs" },
  { key: "memory", zh: "长期记忆", en: "Memory" },
  { key: "screen", zh: "屏幕", en: "Screen" },
  { key: "host+state", zh: "状态与主机", en: "State & Host" },
  { key: "task", zh: "任务", en: "Task" },
  { key: "plugins", zh: "插件", en: "Plugins" },
  { key: "monitor", zh: "监控", en: "Monitor" },
  { key: "forward", zh: "转发", en: "Forwards" },
  { key: "system", zh: "系统", en: "System" },
  { key: "journal", zh: "日志", en: "Journal" }
];

const CAPABILITY_META: ReadonlyMap<string, CapabilityMeta> = new Map(
  CAPABILITY_GROUPS.map((meta) => [meta.key, meta])
);

const CAPABILITY_RANK: ReadonlyMap<string, number> = new Map(
  CAPABILITY_GROUPS.map((meta, index) => [meta.key, index])
);

/** `host` and `state` are one group (`状态与主机`); every other capability keeps its name. */
function groupKeyOf(capability: string): string {
  const key = capability.trim();
  if (key === "host" || key === "state") return "host+state";
  return key === "" ? "other" : key;
}

/**
 * One-line Chinese descriptions for the known tools (the 60 in `accessApi.ts` PINNED_PROFILES:
 * core 38 + full 22). A served `description` is the fallback, and the served description is what
 * English uses; an unknown tool keeps its served text and shows `—` when there is none.
 */
const TOOL_ZH: Readonly<Record<string, string>> = {
  // task
  "task.begin": "开始一个任务，可带标题与步骤计划",
  "task.update": "更新任务的标题或步骤计划",
  "task.end": "结束任务并记录结果",
  "task.status": "查看任务状态、步骤与会话",
  "task.list": "列出此凭据名下的任务",
  // browser
  "browser.open": "打开页面并建立只读观察会话",
  "browser.navigate": "在当前页面跳转到新地址",
  "browser.eval": "在页面内执行脚本，可读写页面",
  "browser.click": "点击页面元素，可指定按钮",
  "browser.type": "在页面元素中输入文本",
  "browser.screenshot": "截取当前页面画面",
  "browser.close": "关闭 AI 打开的页面",
  "browser.list": "列出当前可观察的页面",
  "browser.shutdown": "关闭浏览器引擎，结束相关会话",
  // terminal
  "terminal.create": "新建一个终端会话",
  "terminal.write": "向终端写入命令或输入",
  "terminal.read": "读取终端最近的输出",
  "terminal.resize": "调整终端窗口尺寸",
  "terminal.close": "关闭终端会话",
  "terminal.list": "列出当前的终端会话",
  "terminal.screen": "查看终端当前画面与光标",
  "terminal.goal": "设置或清除终端会话的目标说明",
  // runs
  "runs.exec": "执行命令并等待结束",
  "runs.status": "查看后台命令的运行状态",
  "runs.list": "列出这台机器上的运行记录",
  "runs.get": "读取一次运行的输出与退出码",
  // files
  "files.read": "读取文件内容（按页返回）",
  "files.write": "写入或覆盖文件内容",
  "files.mkdir": "在允许的根目录下新建文件夹",
  "files.list": "列出目录内容与文件大小",
  // memory
  "memory.append": "追加一条长期记忆",
  "memory.update": "修改已有长期记忆的内容或标签",
  "memory.delete": "删除一条长期记忆",
  "memory.search": "按关键词检索长期记忆",
  "memory.list": "列出长期记忆",
  "memory.export": "导出长期记忆",
  // state & host
  "state.get": "读取设备当前状态与运行摘要",
  "host.facts": "读取主机、系统与资源信息",
  "host.restart": "重启 Summrise 应用",
  // screen
  "screen.capture": "截取本机屏幕画面",
  // forwards
  "forward.add": "添加一条端口转发规则",
  "forward.remove": "移除端口转发规则",
  "forward.list": "列出端口转发规则",
  // monitors
  "monitor.add": "添加一个监控目标",
  "monitor.remove": "移除监控目标",
  "monitor.list": "列出监控目标",
  "monitor.probe": "探测监控目标是否可达",
  "monitor.status": "查看监控目标的最新结果",
  // plugins
  "plugins.add": "安装一个插件目录",
  "plugins.remove": "移除已安装的插件",
  "plugins.restart": "重启已安装的插件",
  "plugins.list": "列出已安装的插件",
  "plugins.inspect": "读取插件目录的清单，不启动它",
  "plugins.logs": "读取插件最近的日志",
  // system
  "system.process_list": "列出设备服务看到的进程",
  "system.process_kill": "结束指定 PID 的进程",
  "system.net_test": "测试目标主机的网络连通性",
  // journal
  "journal.get": "检查某次调用是否仍在日志中",
  "journal.read": "按游标读取本机日志记录",
  "journal.day": "按入口统计某一天的调用与失败"
};

type ToolTagKind = "ask" | "write" | "read" | "unknown";

/** The row's default-policy tag: 需确认 beats 修改 beats 只读; an unread flag is 未标注. */
function toolTagKind(tool: CatalogueTool): ToolTagKind {
  if (DEFAULT_ASK_TOOLS.has(tool.name)) return "ask";
  if (tool.destructive === true) return "write";
  if (tool.destructive === false) return "read";
  return "unknown";
}

function toolTagLabel(kind: ToolTagKind, tr: Tr): string {
  switch (kind) {
    case "ask":
      return tr("需确认", "Needs approval");
    case "write":
      return tr("修改", "Modifies");
    case "read":
      return tr("只读", "Read-only");
    default:
      return tr("未标注", "Unlabeled");
  }
}

/** Chinese dictionary first in zh, served description first in English; `null` when neither. */
function toolDescription(tool: CatalogueTool, locale: "zh" | "en"): string | null {
  const zh = TOOL_ZH[tool.name]?.trim() ?? "";
  const served = tool.description?.trim() ?? "";
  const chosen = locale === "zh" ? zh || served : served || zh;
  return chosen === "" ? null : chosen;
}

/** Search reads the name, both capability labels, the Chinese line and the served description. */
function toolMatchesQuery(tool: CatalogueTool, query: string): boolean {
  const meta = CAPABILITY_META.get(groupKeyOf(tool.capability));
  const labels = meta ? `${meta.zh} ${meta.en}` : tool.capability;
  const haystack = [
    tool.name,
    tool.capability,
    labels,
    TOOL_ZH[tool.name] ?? "",
    tool.description ?? ""
  ]
    .join("\n")
    .toLowerCase();
  return haystack.includes(query);
}

// ── Tools page: catalogue card ───────────────────────────────────────────────────────────────

function ToolsCatalogueCard() {
  const tr = useTr();
  const [locale] = useLocale();
  const catalogue = useToolCatalogue();
  const [query, setQuery] = useState("");
  // Default open: browser and files (when present). The set survives a search untouched so
  // clearing the box restores exactly what was expanded before.
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set(["browser", "files"]));
  const [collapsedInSearch, setCollapsedInSearch] = useState<ReadonlySet<string>>(() => new Set());

  const normalizedQuery = query.trim().toLowerCase();
  const searching = normalizedQuery !== "";

  const groups = useMemo(() => {
    const buckets = new Map<string, CatalogueTool[]>();
    for (const tool of catalogue.tools) {
      if (searching && !toolMatchesQuery(tool, normalizedQuery)) continue;
      const key = groupKeyOf(tool.capability);
      const bucket = buckets.get(key);
      if (bucket) bucket.push(tool);
      else buckets.set(key, [tool]);
    }
    const rank = (key: string): number => CAPABILITY_RANK.get(key) ?? CAPABILITY_GROUPS.length;
    return [...buckets.keys()]
      .sort((left, right) => rank(left) - rank(right) || left.localeCompare(right))
      .map((key) => ({
        key,
        tools: (buckets.get(key) ?? []).slice().sort((left, right) => left.name.localeCompare(right.name))
      }));
  }, [catalogue.tools, normalizedQuery, searching]);

  const toggleGroup = (key: string) => {
    if (searching) {
      setCollapsedInSearch((previous) => {
        const next = new Set(previous);
        if (next.has(key)) next.delete(key);
        else next.add(key);
        return next;
      });
      return;
    }
    setExpanded((previous) => {
      const next = new Set(previous);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const clearSearch = () => {
    setQuery("");
    setCollapsedInSearch(new Set());
  };

  const count = catalogue.tools.length;
  const subtitle = catalogue.loading
    ? tr(
        "这台机器向 AI 客户端提供的工具；按能力分组。",
        "Tools this machine offers to AI clients; grouped by capability."
      )
    : count === 0
      ? tr(
          "这台机器向 AI 客户端提供的工具；暂无可显示的工具。",
          "Tools this machine offers to AI clients; none to show yet."
        )
      : tr(
          `这台机器向 AI 客户端提供的工具；共 ${count} 个，按能力分组。`,
          `Tools this machine offers to AI clients; ${count} in total, grouped by capability.`
        );

  let body: ReactNode;
  if (catalogue.loading) {
    body = (
      <div className="d-machine-skeleton-wrap" role="status" aria-live="polite" data-lf-tools-loading="true">
        <span className="d-machine-state">{tr("正在读取工具列表…", "Reading the tool list…")}</span>
        <div className="d-machine-skeleton" aria-hidden="true">
          {[0, 1, 2, 3, 4].map((row) => (
            <div
              className="d-machine-skeleton-row"
              key={row}
              style={{ width: `${row % 2 === 0 ? 92 : 74}%` }}
            />
          ))}
        </div>
      </div>
    );
  } else if (groups.length > 0) {
    body = (
      <div className="d-machine-tool-groups" data-lf-tools-list="true">
        {groups.map((group) => {
          const meta = CAPABILITY_META.get(group.key);
          const primary = meta ? (locale === "zh" ? meta.zh : meta.en) : group.key;
          const secondary = meta && locale === "zh" ? meta.en : null;
          const open = searching ? !collapsedInSearch.has(group.key) : expanded.has(group.key);
          return (
            <section
              className={"d-machine-group" + (open ? " is-open" : "")}
              key={group.key}
              data-lf-tool-group={group.key}
              data-lf-tool-group-open={open ? "true" : "false"}
            >
              <button
                type="button"
                className="d-machine-group-head"
                aria-expanded={open}
                data-lf-tool-group-toggle={group.key}
                onClick={() => toggleGroup(group.key)}
              >
                <span className="d-machine-group-name">{primary}</span>
                {secondary !== null && <span className="d-machine-group-en">{secondary}</span>}
                <span className="d-machine-group-count">{group.tools.length}</span>
                <span className="d-machine-group-chev" aria-hidden="true">
                  {open ? "⌄" : "›"}
                </span>
              </button>
              {open && (
                <div className="d-machine-tool-rows">
                  {group.tools.map((tool) => {
                    const tag = toolTagKind(tool);
                    const description = toolDescription(tool, locale);
                    return (
                      <div
                        className="d-machine-tool-row"
                        key={tool.name}
                        data-lf-tool-row={tool.name}
                        data-lf-tool-tag-kind={tag}
                      >
                        <span className="d-machine-tool-name" title={tool.name}>
                          {tool.name}
                        </span>
                        <span className="d-machine-tool-desc" title={description ?? undefined}>
                          {description ?? "—"}
                        </span>
                        <span className={"d-machine-ttag is-" + tag} data-lf-tool-tag={tag}>
                          {toolTagLabel(tag, tr)}
                        </span>
                      </div>
                    );
                  })}
                </div>
              )}
            </section>
          );
        })}
      </div>
    );
  } else if (count === 0) {
    body = (
      <div className="d-machine-empty" data-lf-tools-empty="true">
        <p>{tr("没有可显示的工具", "No tools to show")}</p>
        {catalogue.error === null && (
          <button type="button" className="d-machine-btn" data-lf-tools-empty-retry="true" onClick={catalogue.retry}>
            {tr("重试", "Retry")}
          </button>
        )}
      </div>
    );
  } else {
    body = (
      <div className="d-machine-empty" data-lf-tools-nomatch="true">
        <p>{tr("没有匹配的工具", "No tools match your search")}</p>
        <button type="button" className="d-machine-btn" data-lf-tools-clear="true" onClick={clearSearch}>
          {tr("清除搜索", "Clear search")}
        </button>
      </div>
    );
  }

  return (
    <section className="d-machine-card d-machine-tools-card" data-lf-tools-card="true" aria-labelledby="d-machine-tools-title">
      <div className="d-machine-card-head">
        <div className="d-machine-card-heading">
          <h2 id="d-machine-tools-title">{tr("工具目录", "Tool catalogue")}</h2>
          <p className="d-machine-sub" data-lf-tools-subtitle="true">
            {subtitle}
          </p>
        </div>
        <input
          type="search"
          className="d-machine-search-input d-machine-tools-search"
          placeholder={tr("搜索工具或能力…", "Search tools or capabilities…")}
          aria-label={tr("搜索工具或能力", "Search tools or capabilities")}
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setCollapsedInSearch(new Set());
          }}
          data-lf-tools-search="true"
        />
      </div>

      {catalogue.error !== null && (
        <div className="d-machine-error" role="alert" data-lf-tools-error="true">
          <span>
            {tr("工具目录读取失败：", "Could not read the tool catalogue: ")}
            {catalogue.error}
            {catalogue.source === "fallback"
              ? tr(" 当前显示内置回退列表。", " Showing the built-in fallback list.")
              : ""}
          </span>
          <button type="button" className="d-machine-btn" data-lf-tools-retry="true" onClick={catalogue.retry}>
            {tr("重试", "Retry")}
          </button>
        </div>
      )}

      {body}

      <p className="d-machine-footnote" data-lf-tools-footnote="true">
        {tr(
          "标签为默认策略下的典型动作：只读 / 修改 / 需确认（默认询问 terminal.write、runs.exec、files.write、files.mkdir、host.restart；浏览器动作默认允许）。实际以「接入与策略」为准。",
          "Tags are typical actions under the default policy: read-only / modify / needs approval (by default the page asks for terminal.write, runs.exec, files.write, files.mkdir and host.restart; browser actions are allowed by default). The actual policy in Access & policy applies."
        )}
      </p>
    </section>
  );
}

// ── Tools page: installed plugins card ───────────────────────────────────────────────────────

function pluginStateWord(state: string, tr: Tr): string {
  switch (state) {
    case "running":
      return tr("已启用", "Enabled");
    case "starting":
      return tr("启动中", "Starting");
    case "failed":
      return tr("失败", "Failed");
    case "stopped":
    default:
      return tr("已停止", "Stopped");
  }
}

function pluginStateTone(state: string): string {
  if (state === "running") return "is-green";
  if (state === "starting" || state === "failed") return "is-amber";
  return "is-neutral";
}

function PluginsCard({ device }: { device: Device }) {
  const tr = useTr();
  const [rows, setRows] = useState<PluginRecord[] | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [addOpen, setAddOpen] = useState(false);
  const [addPath, setAddPath] = useState("");
  const [addError, setAddError] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);

  const [busy, setBusy] = useState<{ namespace: string; action: "restart" | "remove" } | null>(null);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const [actionError, setActionError] = useState<{ namespace: string; message: string } | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  // `life` invalidates in-flight actions when the machine changes or the card unmounts;
  // `loadTicket` does the same for list reads (a reload does not invalidate an action).
  const life = useRef(0);
  const loadTicket = useRef(0);

  const reload = useCallback(async () => {
    const ticket = ++loadTicket.current;
    setLoading(true);
    setLoadError(null);
    try {
      const next = await listPlugins(device.id);
      if (ticket !== loadTicket.current) return;
      setRows(next);
    } catch (cause) {
      if (ticket !== loadTicket.current) return;
      setLoadError(pluginFailure(cause).message);
    } finally {
      if (ticket === loadTicket.current) setLoading(false);
    }
  }, [device.id]);

  useEffect(() => {
    const mine = ++life.current;
    setRows(null);
    setLoadError(null);
    setAddOpen(false);
    setAddPath("");
    setAddError(null);
    setAdding(false);
    setBusy(null);
    setConfirmRemove(null);
    setActionError(null);
    setNotice(null);
    void reload();
    return () => {
      if (life.current === mine) {
        life.current += 1;
        loadTicket.current += 1;
      }
    };
  }, [reload]);

  const refresh = () => {
    if (busy !== null || adding) return;
    setActionError(null);
    setConfirmRemove(null);
    setNotice(null);
    void reload();
  };

  const openAdd = () => {
    if (adding) return;
    setAddError(null);
    setAddOpen((open) => !open);
  };

  const cancelAdd = () => {
    if (adding) return;
    setAddOpen(false);
    setAddPath("");
    setAddError(null);
  };

  const submitAdd = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const path = addPath.trim();
    if (path === "" || adding || busy !== null) return;
    const mine = life.current;
    setAdding(true);
    setAddError(null);
    setNotice(null);
    try {
      const added = await addPlugin(device.id, path);
      if (mine !== life.current) return;
      setAdding(false);
      setAddOpen(false);
      setAddPath("");
      setAddError(null);
      const name = added.plugin.name || added.plugin.namespace || path;
      setNotice(
        tr(
          `已添加插件 ${name}（${added.tools} 个工具）。`,
          `Added plugin ${name} (${added.tools} ${added.tools === 1 ? "tool" : "tools"}).`
        )
      );
      void reload();
    } catch (cause) {
      if (mine !== life.current) return;
      setAdding(false);
      setAddError(pluginFailure(cause).message);
    }
  };

  const restartOne = async (plugin: PluginRecord) => {
    const ns = plugin.namespace;
    if (ns === "" || busy !== null || adding) return;
    const mine = life.current;
    setBusy({ namespace: ns, action: "restart" });
    setActionError(null);
    setNotice(null);
    try {
      const updated = await restartPlugin(device.id, ns);
      if (mine !== life.current) return;
      const name = updated.name || plugin.name || ns;
      setBusy(null);
      setNotice(tr(`已重启插件 ${name}。`, `Restarted plugin ${name}.`));
      void reload();
    } catch (cause) {
      if (mine !== life.current) return;
      setBusy(null);
      setActionError({ namespace: ns, message: pluginFailure(cause).message });
    }
  };

  const removeOne = async (plugin: PluginRecord) => {
    const ns = plugin.namespace;
    if (ns === "" || busy !== null || adding) return;
    const mine = life.current;
    setBusy({ namespace: ns, action: "remove" });
    setActionError(null);
    setNotice(null);
    try {
      await removePlugin(device.id, ns);
      if (mine !== life.current) return;
      setBusy(null);
      setConfirmRemove(null);
      const name = plugin.name || ns;
      setNotice(tr(`已移除插件 ${name}。`, `Removed plugin ${name}.`));
      void reload();
    } catch (cause) {
      if (mine !== life.current) return;
      setBusy(null);
      setActionError({ namespace: ns, message: pluginFailure(cause).message });
    }
  };

  return (
    <section className="d-machine-card d-machine-plugins-card" data-lf-plugins-card="true" aria-labelledby="d-machine-plugins-title">
      <div className="d-machine-card-head">
        <div className="d-machine-card-heading">
          <h2 id="d-machine-plugins-title">{tr("已安装插件", "Installed plugins")}</h2>
          <p className="d-machine-sub">
            {tr("扩展这台机器的能力；来自你信任的目录。", "Extend this machine's capabilities; from directories you trust.")}
          </p>
        </div>
        <div className="d-machine-head-actions">
          <button
            type="button"
            className="d-machine-btn"
            data-lf-plugin-refresh="true"
            disabled={loading || busy !== null || adding}
            onClick={refresh}
          >
            {loading && rows !== null ? tr("刷新中…", "Refreshing…") : tr("刷新", "Refresh")}
          </button>
          <button
            type="button"
            className="d-machine-btn"
            data-lf-plugin-add="true"
            aria-expanded={addOpen}
            disabled={adding}
            onClick={openAdd}
          >
            {tr("+ 添加", "+ Add")}
          </button>
        </div>
      </div>

      {addOpen && (
        <form className="d-machine-add-form" data-lf-plugin-add-form="true" onSubmit={submitAdd}>
          <div className="d-machine-add-row">
            <input
              type="text"
              className="d-machine-search-input"
              placeholder={tr("插件目录路径", "Plugin directory path")}
              aria-label={tr("插件目录路径", "Plugin directory path")}
              value={addPath}
              disabled={adding}
              onChange={(event) => setAddPath(event.target.value)}
              data-lf-plugin-add-input="true"
            />
          </div>
          <p className="d-machine-warn" data-lf-plugin-add-warning="true">
            {tr(
              "安装插件会在本机运行它的代码；添加前会说明来源与工具。",
              "Installing a plugin runs its code on this machine; its source and tools are described before it is added."
            )}
          </p>
          {addError !== null && (
            <p className="d-machine-inline-error" role="alert" data-lf-plugin-add-error="true">
              {tr("添加失败：", "Add failed: ")}
              {addError}
            </p>
          )}
          <div className="d-machine-actions">
            <button
              type="submit"
              className="d-machine-btn primary"
              data-lf-plugin-add-submit="true"
              disabled={adding || addPath.trim() === "" || busy !== null}
            >
              {adding ? tr("正在添加…", "Adding…") : tr("添加", "Add")}
            </button>
            <button
              type="button"
              className="d-machine-btn"
              data-lf-plugin-add-cancel="true"
              disabled={adding}
              onClick={cancelAdd}
            >
              {tr("取消", "Cancel")}
            </button>
          </div>
        </form>
      )}

      {loadError !== null && (
        <div className="d-machine-error" role="alert" data-lf-plugins-error="true">
          <span>
            {tr("插件列表读取失败：", "Could not read the plugin list: ")}
            {loadError}
          </span>
          <button type="button" className="d-machine-btn" data-lf-plugins-retry="true" onClick={refresh}>
            {tr("重试", "Retry")}
          </button>
        </div>
      )}

      {rows !== null && loading && (
        <p className="d-machine-state" role="status" data-lf-plugins-loading="true">
          {tr("正在刷新插件列表…", "Refreshing the plugin list…")}
        </p>
      )}

      {rows === null ? (
        loadError === null ? (
          <p className="d-machine-state" role="status" data-lf-plugins-loading="true">
            {tr("正在读取插件…", "Reading plugins…")}
          </p>
        ) : null
      ) : rows.length === 0 ? (
        <div className="d-machine-empty" data-lf-plugins-empty="true">
          <p>{tr("还没有安装插件", "No plugins installed yet")}</p>
          <p className="d-machine-hint">
            {tr("点击「+ 添加」填写插件目录路径。", 'Click "+ Add" and enter the plugin directory path.')}
          </p>
        </div>
      ) : (
        <div className="d-machine-plugin-list" data-lf-plugins-list="true">
          {rows.map((plugin) => {
            const ns = plugin.namespace || plugin.id || plugin.name;
            if (ns === "") return null;
            const rowBusy = busy?.namespace === ns;
            const busyAction = rowBusy ? busy?.action : null;
            const pendingRemove = confirmRemove === ns;
            const stateLabel = pluginStateWord(plugin.state, tr);
            const tone = pluginStateTone(plugin.state);
            return (
              <div
                className="d-machine-plugin-row"
                key={ns}
                data-lf-plugin-row={ns}
                data-lf-plugin-state={plugin.state}
              >
                <div className="d-machine-plugin-main">
                  <div className="d-machine-plugin-title">
                    <b>{plugin.name || ns}</b>
                    {plugin.namespace !== "" && plugin.namespace !== plugin.name && (
                      <code className="d-machine-mono d-machine-plugin-ns">{plugin.namespace}</code>
                    )}
                  </div>
                  <div className="d-machine-plugin-meta">
                    {`v${plugin.version || "—"} · `}
                    <span className={"d-machine-plugin-state " + tone}>{stateLabel}</span>
                    {tr(` · ${plugin.tools} 个工具`, ` · ${plugin.tools} ${plugin.tools === 1 ? "tool" : "tools"}`)}
                  </div>
                  {plugin.description !== "" && (
                    <p className="d-machine-plugin-desc">{plugin.description}</p>
                  )}
                  {plugin.last_error !== null && plugin.last_error !== "" && (
                    <p className="d-machine-row-error" data-lf-plugin-last-error="true">
                      {tr("最近错误：", "Last error: ")}
                      {plugin.last_error}
                    </p>
                  )}
                  {actionError?.namespace === ns && (
                    <p className="d-machine-inline-error" role="alert" data-lf-plugin-row-error="true">
                      {tr("操作失败：", "Action failed: ")}
                      {actionError.message}
                    </p>
                  )}
                </div>
                <div className="d-machine-row-actions">
                  {pendingRemove ? (
                    <>
                      <button
                        type="button"
                        className="d-machine-btn confirm"
                        data-lf-plugin-remove-confirm="true"
                        disabled={busy !== null || adding}
                        onClick={() => void removeOne(plugin)}
                      >
                        {busyAction === "remove" ? tr("正在移除…", "Removing…") : tr("确认移除", "Confirm remove")}
                      </button>
                      <button
                        type="button"
                        className="d-machine-btn"
                        data-lf-plugin-remove-cancel="true"
                        disabled={busy !== null}
                        onClick={() => {
                          setConfirmRemove(null);
                          setActionError(null);
                        }}
                      >
                        {tr("取消", "Cancel")}
                      </button>
                    </>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="d-machine-btn"
                        data-lf-plugin-restart="true"
                        disabled={busy !== null || adding}
                        onClick={() => void restartOne(plugin)}
                      >
                        {busyAction === "restart" ? tr("正在重启…", "Restarting…") : tr("重启", "Restart")}
                      </button>
                      <button
                        type="button"
                        className="d-machine-btn"
                        data-lf-plugin-remove="true"
                        disabled={busy !== null || adding}
                        onClick={() => {
                          setConfirmRemove(ns);
                          setActionError(null);
                          setNotice(null);
                        }}
                      >
                        {tr("移除", "Remove")}
                      </button>
                    </>
                  )}
                </div>
                {pendingRemove && (
                  <div className="d-machine-confirm d-machine-plugin-confirm" role="status" aria-live="polite" data-lf-plugin-remove-panel="true">
                    {tr(
                      `确认移除插件 ${plugin.name || ns}？移除后它的工具将不再提供给 AI。`,
                      `Remove plugin ${plugin.name || ns}? Its tools will no longer be offered to AI.`
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}

      {notice !== null && (
        <p className="d-machine-note is-green" role="status" aria-live="polite" data-lf-plugins-notice="true">
          {notice}
        </p>
      )}
    </section>
  );
}

// ── Tools page: long-term memory card (read-only) ────────────────────────────────────────────

function memoryStamp(entry: MemoryEntry, tr: Tr): string | null {
  if (entry.updatedAt !== null) {
    return tr(`更新于 ${formatLocalDate(entry.updatedAt * 1000)}`, `Updated ${formatLocalDate(entry.updatedAt * 1000)}`);
  }
  if (entry.createdAt !== null) {
    return tr(`创建于 ${formatLocalDate(entry.createdAt * 1000)}`, `Created ${formatLocalDate(entry.createdAt * 1000)}`);
  }
  return null;
}

function MemoryCard({
  grant,
  deviceId,
  deviceOnline
}: {
  grant: Grant;
  deviceId: string;
  deviceOnline?: boolean;
}) {
  const tr = useTr();
  const grantRef = useRef(grant);
  grantRef.current = grant;

  const [entries, setEntries] = useState<MemoryEntry[] | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [applied, setApplied] = useState("");

  const loadTicket = useRef(0);

  const load = useCallback(async (needle: string) => {
    const ticket = ++loadTicket.current;
    setLoading(true);
    setError(null);
    setApplied(needle.trim());
    try {
      const answer = await readMemory(grantRef.current, needle);
      if (ticket !== loadTicket.current) return;
      if (!answer.ok) {
        setEntries(null);
        setError(answer.error?.trim() ?? "");
        return;
      }
      setEntries(answer.entries);
    } catch (cause) {
      if (ticket !== loadTicket.current) return;
      setEntries(null);
      setError(errorText(cause));
    } finally {
      if (ticket === loadTicket.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    setEntries(null);
    setError(null);
    setQuery("");
    setApplied("");
    void load("");
    return () => {
      loadTicket.current += 1;
    };
  }, [deviceId, load]);

  const submitSearch = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    void load(query);
  };

  const clearSearch = () => {
    setQuery("");
    void load("");
  };

  let body: ReactNode;
  if (loading) {
    body = (
      <p className="d-machine-state" role="status" data-lf-memory-loading="true">
        {tr("正在读取长期记忆…", "Reading long-term memory…")}
      </p>
    );
  } else if (error !== null) {
    body = (
      <div className="d-machine-error" role="alert" data-lf-memory-error="true">
        <span>
          {tr("记忆读取失败：", "Could not read memory: ")}
          {error !== "" ? error : tr("机器没有说明原因。", "The machine gave no reason.")}
        </span>
        <button type="button" className="d-machine-btn" data-lf-memory-retry="true" onClick={() => void load(applied)}>
          {tr("重试", "Retry")}
        </button>
      </div>
    );
  } else if (entries === null) {
    body = (
      <p className="d-machine-state" role="status">
        {tr("正在读取长期记忆…", "Reading long-term memory…")}
      </p>
    );
  } else if (entries.length === 0) {
    body =
      applied !== "" ? (
        <div className="d-machine-empty" data-lf-memory-nomatch="true">
          <p>{tr("没有匹配的记忆", "No matching memories")}</p>
          <button type="button" className="d-machine-btn" data-lf-memory-clear="true" onClick={clearSearch}>
            {tr("清除搜索", "Clear search")}
          </button>
        </div>
      ) : (
        <div className="d-machine-empty" data-lf-memory-empty="true">
          <p>{tr("还没有保存的长期记忆", "No long-term memories saved yet")}</p>
        </div>
      );
  } else {
    body = (
      <div className="d-machine-memory-list" data-lf-memory-list="true">
        {entries.map((entry) => {
          const stamp = memoryStamp(entry, tr);
          return (
            <article className="d-machine-memory-row" key={entry.id} data-lf-memory-row={entry.id}>
              <div className="d-machine-memory-title">{entry.title}</div>
              {entry.content !== "" && (
                <p className="d-machine-memory-content" title={entry.content}>
                  {entry.content}
                </p>
              )}
              {(entry.tags.length > 0 || stamp !== null) && (
                <div className="d-machine-memory-meta">
                  {entry.tags.map((tag) => (
                    <span className="d-machine-memory-tag" key={tag}>
                      {tag}
                    </span>
                  ))}
                  {stamp !== null && (
                    <span className="d-machine-memory-date" data-lf-memory-date="true">
                      {stamp}
                    </span>
                  )}
                </div>
              )}
            </article>
          );
        })}
      </div>
    );
  }

  return (
    <section className="d-machine-card d-machine-memory-card" data-lf-memory-card="true" aria-labelledby="d-machine-memory-title">
      <div className="d-machine-card-head">
        <div className="d-machine-card-heading">
          <h2 id="d-machine-memory-title">{tr("长期记忆", "Long-term memory")}</h2>
          <p className="d-machine-sub">
            {tr(
              "这台机器为 AI 保存的事实；这里只读检索。",
              "Facts this machine keeps for AI; this view is read-only search."
            )}
          </p>
        </div>
      </div>

      {deviceOnline === false && (
        <p
          className="d-machine-note is-amber"
          role="status"
          data-lf-machine-offline-notice="true"
          data-lf-memory-offline-notice="true"
        >
          {tr(
            "这台机器当前离线；记忆与插件操作可能不可用。",
            "This machine is offline; memory and plugin actions may be unavailable."
          )}
        </p>
      )}

      <form
        className="d-machine-search-row"
        role="search"
        aria-label={tr("搜索长期记忆", "Search long-term memory")}
        onSubmit={submitSearch}
      >
        <input
          type="search"
          className="d-machine-search-input"
          placeholder={tr("搜索记忆标题、内容或标签…", "Search memory titles, content or tags…")}
          aria-label={tr("搜索长期记忆", "Search long-term memory")}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          data-lf-memory-search="true"
        />
        <button type="submit" className="d-machine-btn" data-lf-memory-submit="true">
          {tr("搜索", "Search")}
        </button>
      </form>

      {body}

      <p className="d-machine-hint" data-lf-memory-note="true">
        {tr(
          "记忆只保存在本机；写入由 AI 在任务中完成，这里只读。",
          "Memory is stored only on this machine; AI writes it during tasks, and this view is read-only."
        )}
      </p>
    </section>
  );
}

// ── Tools page entry ─────────────────────────────────────────────────────────────────────────

function DMachineToolsBody(props: DMachineToolsPageProps) {
  return (
    <div className="d-machine-page d-machine-tools" data-lf-machine-tools="true">
      <div className="d-machine-grid">
        <div className="d-machine-col-main">
          <ToolsCatalogueCard />
        </div>
        <div className="d-machine-col-side">
          <PluginsCard device={props.device} />
          <MemoryCard grant={props.grant} deviceId={props.device.id} deviceOnline={props.deviceOnline} />
        </div>
      </div>
    </div>
  );
}

/**
 * 本机 · 工具: tool catalogue, installed plugins and long-term memory. A remote machine gets the
 * read-only notice instead and none of the cards mount, so no API is called.
 */
export function DMachineToolsPage(props: DMachineToolsPageProps): JSX.Element {
  if (props.remote) {
    return <MachineRemoteNotice device={props.device} onBack={props.onBack} onAccess={props.onAccess} />;
  }
  return <DMachineToolsBody {...props} />;
}

// ── System page: host-fact formatting ────────────────────────────────────────────────────────

type HostOs = NonNullable<HostFacts["os"]>;

/** The short host line the status card shows: `Windows 11`, `linux 6.8.0`. */
function osShort(os: HostOs | undefined): string | null {
  if (!os) return null;
  const name = os.name?.trim() ?? "";
  const release = os.release?.trim() ?? "";
  const version = os.version?.trim() ?? "";
  if (release !== "") return release;
  const joined = [name, version].filter((part) => part !== "").join(" ");
  return joined === "" ? null : joined;
}

/** The facts-card system line: `Windows 11 · 10.0.26100`, `linux 6.8.0`. */
function osFull(os: HostOs | undefined): string | null {
  if (!os) return null;
  const name = os.name?.trim() ?? "";
  const release = os.release?.trim() ?? "";
  const version = os.version?.trim() ?? "";
  const parts: string[] = [];
  if (release !== "") {
    const releaseHasName = name !== "" && release.toLowerCase().startsWith(name.toLowerCase());
    if (name !== "" && !releaseHasName) parts.push(name);
    parts.push(release);
    if (version !== "" && version !== release) parts.push(version);
  } else {
    if (name !== "") parts.push(name);
    if (version !== "") parts.push(version);
  }
  return parts.length === 0 ? null : parts.join(" · ");
}

function coreCount(facts: HostFacts): number | null {
  const cores = facts.cpu?.cores;
  return typeof cores === "number" && Number.isFinite(cores) && cores > 0 ? cores : null;
}

function memoryTotal(facts: HostFacts): number | null {
  const total = facts.memory?.total_bytes;
  return typeof total === "number" && Number.isFinite(total) && total > 0 ? total : null;
}

function memoryAvailable(facts: HostFacts): number | null {
  const available = facts.memory?.available_bytes;
  return typeof available === "number" && Number.isFinite(available) && available >= 0 ? available : null;
}

/** `6 核 · 16 GB 内存` for the 这台主机 status card, only from reported facts. */
function hostStatNote(facts: HostFacts, tr: Tr): string {
  const parts: string[] = [];
  const cores = coreCount(facts);
  if (cores !== null) parts.push(tr(`${cores} 核`, `${cores} ${cores === 1 ? "core" : "cores"}`));
  const total = memoryTotal(facts);
  if (total !== null) parts.push(tr(`${formatBytes(total)} 内存`, `${formatBytes(total)} memory`));
  return parts.length === 0 ? tr("未报告", "Not reported") : parts.join(" · ");
}

type FactRow = { key: string; label: string; value: string; mono?: boolean };

/** The read-only machine facts grid, built only from `host.facts`' own values. */
function buildFactRows(facts: HostFacts, deviceName: string | null, tr: Tr): FactRow[] {
  const hostname = (facts.machine ?? "").trim() || (deviceName ?? "").trim() || "—";
  const system = osFull(facts.os) ?? "—";
  const arch = facts.os?.arch?.trim() || "—";
  const cores = coreCount(facts);
  const cpu = cores === null ? "—" : tr(`${cores} 核`, `${cores} ${cores === 1 ? "core" : "cores"}`);
  const total = memoryTotal(facts);
  const available = memoryAvailable(facts);
  const memory =
    total !== null
      ? tr(
          `${formatBytes(total)} · 可用 ${available !== null ? formatBytes(available) : "—"}`,
          `${formatBytes(total)} · ${available !== null ? formatBytes(available) : "—"} available`
        )
      : available !== null
        ? tr(`可用 ${formatBytes(available)}`, `${formatBytes(available)} available`)
        : "—";

  const disks = Array.isArray(facts.disks)
    ? facts.disks.filter((disk): disk is NonNullable<typeof disk> => disk !== null && typeof disk === "object")
    : [];
  const diskText =
    disks.length === 0
      ? "—"
      : disks
          .map((disk) => {
            const name = typeof disk.name === "string" && disk.name.trim() !== "" ? disk.name.trim() : tr("磁盘", "Disk");
            const totalBytes =
              typeof disk.total_bytes === "number" && Number.isFinite(disk.total_bytes) && disk.total_bytes > 0
                ? disk.total_bytes
                : null;
            const freeBytes =
              typeof disk.free_bytes === "number" && Number.isFinite(disk.free_bytes) && disk.free_bytes >= 0
                ? disk.free_bytes
                : null;
            return `${name} · ${freeBytes !== null ? formatBytes(freeBytes) : "—"} / ${totalBytes !== null ? formatBytes(totalBytes) : "—"}`;
          })
          .join(tr("；", "; "));

  const helper = facts.helper;
  let helperText: string;
  if (helper === undefined || helper === null) {
    helperText = tr("未报告", "Not reported");
  } else if (helper.registered === true) {
    const pid = typeof helper.pid === "number" && Number.isFinite(helper.pid) ? helper.pid : null;
    helperText = pid !== null ? tr(`已注册 · PID ${pid}`, `Registered · PID ${pid}`) : tr("已注册", "Registered");
  } else if (helper.registered === false) {
    helperText = tr("未注册", "Not registered");
  } else {
    helperText = tr("未报告", "Not reported");
  }

  const boot = Array.isArray(facts.restarts) && facts.restarts.length > 0 ? facts.restarts[0] : null;
  let restartText: string;
  if (boot === null || typeof boot !== "object" || typeof boot.at_ms !== "number" || !Number.isFinite(boot.at_ms)) {
    restartText = tr("未报告", "Not reported");
  } else {
    const ver = typeof boot.version === "string" ? withV(boot.version) : null;
    restartText = `${formatLocalMoment(boot.at_ms)}${ver !== null ? ` · ${ver}` : ""}`;
  }

  return [
    { key: "hostname", label: tr("主机名", "Host name"), value: hostname, mono: true },
    { key: "system", label: tr("系统", "System"), value: system },
    { key: "arch", label: tr("架构", "Architecture"), value: arch, mono: true },
    { key: "cpu", label: tr("处理器", "CPU"), value: cpu },
    { key: "memory", label: tr("内存", "Memory"), value: memory },
    { key: "disks", label: tr("磁盘", "Disks"), value: diskText },
    { key: "helper", label: tr("启动助手", "Launch helper"), value: helperText },
    { key: "restart", label: tr("最近启动", "Last boot"), value: restartText, mono: true }
  ];
}

// ── System page: background processes ────────────────────────────────────────────────────────

type ProcessRow = { pid: number; name: string; memory_kb: number };

/** The names the device refuses to end (the same set `SystemPage.tsx` draws as protected). */
const PROTECTED_PROCESS_NAMES: ReadonlySet<string> = new Set([
  "system",
  "system idle process",
  "registry",
  "memory compression",
  "secure system",
  "smss.exe",
  "csrss.exe",
  "wininit.exe",
  "services.exe",
  "lsass.exe",
  "winlogon.exe",
  "systemd",
  "init",
  "launchd",
  "kthreadd"
]);

/** Summrise's own service and launcher are shown as protected with a title, not offered for kill. */
const SERVICE_PROCESS_NAMES: ReadonlySet<string> = new Set(["summrise-device", "summrise-launch"]);

type Protection = "system" | "service" | null;

function protectionOf(row: { pid: number; name: string }): Protection {
  if (row.pid === 0 || row.pid === 1 || row.pid === 4) return "system";
  const lower = row.name.trim().toLowerCase();
  if (PROTECTED_PROCESS_NAMES.has(lower)) return "system";
  if (SERVICE_PROCESS_NAMES.has(lower.replace(/\.exe$/, ""))) return "service";
  return null;
}

function numeric(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

/** `system.process_list` answers a JSON array; an object carrying `processes` is accepted too. */
function parseProcessList(text: string): ProcessRow[] | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return null;
  }
  let list: unknown;
  if (Array.isArray(parsed)) {
    list = parsed;
  } else if (parsed !== null && typeof parsed === "object") {
    const wrapped = (parsed as { processes?: unknown }).processes;
    if (Array.isArray(wrapped)) list = wrapped;
    else return null;
  } else {
    return null;
  }
  const rows: ProcessRow[] = [];
  for (const item of list as unknown[]) {
    if (item === null || typeof item !== "object" || Array.isArray(item)) continue;
    const raw = item as Record<string, unknown>;
    const pid = numeric(raw.pid);
    if (pid === null || !Number.isInteger(pid) || pid < 0) continue;
    const name = typeof raw.name === "string" && raw.name.trim() !== "" ? raw.name.trim() : `PID ${pid}`;
    const kb = numeric(raw.memory_kb);
    rows.push({ pid, name, memory_kb: kb !== null && kb > 0 ? kb : 0 });
  }
  return rows;
}

type KillFailure = { pid: number; reason: string };
type KillReport = { killed: number[]; failed: KillFailure[] };

/** `system.process_kill` answers `{killed: number[], failed: [{pid, reason}]}`. */
function parseKillReport(text: string): KillReport | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return null;
  }
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) return null;
  const raw = parsed as Record<string, unknown>;
  const killed = Array.isArray(raw.killed)
    ? raw.killed.map(numeric).filter((pid): pid is number => pid !== null)
    : [];
  const failed: KillFailure[] = [];
  if (Array.isArray(raw.failed)) {
    for (const item of raw.failed) {
      if (item === null || typeof item !== "object") continue;
      const entry = item as Record<string, unknown>;
      const pid = numeric(entry.pid);
      if (pid === null) continue;
      failed.push({ pid, reason: typeof entry.reason === "string" ? entry.reason.trim() : "" });
    }
  }
  return { killed, failed };
}

type ProcessLoadError = { kind: "parse" } | { kind: "transport"; detail: string };
type ProcessActionError =
  | { pid: number; kind: "parse" }
  | { pid: number; kind: "unconfirmed" }
  | { pid: number; kind: "failed"; reason: string }
  | { pid: number; kind: "transport"; detail: string };

function processMemoryLabel(memory_kb: number): string {
  if (!(memory_kb > 0)) return "0 MB";
  const mb = Math.round((memory_kb / 1024) * 10) / 10;
  return `${mb} MB`;
}

const PROCESS_ROW_LIMIT = 80;

// ── System page body ─────────────────────────────────────────────────────────────────────────

function DMachineSystemBody(props: DMachineSystemPageProps) {
  const tr = useTr();
  const { device, version, snapshotVersion, joined, groupName, onGroup, onAccess, onBack } = props;
  const online = props.deviceOnline !== false;
  const offline = !online;

  const grantRef = useRef(props.grant);
  grantRef.current = props.grant;

  // ── Host facts (feeds both the 这台主机 stat and the 机器事实 card) ─────────────────────────
  const [facts, setFacts] = useState<HostFacts | null>(null);
  const [factsLoading, setFactsLoading] = useState(true);
  const [factsError, setFactsError] = useState<string | null>(null);
  const factsLife = useRef(0);
  const factsTicket = useRef(0);

  const loadFacts = useCallback(async () => {
    const ticket = ++factsTicket.current;
    setFactsLoading(true);
    setFactsError(null);
    try {
      const next = await readHostFacts(grantRef.current);
      if (ticket !== factsTicket.current) return;
      setFacts(next);
    } catch (cause) {
      if (ticket !== factsTicket.current) return;
      setFactsError(hostFactsFailure(cause));
    } finally {
      if (ticket === factsTicket.current) setFactsLoading(false);
    }
  }, []);

  useEffect(() => {
    const mine = ++factsLife.current;
    setFacts(null);
    setFactsError(null);
    setFactsLoading(true);
    void loadFacts();
    return () => {
      if (factsLife.current === mine) {
        factsLife.current += 1;
        factsTicket.current += 1;
      }
    };
  }, [device.id, loadFacts]);

  // ── App restart ───────────────────────────────────────────────────────────────────────────
  const [restartOpen, setRestartOpen] = useState(false);
  const [restartBusy, setRestartBusy] = useState(false);
  const [restartDone, setRestartDone] = useState(false);
  const [restartError, setRestartError] = useState<string | null>(null);
  const restartLife = useRef(0);
  const restartBusyRef = useRef(false);
  const restartDoneRef = useRef(false);

  useEffect(() => {
    const mine = ++restartLife.current;
    restartBusyRef.current = false;
    restartDoneRef.current = false;
    setRestartOpen(false);
    setRestartBusy(false);
    setRestartDone(false);
    setRestartError(null);
    return () => {
      if (restartLife.current === mine) restartLife.current += 1;
    };
  }, [device.id]);

  const openRestart = () => {
    if (offline || restartBusyRef.current || restartDoneRef.current || restartOpen) return;
    setRestartError(null);
    setRestartOpen(true);
  };

  const cancelRestart = () => {
    if (restartBusyRef.current) return;
    setRestartOpen(false);
    setRestartError(null);
  };

  const confirmRestart = async () => {
    if (offline || restartBusyRef.current || restartDoneRef.current) return;
    const mine = restartLife.current;
    restartBusyRef.current = true;
    setRestartBusy(true);
    setRestartError(null);
    try {
      const text = await callTool(grantRef.current, "host.restart", {});
      if (mine !== restartLife.current) return;
      let restarting: unknown;
      try {
        const parsed: unknown = JSON.parse(text);
        restarting =
          parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
            ? (parsed as { restarting?: unknown }).restarting
            : undefined;
      } catch {
        restarting = undefined;
      }
      if (restarting !== true) {
        setRestartError(
          tr(
            "机器没有返回 restarting: true，不能确认重启。",
            "The machine did not answer restarting: true, so the restart is not confirmed."
          )
        );
        return;
      }
      restartDoneRef.current = true;
      setRestartOpen(false);
      setRestartDone(true);
      setRestartError(null);
    } catch (cause) {
      if (mine !== restartLife.current) return;
      setRestartError(errorDetail(cause, tr));
    } finally {
      if (mine === restartLife.current) {
        restartBusyRef.current = false;
        setRestartBusy(false);
      }
    }
  };

  // ── Processes ─────────────────────────────────────────────────────────────────────────────
  const [processes, setProcesses] = useState<ProcessRow[] | null>(null);
  const [processesLoading, setProcessesLoading] = useState(!offline);
  const [processesError, setProcessesError] = useState<ProcessLoadError | null>(null);
  const [processQuery, setProcessQuery] = useState("");
  const [confirmPid, setConfirmPid] = useState<number | null>(null);
  const [killingPid, setKillingPid] = useState<number | null>(null);
  const [processActionError, setProcessActionError] = useState<ProcessActionError | null>(null);
  const [processNotice, setProcessNotice] = useState<{ pid: number; name: string } | null>(null);
  const processLife = useRef(0);
  const processTicket = useRef(0);

  const loadProcesses = useCallback(async () => {
    const ticket = ++processTicket.current;
    setProcessesLoading(true);
    setProcessesError(null);
    try {
      const text = await callTool(grantRef.current, "system.process_list", {});
      if (ticket !== processTicket.current) return;
      const rows = parseProcessList(text);
      if (rows === null) {
        setProcessesError({ kind: "parse" });
        return;
      }
      setProcesses(rows);
    } catch (cause) {
      if (ticket !== processTicket.current) return;
      setProcessesError({ kind: "transport", detail: errorText(cause) });
    } finally {
      if (ticket === processTicket.current) setProcessesLoading(false);
    }
  }, []);

  useEffect(() => {
    const mine = ++processLife.current;
    processTicket.current += 1;
    setProcesses(null);
    setProcessesError(null);
    setProcessesLoading(!offline);
    setProcessQuery("");
    setConfirmPid(null);
    setKillingPid(null);
    setProcessActionError(null);
    setProcessNotice(null);
    if (!offline) void loadProcesses();
    return () => {
      if (processLife.current === mine) {
        processLife.current += 1;
        processTicket.current += 1;
      }
    };
  }, [device.id, offline, loadProcesses]);

  const refreshProcesses = () => {
    if (offline || processesLoading) return;
    setProcessNotice(null);
    setConfirmPid(null);
    setProcessActionError(null);
    void loadProcesses();
  };

  const changeProcessQuery = (value: string) => {
    setProcessQuery(value);
    setConfirmPid(null);
    setProcessActionError(null);
  };

  const openKill = (row: ProcessRow) => {
    if (offline || killingPid !== null) return;
    setConfirmPid(row.pid);
    setProcessActionError(null);
    setProcessNotice(null);
  };

  const cancelKill = () => {
    if (killingPid !== null) return;
    setConfirmPid(null);
    setProcessActionError(null);
  };

  const confirmKill = async (target: ProcessRow) => {
    if (offline || killingPid !== null) return;
    const mine = processLife.current;
    setKillingPid(target.pid);
    setProcessActionError(null);
    setProcessNotice(null);
    try {
      const text = await callTool(grantRef.current, "system.process_kill", { pid: target.pid });
      if (mine !== processLife.current) return;
      const report = parseKillReport(text);
      if (report === null) {
        setProcessActionError({ pid: target.pid, kind: "parse" });
        return;
      }
      const failure = report.failed.find((entry) => entry.pid === target.pid) ?? report.failed[0];
      if (failure !== undefined) {
        setProcessActionError({ pid: target.pid, kind: "failed", reason: failure.reason });
        return;
      }
      if (!report.killed.includes(target.pid)) {
        setProcessActionError({ pid: target.pid, kind: "unconfirmed" });
        return;
      }
      setConfirmPid(null);
      setProcessNotice({ pid: target.pid, name: target.name });
      void loadProcesses();
    } catch (cause) {
      if (mine !== processLife.current) return;
      setProcessActionError({ pid: target.pid, kind: "transport", detail: errorText(cause) });
    } finally {
      if (mine === processLife.current) setKillingPid(null);
    }
  };

  // ── Derived view state ────────────────────────────────────────────────────────────────────
  const onlineWord = online ? tr("运行中", "Running") : tr("离线", "Offline");
  const serviceNote = online
    ? joined
      ? tr("群组内直连", "Direct in group")
      : tr("仅本机", "This machine only")
    : tr("本机页面", "Local page");
  const versionTag = withV(version);
  const snapshotNote =
    snapshotVersion !== null && snapshotVersion !== version
      ? tr(`页面快照 ${snapshotVersion}`, `Page snapshot ${snapshotVersion}`)
      : tr("来自当前机器", "From the current machine");

  let hostValue: string;
  if (facts !== null) {
    hostValue = osShort(facts.os) ?? tr("未报告", "Not reported");
  } else if (factsLoading) {
    hostValue = tr("读取中…", "Reading…");
  } else {
    hostValue = "—";
  }
  const hostNote =
    facts !== null
      ? hostStatNote(facts, tr)
      : factsLoading
        ? ""
        : tr("读取失败", "Read failed");

  const groupValue = joined
    ? groupName !== null && groupName.trim() !== ""
      ? tr(`已连接 ${groupName}`, `Connected to ${groupName}`)
      : tr("已连接", "Connected")
    : tr("未加入群组", "Not in a group");
  const groupNote = joined
    ? tr("本机角色见接入与策略", "See Access & policy for this machine's role")
    : tr("本机模式", "Local mode");

  const factRows = facts !== null ? buildFactRows(facts, device.name, tr) : [];

  const normalizedProcessQuery = processQuery.trim().toLowerCase();
  const allProcesses = processes ?? [];
  const filteredProcesses =
    normalizedProcessQuery === ""
      ? allProcesses
      : allProcesses.filter(
          (row) =>
            row.name.toLowerCase().includes(normalizedProcessQuery) ||
            String(row.pid).includes(normalizedProcessQuery)
        );
  const visibleProcesses = filteredProcesses.slice(0, PROCESS_ROW_LIMIT);
  const truncatedProcesses = filteredProcesses.length > PROCESS_ROW_LIMIT;

  const processActionMessage = (row: ProcessRow): string => {
    const error = processActionError;
    if (error === null || error.pid !== row.pid) return "";
    switch (error.kind) {
      case "parse":
        return tr(
          "没有确认到结束：机器返回的内容无法解析。",
          "Ending the process was not confirmed: the machine's answer could not be read."
        );
      case "unconfirmed":
        return tr(
          `没有确认到结束：${row.name} (PID ${row.pid}) 可能仍在运行。`,
          `Ending ${row.name} (PID ${row.pid}) was not confirmed; it may still be running.`
        );
      case "failed":
        return tr(
          `结束失败：${row.name} (PID ${row.pid})：${error.reason !== "" ? error.reason : "机器没有说明原因。"}`,
          `Failed to end ${row.name} (PID ${row.pid}): ${error.reason !== "" ? error.reason : "the machine gave no reason."}`
        );
      case "transport":
        return tr("结束失败：", "Failed to end the process: ") + (error.detail !== "" ? error.detail : tr("机器没有说明原因。", "The machine gave no reason."));
      default:
        return "";
    }
  };

  // ── Render: top status row ────────────────────────────────────────────────────────────────
  const stats = (
    <div className="d-machine-stats" data-lf-system-stats="true">
      <div className={"d-machine-stat" + (online ? "" : " is-offline")} data-lf-system-stat="service">
        <div className="d-machine-stat-label">{tr("服务状态", "Service status")}</div>
        <div className={"d-machine-stat-value" + (online ? "" : " is-amber")} data-lf-system-stat-value="service">
          {onlineWord}
          {versionTag !== null && <span className="d-machine-stat-ver">{versionTag}</span>}
        </div>
        <div className="d-machine-stat-note" data-lf-system-stat-note="service">
          {serviceNote}
        </div>
      </div>

      <div className="d-machine-stat" data-lf-system-stat="app-version">
        <div className="d-machine-stat-label">{tr("应用版本", "App version")}</div>
        <div className="d-machine-stat-value" data-lf-system-stat-value="app-version">
          {version ?? "—"}
        </div>
        <div className="d-machine-stat-note" data-lf-system-stat-note="app-version">
          {snapshotNote}
        </div>
      </div>

      <div className="d-machine-stat" data-lf-system-stat="host">
        <div className="d-machine-stat-label">{tr("这台主机", "This host")}</div>
        <div className="d-machine-stat-value" data-lf-system-stat-value="host">
          {hostValue}
        </div>
        <div className="d-machine-stat-note" data-lf-system-stat-note="host">
          {hostNote}
        </div>
      </div>

      <div className="d-machine-stat" data-lf-system-stat="group">
        <div className="d-machine-stat-label">{tr("群组", "Group")}</div>
        <div className="d-machine-stat-value" data-lf-system-stat-value="group">
          {groupValue}
        </div>
        <div className="d-machine-stat-note" data-lf-system-stat-note="group">
          {groupNote}
        </div>
      </div>
    </div>
  );

  // ── Render: application / restart card ────────────────────────────────────────────────────
  const appCard = (
    <section className="d-machine-card" data-lf-app-card="true" aria-labelledby="d-machine-app-title">
      <div className="d-machine-card-head">
        <div className="d-machine-card-heading">
          <h2 id="d-machine-app-title">{tr("应用与更新", "App & updates")}</h2>
          <p className="d-machine-sub">
            {tr(
              "这台机器上运行的 Summrise 应用；重启会中断正在运行的任务。",
              "The Summrise app running on this machine; restarting it interrupts running tasks."
            )}
          </p>
        </div>
      </div>

      <dl className="d-machine-meta-grid">
        <div>
          <dt>{tr("当前版本", "Current version")}</dt>
          <dd data-lf-app-version="true">{version ?? "—"}</dd>
        </div>
        <div>
          <dt>{tr("页面快照", "Page snapshot")}</dt>
          <dd data-lf-app-snapshot="true">{snapshotVersion ?? "—"}</dd>
        </div>
        <div>
          <dt>{tr("运行信息", "Runtime")}</dt>
          <dd data-lf-app-runtime="true">{onlineWord}</dd>
        </div>
      </dl>

      {offline && (
        <p className="d-machine-note is-amber" role="status" data-lf-restart-offline="true">
          {tr("这台机器当前离线；重启应用不可用。", "This machine is offline; the app cannot be restarted here.")}
        </p>
      )}

      <div className="d-machine-actions d-machine-app-actions">
        <button
          type="button"
          className="d-machine-btn"
          data-lf-machine-restart="true"
          disabled={offline || restartOpen || restartBusy || restartDone}
          onClick={openRestart}
        >
          {tr("重启应用", "Restart app")}
        </button>
        <button type="button" className="d-machine-btn" data-lf-system-access="true" onClick={onAccess}>
          {tr("查看接入与策略", "View access & policy")}
        </button>
      </div>

      {restartOpen && !restartDone && (
        <div className="d-machine-confirm" role="status" aria-live="polite" data-lf-machine-restart-panel="true">
          <p className="d-machine-warn" data-lf-machine-restart-warning="true">
            {tr(
              "重启会中断这台机器上的终端、浏览器页面和进行中的 AI 任务；建议在任务结束后操作。",
              "Restarting interrupts terminals, browser pages and in-progress AI tasks on this machine; do this after tasks finish."
            )}
          </p>
          {restartError !== null && (
            <p className="d-machine-inline-error" role="alert" data-lf-machine-restart-error="true">
              {tr("没有确认到重启：", "Restart not confirmed: ")}
              {restartError}
            </p>
          )}
          <div className="d-machine-actions">
            <button
              type="button"
              className="d-machine-btn confirm"
              data-lf-machine-restart-confirm="true"
              disabled={restartBusy || offline}
              onClick={() => void confirmRestart()}
            >
              {restartBusy ? tr("正在请求重启…", "Requesting restart…") : tr("确认重启", "Confirm restart")}
            </button>
            <button
              type="button"
              className="d-machine-btn"
              data-lf-machine-restart-cancel="true"
              disabled={restartBusy}
              onClick={cancelRestart}
            >
              {tr("取消", "Cancel")}
            </button>
          </div>
        </div>
      )}

      {restartDone && (
        <p className="d-machine-note is-green" role="status" aria-live="polite" data-lf-machine-restart-status="true">
          {tr(
            "已请求重启；应用恢复后需要刷新页面。",
            "Restart requested; refresh this page once the app is back."
          )}
        </p>
      )}
    </section>
  );

  // ── Render: machine facts card ────────────────────────────────────────────────────────────
  const factsCard = (
    <section className="d-machine-card" data-lf-facts-card="true" aria-labelledby="d-machine-facts-title">
      <div className="d-machine-card-head">
        <div className="d-machine-card-heading">
          <h2 id="d-machine-facts-title">{tr("机器事实", "Machine facts")}</h2>
          <p className="d-machine-sub">
            {tr(
              "这台机器自己报告的身份、系统与数据目录。",
              "Identity, system and directories this machine reports about itself."
            )}
          </p>
        </div>
        <div className="d-machine-head-actions">
          <button
            type="button"
            className="d-machine-btn"
            data-lf-facts-refresh="true"
            disabled={factsLoading}
            onClick={() => void loadFacts()}
          >
            {factsLoading ? tr("读取中…", "Reading…") : tr("刷新", "Refresh")}
          </button>
        </div>
      </div>

      {factsError !== null && (
        <div className="d-machine-error" role="alert" data-lf-facts-error="true">
          <span>{factsError}</span>
          <button type="button" className="d-machine-btn" data-lf-facts-retry="true" onClick={() => void loadFacts()}>
            {tr("重试", "Retry")}
          </button>
        </div>
      )}

      {factsLoading && facts === null ? (
        <p className="d-machine-state" role="status" data-lf-facts-loading="true">
          {tr("正在读取机器事实…", "Reading machine facts…")}
        </p>
      ) : facts !== null ? (
        <>
          {factsLoading && (
            <p className="d-machine-state" role="status" data-lf-facts-refreshing="true">
              {tr("正在刷新机器事实…", "Refreshing machine facts…")}
            </p>
          )}
          <dl className="d-machine-fact-grid" data-lf-facts-grid="true">
            {factRows.map((row) => (
              <div className="d-machine-fact" key={row.key} data-lf-fact={row.key}>
                <dt>{row.label}</dt>
                <dd className={row.mono ? "d-machine-mono" : undefined} data-lf-fact-value={row.key}>
                  {row.value}
                </dd>
              </div>
            ))}
          </dl>
        </>
      ) : null}
    </section>
  );

  // ── Render: processes card ────────────────────────────────────────────────────────────────
  let processBody: ReactNode;
  if (offline) {
    processBody = (
      <p className="d-machine-note is-amber" role="status" data-lf-processes-offline="true">
        {tr(
          "这台机器当前离线；暂时无法读取或结束进程。",
          "This machine is offline; processes cannot be listed or ended right now."
        )}
      </p>
    );
  } else if (processesLoading && processes === null) {
    processBody = (
      <p className="d-machine-state" role="status" data-lf-processes-loading="true">
        {tr("正在读取进程列表…", "Reading the process list…")}
      </p>
    );
  } else if (processes !== null && allProcesses.length === 0) {
    processBody = (
      <div className="d-machine-empty" data-lf-processes-empty="true">
        <p>{tr("没有可显示的进程", "No processes to show")}</p>
      </div>
    );
  } else if (processes !== null && filteredProcesses.length === 0) {
    processBody = (
      <div className="d-machine-empty" data-lf-processes-nomatch="true">
        <p>{tr("没有匹配的进程", "No processes match the filter")}</p>
        <button
          type="button"
          className="d-machine-btn"
          data-lf-processes-clear="true"
          onClick={() => changeProcessQuery("")}
        >
          {tr("清除过滤", "Clear filter")}
        </button>
      </div>
    );
  } else if (processes !== null) {
    processBody = (
      <div className="d-machine-process-scroll">
        <div className="d-machine-process-head" aria-hidden="true">
          <span>{tr("进程", "Process")}</span>
          <span>PID</span>
          <span>{tr("内存", "Memory")}</span>
          <span>{tr("操作", "Action")}</span>
        </div>
        {visibleProcesses.map((row, index) => {
          const protection = protectionOf(row);
          const confirming = confirmPid === row.pid;
          const confirmingRow = confirming ? row : null;
          return (
            <div className="d-machine-process-item" key={`${row.pid}-${index}`}>
              <div className="d-machine-process-row" data-lf-process-row={row.pid}>
                <span className="d-machine-process-name" title={row.name}>
                  {row.name}
                </span>
                <span className="d-machine-process-pid">{row.pid}</span>
                <span className="d-machine-process-mem">{processMemoryLabel(row.memory_kb)}</span>
                <span className="d-machine-process-action">
                  {protection !== null ? (
                    <span
                      className="d-machine-tag is-neutral"
                      data-lf-process-protected={row.pid}
                      title={
                        protection === "service"
                          ? tr("Summrise 服务进程受保护，不能在这里结束。", "A Summrise service process; it is protected and cannot be ended here.")
                          : tr("系统保护进程，不能在这里结束。", "A protected system process; it cannot be ended here.")
                      }
                    >
                      {tr("受保护", "Protected")}
                    </span>
                  ) : (
                    <button
                      type="button"
                      className="d-machine-btn"
                      data-lf-process-kill={row.pid}
                      disabled={killingPid !== null || offline}
                      onClick={() => openKill(row)}
                    >
                      {tr("结束", "End")}
                    </button>
                  )}
                </span>
              </div>
              {confirmingRow !== null && (
                <div className="d-machine-confirm d-machine-process-confirm" role="status" aria-live="polite" data-lf-process-confirm={row.pid}>
                  <p>
                    {tr(
                      `确认结束 ${row.name} (PID ${row.pid})？结束它会中断它正在执行的操作。`,
                      `End ${row.name} (PID ${row.pid})? Ending it interrupts whatever it is doing.`
                    )}
                  </p>
                  {processActionError !== null && processActionError.pid === row.pid && (
                    <p className="d-machine-inline-error" role="alert" data-lf-process-error={row.pid}>
                      {processActionMessage(row)}
                    </p>
                  )}
                  <div className="d-machine-actions">
                    <button
                      type="button"
                      className="d-machine-btn confirm"
                      data-lf-process-confirm-button={row.pid}
                      disabled={killingPid !== null || offline}
                      onClick={() => void confirmKill(row)}
                    >
                      {killingPid === row.pid ? tr("正在结束…", "Ending…") : tr("确认结束", "Confirm end")}
                    </button>
                    <button
                      type="button"
                      className="d-machine-btn"
                      data-lf-process-cancel={row.pid}
                      disabled={killingPid !== null}
                      onClick={cancelKill}
                    >
                      {tr("取消", "Cancel")}
                    </button>
                  </div>
                </div>
              )}
            </div>
          );
        })}
      </div>
    );
  } else {
    processBody = null;
  }

  const processesCard = (
    <section className="d-machine-card" data-lf-processes-card="true" aria-labelledby="d-machine-processes-title">
      <div className="d-machine-card-head">
        <div className="d-machine-card-heading">
          <h2 id="d-machine-processes-title">{tr("后台进程", "Background processes")}</h2>
          <p className="d-machine-sub">
            {tr(
              "设备服务看到的进程；受保护进程不会被结束，结束前会再次确认。",
              "Processes the device service sees; protected processes cannot be ended, and others are confirmed before ending."
            )}
          </p>
        </div>
        <div className="d-machine-head-actions">
          <button
            type="button"
            className="d-machine-btn"
            data-lf-processes-refresh="true"
            disabled={offline || processesLoading}
            onClick={refreshProcesses}
          >
            {processesLoading && processes !== null ? tr("刷新中…", "Refreshing…") : tr("刷新", "Refresh")}
          </button>
        </div>
      </div>

      {!offline && (
        <div className="d-machine-search-row">
          <input
            type="search"
            className="d-machine-search-input"
            placeholder={tr("过滤进程名或 PID…", "Filter by process name or PID…")}
            aria-label={tr("过滤进程", "Filter processes")}
            value={processQuery}
            onChange={(event) => changeProcessQuery(event.target.value)}
            data-lf-process-search="true"
          />
        </div>
      )}

      {processesError !== null && (
        <div className="d-machine-error" role="alert" data-lf-processes-error="true">
          <span>
            {tr("进程列表读取失败：", "Could not read the process list: ")}
            {processesError.kind === "parse"
              ? tr("机器返回的内容不是进程列表。", "the machine's answer was not a process list.")
              : processesError.detail || tr("机器没有说明原因。", "the machine gave no reason.")}
          </span>
          <button
            type="button"
            className="d-machine-btn"
            data-lf-processes-retry="true"
            disabled={offline}
            onClick={() => {
              setProcessNotice(null);
              void loadProcesses();
            }}
          >
            {tr("重试", "Retry")}
          </button>
        </div>
      )}

      {processes !== null && processesLoading && (
        <p className="d-machine-state" role="status" data-lf-processes-loading="true">
          {tr("正在刷新进程列表…", "Refreshing the process list…")}
        </p>
      )}

      {processNotice !== null && (
        <p className="d-machine-note is-green" role="status" aria-live="polite" data-lf-process-notice="true">
          {tr(`已结束 ${processNotice.name} (PID ${processNotice.pid})`, `Ended ${processNotice.name} (PID ${processNotice.pid})`)}
        </p>
      )}

      {processBody}

      {truncatedProcesses && (
        <p className="d-machine-hint" data-lf-processes-truncated="true">
          {tr(
            `仅显示前 ${PROCESS_ROW_LIMIT} 个进程（共 ${filteredProcesses.length} 个）；可用过滤缩小范围。`,
            `Showing the first ${PROCESS_ROW_LIMIT} processes (of ${filteredProcesses.length}); use the filter to narrow the list.`
          )}
        </p>
      )}
    </section>
  );

  // ── Render: related links (optional compact side card) ───────────────────────────────────
  const linksCard = (
    <section className="d-machine-card" data-lf-system-links="true" aria-labelledby="d-machine-links-title">
      <h2 id="d-machine-links-title">{tr("相关入口", "Related")}</h2>
      <p className="d-machine-sub">
        {tr(
          "接入与策略管理本机页面自身的设置；群组设置不在本页修改。",
          "Access & policy manages this local page's own settings; group settings are not changed here."
        )}
      </p>
      <div className="d-machine-link-list">
        <button type="button" className="d-machine-btn" data-lf-system-links-access="true" onClick={onAccess}>
          {tr("查看接入与策略", "View access & policy")}
        </button>
        {joined && onGroup && (
          <button type="button" className="d-machine-btn" data-lf-system-group="true" onClick={onGroup}>
            {tr("群组", "Group")}
          </button>
        )}
        <button type="button" className="d-machine-btn" data-lf-system-back="true" onClick={onBack}>
          {tr("返回 AI 工作台", "Back to AI workbench")}
        </button>
      </div>
    </section>
  );

  return (
    <div className="d-machine-page d-machine-system" data-lf-machine-system="true">
      {stats}
      <div className="d-machine-grid">
        <div className="d-machine-col-main">
          {appCard}
          {factsCard}
          {processesCard}
        </div>
        <aside className="d-machine-col-side">{linksCard}</aside>
      </div>
    </div>
  );
}

/**
 * 本机 · 机器: service status, app restart, machine facts and background processes. A remote
 * machine gets the read-only notice instead and none of the cards mount, so no API is called.
 */
export function DMachineSystemPage(props: DMachineSystemPageProps): JSX.Element {
  if (props.remote) {
    return <MachineRemoteNotice device={props.device} onBack={props.onBack} onAccess={props.onAccess} />;
  }
  return <DMachineSystemBody {...props} />;
}
