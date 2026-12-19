/**
 * Every new string of the AI-operations chrome (design/page.md §0.3, Appendix).
 *
 * The approved page keeps the existing English shell (rail labels, onboarding, Fleet, group
 * panel, reused tabs) and draws the new AI-operations surface in Chinese, exactly as the D
 * mockup does. New chrome reads its words from this one table so a locale switch is one file:
 * nothing in the components below hard-codes a new label. Numerals are rendered with
 * `font-variant-numeric: tabular-nums` in CSS; `Esc`/`Alt+1..5`/`Alt+M` hints use `<kbd>`.
 *
 * Copy rules (page.md §3.2/§3.3):
 *  - state is always a word, never colour alone (`等待确认`, `已拒绝`, `失败`, …);
 *  - task/step/arg text is untrusted display data, never interpolated into a template that
 *    parses or echoes HTML; clauses only join bounded labels;
 *  - the AI never sees `approval_id`, and the page never offers "always allow" or edits args.
 */
import type { AiCallState, AiErrorCode, AiTaskOrigin, AiTaskState } from "./localAiModel";

/** Fixed labels (no parameters). */
export const AI_COPY = {
  // Sidebar chrome
  ops: "AI 操作",
  live: "实时",
  connecting: "正在连接",
  offline: "离线",
  empty: "当前没有 AI 任务",
  recent: "最近任务",
  clients: "AI 客户端",
  viewAccess: "查看接入方式",
  loading: "正在连接 AI 操作…",
  emptyHint: "等待 AI 客户端通过 MCP 接入本机；接入后任务、调用与等待确认会实时出现在这里。",
  pickTaskHint: "选择最近任务查看步骤与动作卡。",
  waitingFirstCall: "等待 AI 调用",
  detachedNote: "AI 已断开 · 任务保持运行，重连后可恢复",
  taskEndedNote: "任务已结束 · 调用记录只读",
  expand: "展开",
  collapse: "收起",
  feedFailed: "AI 操作读取失败",
  feedOffline: "AI 操作连接已断开",
  retry: "重试",
  stale: "可能已过期",
  auto: "自动",
  untitledTask: "未命名任务",
  taskPickerLabel: "任务",
  aiMode: "AI 操作",
  aiActive: "AI 操作中",
  cancel: "取消",
  // Task / plan
  task: "任务",
  planTitle: "AI 计划",
  pendingTag: "等待确认",
  allowOnce: "允许一次",
  deny: "拒绝",
  immutableNote: "仅本次调用 · 参数不可改",
  remoteReadOnly: "只读 · 在目标机器本机页面确认",
  handedOverPause: "你已接手 · AI 已暂停",
  handback: "交还任务",
  endTask: "结束任务",
  pauseTask: "暂停任务",
  resumeTask: "继续任务",
  pause: "暂停",
  pauseAll: "暂停全部 AI 调用",
  resume: "恢复",
  takeoverHint: "接手或按 Esc 时 AI 立即暂停",
  aiOperating: "AI 正在操作",
  aiPaused: "AI 已暂停",
  aiDetached: "AI 已断开",
  waitingAi: "等待 AI 调用",
  lastActivity: (clock: string) => `最近活动 ${clock}`,
  takeover: "接手操作",
  takingOver: "正在接手…",
  waitInflight: "等待进行中的调用结束",
  cancelAndTakeover: "取消这些调用并接手",
  retryWait: "等待后重试",
  markCompleted: "标记为完成",
  abort: "中止",
  endDialogTitle: "结束任务",
  endDialogNote: "结束后 AI 不能再调用此任务；会话保留给操作者关闭",
  reasonOptional: "原因（可选）",
  // Stage / windows
  operationDisplay: "操作显示",
  followAi: "跟随 AI",
  windowOverview: "窗口总览",
  windowTabsLabel: "操作窗口",
  observe: "只读观察",
  observeNoInput: "只读观察 · 不接受输入",
  observeBrowser: "只读观察 · 浏览器会话",
  observeTerminal: (n: number) => `只读观察 · 终端会话 #${n}`,
  browserSession: "浏览器会话",
  terminalSession: (n: number) => `终端会话 #${n}`,
  runsWindow: "Runs",
  filesWindow: "Files",
  screenWindow: "Screen",
  youTookOver: "你已接手",
  waitingFrame: "等待第一帧…",
  noFrame: "暂无画面",
  frameTooLarge: "画面过大",
  observeDisconnected: "观察连接已断开 · 重试",
  frameGap: "画面可能不完整",
  sessionEnded: "会话已结束",
  backToLocal: "返回本机会话",
  taskEnded: "任务已结束",
  aiControl: "AI 控制中",
  missionControlHint: "点按切换窗口 · Esc 关闭",
  currentWindow: "当前窗口",
  windowPreview: "实时画面在只读观察接入后显示",
  windowPreviewTab: "点按打开此窗口当前页面",
  windowTabs: {
    browser: "Browser",
    terminal: "Terminal",
    files: "Files",
    runs: "Runs",
    screen: "Screen"
  } as Record<"browser" | "terminal" | "files" | "runs" | "screen", string>,
  // D workbench: history + observation state labels (design/d-monochrome board-1/board-2)
  historyTitle: "处理记录",
  historyEmpty: "还没有处理记录",
  allowedOnceShort: "已允许",
  deniedShort: "已拒绝",
  expiredShort: "已过期",
  cancelledShort: "已取消",
  unavailableShort: "不可用",
  stepDone: "完成",
  sessionLabel: (n: number) => `会话 #${n}`,
  nextStepPendingTag: "下一步 · 待批准",
  approvalWaitingHint: "允许后 AI 自动切到 Terminal 并运行",
  approvalNoteReadonly: "只读",
  approvalNoteBuild: "只读构建",
  approvalNoteConfirm: "等待确认",
  endReasonPlaceholder: "例如：构建已通过，提前收尾",
  cancelCall: "取消",
  cancellingCall: "正在取消…",
  cancelCallFailed: "取消失败",
  observeUnavailable: "只读观察暂不可用",
  waitReconnect: "正在重新连接…",
  frameUnavailable: "画面不可用",
  observeEnded: "只读观察已结束",
  observeRetry: "重试",
  taskOpen: "任务仍在进行",
  // Remote / honesty
  remoteListPending: "此机器的 AI 任务列表尚未接入",
  localOnlyAction: "只能在本机页面操作",
  // Access
  accessPolicy: "确认策略",
  askTools: "等待确认的工具",
  browserActions: "浏览器操作",
  allow: "允许",
  ask: "需要确认",
  inherit: "跟随权限",
  perClient: "按客户端",
  allClients: "全部客户端（默认）",
  savePolicy: "保存策略",
  policySaved: "已保存（已记入记录）",
  policyReloaded: "策略已被其他页面更新，已重新载入",
  noClients: "还没有 AI 客户端接入",
  remoteAccessNote: "在目标机器的本机页面查看和管理",
  clientsNote: "客户端自报名称仅用于展示；策略按已验证凭据生效",
  // Decision / error sentences
  unknownResult: "结果未知，正在核对…",
  resend: "重新发送",
  alreadyHandled: "已被处理",
  unavailable: "不可用",
  notAppliedRetry: "未生效 · 重试",
  rateLimited: "操作过于频繁 · 稍后重试",
  offlineDecision: "离线 · 暂时不能确认",
  reconnect: "重试连接",
  deciding: "正在处理…",
  expiredSync: "已过期 · 等待记录同步",
  reconcile: "核对中…",
  pausePending: "暂停中…",
  resumePending: "继续中…",
  pauseFailed: "暂停没有生效 · 重试",
  handbackPending: "正在交还…",
  endPending: "正在结束…",
  allowedOnce: "已允许本次",
  denied: "已拒绝",
  ended: "任务已结束",
  plan: "计划",
  noPlan: "无计划",
  // Dock / window labels
  dockLabel: "窗口 Dock",
  dockBrowser: "Browser",
  dockTerminal: "Terminal",
  dockFiles: "Files",
  dockRuns: "Runs",
  dockScreen: "Screen",
  dockMission: "窗口总览",
  // Terminal state labels (approval card etc.)
  remaining: (seconds: number) => `剩余 ${seconds}s`,
  taskTitle: (title: string) => `任务：${title}`,
  steps: (count: number) => `${count} 步`,
  pendingCount: (count: number) => `${count} 个等待确认`,
  pendingChip: (count: number) => `等待确认 ${count}`,
  callsExecuted: (count: number) => `已执行 ${count} 次调用`,
  stepOf: (index: number, total: number) => `步骤 ${index} / ${total}`,
  progress: (done: number, total: number) => `${done} / ${total}`,
  nextStep: (title: string) => `下一步：${title}`,
  // Action-card title verbs (design/page.md §3.2): title = verb + scrubbed args token only,
  // never AI display copy or result text; `browser.type` never echoes its `text`.
  titleVerbs: {
    open: "打开",
    click: "点击",
    type: "填写",
    evaluate: "页面内执行",
    terminalInput: "终端输入",
    run: "运行",
    writeFile: "写入",
    readFile: "读取",
    makeDir: "新建目录",
    listFiles: "列出",
    restartHost: "重启主机",
    openTerminal: "打开终端",
    readTerminal: "读取终端",
    closeTerminal: "关闭终端",
    screenshot: "截图",
    captureScreen: "截屏",
    beginTask: "开始任务",
    updateTask: "更新任务",
    endTask: "结束任务",
    statusTask: "查看任务"
  },
  // Task states
  taskState: {
    running: "进行中",
    handed_over: "已接手",
    completed: "已完成",
    aborted: "已中止",
    expired: "已过期"
  } as Record<AiTaskState, string>,
  originLabel: {
    api: "任务",
    auto: "自动",
    legacy_txn: "兼容事务"
  } as Record<AiTaskOrigin, string>,
  // Card/stage states
  callState: {
    pending: "待执行",
    running: "进行中",
    waiting: "等待确认",
    done: "完成",
    failed: "失败",
    denied: "已拒绝",
    cancelled: "已取消",
    expired: "已过期",
    refused: "已拒绝"
  } as Record<AiCallState, string>,
  stepState: {
    pending: "待执行",
    active: "进行中",
    done: "完成",
    failed: "失败",
    waiting: "等待确认"
  } as Record<"pending" | "active" | "done" | "failed" | "waiting", string>,
  // Closed refusal reasons (page.md §3.2)
  refusal: {
    approval_denied: "已拒绝",
    operator_paused: "AI 已暂停",
    task_paused: "任务已暂停",
    task_ended: "任务已结束",
    session_not_owned: "会话已交接"
  } as Record<string, string>,
  // Browser-action policy choices
  browserActionsChoice: {
    allow: "允许",
    ask: "需要确认",
    inherit: "跟随权限"
  } as Record<"allow" | "ask" | "inherit", string>,
  // Named failure codes → one honest sentence with the next action.
  error: {
    timeout: "请求未在时限内回应 · 重试",
    network: "无法连接设备 · 重试",
    approval_unknown: "这个确认已不可用",
    approval_not_pending: "这条确认已被处理",
    approval_expired: "这条确认已过期",
    approval_cancelled: "这条确认已取消",
    rate_limited: "操作过于频繁 · 稍后重试",
    invalid_policy: "策略无效，未保存",
    policy_conflict: "策略已被其他页面更新，已重新载入",
    audit_unavailable: "未生效，未保存 · 重试",
    task_unknown: "任务不存在或已失效",
    task_ended: "任务已结束",
    task_handed_over: "任务已由操作者接手",
    task_not_handed_over: "任务尚未被接手",
    task_not_paused: "任务仍在运行 · 先暂停或接管再结束",
    handover_busy: "另一个接手请求进行中 · 重试",
    no_handover_sessions: "没有可接手的会话",
    calls_in_flight: "还有调用在进行中",
    session_not_held_by_operator: "会话不在操作者手中",
    call_unknown: "调用已不存在",
    invalid_request: "请求无效",
    not_available: "当前设备版本还不支持此操作",
    http_error: "操作没有成功 · 重试"
  } as Record<AiErrorCode, string>
} as const;

/**
 * The closed-set error sentence for a failure code, or the generic sentence when a newer build
 * sends a code this page does not know. One lookup so no component invents its own wording.
 */
export function aiErrorSentence(code: AiErrorCode): string {
  return AI_COPY.error[code] ?? AI_COPY.error.http_error;
}

/** The task sidebar summary line: plan tasks say `N 步 · M 个等待确认`; no-plan tasks say
 * `已执行 N 次调用 / M 个等待确认` and never a plan fraction. */
export function aiTaskSummaryLine(view: {
  hasPlan: boolean;
  totalSteps: number;
  executedCalls: number;
  pendingApprovals: number;
}): string {
  if (view.hasPlan) {
    const parts = [AI_COPY.steps(view.totalSteps)];
    if (view.pendingApprovals > 0) parts.push(AI_COPY.pendingCount(view.pendingApprovals));
    return parts.join(" · ");
  }
  return `${AI_COPY.callsExecuted(view.executedCalls)} / ${AI_COPY.pendingCount(view.pendingApprovals)}`;
}
