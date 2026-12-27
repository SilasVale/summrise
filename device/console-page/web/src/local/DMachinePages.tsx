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
 * confirmation, amber #a45f00 / #fff8ec for waiting and offline, green #0e7a49 for success.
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
  inspectPlugin,
  listPlugins,
  pluginFailure,
  pluginLogs,
  removePlugin,
  restartPlugin,
  type PluginRecord,
  type PluginSummary
} from "../pluginApi";
import { readMemory, type MemoryEntry } from "../memoryApi";
import { hostFactsFailure, readHostFacts } from "../hostFactsApi";
import {
  readGroupFleet,
  readGroupStatus,
  type FetchLike,
  type GroupMachinesRead,
  type GroupStatusRead
} from "../localApi";
import { useLocale, useTr } from "./locale";
import {
  deriveUpdateStatus,
  effectiveVersion,
  newestCheckAtMs,
  newestUpdateEventTs,
  panelLogLines,
  panelOperations,
  readPanelSnapshot,
  requestUpdateCheck,
  PANEL_LOG_LIMIT,
  RECENT_OPERATION_LIMIT,
  UPDATE_CHECK_POLL_MS,
  UPDATE_CHECK_WAIT_MS,
  UPDATE_SETTLE_MS,
  type PanelSnapshot,
  type RecentOp,
  type UpdateStatus
} from "./machineAdminApi";
import "./dMachinePages.css";

// ── Shared API types and helpers ──────────────────────────────────────────────────────────────

type Tr = (zh: string, en: string) => string;

/**
 * Localize the reader's own transport failures; HTTP and device messages pass through unchanged.
 * The raw cause is shown after the translated prefix so the operator can still tell what broke.
 */
function readErrorText(error: string, tr: Tr): string {
  if (error === "the panel answered without an object") {
    return tr("本机返回的内容无法识别", "the machine answered with something unreadable");
  }
  const timeout = /^timed out after (\d+) ms$/.exec(error);
  if (timeout !== null) {
    return tr(`读取超时（${timeout[1]} ms 内没有回答）`, `timed out after ${timeout[1]} ms`);
  }
  if (error === "request failed") return tr("请求失败", "request failed");
  return error;
}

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
  /** Transport for `/api/panel`, the update check and group reads; defaults to the global fetch. */
  fetchFn?: FetchLike;
};

export type DMachineToolsPageProps = DMachinePageCommonProps & {
  /** The loaded catalogue count for the `工具 N` tab, or `null` while loading/on failure/remote. */
  onToolCount?: (count: number | null) => void;
};

export type DMachineSystemPageProps = DMachinePageCommonProps & {
  /** The selected machine's version, when the fleet read carries one. */
  version: string | null;
  /** The version the page snapshot was built from, when it differs from the selected machine. */
  snapshotVersion: string | null;
  joined: boolean;
  groupName: string | null;
  /** Go to the group overview; only present when the machine has joined a group. */
  onGroup?: () => void;
  /** Test seam: bounds for the bounded update-check confirmation poll. */
  updateCheckWaitMs?: number;
  updateCheckPollMs?: number;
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

/** Local clock `HH:mm`, with `MM-DD ` in front when the moment is not today. */
function formatClock(ms: number, nowMs: number): string {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  const now = new Date(nowMs);
  const clock = `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();
  return sameDay ? clock : `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${clock}`;
}

/** A real measured duration as `3 小时 12 分` / `5 分 4 秒` / `12 秒`. */
function formatUptime(startedAtMs: number, nowMs: number, tr: Tr): string | null {
  if (!Number.isFinite(startedAtMs)) return null;
  const total = Math.max(0, Math.floor((nowMs - startedAtMs) / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  if (hours > 0) return tr(`${hours} 小时 ${minutes} 分`, `${hours}h ${minutes}m`);
  if (minutes > 0) return tr(`${minutes} 分 ${seconds} 秒`, `${minutes}m ${seconds}s`);
  return tr(`${seconds} 秒`, `${seconds}s`);
}

/** The device's own refusal text when a tool call failed; the JSON `{message}` shape is unwrapped. */
function toolFailureText(cause: unknown, tr: Tr): string {
  const raw = errorText(cause);
  try {
    const parsed: unknown = JSON.parse(raw);
    if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)) {
      const message = (parsed as { message?: unknown }).message;
      if (typeof message === "string" && message.trim() !== "") return message.trim();
    }
  } catch {
    // Plain text is the usual refusal; keep it as it is.
  }
  return raw !== "" ? raw : tr("机器没有说明原因。", "The machine gave no reason.");
}

/** Comma-separated tags from the edit fields: commas (ASCII or full-width) and newlines separate. */
function parseTags(value: string): string[] {
  const seen = new Set<string>();
  const tags: string[] = [];
  for (const part of value.split(/[,，\n]/)) {
    const tag = part.trim();
    if (tag === "" || seen.has(tag)) continue;
    seen.add(tag);
    tags.push(tag);
  }
  return tags;
}

/** The editable text of a memory entry: the store's single `text`, or title + body when split. */
function memoryText(entry: MemoryEntry): string {
  return entry.content === "" ? entry.title : `${entry.title}\n${entry.content}`;
}

/** Parse a tool's JSON text result; anything else is not a result object. */
function parseToolResult(text: string): Record<string, unknown> | null {
  try {
    const parsed: unknown = JSON.parse(text);
    return parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

// ── Remote machine notice (shared by both pages) ─────────────────────────────────────────────

function MachineRemoteNotice(props: {
  device: Device;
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

function ToolsCatalogueCard({ catalogue }: { catalogue: ReturnType<typeof useToolCatalogue> }) {
  const tr = useTr();
  const [locale] = useLocale();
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
  // The profile split is the product's fixed contract (38 core + 19 full-only; A3 made plugin
  // mutations page-only), not a count of what loaded: the real loaded counts live on each group
  // row, so a partial or fallback list cannot make this sentence lie about the composition.
  const subtitle = tr(
    "这台机器向 AI 客户端提供的工具；core 38 个默认下发，full 另加 19 个管理工具。",
    "Tools this machine offers to AI clients; core ships 38 by default, full adds 19 management tools."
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
          "标签为默认策略下的典型动作：只读 / 修改 / 需确认（默认询问 terminal.write、runs.exec、files.write、files.mkdir、host.restart；浏览器动作默认允许）。core 38 个默认下发，full 另加 19 个管理工具；实际以「接入与策略」为准。",
          "Tags are typical actions under the default policy: read-only / modify / needs approval (by default the page asks for terminal.write, runs.exec, files.write, files.mkdir and host.restart; browser actions are allowed by default). Core ships 38 by default and full adds 19 management tools; the actual policy in Access & policy applies."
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

/** One row's inline 检查 / 日志 panel: read-only, loaded on an explicit press. */
type PluginDetail =
  | {
      namespace: string;
      kind: "inspect";
      loading: boolean;
      error: string | null;
      summary: PluginSummary | null;
    }
  | {
      namespace: string;
      kind: "logs";
      loading: boolean;
      error: string | null;
      lines: string[] | null;
    };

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
  const [detail, setDetail] = useState<PluginDetail | null>(null);

  // `life` invalidates in-flight actions when the machine changes or the card unmounts;
  // `loadTicket` does the same for list reads (a reload does not invalidate an action).
  const life = useRef(0);
  const loadTicket = useRef(0);
  const detailTicket = useRef(0);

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
    setDetail(null);
    detailTicket.current += 1;
    void reload();
    return () => {
      if (life.current === mine) {
        life.current += 1;
        loadTicket.current += 1;
        detailTicket.current += 1;
      }
    };
  }, [reload]);

  const refresh = () => {
    if (busy !== null || adding) return;
    detailTicket.current += 1;
    setDetail(null);
    setActionError(null);
    setConfirmRemove(null);
    setNotice(null);
    void reload();
  };

  /** Load 检查 or 日志 for one row into its inline panel; a stale response is dropped. */
  const loadDetail = async (plugin: PluginRecord, kind: "inspect" | "logs") => {
    const ns = plugin.namespace || plugin.id || plugin.name;
    if (ns === "") return;
    const mine = life.current;
    const ticket = ++detailTicket.current;
    if (kind === "inspect") {
      const path = plugin.path.trim();
      if (path === "") {
        setDetail({
          namespace: ns,
          kind,
          loading: false,
          error: tr("插件记录里没有目录路径，无法检查清单。", "The plugin record has no directory path to inspect."),
          summary: null
        });
        return;
      }
      setDetail({ namespace: ns, kind, loading: true, error: null, summary: null });
      try {
        const summary = await inspectPlugin(device.id, path);
        if (ticket !== detailTicket.current || mine !== life.current) return;
        setDetail({ namespace: ns, kind, loading: false, error: null, summary });
      } catch (cause) {
        if (ticket !== detailTicket.current || mine !== life.current) return;
        setDetail({ namespace: ns, kind, loading: false, error: pluginFailure(cause).message, summary: null });
      }
      return;
    }
    setDetail({ namespace: ns, kind, loading: true, error: null, lines: null });
    try {
      const lines = await pluginLogs(device.id, ns, 100);
      if (ticket !== detailTicket.current || mine !== life.current) return;
      setDetail({ namespace: ns, kind, loading: false, error: null, lines });
    } catch (cause) {
      if (ticket !== detailTicket.current || mine !== life.current) return;
      setDetail({ namespace: ns, kind, loading: false, error: pluginFailure(cause).message, lines: null });
    }
  };

  const toggleDetail = (plugin: PluginRecord, kind: "inspect" | "logs") => {
    const ns = plugin.namespace || plugin.id || plugin.name;
    if (detail !== null && detail.namespace === ns && detail.kind === kind) {
      detailTicket.current += 1;
      setDetail(null);
      return;
    }
    void loadDetail(plugin, kind);
  };

  const closeDetail = () => {
    detailTicket.current += 1;
    setDetail(null);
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
    detailTicket.current += 1;
    setDetail(null);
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
    detailTicket.current += 1;
    setDetail(null);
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
              "插件以设备用户身份运行未沙箱代码（服务以 SYSTEM 运行时即 SYSTEM）；只从你信任的目录安装，添加前会说明来源与工具。",
              "Plugins run unsandboxed code as the device user (SYSTEM when the service runs as SYSTEM); install only from directories you trust — the source and tools are described before it is added."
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
            const rowDetail = detail !== null && detail.namespace === ns ? detail : null;
            const detailId = `d-machine-plugin-detail-${ns}`;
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
                        data-lf-plugin-inspect={ns}
                        aria-expanded={rowDetail?.kind === "inspect"}
                        aria-controls={detailId}
                        disabled={busy !== null || adding}
                        onClick={() => toggleDetail(plugin, "inspect")}
                      >
                        {tr("检查", "Inspect")}
                      </button>
                      <button
                        type="button"
                        className="d-machine-btn"
                        data-lf-plugin-logs={ns}
                        aria-expanded={rowDetail?.kind === "logs"}
                        aria-controls={detailId}
                        disabled={busy !== null || adding}
                        onClick={() => toggleDetail(plugin, "logs")}
                      >
                        {tr("日志", "Logs")}
                      </button>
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
                {rowDetail !== null && (
                  <div
                    className="d-machine-plugin-detail"
                    id={detailId}
                    data-lf-plugin-detail={ns}
                    data-lf-plugin-detail-kind={rowDetail.kind}
                    aria-live="polite"
                  >
                    {rowDetail.kind === "inspect" ? (
                      rowDetail.loading ? (
                        <p className="d-machine-state" role="status" data-lf-plugin-inspect-loading={ns}>
                          {tr("正在读取插件清单…", "Reading the plugin manifest…")}
                        </p>
                      ) : rowDetail.error !== null ? (
                        <div className="d-machine-error" role="alert" data-lf-plugin-inspect-error={ns}>
                          <span>
                            {tr("检查失败：", "Inspect failed: ")}
                            {rowDetail.error}
                          </span>
                          <button
                            type="button"
                            className="d-machine-btn"
                            data-lf-plugin-inspect-retry={ns}
                            onClick={() => void loadDetail(plugin, "inspect")}
                          >
                            {tr("重试", "Retry")}
                          </button>
                        </div>
                      ) : rowDetail.summary !== null ? (
                        <dl className="d-machine-plugin-manifest" data-lf-plugin-inspect-result={ns}>
                          <div>
                            <dt>{tr("名称", "Name")}</dt>
                            <dd>{rowDetail.summary.name || "—"}</dd>
                          </div>
                          <div>
                            <dt>{tr("命名空间", "Namespace")}</dt>
                            <dd className="d-machine-mono">{rowDetail.summary.namespace || "—"}</dd>
                          </div>
                          <div>
                            <dt>{tr("版本", "Version")}</dt>
                            <dd className="d-machine-mono">{rowDetail.summary.version || "—"}</dd>
                          </div>
                          <div>
                            <dt>ID</dt>
                            <dd className="d-machine-mono">{rowDetail.summary.id || "—"}</dd>
                          </div>
                        </dl>
                      ) : null
                    ) : rowDetail.loading ? (
                      <p className="d-machine-state" role="status" data-lf-plugin-logs-loading={ns}>
                        {tr("正在读取插件日志…", "Reading plugin logs…")}
                      </p>
                    ) : rowDetail.error !== null ? (
                      <div className="d-machine-error" role="alert" data-lf-plugin-logs-error={ns}>
                        <span>
                          {tr("日志读取失败：", "Could not read the logs: ")}
                          {rowDetail.error}
                        </span>
                        <button
                          type="button"
                          className="d-machine-btn"
                          data-lf-plugin-logs-retry={ns}
                          onClick={() => void loadDetail(plugin, "logs")}
                        >
                          {tr("重试", "Retry")}
                        </button>
                      </div>
                    ) : rowDetail.lines !== null ? (
                      rowDetail.lines.length === 0 ? (
                        <div className="d-machine-empty" data-lf-plugin-logs-empty={ns}>
                          <p>{tr("插件还没有日志输出", "The plugin has no log lines yet")}</p>
                        </div>
                      ) : (
                        <pre className="d-machine-plugin-log" data-lf-plugin-logs-lines={ns}>
                          {rowDetail.lines.join("\n")}
                        </pre>
                      )
                    ) : null}
                    {rowDetail.kind === "inspect" && rowDetail.summary !== null && rowDetail.summary.description !== "" && (
                      <p className="d-machine-plugin-desc">{rowDetail.summary.description}</p>
                    )}
                    <div className="d-machine-actions">
                      <button
                        type="button"
                        className="d-machine-btn"
                        data-lf-plugin-detail-close={ns}
                        onClick={closeDetail}
                      >
                        {tr("关闭", "Close")}
                      </button>
                    </div>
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

// ── Tools page: long-term memory card (local operator edit / delete / add) ───────────────────

function memoryStamp(entry: MemoryEntry, tr: Tr): string | null {
  if (entry.updatedAt !== null) {
    return tr(`更新于 ${formatLocalDate(entry.updatedAt * 1000)}`, `Updated ${formatLocalDate(entry.updatedAt * 1000)}`);
  }
  if (entry.createdAt !== null) {
    return tr(`创建于 ${formatLocalDate(entry.createdAt * 1000)}`, `Created ${formatLocalDate(entry.createdAt * 1000)}`);
  }
  return null;
}

type MemoryBusy = { id: string; action: "save" | "delete" } | null;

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

  const [notice, setNotice] = useState<string | null>(null);
  const [rowError, setRowError] = useState<{ id: string; message: string } | null>(null);
  const [editId, setEditId] = useState<string | null>(null);
  const [editText, setEditText] = useState("");
  const [editTags, setEditTags] = useState("");
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [busy, setBusy] = useState<MemoryBusy>(null);

  const [addOpen, setAddOpen] = useState(false);
  const [addText, setAddText] = useState("");
  const [addTags, setAddTags] = useState("");
  const [adding, setAdding] = useState(false);
  const [addError, setAddError] = useState<string | null>(null);

  const loadTicket = useRef(0);
  const life = useRef(0);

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
    const mine = ++life.current;
    setEntries(null);
    setError(null);
    setQuery("");
    setApplied("");
    setNotice(null);
    setRowError(null);
    setEditId(null);
    setEditText("");
    setEditTags("");
    setConfirmDelete(null);
    setBusy(null);
    setAddOpen(false);
    setAddText("");
    setAddTags("");
    setAdding(false);
    setAddError(null);
    void load("");
    return () => {
      if (life.current === mine) {
        life.current += 1;
        loadTicket.current += 1;
      }
    };
  }, [deviceId, load]);

  const submitSearch = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    setNotice(null);
    setRowError(null);
    setEditId(null);
    setConfirmDelete(null);
    void load(query);
  };

  const clearSearch = () => {
    setQuery("");
    setNotice(null);
    setRowError(null);
    setEditId(null);
    setConfirmDelete(null);
    void load("");
  };

  const startEdit = (entry: MemoryEntry) => {
    if (busy !== null || adding) return;
    setEditId(entry.id);
    setEditText(memoryText(entry));
    setEditTags(entry.tags.join(", "));
    setConfirmDelete(null);
    setRowError(null);
    setNotice(null);
  };

  const cancelEdit = () => {
    if (busy !== null) return;
    setEditId(null);
    setRowError(null);
  };

  const saveEdit = async (entry: MemoryEntry) => {
    if (busy !== null || adding) return;
    const text = editText.trim();
    if (text === "") return;
    const tags = parseTags(editTags);
    const mine = life.current;
    setBusy({ id: entry.id, action: "save" });
    setRowError(null);
    setNotice(null);
    try {
      const answer = await callTool(grantRef.current, "memory.update", { id: entry.id, text, tags });
      if (mine !== life.current) return;
      const parsed = parseToolResult(answer);
      if (parsed === null || typeof parsed.id !== "string") {
        setBusy(null);
        setRowError({
          id: entry.id,
          message: tr("机器没有返回更新后的记忆，无法确认已保存。", "The machine returned no updated memory, so the save is not confirmed.")
        });
        return;
      }
      setBusy(null);
      setEditId(null);
      setNotice(tr("已保存记忆。", "Memory saved."));
      await load(applied);
    } catch (cause) {
      if (mine !== life.current) return;
      setBusy(null);
      setRowError({ id: entry.id, message: toolFailureText(cause, tr) });
    }
  };

  const deleteOne = async (entry: MemoryEntry) => {
    if (busy !== null || adding) return;
    const mine = life.current;
    setBusy({ id: entry.id, action: "delete" });
    setRowError(null);
    setNotice(null);
    try {
      const answer = await callTool(grantRef.current, "memory.delete", { id: entry.id });
      if (mine !== life.current) return;
      const parsed = parseToolResult(answer);
      if (parsed === null || parsed.deleted !== true) {
        setBusy(null);
        setRowError({
          id: entry.id,
          message: tr("机器没有确认删除这条记忆。", "The machine did not confirm the memory was deleted.")
        });
        return;
      }
      setBusy(null);
      setConfirmDelete(null);
      setEditId(null);
      setNotice(tr("已删除记忆。", "Memory deleted."));
      await load(applied);
    } catch (cause) {
      if (mine !== life.current) return;
      setBusy(null);
      setRowError({ id: entry.id, message: toolFailureText(cause, tr) });
    }
  };

  const submitAdd = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const text = addText.trim();
    if (text === "" || adding || busy !== null) return;
    const mine = life.current;
    setAdding(true);
    setAddError(null);
    setNotice(null);
    try {
      const answer = await callTool(grantRef.current, "memory.append", { text, tags: parseTags(addTags) });
      if (mine !== life.current) return;
      const parsed = parseToolResult(answer);
      if (parsed === null || parsed.appended !== true) {
        setAdding(false);
        setAddError(tr("机器没有确认已添加这条记忆。", "The machine did not confirm the new memory was added."));
        return;
      }
      setAdding(false);
      setAddOpen(false);
      setAddText("");
      setAddTags("");
      setQuery("");
      setNotice(tr("已添加记忆。", "Memory added."));
      await load("");
    } catch (cause) {
      if (mine !== life.current) return;
      setAdding(false);
      setAddError(toolFailureText(cause, tr));
    }
  };

  const cancelAdd = () => {
    if (adding) return;
    setAddOpen(false);
    setAddText("");
    setAddTags("");
    setAddError(null);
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
          <p className="d-machine-hint">
            {tr(
              "AI 在任务中保存的事实会显示在这里；你也可以新建一条。",
              "Facts AI saves during tasks appear here; you can also add one yourself."
            )}
          </p>
          <button
            type="button"
            className="d-machine-btn"
            data-lf-memory-add-empty="true"
            disabled={adding || busy !== null}
            onClick={() => {
              setAddOpen(true);
              setAddError(null);
            }}
          >
            {tr("新建记忆", "New memory")}
          </button>
        </div>
      );
  } else {
    body = (
      <div className="d-machine-memory-list" data-lf-memory-list="true">
        {entries.map((entry) => {
          const stamp = memoryStamp(entry, tr);
          const editing = editId === entry.id;
          const confirming = confirmDelete === entry.id;
          const rowBusy = busy !== null && busy.id === entry.id ? busy : null;
          return (
            <article className="d-machine-memory-row" key={entry.id} data-lf-memory-row={entry.id}>
              <div className="d-machine-memory-head">
                <div className="d-machine-memory-title">{entry.title}</div>
                {!editing && !confirming && (
                  <div className="d-machine-row-actions">
                    <button
                      type="button"
                      className="d-machine-btn"
                      data-lf-memory-edit={entry.id}
                      disabled={busy !== null || adding}
                      onClick={() => startEdit(entry)}
                    >
                      {tr("编辑", "Edit")}
                    </button>
                    <button
                      type="button"
                      className="d-machine-btn"
                      data-lf-memory-delete={entry.id}
                      disabled={busy !== null || adding}
                      onClick={() => {
                        setConfirmDelete(entry.id);
                        setEditId(null);
                        setRowError(null);
                        setNotice(null);
                      }}
                    >
                      {tr("删除", "Delete")}
                    </button>
                  </div>
                )}
              </div>

              {editing ? (
                <form
                  className="d-machine-memory-form"
                  data-lf-memory-edit-form={entry.id}
                  onSubmit={(event) => {
                    event.preventDefault();
                    void saveEdit(entry);
                  }}
                >
                  <label className="d-machine-field-label" htmlFor={`d-machine-memory-text-${entry.id}`}>
                    {tr("记忆内容", "Memory text")}
                  </label>
                  <textarea
                    id={`d-machine-memory-text-${entry.id}`}
                    className="d-machine-textarea"
                    rows={4}
                    value={editText}
                    disabled={rowBusy !== null}
                    onChange={(event) => setEditText(event.target.value)}
                    data-lf-memory-edit-text={entry.id}
                  />
                  <label className="d-machine-field-label" htmlFor={`d-machine-memory-tags-${entry.id}`}>
                    {tr("标签（用逗号分隔）", "Tags (comma-separated)")}
                  </label>
                  <input
                    id={`d-machine-memory-tags-${entry.id}`}
                    type="text"
                    className="d-machine-search-input"
                    value={editTags}
                    disabled={rowBusy !== null}
                    onChange={(event) => setEditTags(event.target.value)}
                    data-lf-memory-edit-tags={entry.id}
                  />
                  {rowError !== null && rowError.id === entry.id && (
                    <p className="d-machine-inline-error" role="alert" data-lf-memory-row-error={entry.id}>
                      {tr("保存失败：", "Save failed: ")}
                      {rowError.message}
                    </p>
                  )}
                  <div className="d-machine-actions">
                    <button
                      type="submit"
                      className="d-machine-btn primary"
                      data-lf-memory-edit-save={entry.id}
                      disabled={rowBusy !== null || adding || editText.trim() === ""}
                    >
                      {rowBusy?.action === "save" ? tr("正在保存…", "Saving…") : tr("保存", "Save")}
                    </button>
                    <button
                      type="button"
                      className="d-machine-btn"
                      data-lf-memory-edit-cancel={entry.id}
                      disabled={rowBusy !== null}
                      onClick={cancelEdit}
                    >
                      {tr("取消", "Cancel")}
                    </button>
                  </div>
                </form>
              ) : (
                <>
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
                </>
              )}

              {confirming && (
                <div className="d-machine-confirm" role="status" aria-live="polite" data-lf-memory-delete-panel={entry.id}>
                  <p>
                    {tr(
                      `确认删除记忆「${entry.title}」？删除后 AI 将无法再检索到它。`,
                      `Delete the memory "${entry.title}"? AI will no longer be able to retrieve it.`
                    )}
                  </p>
                  {rowError !== null && rowError.id === entry.id && (
                    <p className="d-machine-inline-error" role="alert" data-lf-memory-row-error={entry.id}>
                      {tr("删除失败：", "Delete failed: ")}
                      {rowError.message}
                    </p>
                  )}
                  <div className="d-machine-actions">
                    <button
                      type="button"
                      className="d-machine-btn confirm"
                      data-lf-memory-delete-confirm={entry.id}
                      disabled={rowBusy !== null || adding}
                      onClick={() => void deleteOne(entry)}
                    >
                      {rowBusy?.action === "delete" ? tr("正在删除…", "Deleting…") : tr("确认删除", "Confirm delete")}
                    </button>
                    <button
                      type="button"
                      className="d-machine-btn"
                      data-lf-memory-delete-cancel={entry.id}
                      disabled={rowBusy !== null}
                      onClick={() => {
                        setConfirmDelete(null);
                        setRowError(null);
                      }}
                    >
                      {tr("取消", "Cancel")}
                    </button>
                  </div>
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
              "这台机器为 AI 保存的事实；可检索、编辑或删除。",
              "Facts this machine keeps for AI; search, edit or delete them."
            )}
          </p>
        </div>
        <div className="d-machine-head-actions">
          <button
            type="button"
            className="d-machine-btn"
            data-lf-memory-add="true"
            aria-expanded={addOpen}
            aria-controls="d-machine-memory-add-form"
            disabled={adding || busy !== null}
            onClick={() => {
              setAddOpen((open) => !open);
              setAddError(null);
              setEditId(null);
              setConfirmDelete(null);
            }}
          >
            {tr("+ 新建", "+ New")}
          </button>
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

      {addOpen && (
        <form className="d-machine-memory-form is-add" id="d-machine-memory-add-form" data-lf-memory-add-form="true" onSubmit={submitAdd}>
          <label className="d-machine-field-label" htmlFor="d-machine-memory-add-text">
            {tr("新记忆内容", "New memory text")}
          </label>
          <textarea
            id="d-machine-memory-add-text"
            className="d-machine-textarea"
            rows={3}
            value={addText}
            disabled={adding}
            placeholder={tr("例如：构建命令是 npm run build。", "For example: the build command is npm run build.")}
            onChange={(event) => setAddText(event.target.value)}
            data-lf-memory-add-text="true"
          />
          <label className="d-machine-field-label" htmlFor="d-machine-memory-add-tags">
            {tr("标签（用逗号分隔）", "Tags (comma-separated)")}
          </label>
          <input
            id="d-machine-memory-add-tags"
            type="text"
            className="d-machine-search-input"
            value={addTags}
            disabled={adding}
            placeholder={tr("project, build", "project, build")}
            onChange={(event) => setAddTags(event.target.value)}
            data-lf-memory-add-tags="true"
          />
          {addError !== null && (
            <p className="d-machine-inline-error" role="alert" data-lf-memory-add-error="true">
              {tr("添加失败：", "Add failed: ")}
              {addError}
            </p>
          )}
          <div className="d-machine-actions">
            <button
              type="submit"
              className="d-machine-btn primary"
              data-lf-memory-add-submit="true"
              disabled={adding || addText.trim() === "" || busy !== null}
            >
              {adding ? tr("正在添加…", "Adding…") : tr("添加", "Add")}
            </button>
            <button
              type="button"
              className="d-machine-btn"
              data-lf-memory-add-cancel="true"
              disabled={adding}
              onClick={cancelAdd}
            >
              {tr("取消", "Cancel")}
            </button>
          </div>
        </form>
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

      {notice !== null && (
        <p className="d-machine-note is-green" role="status" aria-live="polite" data-lf-memory-notice="true">
          {notice}
        </p>
      )}

      {body}

      <p className="d-machine-hint" data-lf-memory-note="true">
        {tr(
          "记忆只保存在本机；AI 在任务中可检索已保存的内容。",
          "Memory is stored only on this machine; AI can retrieve saved entries during tasks."
        )}
      </p>
    </section>
  );
}

// ── Tools page entry ─────────────────────────────────────────────────────────────────────────

/** Resets the `工具 N` tab count while a remote machine's read-only notice is shown. */
function RemoteCountReset({ onToolCount }: { onToolCount?: (count: number | null) => void }) {
  const ref = useRef(onToolCount);
  ref.current = onToolCount;
  useEffect(() => {
    ref.current?.(null);
  }, []);
  return null;
}

/** The 回工作台 hint card: this page manages what the machine offers AI, not manual work. */
function BackToWorkbenchCard({ onBack }: { onBack: () => void }) {
  const tr = useTr();
  return (
    <section className="d-machine-card d-machine-hintcard" data-lf-machine-back-hint="true" aria-labelledby="d-machine-back-hint-title">
      <h2 id="d-machine-back-hint-title">{tr("要执行命令或查看文件？", "Need to run a command or look at files?")}</h2>
      <p className="d-machine-sub">
        {tr(
          "回 AI 工作台：无任务用本机会话，有任务打开「本机工具」抽屉；这里只管理向 AI 提供的能力。",
          "Go back to the AI workbench: local sessions without a task, or the Local tools drawer with one. This page only manages what the machine offers AI."
        )}
      </p>
      <div className="d-machine-actions">
        <button
          type="button"
          className="d-machine-btn"
          data-lf-machine-back-hint-back="true"
          onClick={onBack}
        >
          {tr("回工作台 →", "Back to workbench →")}
        </button>
      </div>
    </section>
  );
}

function DMachineToolsBody(props: DMachineToolsPageProps) {
  const catalogue = useToolCatalogue();
  const count = catalogue.loading || catalogue.error !== null ? null : catalogue.tools.length;
  const onToolCountRef = useRef(props.onToolCount);
  onToolCountRef.current = props.onToolCount;
  // The tab count follows the real loaded catalogue: `null` while loading and on failure (including
  // the built-in fallback); a number only after a real load. The shell clears it on tab/machine change.
  useEffect(() => {
    onToolCountRef.current?.(count);
  }, [count]);

  return (
    <div className="d-machine-page d-machine-tools" data-lf-machine-tools="true">
      <div className="d-machine-grid">
        <div className="d-machine-col-main">
          <ToolsCatalogueCard catalogue={catalogue} />
        </div>
        <div className="d-machine-col-side">
          <PluginsCard device={props.device} />
          <MemoryCard grant={props.grant} deviceId={props.device.id} deviceOnline={props.deviceOnline} />
          <BackToWorkbenchCard onBack={props.onBack} />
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
    return (
      <>
        <RemoteCountReset onToolCount={props.onToolCount} />
        <MachineRemoteNotice device={props.device} onAccess={props.onAccess} />
      </>
    );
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
  if (release !== "") {
    // `Windows 11` already names the OS; `Ubuntu` + `24.04` should read as both.
    if (name !== "" && !release.toLowerCase().startsWith(name.toLowerCase())) return `${name} ${release}`;
    return release;
  }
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
  return parts.length === 0 ? tr("未知", "Unknown") : parts.join(" · ");
}

type FactRow = { key: string; label: string; value: string; mono?: boolean };

/** The read-only machine facts grid, built only from reported values; anything absent is `未知`. */
function buildFactRows(
  facts: HostFacts,
  deviceName: string | null,
  dataDir: string | null,
  pageOrigin: string | null,
  tr: Tr
): FactRow[] {
  const unknown = tr("未知", "Unknown");
  const hostname = (facts.machine ?? "").trim() || (deviceName ?? "").trim() || unknown;
  const system = osFull(facts.os) ?? unknown;
  const arch = facts.os?.arch?.trim() || unknown;
  const cores = coreCount(facts);
  const cpu = cores === null ? unknown : tr(`${cores} 核`, `${cores} ${cores === 1 ? "core" : "cores"}`);
  const total = memoryTotal(facts);
  const available = memoryAvailable(facts);
  const memory =
    total !== null
      ? tr(
          `${formatBytes(total)} · 可用 ${available !== null ? formatBytes(available) : tr("未知", "Unknown")}`,
          `${formatBytes(total)} · ${available !== null ? formatBytes(available) : "unknown"} available`
        )
      : available !== null
        ? tr(`可用 ${formatBytes(available)}`, `${formatBytes(available)} available`)
        : unknown;

  const disks = Array.isArray(facts.disks)
    ? facts.disks.filter((disk): disk is NonNullable<typeof disk> => disk !== null && typeof disk === "object")
    : [];
  const diskText =
    disks.length === 0
      ? unknown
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
            return `${name} · ${freeBytes !== null ? formatBytes(freeBytes) : unknown} / ${totalBytes !== null ? formatBytes(totalBytes) : unknown}`;
          })
          .join(tr("；", "; "));

  const helper = facts.helper;
  let helperText: string;
  if (helper === undefined || helper === null) {
    helperText = unknown;
  } else if (helper.registered === true) {
    const pid = typeof helper.pid === "number" && Number.isFinite(helper.pid) ? helper.pid : null;
    const session = typeof helper.session === "number" && Number.isFinite(helper.session) ? helper.session : null;
    const parts: string[] = [tr("已注册", "Registered")];
    if (session !== null) parts.push(tr(`会话 ${session}`, `session ${session}`));
    if (pid !== null) parts.push(`PID ${pid}`);
    helperText = parts.join(" · ");
  } else if (helper.registered === false) {
    helperText = tr("未注册", "Not registered");
  } else {
    helperText = unknown;
  }

  const boot = Array.isArray(facts.restarts) && facts.restarts.length > 0 ? facts.restarts[0] : null;
  let restartText: string;
  if (boot === null || typeof boot !== "object" || typeof boot.at_ms !== "number" || !Number.isFinite(boot.at_ms)) {
    restartText = unknown;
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
    { key: "dataDir", label: tr("数据目录", "Data directory"), value: dataDir ?? unknown, mono: true },
    { key: "disks", label: tr("磁盘", "Disks"), value: diskText },
    { key: "helper", label: tr("启动助手", "Launch helper"), value: helperText },
    { key: "restart", label: tr("最近启动", "Last boot"), value: restartText, mono: true },
    { key: "pageOrigin", label: tr("页面地址", "Page address"), value: pageOrigin ?? unknown, mono: true }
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

// ── System page: update / recent-operation copy ──────────────────────────────────────────────

const defaultFetch: FetchLike = (input, init) => fetch(input, init);

/** Short status for the top 更新 card and the app card's 更新状态 field. */
function updateShortLabel(status: UpdateStatus, tr: Tr): string {
  switch (status.kind) {
    case "updating":
      return status.target
        ? tr(`更新中 → ${withV(status.target)}`, `Updating → ${withV(status.target)}`)
        : tr("更新中", "Updating");
    case "checking":
      return tr("检查中…", "Checking…");
    case "up-to-date":
      return tr("已是最新", "Up to date");
    case "checked":
      return tr("已检查", "Checked");
    case "applied":
      return tr("已更新", "Updated");
    case "rolled-back":
      return tr("已回滚", "Rolled back");
    case "refused":
      return tr("更新被拒绝", "Update refused");
    case "never":
      return tr("尚未检查", "Not checked yet");
    default:
      return tr("未知", "Unknown");
  }
}

/** The one-sentence explanation under the app card's update fields; never asserts more than the data. */
function updateDetail(status: UpdateStatus, tr: Tr): string {
  const target = status.resultTarget !== null ? withV(status.resultTarget) : null;
  const current = status.current !== null ? withV(status.current) : null;
  switch (status.kind) {
    case "updating":
      if (status.phase === "staged") {
        return target !== null
          ? tr(`更新进行中：${target} 已暂存，等待应用；检查更新与重启应用已锁定。`, `Update in progress: ${target} is staged and waiting to apply; check and restart are locked.`)
          : tr("更新进行中：更新已暂存，等待应用；检查更新与重启应用已锁定。", "Update in progress: the update is staged and waiting to apply; check and restart are locked.");
      }
      if (status.phase === "applying") {
        return target !== null
          ? tr(`更新进行中：正在应用 ${target}；检查更新与重启应用已锁定。`, `Update in progress: applying ${target}; check and restart are locked.`)
          : tr("更新进行中：正在应用更新；检查更新与重启应用已锁定。", "Update in progress: applying the update; check and restart are locked.");
      }
      return target !== null
        ? tr(`更新进行中：正在下载 ${target}；检查更新与重启应用已锁定。`, `Update in progress: downloading ${target}; check and restart are locked.`)
        : tr("更新进行中：正在下载更新；检查更新与重启应用已锁定。", "Update in progress: downloading the update; check and restart are locked.");
    case "checking":
      return tr("已发送检查请求，正在等待本机记录结果。", "The check request was sent; waiting for the machine to record the result.");
    case "up-to-date":
      return current !== null
        ? tr(`最近一次检查没有报告待应用的更新；当前版本 ${current}。`, `The latest check reported no update to apply; current version ${current}.`)
        : tr("最近一次检查没有报告待应用的更新。", "The latest check reported no update to apply.");
    case "checked":
      return current !== null
        ? tr(`已检查，但还不能确认已是最新；当前版本 ${current}。`, `Checked, but this page cannot confirm the machine is up to date yet; current version ${current}.`)
        : tr("已检查，但还不能确认已是最新。", "Checked, but this page cannot confirm the machine is up to date yet.");
    case "applied":
      return target !== null
        ? tr(`上次更新已应用到 ${target}。`, `The last update was applied: ${target}.`)
        : tr("上次更新已应用。", "The last update was applied.");
    case "rolled-back":
      return target !== null
        ? tr(`上次更新失败并已回滚（${target}）。`, `The last update failed and was rolled back (${target}).`)
        : tr("上次更新失败并已回滚。", "The last update failed and was rolled back.");
    case "refused":
      return target !== null
        ? tr(`上次更新被拒绝，未安装新版本（${target}）。`, `The last update was refused; the new version was not installed (${target}).`)
        : tr("上次更新被拒绝，未安装新版本。", "The last update was refused; the new version was not installed.");
    case "never":
      return tr("本机还没有更新检查记录。", "This machine has no update-check record yet.");
    default:
      return tr("本机状态没有报告更新信息；更新状态未知。", "The local state reports no update information; update status is unknown.");
  }
}

/** `start` / `channel` / `schedule` in words; an unknown trigger is shown as reported. */
function updateTriggerLabel(trigger: string, tr: Tr): string {
  switch (trigger) {
    case "start":
      return tr("本机启动", "machine start");
    case "channel":
      return tr("通道恢复", "channel resumed");
    case "schedule":
      return tr("定时或手动", "scheduled or manual");
    default:
      return trigger;
  }
}

/** Factual sentence for one mapped recent operation. */
function recentOpSentence(op: RecentOp, tr: Tr): string {
  switch (op.kind) {
    case "update-check":
      return op.from !== null
        ? tr(`检查了更新（当前版本 ${withV(op.from)}）`, `Checked for updates (running ${withV(op.from)})`)
        : tr("检查了更新", "Checked for updates");
    case "update-applied":
      return op.version !== null
        ? tr(`机器更新到 ${withV(op.version)}`, `Machine updated to ${withV(op.version)}`)
        : tr("更新已应用", "Update applied");
    case "update-rolled-back":
      return op.version !== null
        ? tr(`更新已回滚（${withV(op.version)}）`, `Update rolled back (${withV(op.version)})`)
        : tr("更新已回滚", "Update rolled back");
    case "update-refused":
      return op.version !== null
        ? tr(`更新被拒绝（${withV(op.version)}）`, `Update refused (${withV(op.version)})`)
        : tr("更新被拒绝", "Update refused");
    case "operator-paused":
      return op.scope === "all"
        ? tr("你暂停了全部 AI 操作", "You paused all AI operations")
        : op.scope === "task"
          ? tr("你暂停了 AI 任务", "You paused an AI task")
          : tr("你暂停了 AI 操作", "You paused AI operations");
    case "operator-resumed":
      return op.scope === "all"
        ? tr("你恢复了全部 AI 操作", "You resumed all AI operations")
        : op.scope === "task"
          ? tr("你恢复了 AI 任务", "You resumed an AI task")
          : tr("你恢复了 AI 操作", "You resumed AI operations");
    case "policy-updated":
      return tr("你更新了确认策略", "You updated the approval policy");
    case "profile-updated":
      return op.toProfile !== null
        ? op.fromProfile !== null
          ? tr(`AI 工具集从 ${op.fromProfile} 切换为 ${op.toProfile}`, `AI tools profile changed from ${op.fromProfile} to ${op.toProfile}`)
          : tr(`AI 工具集切换为 ${op.toProfile}`, `AI tools profile switched to ${op.toProfile}`)
        : tr("AI 工具集已更新", "The AI tools profile was updated");
    case "approval-requested":
      return op.tool !== null ? tr(`AI 请求确认 ${op.tool}`, `AI asked to approve ${op.tool}`) : tr("AI 请求了一次确认", "AI requested an approval");
    case "approval-decided": {
      const tool = op.tool ?? tr("工具调用", "tool call");
      switch (op.decision) {
        case "allow_once":
        case "allowed_once":
          return tr(`你允许了一次 ${tool}`, `You allowed ${tool} once`);
        case "deny":
        case "denied":
          return tr(`你拒绝了一次 ${tool}`, `You refused ${tool}`);
        case "expired":
          return tr(`${tool} 的等待确认已过期`, `The approval for ${tool} expired`);
        case "cancelled":
          return tr(`${tool} 的等待确认已取消`, `The approval for ${tool} was cancelled`);
        default:
          return tr(`你处理了 ${tool} 的等待确认`, `You handled the approval for ${tool}`);
      }
    }
    case "takeover":
      return tr("你接手了任务", "You took over a task");
    case "handback":
      return tr("你把任务交还给了 AI", "You handed a task back to AI");
    case "task-ended": {
      if (op.outcome === null) return tr("你结束了任务", "You ended a task");
      const outcome =
        op.outcome === "completed"
          ? tr("已完成", "completed")
          : op.outcome === "aborted"
            ? tr("已中止", "aborted")
            : op.outcome;
      return tr(`你结束了任务（${outcome}）`, `You ended a task (${outcome})`);
    }
    case "task-detached":
      return tr("AI 客户端断开了连接", "An AI client disconnected");
    case "task-expired":
      return tr("AI 任务因过期被结束", "An AI task ended because it expired");
    case "operator-tool": {
      if (op.tool === "runs.exec") {
        const state = op.ok === false ? tr("失败", "failed") : tr("完成", "completed");
        return op.args !== null
          ? tr(`本机命令${state}：${op.args}`, `Local command ${state}: ${op.args}`)
          : tr(`本机命令${state}`, `Local command ${state}`);
      }
      const args = op.args !== null ? tr(`（${op.args}）`, ` (${op.args})`) : "";
      const failed = op.ok === false ? tr("（失败）", " (failed)") : "";
      return tr(`你在本机页面调用了 ${op.tool}${args}${failed}`, `You called ${op.tool} from the local page${args}${failed}`);
    }
    case "ai-tool": {
      const client =
        op.clientName !== null
          ? `${op.clientName}${op.clientVersion !== null ? ` ${op.clientVersion}` : ""}`
          : tr("AI 客户端", "An AI client");
      if (op.tool === "runs.exec" && op.args !== null) {
        return op.ok === false
          ? tr(`${client} 运行了命令失败：${op.args}`, `${client} ran a command that failed: ${op.args}`)
          : tr(`${client} 运行了命令：${op.args}`, `${client} ran a command: ${op.args}`);
      }
      return op.ok === false
        ? tr(`${client} 调用 ${op.tool} 失败`, `${client} called ${op.tool} (failed)`)
        : tr(`${client} 调用了 ${op.tool}`, `${client} called ${op.tool}`);
    }
    case "call-refused": {
      const actor = op.actor === "operator" ? tr("你", "You") : op.actor === "ai" ? tr("AI", "AI") : tr("一次调用", "A call");
      const where = op.actor === "operator" ? tr("在本机页面", "on the local page") : "";
      return op.actor === "unknown"
        ? tr(`一次对 ${op.tool} 的调用被拒绝`, `A call to ${op.tool} was refused`)
        : tr(`${actor}${where}调用 ${op.tool} 被拒绝`, `${actor} called ${op.tool}${where !== "" ? ` ${where}` : ""} and was refused`);
    }
  }
}

/** The secondary line beside one recent operation (source and outcome, never invented). */
function recentOpMeta(op: RecentOp, tr: Tr): string {
  switch (op.kind) {
    case "update-check":
    case "update-applied":
    case "update-rolled-back":
    case "update-refused":
      return tr("系统 · 更新", "System · update");
    case "operator-paused":
    case "operator-resumed":
      return op.scope === "task"
        ? tr("本机页面 · 任务", "Local page · task")
        : tr("本机页面 · AI 操作", "Local page · AI operations");
    case "policy-updated":
      return tr("本机页面 · 确认策略", "Local page · approval policy");
    case "profile-updated":
      return tr("本机页面 · AI 工具集", "Local page · AI tools profile");
    case "approval-requested":
      return tr("等待确认", "Awaiting approval");
    case "approval-decided":
      return tr("本机页面 · 等待确认", "Local page · approval");
    case "takeover":
    case "handback":
    case "task-ended":
      return tr("本机页面 · 任务", "Local page · task");
    case "task-detached":
      return tr("AI 客户端 · 任务", "AI client · task");
    case "task-expired":
      return tr("系统 · 任务", "System · task");
    case "operator-tool":
      if (op.tool === "runs.exec") return tr("本机工具", "Local tools");
      return tr("本机页面", "Local page");
    case "ai-tool":
      return tr("AI 客户端", "AI client");
    case "call-refused":
      return op.reason !== null ? tr(`未执行 · ${op.reason}`, `Not run · ${op.reason}`) : tr("未执行", "Not run");
  }
}

/** The two Summrise service processes get their product names as a second line; nothing else is guessed. */
function processServiceLabel(name: string): string | null {
  const base = name.trim().toLowerCase().replace(/\.exe$/, "");
  if (base === "summrise-device") return "Summrise device service";
  if (base === "summrise-launch") return "Launcher / supervisor";
  return null;
}

// ── System page body ─────────────────────────────────────────────────────────────────────────

function DMachineSystemBody(props: DMachineSystemPageProps) {
  const tr = useTr();
  const { device, version, snapshotVersion, joined, groupName, onGroup, onAccess } = props;
  const online = props.deviceOnline !== false;
  const offline = !online;
  const fetchFn = props.fetchFn ?? defaultFetch;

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

  // ── Local panel facts (/api/panel): service, update, network endpoints, event tails ────────
  const pageLife = useRef(0);
  const panelTicket = useRef(0);
  const sleepCancelRef = useRef<(() => void) | null>(null);
  const [panel, setPanel] = useState<PanelSnapshot | null>(null);
  const [panelLoading, setPanelLoading] = useState(true);
  const [panelError, setPanelError] = useState<string | null>(null);
  const [panelReadAtMs, setPanelReadAtMs] = useState<number | null>(null);
  const [panelLatencyMs, setPanelLatencyMs] = useState<number | null>(null);
  const [lastTestAtMs, setLastTestAtMs] = useState<number | null>(null);
  const [logOpen, setLogOpen] = useState(false);

  const loadPanel = useCallback(async () => {
    const ticket = ++panelTicket.current;
    setPanelLoading(true);
    setPanelError(null);
    const read = await readPanelSnapshot(fetchFn);
    if (ticket !== panelTicket.current) return;
    setPanelLoading(false);
    if (!read.ok) {
      setPanelError(read.error);
      return;
    }
    setPanel(read.snapshot);
    setPanelReadAtMs(Date.now());
    setPanelLatencyMs(read.latencyMs);
  }, [fetchFn]);

  const reloadPanel = () => {
    void loadPanel();
  };

  // ── Group read: only on the local page and only while joined (`/api/group/status` + fleet) ─
  const groupTicket = useRef(0);
  const [groupStatus, setGroupStatus] = useState<GroupStatusRead | null>(null);
  const [groupFleet, setGroupFleet] = useState<GroupMachinesRead | null>(null);
  const [groupLoading, setGroupLoading] = useState(false);

  const loadGroup = useCallback(async () => {
    const ticket = ++groupTicket.current;
    setGroupLoading(true);
    try {
      const status = await readGroupStatus(fetchFn);
      let fleet: GroupMachinesRead | null = null;
      if (status.kind === "joined") fleet = await readGroupFleet(fetchFn);
      if (ticket !== groupTicket.current) return;
      setGroupStatus(status);
      setGroupFleet(fleet);
    } catch {
      if (ticket !== groupTicket.current) return;
      setGroupStatus({ kind: "failed", reason: "the group read failed" });
      setGroupFleet(null);
    } finally {
      if (ticket === groupTicket.current) setGroupLoading(false);
    }
  }, [fetchFn]);

  // ── Update check (bounded poll for the device's confirmation) ──────────────────────────────
  const [updateChecking, setUpdateChecking] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [updateNotice, setUpdateNotice] = useState<string | null>(null);
  const [updateResult, setUpdateResult] = useState<"recorded" | "pending" | "error" | null>(null);
  const updateCheckingRef = useRef(false);

  const sleep = useCallback(
    (ms: number) =>
      new Promise<boolean>((resolve) => {
        let done = false;
        let timer: ReturnType<typeof setTimeout> | null = null;
        const finish = (ok: boolean) => {
          if (done) return;
          done = true;
          if (timer !== null) clearTimeout(timer);
          resolve(ok);
        };
        const cancel = () => finish(false);
        sleepCancelRef.current = cancel;
        timer = setTimeout(() => {
          if (sleepCancelRef.current === cancel) sleepCancelRef.current = null;
          finish(true);
        }, ms);
      }),
    []
  );

  // ── One bounded mount read per source; no polling on mount ─────────────────────────────────
  useEffect(() => {
    const mine = ++pageLife.current;
    setPanel(null);
    setPanelError(null);
    setPanelLoading(true);
    setPanelReadAtMs(null);
    setPanelLatencyMs(null);
    setUpdateChecking(false);
    updateCheckingRef.current = false;
    setUpdateError(null);
    setUpdateNotice(null);
    setUpdateResult(null);
    setLastTestAtMs(null);
    setLogOpen(false);
    void loadPanel();
    return () => {
      if (pageLife.current === mine) pageLife.current += 1;
      sleepCancelRef.current?.();
      sleepCancelRef.current = null;
    };
  }, [device.id, loadPanel]);

  useEffect(() => {
    groupTicket.current += 1;
    setGroupStatus(null);
    setGroupFleet(null);
    setGroupLoading(false);
    if (joined) void loadGroup();
    return () => {
      groupTicket.current += 1;
    };
  }, [device.id, joined, loadGroup]);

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

  // ── Update / restart lock + derived status ─────────────────────────────────────────────────
  const nowMs = Date.now();
  const currentVersion = effectiveVersion(panel, version);
  const updateStatus = deriveUpdateStatus({ panel, currentVersion, checking: updateChecking, nowMs });
  const updateBusy = updateChecking || updateStatus.busy;
  /** Offline / an update check / an in-flight update blocks both controls. */
  const actionLocked = offline || updateBusy;
  const restartLocked = actionLocked || restartOpen || restartBusy || restartDone;

  const openRestart = () => {
    if (actionLocked || restartOpen || restartBusyRef.current || restartDoneRef.current) return;
    setRestartError(null);
    setRestartOpen(true);
  };

  const cancelRestart = () => {
    if (restartBusyRef.current) return;
    setRestartOpen(false);
    setRestartError(null);
  };

  const confirmRestart = async () => {
    if (actionLocked || restartBusyRef.current || restartDoneRef.current) return;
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

  // ── Network test + log dialog ─────────────────────────────────────────────────────────────
  const [networkTesting, setNetworkTesting] = useState(false);
  const networkTestingRef = useRef(false);
  const logDialogRef = useRef<HTMLDivElement | null>(null);
  const logCloseRef = useRef<HTMLButtonElement | null>(null);
  const logTriggerRef = useRef<HTMLButtonElement | null>(null);

  const runNetworkTest = async () => {
    if (networkTestingRef.current) return;
    const mine = pageLife.current;
    networkTestingRef.current = true;
    setNetworkTesting(true);
    try {
      const read = await readPanelSnapshot(fetchFn);
      if (mine !== pageLife.current) return;
      if (read.ok) {
        setPanel(read.snapshot);
        setPanelReadAtMs(Date.now());
        setPanelLatencyMs(read.latencyMs);
        setPanelError(null);
        setPanelLoading(false);
      } else {
        setPanelLatencyMs(read.latencyMs);
        setPanelError(read.error);
      }
      if (joined) await loadGroup();
      if (mine !== pageLife.current) return;
      setLastTestAtMs(Date.now());
    } finally {
      networkTestingRef.current = false;
      if (mine === pageLife.current) setNetworkTesting(false);
    }
  };

  const runUpdateCheck = async () => {
    if (updateCheckingRef.current || offline) return;
    if (updateBusy || restartOpen || restartBusyRef.current || restartDoneRef.current) return;
    const mine = pageLife.current;
    updateCheckingRef.current = true;
    setUpdateChecking(true);
    setUpdateError(null);
    setUpdateNotice(null);
    setUpdateResult(null);
    try {
      // A fresh baseline lets the poll prove the check is new rather than an old record.
      const pre = await readPanelSnapshot(fetchFn);
      if (mine !== pageLife.current) return;
      const baseline = pre.ok ? pre.snapshot : panel;
      if (pre.ok) {
        setPanel(pre.snapshot);
        setPanelReadAtMs(Date.now());
        setPanelLatencyMs(pre.latencyMs);
        setPanelError(null);
      }
      const baselineCheck = newestCheckAtMs(baseline);
      const baselineEvent = newestUpdateEventTs(baseline);
      const baselinePhase = baseline?.update.phase ?? null;
      const requestedAt = Date.now();
      const post = await requestUpdateCheck(fetchFn);
      if (mine !== pageLife.current) return;
      if (!post.ok) {
        setUpdateResult("error");
        setUpdateError(
          post.unconfigured
            ? tr("本机没有配置更新源，无法检查更新。", "No update source is configured on this machine, so updates cannot be checked.")
            : post.detail !== null
              ? post.detail
              : post.error !== null
                ? post.error
                : tr(`本机返回 HTTP ${post.status ?? "?"}。`, `The machine answered HTTP ${post.status ?? "?"}.`)
        );
        return;
      }
      const waitMs =
        typeof props.updateCheckWaitMs === "number" && props.updateCheckWaitMs > 0 ? props.updateCheckWaitMs : UPDATE_CHECK_WAIT_MS;
      const pollMs =
        typeof props.updateCheckPollMs === "number" && props.updateCheckPollMs > 0 ? props.updateCheckPollMs : UPDATE_CHECK_POLL_MS;
      const deadline = Date.now() + waitMs;
      let latest: PanelSnapshot | null = baseline;
      let progress = false;
      const isBusyPhase = (value: PanelSnapshot["update"]["phase"]): boolean =>
        value === "downloading" || value === "staged" || value === "applying";
      const sawProgress = (snapshot: PanelSnapshot): boolean => {
        const check = newestCheckAtMs(snapshot);
        const event = newestUpdateEventTs(snapshot);
        if (baseline !== null) {
          if (check !== null && (baselineCheck === null || check > baselineCheck)) return true;
          if (event !== null && (baselineEvent === null || event > baselineEvent)) return true;
          return snapshot.update.phase !== baselinePhase && isBusyPhase(snapshot.update.phase);
        }
        // No baseline to compare against: only a record at/after this request is evidence of it.
        if (check !== null && check >= requestedAt - 2_000) return true;
        if (event !== null && event >= requestedAt - 2_000) return true;
        return isBusyPhase(snapshot.update.phase);
      };
      while (Date.now() < deadline) {
        const slept = await sleep(pollMs);
        if (!slept || mine !== pageLife.current) break;
        const read = await readPanelSnapshot(fetchFn);
        if (mine !== pageLife.current) return;
        if (!read.ok) continue;
        latest = read.snapshot;
        setPanel(read.snapshot);
        setPanelReadAtMs(Date.now());
        setPanelLatencyMs(read.latencyMs);
        setPanelError(null);
        setPanelLoading(false);
        if (sawProgress(read.snapshot)) progress = true;
        if (progress) {
          const check = newestCheckAtMs(read.snapshot);
          const event = newestUpdateEventTs(read.snapshot);
          const resultNewer = check !== null && event !== null && event > check;
          const settled = check !== null && Date.now() - check >= UPDATE_SETTLE_MS;
          if (isBusyPhase(read.snapshot.update.phase) || resultNewer || settled) break;
        }
      }
      if (mine !== pageLife.current) return;
      const finalRead = await readPanelSnapshot(fetchFn);
      if (mine !== pageLife.current) return;
      if (finalRead.ok) {
        latest = finalRead.snapshot;
        setPanel(finalRead.snapshot);
        setPanelReadAtMs(Date.now());
        setPanelLatencyMs(finalRead.latencyMs);
        setPanelError(null);
        setPanelLoading(false);
      }
      if (progress && latest !== null) {
        setUpdateResult("recorded");
        setUpdateNotice(tr("本机已记录这次更新检查。", "The machine recorded this update check."));
      } else {
        setUpdateResult("pending");
        setUpdateNotice(
          tr(
            "已发送检查请求，但等待期间没有看到新的检查记录；可能距上次检查不足 10 分钟、处于失败退避或更新正在进行。稍后刷新查看。",
            "The check request was sent, but no new check record appeared while waiting; the machine may have checked within the last 10 minutes, be in failure backoff, or be updating. Refresh later."
          )
        );
      }
    } catch (cause) {
      if (mine !== pageLife.current) return;
      setUpdateResult("error");
      setUpdateError(errorDetail(cause, tr));
    } finally {
      if (mine === pageLife.current) {
        updateCheckingRef.current = false;
        setUpdateChecking(false);
      }
      sleepCancelRef.current = null;
    }
  };

  // The log dialog: focus moves in on open, Tab stays inside, Escape closes, focus returns to the
  // trigger button. The page underneath stays mounted (the trigger keeps its place).
  useEffect(() => {
    if (!logOpen) return;
    logCloseRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setLogOpen(false);
        return;
      }
      if (event.key !== "Tab") return;
      const root = logDialogRef.current;
      if (root === null) return;
      const focusable = Array.from(
        root.querySelectorAll<HTMLElement>(
          'button:not([disabled]), [href], input:not([disabled]), textarea:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])'
        )
      );
      if (focusable.length === 0) {
        event.preventDefault();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (event.shiftKey) {
        if (active === first || !root.contains(active)) {
          event.preventDefault();
          last.focus();
        }
      } else if (active === last || !root.contains(active)) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      const trigger = logTriggerRef.current;
      if (trigger !== null && typeof trigger.focus === "function") trigger.focus();
    };
  }, [logOpen]);

  // ── Derived view state ────────────────────────────────────────────────────────────────────
  const pageOrigin =
    typeof window !== "undefined" && typeof window.location?.origin === "string" && window.location.origin !== ""
      ? window.location.origin
      : null;
  const panelErrorText = panelError !== null ? readErrorText(panelError, tr) : null;
  const dataDir = panel?.dataDir ?? null;
  const mcpEndpoint = panel?.mcpEndpoint ?? null;

  // Before the first successful panel read, nothing is known yet: say so instead of guessing a
  // state from `online`/props (an in-flight read must never flash "运行中" or "已是最新").
  const panelLoadingInitial = panel === null && panelLoading && panelError === null;
  const serviceState = panel?.service.state ?? null;
  let serviceWord: string;
  if (serviceState === "running") serviceWord = tr("运行中", "Running");
  else if (serviceState === "starting") serviceWord = tr("启动中", "Starting");
  else if (serviceState === "stopping") serviceWord = tr("停止中", "Stopping");
  else if (serviceState === "stopped") serviceWord = tr("已停止", "Stopped");
  else if (panelLoadingInitial) serviceWord = tr("读取中…", "Reading…");
  else if (online) serviceWord = tr("运行中", "Running");
  else serviceWord = tr("离线", "Offline");
  const serviceNeedsAttention =
    serviceState === "starting" ||
    serviceState === "stopping" ||
    serviceState === "stopped" ||
    (serviceState === null && !online && !panelLoadingInitial) ||
    (panel === null && panelError !== null);
  const versionTag = withV(currentVersion);
  const uptimeMs =
    panel?.service.startedAtMs !== null && panel?.service.startedAtMs !== undefined
      ? formatUptime(panel.service.startedAtMs, nowMs, tr)
      : null;

  let serviceNote: ReactNode;
  if (panelError !== null && panel === null) {
    serviceNote = (
      <>
        {tr("本机状态读取失败", "Could not read local state")}
        <button type="button" className="d-machine-linkbtn" data-lf-service-retry="true" onClick={reloadPanel}>
          {tr("重试", "Retry")}
        </button>
      </>
    );
  } else if (panelLoadingInitial) {
    serviceNote = tr("正在读取本机状态…", "Reading local state…");
  } else if (serviceState === "stopped" || serviceState === "stopping") {
    serviceNote = tr("本机服务已停止或正在停止", "The local service is stopped or stopping");
  } else if (serviceState === "starting") {
    serviceNote = tr("服务正在启动", "The service is starting");
  } else if (!online && serviceState === null) {
    serviceNote = tr("本机状态不可用；请重试", "Local state unavailable; retry");
  } else {
    const parts: string[] = [tr("在线", "Online")];
    if (uptimeMs !== null) parts.push(tr(`已运行 ${uptimeMs}`, `up ${uptimeMs}`));
    parts.push(joined ? tr("群组内直连", "Direct in group") : tr("仅本机", "This machine only"));
    serviceNote = parts.join(" · ");
  }

  // 这台主机
  let hostValue: string;
  let hostNote: string;
  if (facts !== null) {
    hostValue = osShort(facts.os) ?? tr("未知", "Unknown");
    const hostname = (facts.machine ?? "").trim() || (device.name ?? "").trim();
    hostNote = hostStatNote(facts, tr) + (hostname !== "" ? ` · ${hostname}` : "");
  } else if (factsLoading) {
    hostValue = tr("读取中…", "Reading…");
    hostNote = "";
  } else {
    hostValue = tr("未知", "Unknown");
    hostNote = tr("读取失败", "Read failed");
  }
  const factRows = facts !== null ? buildFactRows(facts, device.name, dataDir, pageOrigin, tr) : [];

  // 群组连接
  const groupNameResolved = groupName ?? (groupStatus?.kind === "joined" ? groupStatus.group.name : null);
  let groupValue: string;
  let groupNote: ReactNode;
  let groupAmber = false;
  let groupRetryable = false;
  if (!joined) {
    groupValue = tr("未加入", "Not joined");
    groupNote = tr("本机模式；可在账号菜单的「群组面板」加入", "Local mode; join from the Group panel in the account menu");
  } else if (groupStatus?.kind === "unreachable") {
    groupValue = tr("群组不可达", "Group unreachable");
    groupAmber = true;
    groupRetryable = true;
    groupNote = tr("群组主机不可达；在线数未知", "The group host is unreachable; online count unknown");
  } else if (groupStatus?.kind === "failed") {
    groupValue = tr("群组状态未知", "Group status unknown");
    groupAmber = true;
    groupRetryable = true;
    groupNote = groupStatus.reason || tr("群组状态读取失败", "Could not read the group status");
  } else if (groupStatus?.kind === "not_joined") {
    groupValue = tr("未加入", "Not joined");
    groupNote = tr("本机模式；可在账号菜单的「群组面板」加入", "Local mode; join from the Group panel in the account menu");
  } else {
    groupValue = groupNameResolved !== null ? tr(`已连接 ${groupNameResolved}`, `Connected to ${groupNameResolved}`) : tr("已连接", "Connected");
    if (groupStatus?.kind === "joined") {
      if (groupFleet?.kind === "ok" && groupFleet.machines.length > 0) {
        const total = groupFleet.machines.length;
        const onlineCount = groupFleet.machines.filter((machine) => machine.online).length;
        groupNote = tr(`${onlineCount} / ${total} 台机器在线 · 直连`, `${onlineCount} / ${total} machines online · direct`);
      } else if (groupLoading) {
        groupNote = tr("正在读取在线情况…", "Reading online status…");
      } else {
        groupNote = tr("直连 · 在线数未知", "Direct · online count unknown");
      }
    } else {
      groupNote = groupLoading ? tr("正在读取群组状态…", "Reading group status…") : tr("群组状态未知", "Group status unknown");
    }
  }

  // 网络与可达性
  const fleetOnline = groupFleet?.kind === "ok" ? groupFleet.machines.filter((machine) => machine.online).length : null;
  const fleetTotal = groupFleet?.kind === "ok" ? groupFleet.machines.length : null;
  let groupNetBadge: string;
  let groupNetTone: string;
  let groupNetMeta: string;
  if (groupStatus?.kind === "unreachable") {
    groupNetBadge = tr("不可达", "Unreachable");
    groupNetTone = "is-amber";
    groupNetMeta = tr("群组主机不可达；在线数未知", "Group host unreachable; online count unknown");
  } else if (groupStatus?.kind === "failed") {
    groupNetBadge = tr("未知", "Unknown");
    groupNetTone = "is-neutral";
    groupNetMeta = tr("群组状态读取失败", "Could not read group status");
  } else if (groupStatus?.kind === "joined") {
    if (fleetOnline !== null && fleetTotal !== null) {
      groupNetMeta = tr(`${fleetOnline} / ${fleetTotal} 台机器在线`, `${fleetOnline} / ${fleetTotal} machines online`);
      if (fleetOnline > 0) {
        groupNetBadge = tr("已连接", "Connected");
        groupNetTone = "is-green";
      } else {
        groupNetBadge = tr("无在线机器", "No machine online");
        groupNetTone = "is-amber";
      }
    } else {
      groupNetMeta = tr("在线数未知", "Online count unknown");
      groupNetBadge = tr("已连接", "Connected");
      groupNetTone = "is-green";
    }
  } else {
    groupNetBadge = groupLoading ? tr("读取中…", "Reading…") : tr("未知", "Unknown");
    groupNetTone = "is-neutral";
    groupNetMeta = groupLoading ? tr("正在读取群组状态…", "Reading group status…") : tr("群组状态未知", "Group status unknown");
  }

  // 更新 / 上次检查
  const updateDisplayKind = panelLoadingInitial ? "loading" : updateStatus.kind;
  const updateShort = updateShortLabel(updateStatus, tr);
  const checkAt = updateStatus.checkAtMs;
  const checkValue =
    checkAt !== null
      ? `${formatLocalMoment(checkAt)}${updateStatus.checkTrigger !== null ? ` · ${updateTriggerLabel(updateStatus.checkTrigger, tr)}` : ""}`
      : panelLoadingInitial
        ? tr("读取中…", "Reading…")
        : tr("未检查", "Not checked");
  let updateNoteText: string;
  if (panelLoadingInitial) {
    updateNoteText = tr("正在读取本机状态与更新信息…", "Reading local state and update information…");
  } else if (updateStatus.kind === "updating") {
    updateNoteText = tr(
      `当前版本 ${currentVersion !== null ? withV(currentVersion) : "未知"} · 更新进行中`,
      `Current ${currentVersion !== null ? withV(currentVersion) : "unknown"} · update in progress`
    );
  } else if (updateStatus.kind === "checking") {
    updateNoteText = tr(
      `当前版本 ${currentVersion !== null ? withV(currentVersion) : "未知"} · 等待检查结果`,
      `Current ${currentVersion !== null ? withV(currentVersion) : "unknown"} · waiting for check result`
    );
  } else if (checkAt !== null) {
    updateNoteText = tr(
      `当前版本 ${currentVersion !== null ? withV(currentVersion) : "未知"} · 已检查 ${formatClock(checkAt, nowMs)}`,
      `Current ${currentVersion !== null ? withV(currentVersion) : "unknown"} · checked ${formatClock(checkAt, nowMs)}`
    );
  } else if (updateStatus.resultOutcome !== null) {
    updateNoteText = tr(
      `当前版本 ${currentVersion !== null ? withV(currentVersion) : "未知"} · 上次更新${updateStatus.resultOutcome === "applied" ? "已应用" : updateStatus.resultOutcome === "rolled_back" ? "已回滚" : "被拒绝"}`,
      `Current ${currentVersion !== null ? withV(currentVersion) : "unknown"} · last update ${updateStatus.resultOutcome === "applied" ? "applied" : updateStatus.resultOutcome === "rolled_back" ? "rolled back" : "refused"}`
    );
  } else {
    updateNoteText = tr(
      `当前版本 ${currentVersion !== null ? withV(currentVersion) : "未知"} · 未检查`,
      `Current ${currentVersion !== null ? withV(currentVersion) : "unknown"} · not checked`
    );
  }

  // 网络 footer: measured time only, never a fabricated group latency.
  const groupFootSuffix = !joined
    ? ""
    : groupStatus?.kind === "unreachable"
      ? tr(" · 群组主机不可达", " · group host unreachable")
      : groupStatus?.kind === "failed"
        ? tr(" · 群组状态读取失败", " · group status read failed")
        : groupStatus?.kind === "joined" && fleetOnline !== null && fleetTotal !== null
          ? tr(` · 群组直连 ${fleetOnline} / ${fleetTotal} 在线`, ` · group direct ${fleetOnline} / ${fleetTotal} online`)
          : tr(" · 群组在线数未知", " · group online count unknown");
  const latencyText = panelLatencyMs !== null ? `${Math.round(panelLatencyMs)} ms` : null;
  let networkFoot: string;
  if (panelError !== null && lastTestAtMs !== null) {
    networkFoot = tr(
      `最近一次测试失败：${panelErrorText}${latencyText !== null ? `（耗时 ${latencyText}）` : ""}。`,
      `The last test failed: ${panelErrorText}${latencyText !== null ? ` (took ${latencyText})` : ""}.`
    );
  } else if (panelError !== null && panel === null) {
    networkFoot = tr(
      `本机状态读取失败：${panelErrorText}${latencyText !== null ? `（耗时 ${latencyText}）` : ""}。`,
      `Could not read local state: ${panelErrorText}${latencyText !== null ? ` (took ${latencyText})` : ""}.`
    );
  } else if (panelError !== null) {
    networkFoot = tr(
      `最近一次读取失败：${panelErrorText}；本页显示的是上次成功读取的结果。`,
      `The last read failed: ${panelErrorText}; this page shows the last successful read.`
    );
  } else if (lastTestAtMs !== null && panelReadAtMs !== null) {
    networkFoot = tr(
      `最近一次测试：${formatLocalMoment(lastTestAtMs)}${latencyText !== null ? ` · 本机状态读取 ${latencyText}（实测请求耗时）` : ""}${groupFootSuffix}。`,
      `Last test: ${formatLocalMoment(lastTestAtMs)}${latencyText !== null ? ` · local state read took ${latencyText} (measured)` : ""}${groupFootSuffix}.`
    );
  } else if (panelReadAtMs !== null) {
    networkFoot = tr(
      `最近一次读取：${formatLocalMoment(panelReadAtMs)}${latencyText !== null ? ` · 本机状态读取 ${latencyText}（实测请求耗时）` : ""}${groupFootSuffix}。`,
      `Last read: ${formatLocalMoment(panelReadAtMs)}${latencyText !== null ? ` · local state read took ${latencyText} (measured)` : ""}${groupFootSuffix}.`
    );
  } else {
    networkFoot = panelLoading
      ? tr("正在读取本机网络信息…", "Reading local network info…")
      : tr("还没有读取到本机网络信息。", "No local network read yet.");
  }
  const networkHonesty = tr(
    "页面与 MCP 只在本机回环监听；群组延迟未报告。",
    "The page and MCP listen only on loopback; group latency is not reported."
  );

  // 最近操作 / 日志
  const recentOps = useMemo(() => panelOperations(panel, { limit: RECENT_OPERATION_LIMIT }), [panel]);
  const logLines = useMemo(() => (logOpen && panel !== null ? panelLogLines(panel, PANEL_LOG_LIMIT) : []), [logOpen, panel]);
  const eventsUnreadable = panel !== null && panel.events === null;
  const eventsOnlyUpdates = eventsUnreadable && panel !== null && panel.updateEvents !== null;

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

  // ── Render: top status cards ──────────────────────────────────────────────────────────────
  const stats = (
    <div className="d-machine-stats" data-lf-system-stats="true">
      <div className={"d-machine-stat" + (serviceNeedsAttention ? " is-offline" : "")} data-lf-system-stat="service">
        <div className="d-machine-stat-label">{tr("服务状态", "Service status")}</div>
        <div className={"d-machine-stat-value" + (serviceNeedsAttention ? " is-amber" : "")} data-lf-system-stat-value="service">
          {serviceWord}
          {versionTag !== null && (
            <span className="d-machine-stat-ver">{tr(`Summrise ${versionTag}`, `Summrise ${versionTag}`)}</span>
          )}
        </div>
        <div className="d-machine-stat-note" data-lf-system-stat-note="service">
          {serviceNote}
        </div>
      </div>

      <div className="d-machine-stat" data-lf-system-stat="update">
        <div className="d-machine-stat-label">{tr("更新", "Updates")}</div>
        <div className="d-machine-stat-value" data-lf-system-stat-value="update" data-lf-system-update-kind={updateDisplayKind}>
          {panelLoadingInitial ? tr("读取中…", "Reading…") : updateShort}
        </div>
        <div className="d-machine-stat-note" data-lf-system-stat-note="update">
          {updateNoteText}
        </div>
      </div>

      <div className="d-machine-stat" data-lf-system-stat="host">
        <div className="d-machine-stat-label">{tr("这台主机", "This host")}</div>
        <div className="d-machine-stat-value" data-lf-system-stat-value="host">
          {hostValue}
        </div>
        <div className="d-machine-stat-note" data-lf-system-stat-note="host">
          {hostNote}
          {factsError !== null && !factsLoading && (
            <>
              {" "}
              <button type="button" className="d-machine-linkbtn" data-lf-host-retry="true" onClick={() => void loadFacts()}>
                {tr("重试", "Retry")}
              </button>
            </>
          )}
        </div>
      </div>

      <div className={"d-machine-stat" + (groupAmber ? " is-offline" : "")} data-lf-system-stat="group">
        <div className="d-machine-stat-label">{tr("群组连接", "Group connection")}</div>
        <div className={"d-machine-stat-value" + (groupAmber ? " is-amber" : "")} data-lf-system-stat-value="group">
          {groupValue}
        </div>
        <div className="d-machine-stat-note" data-lf-system-stat-note="group">
          {groupNote}
          {groupRetryable && (
            <>
              {" "}
              <button type="button" className="d-machine-linkbtn" data-lf-group-retry="true" onClick={() => void loadGroup()}>
                {tr("重试", "Retry")}
              </button>
            </>
          )}
          {joined && onGroup !== undefined && (
            <>
              {" "}
              <button type="button" className="d-machine-linkbtn" data-lf-system-group="true" onClick={onGroup}>
                {tr("查看群组 →", "View group →")}
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );

  // ── Render: application / update / restart card ───────────────────────────────────────────
  const appCard = (
    <section className="d-machine-card" data-lf-app-card="true" aria-labelledby="d-machine-app-title">
      <div className="d-machine-card-head">
        <div className="d-machine-card-heading">
          <h2 id="d-machine-app-title">{tr("应用与更新", "App & updates")}</h2>
          <p className="d-machine-sub">
            {tr(
              "这台机器上运行的 Summrise 应用；更新与重启会影响正在运行的任务。",
              "The Summrise app running on this machine; updating and restarting affect running tasks."
            )}
          </p>
        </div>
        <div className="d-machine-head-actions">
          <button
            type="button"
            className="d-machine-btn"
            data-lf-update-check="true"
            disabled={restartLocked || updateChecking}
            onClick={() => void runUpdateCheck()}
          >
            {updateChecking ? tr("正在检查…", "Checking…") : tr("检查更新", "Check for updates")}
          </button>
          <button
            type="button"
            className="d-machine-btn"
            data-lf-machine-restart="true"
            disabled={restartLocked}
            onClick={openRestart}
          >
            {tr("重启应用", "Restart app")}
          </button>
        </div>
      </div>

      <dl className="d-machine-meta-grid">
        <div>
          <dt>{tr("当前版本", "Current version")}</dt>
          <dd data-lf-app-version="true">{currentVersion ?? tr("未知", "Unknown")}</dd>
        </div>
        <div>
          <dt>{tr("更新状态", "Update status")}</dt>
          <dd data-lf-update-status="true" data-lf-update-kind={updateDisplayKind}>
            {panelLoadingInitial ? tr("读取中…", "Reading…") : updateShort}
          </dd>
        </div>
        <div>
          <dt>{tr("上次检查", "Last check")}</dt>
          <dd data-lf-app-last-check="true">{checkValue}</dd>
        </div>
        <div>
          <dt>{tr("页面快照", "Page snapshot")}</dt>
          <dd data-lf-app-snapshot="true">{snapshotVersion ?? tr("未知", "Unknown")}</dd>
        </div>
      </dl>

      <p className="d-machine-hint" data-lf-update-detail="true">
        {panelLoadingInitial
          ? tr("正在读取本机状态与更新信息…", "Reading local state and update information…")
          : updateDetail(updateStatus, tr)}
      </p>

      {offline && (
        <p className="d-machine-note is-amber" role="status" data-lf-restart-offline="true">
          {tr(
            "这台机器当前离线；检查更新与重启应用不可用。",
            "This machine is offline; checking for updates and restarting the app are unavailable."
          )}
        </p>
      )}

      {updateError !== null && (
        <p className="d-machine-inline-error" role="alert" data-lf-update-error="true">
          {tr("检查更新失败：", "Update check failed: ")}
          {updateError}
        </p>
      )}

      {updateChecking && (
        <p className="d-machine-state" role="status" data-lf-update-checking="true">
          {tr("正在检查更新，等待本机记录结果…", "Checking for updates; waiting for the machine to record the result…")}
        </p>
      )}

      {updateNotice !== null && (
        <p
          className={"d-machine-note " + (updateResult === "pending" ? "is-amber" : "is-green")}
          role="status"
          aria-live="polite"
          data-lf-update-note="true"
          data-lf-update-result={updateResult ?? undefined}
        >
          {updateNotice}
        </p>
      )}

      <p className="d-machine-warn" data-lf-machine-restart-hint="true">
        {tr(
          "重启会中断这台机器上的终端、浏览器页面和进行中的 AI 任务；建议在任务结束后操作。",
          "Restarting interrupts terminals, browser pages and in-progress AI tasks on this machine; do this after tasks finish."
        )}
      </p>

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
              disabled={restartBusy || offline || updateBusy}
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

      <div className="d-machine-actions d-machine-app-actions">
        <button type="button" className="d-machine-btn" data-lf-system-access="true" onClick={onAccess}>
          {tr("查看接入与策略", "View access & policy")}
        </button>
      </div>
    </section>
  );

  // ── Render: background processes card ──────────────────────────────────────────────────────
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
          const serviceLabel = processServiceLabel(row.name);
          return (
            <div className="d-machine-process-item" key={`${row.pid}-${index}`}>
              <div className="d-machine-process-row" data-lf-process-row={row.pid}>
                <span className="d-machine-process-name" title={row.name}>
                  <span className="d-machine-process-name-text">{row.name}</span>
                  {serviceLabel !== null && (
                    <span className="d-machine-process-sub" data-lf-process-sub={row.pid}>
                      {serviceLabel}
                    </span>
                  )}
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
              "设备服务看到的进程；系统保护进程不会被结束，其他进程结束前会再次确认。",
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

  // ── Render: network & reachability card ───────────────────────────────────────────────────
  const networkCard = (
    <section className="d-machine-card" data-lf-network-card="true" aria-labelledby="d-machine-network-title">
      <div className="d-machine-card-head">
        <div className="d-machine-card-heading">
          <h2 id="d-machine-network-title">{tr("网络与可达性", "Network & reachability")}</h2>
          <p className="d-machine-sub">
            {joined
              ? tr("本机页面、MCP 端点与群组直连。", "This local page, the MCP endpoint and group direct links.")
              : tr("本机页面与 MCP 端点；加入群组后显示直连。", "This local page and the MCP endpoint; direct group links appear after joining.")}
          </p>
        </div>
        <div className="d-machine-head-actions">
          <button
            type="button"
            className="d-machine-btn"
            data-lf-network-test="true"
            disabled={networkTesting}
            onClick={() => void runNetworkTest()}
          >
            {networkTesting ? tr("测试中…", "Testing…") : tr("测试", "Test")}
          </button>
        </div>
      </div>

      <div className="d-machine-net-list">
        <div className="d-machine-net-row" data-lf-network-row="page">
          <div className="d-machine-net-main">
            <div className="d-machine-net-name">{tr("本机页面", "Local page")}</div>
            <code className="d-machine-mono d-machine-net-value" data-lf-network-page-url="true">
              {pageOrigin !== null ? `${pageOrigin}/` : tr("未知", "Unknown")}
            </code>
          </div>
          <span className="d-machine-tag is-green" data-lf-network-state="page">
            {tr("当前页面", "This page")}
          </span>
        </div>

        <div className="d-machine-net-row" data-lf-network-row="mcp">
          <div className="d-machine-net-main">
            <div className="d-machine-net-name">{tr("本机 MCP", "Local MCP")}</div>
            <code className="d-machine-mono d-machine-net-value" data-lf-network-mcp-url="true">
              {mcpEndpoint ?? (panel === null && panelLoading ? tr("读取中…", "Reading…") : tr("未知", "Unknown"))}
            </code>
          </div>
          <span
            className={"d-machine-tag " + (mcpEndpoint !== null ? "is-green" : panelError !== null && panel === null ? "is-amber" : "is-neutral")}
            data-lf-network-state="mcp"
          >
            {mcpEndpoint !== null
              ? tr("已由本机报告", "Reported by this machine")
              : panel === null && panelLoading
                ? tr("读取中…", "Reading…")
                : panelError !== null && panel === null
                  ? tr("读取失败", "Read failed")
                  : tr("未知", "Unknown")}
          </span>
        </div>

        {joined && (
          <div className="d-machine-net-row" data-lf-network-row="group">
            <div className="d-machine-net-main">
              <div className="d-machine-net-name">{tr("群组直连", "Group direct")}</div>
              <span className="d-machine-net-value d-machine-net-group" data-lf-network-group-name="true">
                {groupNameResolved ?? tr("未知", "Unknown")}
              </span>
              <span className="d-machine-net-meta" data-lf-network-group-meta="true">
                {groupNetMeta}
              </span>
            </div>
            <span className={"d-machine-tag " + groupNetTone} data-lf-network-state="group">
              {groupNetBadge}
            </span>
          </div>
        )}
      </div>

      <p className="d-machine-hint" data-lf-network-footnote="true">
        {networkFoot} {networkHonesty}
      </p>
    </section>
  );

  // ── Render: recent operations card ────────────────────────────────────────────────────────
  let recentBody: ReactNode;
  if (panel === null && panelLoading) {
    recentBody = (
      <p className="d-machine-state" role="status" data-lf-recent-loading="true">
        {tr("正在读取本机状态…", "Reading local state…")}
      </p>
    );
  } else if (eventsUnreadable && recentOps.length === 0) {
    recentBody = (
      <div className="d-machine-error" role="alert" data-lf-recent-unreadable="true">
        <span>{tr("本机事件记录不可读，无法显示最近操作。", "The local event log could not be read, so recent operations are unavailable.")}</span>
        <button type="button" className="d-machine-btn" data-lf-recent-retry="true" onClick={reloadPanel}>
          {tr("重试", "Retry")}
        </button>
      </div>
    );
  } else if (panel !== null && recentOps.length === 0) {
    recentBody = (
      <div className="d-machine-empty" data-lf-recent-empty="true">
        <p>{tr("还没有本机操作记录", "No local operations recorded yet")}</p>
      </div>
    );
  } else if (panel === null) {
    recentBody = (
      <div className="d-machine-empty" data-lf-recent-empty="true">
        <p>{tr("还没有本机操作记录", "No local operations recorded yet")}</p>
      </div>
    );
  } else {
    recentBody = (
      <ol className="d-machine-recent-list" data-lf-recent-list="true">
        {recentOps.map((op, index) => (
          <li className="d-machine-recent-item" key={`${op.kind}-${op.tsMs}-${index}`} data-lf-recent-op={op.kind}>
            <span className="d-machine-recent-dot" aria-hidden="true" />
            <div className="d-machine-recent-main">
              <p className="d-machine-recent-sentence">{recentOpSentence(op, tr)}</p>
              <p className="d-machine-recent-meta">{recentOpMeta(op, tr)}</p>
            </div>
            <time className="d-machine-recent-time" dateTime={new Date(op.tsMs).toISOString()} data-lf-recent-time={op.tsMs}>
              {formatClock(op.tsMs, nowMs)}
            </time>
          </li>
        ))}
      </ol>
    );
  }

  const recentCard = (
    <section className="d-machine-card" data-lf-recent-card="true" aria-labelledby="d-machine-recent-title">
      <div className="d-machine-card-head">
        <div className="d-machine-card-heading">
          <h2 id="d-machine-recent-title">{tr("最近操作", "Recent operations")}</h2>
          <p className="d-machine-sub">{tr("这台机器最近记录的本机操作。", "Operations this machine recorded recently.")}</p>
        </div>
        <div className="d-machine-head-actions">
          <button
            type="button"
            className="d-machine-btn"
            data-lf-recent-refresh="true"
            disabled={panelLoading && panel === null}
            onClick={reloadPanel}
          >
            {panelLoading && panel !== null ? tr("刷新中…", "Refreshing…") : tr("刷新", "Refresh")}
          </button>
        </div>
      </div>

      {eventsOnlyUpdates && (
        <p className="d-machine-note is-amber" data-lf-recent-partial="true">
          {tr(
            "本机事件日志不可读；下面只显示更新记录。",
            "The local event log could not be read; only update records are shown below."
          )}
        </p>
      )}

      {recentBody}

      <div className="d-machine-recent-foot">
        <span className="d-machine-hint">{tr("需要更多历史？", "Need more history?")}</span>
        <button
          type="button"
          className="d-machine-btn"
          ref={logTriggerRef}
          data-lf-recent-logs="true"
          onClick={() => setLogOpen(true)}
        >
          {tr("查看本机日志 →", "View local log →")}
        </button>
      </div>
    </section>
  );

  // ── Render: local log dialog ──────────────────────────────────────────────────────────────
  const logDialog = logOpen ? (
    <div
      className="d-machine-dialog-backdrop"
      data-lf-log-backdrop="true"
      role="presentation"
      onClick={(event) => {
        if (event.target === event.currentTarget) setLogOpen(false);
      }}
    >
      <div
        className="d-machine-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="d-machine-log-title"
        ref={logDialogRef}
        data-lf-log-dialog="true"
      >
        <div className="d-machine-dialog-head">
          <div className="d-machine-dialog-heading">
            <h2 id="d-machine-log-title">{tr("本机日志", "Local log")}</h2>
            <p className="d-machine-sub">
              {tr(
                `来自 /api/panel 的最近事件，只读；最多显示 ${PANEL_LOG_LIMIT} 条。`,
                `Recent events from /api/panel, read-only; at most ${PANEL_LOG_LIMIT} rows.`
              )}
            </p>
          </div>
          <button
            type="button"
            className="d-machine-btn"
            ref={logCloseRef}
            data-lf-log-close="true"
            onClick={() => setLogOpen(false)}
          >
            {tr("关闭", "Close")}
          </button>
        </div>

        <div className="d-machine-dialog-body">
          {panelError !== null && (
            <div className="d-machine-error" role="alert" data-lf-log-error="true">
              <span>
                {tr("本机状态读取失败：", "Could not read local state: ")}
                {panelErrorText}
              </span>
              <button type="button" className="d-machine-btn" data-lf-log-retry="true" onClick={reloadPanel} disabled={panelLoading}>
                {tr("重试", "Retry")}
              </button>
            </div>
          )}
          {panel === null && panelLoading && (
            <p className="d-machine-state" role="status" data-lf-log-loading="true">
              {tr("正在读取本机事件记录…", "Reading local event records…")}
            </p>
          )}
          {panel !== null && panelLoading && (
            <p className="d-machine-state" role="status" data-lf-log-refreshing="true">
              {tr("正在刷新本机事件记录…", "Refreshing local event records…")}
            </p>
          )}
          {panel !== null && eventsUnreadable && logLines.length === 0 ? (
            <div className="d-machine-empty" data-lf-log-unreadable="true">
              <p>{tr("本机事件记录不可读。", "The local event log could not be read.")}</p>
              <button type="button" className="d-machine-btn" data-lf-log-retry="true" onClick={reloadPanel}>
                {tr("重试", "Retry")}
              </button>
            </div>
          ) : panel !== null && logLines.length === 0 ? (
            <div className="d-machine-empty" data-lf-log-empty="true">
              <p>{tr("还没有本机操作记录", "No local operations recorded yet")}</p>
            </div>
          ) : panel !== null ? (
            <ol className="d-machine-log-list" data-lf-log-list="true">
              {logLines.map((line) => (
                <li className="d-machine-log-row" key={line.key} data-lf-log-row={line.event ?? "raw"}>
                  <span className="d-machine-log-time d-machine-mono">
                    {line.tsMs !== null ? formatLocalMoment(line.tsMs) : "—"}
                  </span>
                  <div className="d-machine-log-main">
                    {line.op !== null ? (
                      <>
                        <p className="d-machine-log-sentence">{recentOpSentence(line.op, tr)}</p>
                        <p className="d-machine-log-meta">{recentOpMeta(line.op, tr)}</p>
                      </>
                    ) : (
                      <p className="d-machine-log-raw d-machine-mono">{line.raw ?? line.event ?? "—"}</p>
                    )}
                  </div>
                </li>
              ))}
            </ol>
          ) : null}
        </div>

        <div className="d-machine-dialog-foot">
          <span className="d-machine-hint">
            {tr("日志只读；完整的设备审计保留在本机。", "This log is read-only; the full device audit stays on this machine.")}
          </span>
          <div className="d-machine-actions">
            <button
              type="button"
              className="d-machine-btn"
              data-lf-log-refresh="true"
              disabled={panelLoading}
              onClick={reloadPanel}
            >
              {panelLoading ? tr("刷新中…", "Refreshing…") : tr("刷新", "Refresh")}
            </button>
            <button
              type="button"
              className="d-machine-btn"
              data-lf-log-close-foot="true"
              onClick={() => setLogOpen(false)}
            >
              {tr("关闭", "Close")}
            </button>
          </div>
        </div>
      </div>
    </div>
  ) : null;

  return (
    <div className="d-machine-page d-machine-system" data-lf-machine-system="true">
      {stats}
      {panelError !== null && (
        <div className="d-machine-error" role="alert" data-lf-panel-error="true">
          <span>
            {tr("读取本机状态失败：", "Could not read local state: ")}
            {panelErrorText}
            {panel !== null ? tr("（当前显示上次读取的结果）", " (showing the last successful read)") : ""}
          </span>
          <button type="button" className="d-machine-btn" data-lf-panel-retry="true" onClick={reloadPanel}>
            {tr("重试", "Retry")}
          </button>
        </div>
      )}
      <div className="d-machine-grid">
        <div className="d-machine-col-main">
          {appCard}
          {processesCard}
          {factsCard}
        </div>
        <aside className="d-machine-col-side">
          {networkCard}
          {recentCard}
        </aside>
      </div>
      {logDialog}
    </div>
  );
}

/**
 * 本机 · 机器: status, update check/restart, processes, machine facts, network reachability and
 * recent operations. A remote machine gets the read-only notice instead and none of the cards
 * mount, so no API is called.
 */
export function DMachineSystemPage(props: DMachineSystemPageProps): JSX.Element {
  if (props.remote) {
    return <MachineRemoteNotice device={props.device} onAccess={props.onAccess} />;
  }
  return <DMachineSystemBody {...props} />;
}
