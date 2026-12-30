/**
 * Group · Overview / Machines / Activity pages.
 *
 * These cases render the three group pages against fixture backends and assert the operator-facing
 * contract: real counts and rows (never zero-filled when a read failed), bounded reads on mount and
 * explicit retry, the read-only boundaries (no task controls, no writes, admin-only actions gated),
 * the canonical invite link from real `code` + `invite_hints`, keyboard access on the machine menu,
 * and the English chrome with no leftover Chinese.
 */
import { fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostlessRead } from "../localApi";
import { restoreGlobal } from "../test/dom";
import {
  ANCHOR_FP,
  ANCHOR_PUB,
  DEV_A,
  DEV_B,
  DEV_C,
  EXPIRES_MS,
  GROUP_ID,
  INVITE_CODE,
  INVITE_HINTS,
  INVITE_ID,
  NOW_MS,
  makeFetch,
  parsedStatus,
  reply,
  stubClipboard,
  type RecordedCall,
  type Route
} from "./LocalGroupTestKit";
import {
  deriveGroupView,
  parseHostlessFleet,
  type HostlessFleet,
  type HostlessStatus
} from "./localGroupModel";
import { DGroupActivity, DGroupMachines, DGroupOverview, type DGroupCommonProps } from "./DGroupPages";
import { buildInviteUri } from "./groupPageData";
import { resetLocaleForTest, setLocale } from "./locale";

// ── Fixtures ─────────────────────────────────────────────────────────────────────────────────

const pendingProposalRaw = {
  proposal_id: "prop-1",
  kind: "admin_add",
  target_device_id: DEV_B,
  target_name: "attic",
  required_signers: [DEV_A, DEV_B],
  collected_signers: [DEV_A],
  missing_signers: [DEV_B],
  state: "pending_signatures",
  generation: 5,
  proposed_by: DEV_A,
  created_ms: NOW_MS - 60_000,
  expires_ms: EXPIRES_MS
};

function proposalsBody(proposals: unknown[] = []) {
  return { proposals, incoming: [], pending: proposals.length };
}

function fleetFixture(): HostlessFleet {
  return parseHostlessFleet({
    this_device_id: DEV_A,
    machines: [
      { id: DEV_A, name: "workshop", role: "admin", is_self: true, presence: "online", version: "2.2.7", last_seen_ms: NOW_MS - 5_000 },
      { id: DEV_B, name: "attic", role: "member", presence: "online", version: "2.2.7", last_seen_ms: NOW_MS - 9_000 },
      { id: DEV_C, name: "loft", role: "member", presence: "offline", last_seen_ms: NOW_MS - 60_000 }
    ],
    online: 2,
    total: 3,
    observed_ms: NOW_MS
  });
}

function auditLine(over: Record<string, unknown> = {}) {
  return {
    ts_ms: NOW_MS,
    kind: "call",
    outcome: "ok",
    status: 200,
    tool: "runs.exec",
    device_id: DEV_B,
    target_device_id: DEV_B,
    caller: "group:client",
    caller_device_id: DEV_A,
    credential_kind: "fleet_token",
    credential_id: "tok-1",
    token_id: "tok-1",
    sentence: "ran a task",
    scope: "group",
    ...over
  };
}

function auditBody(lines: unknown[], over: Record<string, unknown> = {}) {
  return {
    lines,
    window: { limit: 20, returned: lines.length },
    members: [
      { id: DEV_A, name: "workshop", reachable: true, rows: 1 },
      { id: DEV_B, name: "attic", reachable: true, rows: 1 },
      { id: DEV_C, name: "loft", reachable: false, error: "timeout" }
    ],
    partial: true,
    unreachable: [{ id: DEV_C, name: "loft", error: "timeout" }],
    ...over
  };
}

function invitesBody(over: Record<string, unknown> = {}) {
  return {
    invites: [{ id: INVITE_ID, state: "live", expires_ms: EXPIRES_MS, created_ms: NOW_MS - 1_000, code: INVITE_CODE }],
    live: 1,
    invite_hints: INVITE_HINTS,
    ...over
  };
}

function recoveryBody(over: Record<string, unknown> = {}) {
  return {
    needed: false,
    reason: null,
    anchor: { configured: true, pubkey: ANCHOR_PUB, fingerprint: ANCHOR_FP },
    head: null,
    conflict: null,
    pending: null,
    last_recovery: null,
    ...over
  };
}

function routeMap(extra: Record<string, Route> = {}): Record<string, Route> {
  return {
    "GET /api/group/proposals": () => reply(200, proposalsBody()),
    "GET /api/group/recovery": () => reply(200, recoveryBody()),
    "GET /api/group/invites": () => reply(200, { invites: [], live: 0 }),
    "GET /api/group/audit?limit=20": () => reply(200, { lines: [], window: { limit: 20, returned: 0 }, partial: false, members: [] }),
    "GET /api/group/audit?limit=200": () => reply(200, { lines: [], window: { limit: 200, returned: 0 }, partial: false, members: [] }),
    ...extra
  };
}

type PageName = "overview" | "machines" | "activity";

type RenderOptions = {
  status?: HostlessStatus | null;
  fleetRead?: HostlessRead<HostlessFleet> | null;
  routes?: Record<string, Route>;
  props?: Partial<DGroupCommonProps>;
};

function renderPage(page: PageName, options: RenderOptions = {}) {
  const fetch = makeFetch(routeMap(options.routes));
  const status = options.status === undefined ? parsedStatus() : options.status;
  const handlers = {
    onRetryFleet: vi.fn(),
    onOpenMachine: vi.fn(),
    onOpenAddMachine: vi.fn(),
    onOpenProposals: vi.fn(),
    onOpenRecovery: vi.fn(),
    onOpenGroupPanel: vi.fn(),
    onOpenActivity: vi.fn(),
    onOpenAccess: vi.fn(),
    onChanged: vi.fn(),
    onOpenMachines: vi.fn()
  };
  const props: DGroupCommonProps = {
    status,
    view: deriveGroupView(status ?? parsedStatus()),
    thisId: DEV_A,
    thisName: "workshop",
    fleetRead: options.fleetRead === undefined ? { kind: "ok", value: fleetFixture() } : options.fleetRead,
    fetchFn: fetch.fetchFn,
    ...handlers,
    ...options.props
  };
  const Component = page === "overview" ? DGroupOverview : page === "machines" ? DGroupMachines : DGroupActivity;
  const utils = render(<Component {...props} />);
  return { ...utils, props, handlers, calls: fetch.calls };
}

// ── Query helpers ────────────────────────────────────────────────────────────────────────────

function q(selector: string): HTMLElement {
  const element = document.querySelector(selector);
  if (element === null) throw new Error(`missing element: ${selector}`);
  return element as HTMLElement;
}

function qa(selector: string): HTMLElement[] {
  return Array.from(document.querySelectorAll(selector)) as HTMLElement[];
}

async function waitForEl(selector: string): Promise<HTMLElement> {
  return waitFor(() => q(selector));
}

function expectReadOnly(calls: RecordedCall[]): void {
  expect(calls.length).toBeGreaterThan(0);
  expect(calls.every((call) => call.method === "GET")).toBe(true);
}

function expectNoWrites(calls: RecordedCall[], paths: string[]): void {
  for (const path of paths) {
    expect(calls.some((call) => call.method !== "GET" && call.url.startsWith(path))).toBe(false);
  }
}

let clipboardRestore: (() => void) | null = null;

beforeEach(() => {
  clipboardRestore = null;
});

afterEach(() => {
  clipboardRestore?.();
  clipboardRestore = null;
  resetLocaleForTest("zh");
});

// ── 群组 · 总览 ───────────────────────────────────────────────────────────────────────────────

describe("DGroupOverview", () => {
  it("shows real online, role, pending and anchor stats, member rows, pending details and recent activity", async () => {
    const status = parsedStatus({ sync: { pendingProposals: 1 } });
    const { handlers, calls } = renderPage("overview", {
      status,
      routes: {
        "GET /api/group/proposals": () => reply(200, proposalsBody([pendingProposalRaw])),
        "GET /api/group/audit?limit=20": () =>
          reply(
            200,
            auditBody(
              [
                auditLine(),
                auditLine({ ts_ms: NOW_MS - 3_600_000, tool: "", kind: "member", device_id: DEV_A, target_device_id: DEV_A, sentence: "member event" })
              ],
              { window: { limit: 20, returned: 2 } }
            )
          )
      }
    });
    await waitForEl('[data-lf-group-pending-item="prop-1"]');
    await waitForEl("[data-lf-group-recent-row]");

    // Stats come from the real fleet read and canonical status.
    expect(q("[data-lf-group-online-count]").textContent).toBe("2 / 3");
    const onlineStat = q('[data-lf-group-stat="online"]');
    expect(onlineStat.textContent).toContain("1 台离线");
    expect(onlineStat.textContent).toContain("loft 当前离线");
    expect(q("[data-lf-group-my-role]").getAttribute("data-lf-group-my-role")).toBe("admin");
    expect(q("[data-lf-group-my-role]").textContent).toBe("管理员");
    expect(q('[data-lf-group-stat="role"]').textContent).toContain("这台机器 workshop");
    expect(q("[data-lf-group-pending-count]").textContent).toBe("1");
    const anchorStat = q('[data-lf-group-stat="anchor"]').textContent;
    expect(anchorStat).toContain("公钥已配置");
    expect(anchorStat).toContain(ANCHOR_FP);
    expect(anchorStat).not.toContain("离线保存");

    // Member rows: one per canonical member, with observed presence and no fake online state.
    const rows = qa("[data-lf-overview-machine]");
    expect(rows).toHaveLength(3);
    const loftRow = q(`[data-lf-overview-machine="${DEV_C}"]`);
    expect(loftRow.className).toContain("is-offline");
    expect(loftRow.textContent).toContain("离线");
    expect(loftRow.getAttribute("data-lf-group-member-presence")).toBe("offline");
    const atticRow = q(`[data-lf-overview-machine="${DEV_B}"]`);
    expect(atticRow.textContent).toContain("attic");
    expect(atticRow.textContent).toContain("在线");
    expect(atticRow.getAttribute("data-lf-group-member-role")).toBe("member");
    expect(atticRow.querySelector("[data-lf-overview-open]")).not.toBeNull();
    fireEvent.click(q(`[data-lf-overview-open-machine="${DEV_B}"]`));
    expect(handlers.onOpenMachine).toHaveBeenCalledWith(DEV_B);
    expect(q("[data-lf-group-members-note]").textContent).toContain("提示：离线机器仍保留在群组里");

    // Pending change details: real progress from the proposal's signers.
    const pendingItem = q('[data-lf-group-pending-item="prop-1"]');
    expect(pendingItem.textContent).toContain("将 attic 提升为管理员");
    expect(pendingItem.textContent).toContain("发起人 workshop");
    expect(pendingItem.textContent).toContain("变更 #5");
    expect(pendingItem.textContent).toContain("确认进度 1 / 2");
    expect(pendingItem.textContent).toContain("还需 1 位管理员");
    expect(pendingItem.textContent).toMatch(/过期 \d{4}-\d{2}-\d{2} \d{2}:\d{2}/);
    expect(within(pendingItem).getByRole("progressbar").getAttribute("aria-valuenow")).toBe("1");

    // Recent activity is the latest real audit rows, and says when the fanout was partial.
    expect(qa("[data-lf-group-recent-row]")).toHaveLength(2);
    const recent = q("[data-lf-group-recent-list]");
    expect(recent.textContent).toContain("调用 runs.exec · attic");
    expect(recent.textContent).toContain("member · workshop");
    expect(q("[data-lf-group-recent-partial]").textContent).toContain("loft");
    expect(q("[data-lf-group-recent-activity]").textContent).toContain("只显示最近 2 条");

    // Group info fields, including the cheap compatibility aliases.
    expect(q("[data-lf-group-name]").textContent).toBe("Local");
    expect(q("[data-lf-group-id]").textContent).toBe(GROUP_ID);
    expect(q("[data-lf-group-sync]").textContent).toContain("已同步");
    expect(q("[data-lf-group-info-members]").textContent).toBe("3 台 · 1 位管理员");
    expect(q("[data-lf-group-anchor-fingerprint]").textContent).toBe(ANCHOR_FP);
    expect(q("[data-lf-group-info-name]")).toBeTruthy();
    expect(q("[data-lf-group-info-id]")).toBeTruthy();
    expect(q("[data-lf-group-info-sync]")).toBeTruthy();
    expect(q("[data-lf-group-info-anchor]")).toBeTruthy();

    // Callbacks: only navigation, never a write.
    fireEvent.click(q("[data-lf-group-all-machines]"));
    expect(handlers.onOpenMachines).toHaveBeenCalledTimes(1);
    fireEvent.click(q("[data-lf-group-all-activity]"));
    expect(handlers.onOpenActivity).toHaveBeenCalledTimes(1);
    fireEvent.click(q("[data-lf-group-info-manage]"));
    expect(handlers.onOpenGroupPanel).toHaveBeenCalledTimes(1);

    // Bounded reads: proposals once and the 20-row audit window once, all GET.
    expectReadOnly(calls);
    expect(calls.filter((call) => call.url === "/api/group/proposals")).toHaveLength(1);
    expect(calls.filter((call) => call.url === "/api/group/audit?limit=20")).toHaveLength(1);
    expect(calls.filter((call) => call.url === "/api/group/audit?limit=200")).toHaveLength(0);
    expectNoWrites(calls, ["/api/group"]);
  });

  it("routes pending-change confirmation to management and keeps 稍后处理 local", async () => {
    const status = parsedStatus({ sync: { pendingProposals: 1 } });
    const { handlers } = renderPage("overview", {
      status,
      routes: { "GET /api/group/proposals": () => reply(200, proposalsBody([pendingProposalRaw])) }
    });
    await waitForEl('[data-lf-group-pending-item="prop-1"]');

    fireEvent.click(q("[data-lf-group-pending-review]"));
    expect(handlers.onOpenProposals).toHaveBeenCalledTimes(1);

    fireEvent.click(q("[data-lf-group-pending-later]"));
    expect(q("[data-lf-group-pending-dismissed]").textContent).toContain("已稍后处理 1 项待确认变更");
    expect(document.querySelector('[data-lf-group-pending-item="prop-1"]')).toBeNull();
    expect(q("[data-lf-group-pending-count]").textContent).toBe("1");

    fireEvent.click(q("[data-lf-group-pending-restore]"));
    await waitForEl('[data-lf-group-pending-item="prop-1"]');
    expect(document.querySelector("[data-lf-group-pending-dismissed]")).toBeNull();
  });

  it("states recovery-needed and out-of-sync without claiming recovery is configured", async () => {
    const status = parsedStatus({ recovery: { needed: true, reason: "anchor_required" } });
    const { handlers } = renderPage("overview", { status });
    await waitForEl("[data-lf-group-pending-empty]");

    expect(q("[data-lf-group-anchor-stat]").getAttribute("data-lf-group-anchor-stat")).toBe("needed");
    expect(q('[data-lf-group-stat="anchor"]').textContent).toContain("需要恢复");
    const recoveryNotice = q('[data-lf-group-notice="recovery-needed"]');
    expect(recoveryNotice.getAttribute("data-lf-group-recovery-needed")).toBe("true");
    expect(recoveryNotice.textContent).toContain("群组需要锚点签名的恢复");
    const syncNotice = q('[data-lf-group-notice="out-of-sync"]');
    expect(syncNotice.getAttribute("data-lf-group-out-of-sync")).toBe("true");
    expect(syncNotice.textContent).toContain("群组状态待同步");

    fireEvent.click(q("[data-lf-group-open-recovery]"));
    expect(handlers.onOpenRecovery).toHaveBeenCalledTimes(1);
    expect(handlers.onOpenGroupPanel).not.toHaveBeenCalled();
  });

  it("shows the out-of-sync notice for a stale sync state even when recovery is ready", async () => {
    const status = parsedStatus({ sync: { state: "stale" } });
    renderPage("overview", { status });
    await waitForEl("[data-lf-group-pending-empty]");
    expect(q('[data-lf-group-notice="out-of-sync"]').getAttribute("data-lf-group-out-of-sync")).toBe("true");
    expect(document.querySelector('[data-lf-group-notice="recovery-needed"]')).toBeNull();
    expect(q("[data-lf-group-info-sync]").textContent).toContain("待同步");
    expect(q("[data-lf-group-anchor-stat]").getAttribute("data-lf-group-anchor-stat")).toBe("configured");
  });

  it("never fakes online counts when the fleet read fails, is unavailable, or has not answered", () => {
    const failed: HostlessRead<HostlessFleet> = { kind: "failed", status: 503, reason: "fleet down", code: "fleet_down", retryAfterMs: null };
    const first = renderPage("overview", { fleetRead: failed });
    const failure = q('[data-lf-group-error="fleet"]');
    expect(failure.getAttribute("data-lf-group-fleet-warning")).toBe("true");
    expect(failure.textContent).toContain("在线状态读取失败");
    expect(q("[data-lf-group-online-count]").textContent).toBe("— / 3");
    expect(q('[data-lf-group-stat="online"]').textContent).toContain("读取失败");
    expect(q("[data-lf-group-members-note]").textContent).toContain("Fleet 读取未完成");
    fireEvent.click(q('[data-lf-group-retry="fleet"]'));
    expect(first.handlers.onRetryFleet).toHaveBeenCalledTimes(1);
    first.unmount();

    const second = renderPage("overview", { fleetRead: { kind: "unavailable", status: 404, code: null } });
    expect(q('[data-lf-group-error="fleet"]').textContent).toContain("此版本未提供群组在线状态读取。");
    expect(q("[data-lf-group-online-count]").textContent).toBe("— / 3");
    expect(q('[data-lf-group-stat="online"]').textContent).toContain("读取失败");
    second.unmount();

    const third = renderPage("overview", { fleetRead: null });
    expect(document.querySelector('[data-lf-group-error="fleet"]')).toBeNull();
    expect(q("[data-lf-group-online-count]").textContent).toBe("— / 3");
    expect(q('[data-lf-group-stat="online"]').textContent).toContain("读取中");
    expect(q("[data-lf-group-members-note]").textContent).toContain("正在读取在线状态");
    third.unmount();
  });

  it("reports a failed proposals read, keeps the status count, and retries into real details", async () => {
    const status = parsedStatus({ sync: { pendingProposals: 1 } });
    let attempts = 0;
    const { calls } = renderPage("overview", {
      status,
      routes: {
        "GET /api/group/proposals": () => {
          attempts += 1;
          return attempts === 1
            ? reply(503, { error: { code: "busy", message: "busy" } })
            : reply(200, proposalsBody([pendingProposalRaw]));
        }
      }
    });
    await waitForEl('[data-lf-group-error="overview-pending"]');
    const error = q('[data-lf-group-error="overview-pending"]');
    expect(error.textContent).toContain("待确认变更读取失败");
    expect(error.textContent).toContain("群组服务暂时不可用");
    expect(document.querySelector("[data-lf-group-pending-empty]")).toBeNull();
    expect(q("[data-lf-group-pending-count]").textContent).toBe("1");
    const countOnly = q("[data-lf-group-pending-count-only]");
    expect(countOnly.textContent).toContain("状态报告有 1 项待确认变更");
    expect(countOnly.textContent).toContain("群组管理");

    fireEvent.click(q('[data-lf-group-retry="overview-pending"]'));
    await waitForEl('[data-lf-group-pending-item="prop-1"]');
    expect(attempts).toBe(2);
    expect(document.querySelector('[data-lf-group-error="overview-pending"]')).toBeNull();
    expect(document.querySelector("[data-lf-group-pending-count-only]")).toBeNull();
    expect(q('[data-lf-group-pending-item="prop-1"]').textContent).toContain("将 attic 提升为管理员");
    expectReadOnly(calls);
  });

  it("shows empty states only after both reads succeeded", async () => {
    renderPage("overview");
    await waitForEl("[data-lf-group-pending-empty]");
    await waitForEl("[data-lf-group-recent-empty]");
    expect(q("[data-lf-group-pending-empty]").textContent).toContain("当前没有待确认变更");
    expect(q("[data-lf-group-recent-empty]").textContent).toContain("最近没有群组活动");
    expect(q("[data-lf-group-pending-count]").textContent).toBe("0");
    expect(q("[data-lf-group-recent-activity]").textContent).toContain("全部活动");
  });

  it("gives members progress only: no confirm or later controls, and no fake pending count", async () => {
    const status = parsedStatus({ role: "member", admins: [DEV_B], sync: { pendingProposals: 1 } });
    const { handlers, calls } = renderPage("overview", {
      status,
      routes: { "GET /api/group/proposals": () => reply(200, proposalsBody([pendingProposalRaw])) }
    });
    await waitForEl('[data-lf-group-pending-item="prop-1"]');

    expect(q('[data-lf-group-pending-item="prop-1"]').textContent).toContain("确认进度 1 / 2");
    expect(q("[data-lf-group-pending-readonly]").textContent).toContain("只有管理员可以共同确认");
    expect(document.querySelector("[data-lf-group-pending-review]")).toBeNull();
    expect(document.querySelector("[data-lf-group-pending-later]")).toBeNull();
    expect(q("[data-lf-group-pending-count]").textContent).toBe("1");
    expect(handlers.onOpenMachine).not.toHaveBeenCalled();
    expectReadOnly(calls);
  });

  it("renders a loading line with no reads for every page when status is null", () => {
    for (const page of ["overview", "machines", "activity"] as const) {
      const { calls, unmount } = renderPage(page, { status: null });
      expect(q(`[data-lf-group-${page}]`).textContent).toContain("正在读取群组状态…");
      expect(calls).toHaveLength(0);
      unmount();
    }
  });
});

// ── 群组 · 机器 ───────────────────────────────────────────────────────────────────────────────

describe("DGroupMachines", () => {
  it("renders read-only members, the real invite link, recovery readiness, and copies honestly", async () => {
    const clip = stubClipboard();
    clipboardRestore = clip.restore;
    const { handlers, calls } = renderPage("machines", {
      routes: {
        "GET /api/group/invites": () => reply(200, invitesBody()),
        "GET /api/group/recovery": () => reply(200, recoveryBody())
      }
    });
    await waitForEl("[data-lf-group-invite-link]");
    await waitForEl("[data-lf-group-pending-empty]");

    // Read-only banner.
    const readonly = q("[data-lf-group-readonly]");
    expect(readonly.textContent).toContain("群组页面只读");
    expect(readonly.textContent).toContain("屏幕右下角任务栏的 Summrise 图标");
    expect(readonly.textContent).toContain("Stop AI Work 或 Resume AI Work");
    expect(readonly.textContent).not.toContain("scripts/operator-stop");
    expect(readonly.getAttribute("data-lf-group-readonly-banner")).toBe("true");

    // Member table from canonical status + fleet observation.
    expect(qa("[data-lf-machine-row]")).toHaveLength(3);
    expect(q("[data-lf-group-member-table]")).toBeTruthy();
    expect(q("[data-lf-group-machines-total]").textContent).toBe("3 台");
    expect(q("[data-lf-group-machines-online]").textContent).toBe("2 在线");
    expect(q(`[data-lf-machine-row="${DEV_C}"]`).className).toContain("is-offline");
    expect(q(`[data-lf-machine-row="${DEV_C}"]`).textContent).toContain("离线");
    fireEvent.click(q(`[data-lf-machine-open="${DEV_B}"]`));
    expect(handlers.onOpenMachine).toHaveBeenCalledWith(DEV_B);

    // Live invite: the link is built from the real code + hints; the code is shown separately.
    const linkText = q("[data-lf-group-invite-link]").textContent ?? "";
    expect(linkText).toBe(buildInviteUri(GROUP_ID, INVITE_ID, INVITE_CODE, INVITE_HINTS));
    expect(q("[data-lf-group-invite-code]").textContent).toBe(INVITE_CODE);
    expect(q("[data-lf-group-invite-live]").getAttribute("data-lf-group-invite-live")).toBe(INVITE_ID);
    const meta = q("[data-lf-group-invite-meta]").textContent ?? "";
    expect(meta).toContain("邀请 inv-7");
    expect(meta).toContain("未绑定目标机器");
    expect(meta).toMatch(/过期 \d{4}-\d{2}-\d{2} \d{2}:\d{2}/);
    expect(document.querySelector("[data-lf-group-invite-nocode]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-nouri]")).toBeNull();

    fireEvent.click(q("[data-lf-group-invite-copy]"));
    await waitFor(() => expect(clip.written).toEqual([linkText]));
    await waitFor(() => expect(q("[data-lf-group-invite-copy-status]").textContent).toBe("已复制邀请链接。"));
    expect(q("[data-lf-group-invite-copy-status]").getAttribute("data-lf-group-copy-feedback")).toBe("true");
    fireEvent.click(q("[data-lf-group-invite-copy-code]"));
    await waitFor(() => expect(clip.written).toEqual([linkText, INVITE_CODE]));
    await waitFor(() => expect(q("[data-lf-group-invite-copy-status]").textContent).toBe("已复制邀请码。"));

    // Recovery: configured and ready, with the real fingerprint from the read.
    expect(q("[data-lf-group-recovery]").getAttribute("data-lf-group-recovery-state")).toBe("ready");
    expect(q("[data-lf-group-recovery]").textContent).toContain("就绪");
    expect(q("[data-lf-group-recovery]").textContent).toContain(ANCHOR_FP);
    expect(q("[data-lf-group-recovery-ready]")).toBeTruthy();

    // Pending empty is stated only after the proposals read answered.
    expect(q("[data-lf-group-pending-empty]").textContent).toBe("当前没有待确认变更。");
    expect(q("[data-lf-group-pending-empty]").getAttribute("data-lf-group-cosign-empty")).toBe("true");

    // Footer callbacks go to management, never to a write.
    fireEvent.click(q("[data-lf-group-invite-manage]"));
    expect(handlers.onOpenGroupPanel).toHaveBeenCalledTimes(1);
    fireEvent.click(q("[data-lf-group-cosign-manage]"));
    expect(handlers.onOpenGroupPanel).toHaveBeenCalledTimes(2);

    // Machines reads proposals, recovery and invites exactly once, all GET; no audit/fleet read.
    expectReadOnly(calls);
    const urls = calls.map((call) => `${call.method} ${call.url}`).sort();
    expect(urls).toEqual(["GET /api/group/invites", "GET /api/group/proposals", "GET /api/group/recovery"]);
    expectNoWrites(calls, ["/api/group"]);
  });

  it("never invents an invite link or code, and offers creation when no invite is live", async () => {
    // Live invite issued elsewhere: no code and no link on this machine.
    const noCode = renderPage("machines", {
      routes: { "GET /api/group/invites": () => reply(200, { invites: [{ id: INVITE_ID, state: "live" }], live: 1 }) }
    });
    await waitForEl("[data-lf-group-invite-nocode]");
    expect(q("[data-lf-group-invite-nocode]").textContent).toContain("本机不显示邀请链接与邀请码");
    expect(document.querySelector("[data-lf-group-invite-link]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-code]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-copy]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-copy-code]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-nouri]")).toBeNull();
    expect(q("[data-lf-group-invite-meta]").textContent).toContain("邀请 inv-7");
    noCode.unmount();

    // Code present but no hints: the code is copyable, the link is not invented.
    const noHints = renderPage("machines", {
      routes: { "GET /api/group/invites": () => reply(200, { invites: [{ id: INVITE_ID, state: "live", code: INVITE_CODE }], live: 1 }) }
    });
    await waitForEl("[data-lf-group-invite-code]");
    expect(q("[data-lf-group-invite-code]").textContent).toBe(INVITE_CODE);
    expect(q("[data-lf-group-invite-nouri]").textContent).toContain("未取得该邀请的引导地址");
    expect(document.querySelector("[data-lf-group-invite-link]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-copy]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-copy-code]")).not.toBeNull();
    noHints.unmount();

    // No live invite: empty state with a create action, and no copy controls.
    const empty = renderPage("machines", {
      routes: { "GET /api/group/invites": () => reply(200, { invites: [], live: 0 }) }
    });
    await waitForEl("[data-lf-group-invites-empty]");
    expect(q("[data-lf-group-invites-empty]").textContent).toBe("当前没有有效邀请");
    expect(q("[data-lf-group-invites-empty]").getAttribute("data-lf-group-invite-empty")).toBe("true");
    expect(document.querySelector("[data-lf-group-invite-link]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-copy]")).toBeNull();
    fireEvent.click(q("[data-lf-group-invite-create]"));
    expect(empty.handlers.onOpenAddMachine).toHaveBeenCalledTimes(1);
    empty.unmount();

    // Reissue required is stated; a cleared list names the admin change as the reason.
    const reissue = renderPage("machines", {
      status: parsedStatus({ inviteReissueRequired: true }),
      routes: { "GET /api/group/invites": () => reply(200, { invites: [], live: 0 }) }
    });
    await waitForEl('[data-lf-group-notice="invite-reissue"]');
    expect(q('[data-lf-group-notice="invite-reissue"]').getAttribute("data-lf-group-invite-reissue")).toBe("true");
    expect(q('[data-lf-group-notice="invite-reissue"]').textContent).toContain("请重新签发");
    reissue.unmount();

    const cleared = renderPage("machines", {
      routes: {
        "GET /api/group/invites": () =>
          reply(200, { invites: [], live: 0, cleared: { at_ms: NOW_MS, at_fence_id: "f-1", reason: "admin-change" } })
      }
    });
    await waitForEl('[data-lf-group-notice="invite-reissue"]');
    expect(q('[data-lf-group-notice="invite-reissue"]').textContent).toContain("邀请已被管理员变更清空");
    cleared.unmount();
  });

  it("states an invite read failure and retries into the real link", async () => {
    let attempts = 0;
    const { calls } = renderPage("machines", {
      routes: {
        "GET /api/group/invites": () => {
          attempts += 1;
          return attempts === 1
            ? reply(503, { error: { code: "busy", message: "busy" } })
            : reply(200, invitesBody());
        }
      }
    });
    await waitForEl('[data-lf-group-error="invites"]');
    const error = q('[data-lf-group-error="invites"]');
    expect(error.textContent).toContain("邀请读取失败");
    expect(error.textContent).toContain("群组服务暂时不可用");
    expect(document.querySelector("[data-lf-group-invites-empty]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-link]")).toBeNull();

    fireEvent.click(q('[data-lf-group-retry="invites"]'));
    await waitForEl("[data-lf-group-invite-link]");
    expect(attempts).toBe(2);
    expect(document.querySelector('[data-lf-group-error="invites"]')).toBeNull();
    expectReadOnly(calls);
  });

  it("supports keyboard and outside-click on the machine menu, then copies, opens and manages", async () => {
    const clip = stubClipboard();
    clipboardRestore = clip.restore;
    const { handlers } = renderPage("machines");
    await waitForEl("[data-lf-group-pending-empty]");
    const menuSelector = `[data-lf-group-machine-menu-list="${DEV_B}"]`;
    const trigger = q(`[data-lf-group-machine-menu="${DEV_B}"]`);

    fireEvent.click(trigger);
    await waitForEl(menuSelector);
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    let items = qa('[role="menuitem"]');
    expect(items).toHaveLength(3);
    await waitFor(() => expect(document.activeElement).toBe(items[0]));

    fireEvent.keyDown(q(menuSelector), { key: "ArrowDown" });
    expect(document.activeElement).toBe(items[1]);
    fireEvent.keyDown(q(menuSelector), { key: "End" });
    expect(document.activeElement).toBe(items[2]);
    fireEvent.keyDown(q(menuSelector), { key: "Home" });
    expect(document.activeElement).toBe(items[0]);
    fireEvent.keyDown(q(menuSelector), { key: "ArrowUp" });
    expect(document.activeElement).toBe(items[2]);
    fireEvent.keyDown(q(menuSelector), { key: "Escape" });
    await waitFor(() => expect(document.querySelector(menuSelector)).toBeNull());
    expect(document.activeElement).toBe(trigger);
    expect(trigger.getAttribute("aria-expanded")).toBe("false");

    // ArrowDown on the trigger opens the menu and focuses its first item.
    trigger.focus();
    fireEvent.keyDown(trigger, { key: "ArrowDown" });
    await waitForEl(menuSelector);
    items = qa('[role="menuitem"]');
    await waitFor(() => expect(document.activeElement).toBe(items[0]));

    // An outside mousedown closes the menu.
    fireEvent.mouseDown(document.body);
    await waitFor(() => expect(document.querySelector(menuSelector)).toBeNull());

    // 查看详情 opens the machine.
    fireEvent.click(trigger);
    await waitForEl(menuSelector);
    fireEvent.click(q(`[data-lf-group-machine-detail="${DEV_B}"]`));
    await waitFor(() => expect(document.querySelector(menuSelector)).toBeNull());
    expect(handlers.onOpenMachine).toHaveBeenCalledWith(DEV_B);

    // 复制机器名 copies and reports the copied name.
    fireEvent.click(trigger);
    await waitForEl(menuSelector);
    fireEvent.click(q(`[data-lf-group-machine-copy="${DEV_B}"]`));
    await waitFor(() => expect(clip.written).toEqual(["attic"]));
    await waitFor(() => expect(q("[data-lf-group-machine-copy-status]").textContent).toBe("已复制机器名：attic"));
    expect(q("[data-lf-group-machine-copy-status]").getAttribute("data-lf-group-copy-feedback")).toBe("true");
    expect(document.querySelector(menuSelector)).toBeNull();

    // 移除管理员或机器 goes to management, not a write from this page.
    fireEvent.click(trigger);
    await waitForEl(menuSelector);
    fireEvent.click(q(`[data-lf-group-machine-manage="${DEV_B}"]`));
    await waitFor(() => expect(document.querySelector(menuSelector)).toBeNull());
    expect(handlers.onOpenGroupPanel).toHaveBeenCalledTimes(1);

    // The self row has no removal action.
    const selfTrigger = q(`[data-lf-group-machine-menu="${DEV_A}"]`);
    fireEvent.click(selfTrigger);
    await waitForEl(`[data-lf-group-machine-menu-list="${DEV_A}"]`);
    expect(qa('[role="menuitem"]')).toHaveLength(2);
    expect(document.querySelector(`[data-lf-group-machine-manage="${DEV_A}"]`)).toBeNull();
    fireEvent.keyDown(q(`[data-lf-group-machine-menu-list="${DEV_A}"]`), { key: "Escape" });
    await waitFor(() => expect(document.querySelector(`[data-lf-group-machine-menu-list="${DEV_A}"]`)).toBeNull());
  });

  it("reports clipboard unavailability instead of claiming the machine name was copied", async () => {
    const original = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async () => {
          throw new Error("clipboard denied");
        }
      }
    });
    clipboardRestore = () => restoreGlobal(navigator, "clipboard", original);
    renderPage("machines");
    await waitForEl("[data-lf-group-pending-empty]");
    fireEvent.click(q(`[data-lf-group-machine-menu="${DEV_B}"]`));
    await waitForEl(`[data-lf-group-machine-menu-list="${DEV_B}"]`);
    fireEvent.click(q(`[data-lf-group-machine-copy="${DEV_B}"]`));
    await waitFor(() =>
      expect(q("[data-lf-group-machine-copy-status]").textContent).toBe("无法访问剪贴板；请手动复制机器名。")
    );
  });

  it("gates invites and co-signing for members, reads no invites, and offers no removal action", async () => {
    const status = parsedStatus({ role: "member", admins: [DEV_B] });
    const { calls } = renderPage("machines", { status });
    await waitForEl("[data-lf-group-invites-gated]");
    await waitForEl("[data-lf-group-pending-empty]");
    await waitForEl('[data-lf-group-recovery-state="ready"]');

    expect(q("[data-lf-group-invites-gated]").textContent).toContain("只有管理员可以查看邀请链接");
    expect(q("[data-lf-group-invites-gated]").textContent).toContain("当前没有有效邀请");
    expect(document.querySelector("[data-lf-group-invite-link]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-copy]")).toBeNull();
    expect(document.querySelector("[data-lf-group-invite-create]")).toBeNull();
    expect(q("[data-lf-group-gated-note]").textContent).toContain("只有管理员可以共同签署或发起恢复");
    expect(q("[data-lf-group-readonly]")).toBeTruthy();

    // The member still sees the member list, pending progress and recovery status.
    expect(qa("[data-lf-machine-row]")).toHaveLength(3);
    expect(q("[data-lf-group-pending-empty]").textContent).toBe("当前没有待确认变更。");

    // No invite read at all; proposals and recovery are read once each, all GET.
    expect(calls.filter((call) => call.url === "/api/group/invites")).toHaveLength(0);
    expect(calls.filter((call) => call.url === "/api/group/proposals")).toHaveLength(1);
    expect(calls.filter((call) => call.url === "/api/group/recovery")).toHaveLength(1);
    expectReadOnly(calls);

    fireEvent.click(q(`[data-lf-group-machine-menu="${DEV_B}"]`));
    await waitForEl(`[data-lf-group-machine-menu-list="${DEV_B}"]`);
    expect(qa('[role="menuitem"]')).toHaveLength(2);
    expect(document.querySelector(`[data-lf-group-machine-manage="${DEV_B}"]`)).toBeNull();
  });
});

// ── 群组 · 活动 ───────────────────────────────────────────────────────────────────────────────

function activityRows() {
  return [
    auditLine({ ts_ms: NOW_MS - 5_000, tool: "runs.exec", kind: "call", outcome: "ok", device_id: DEV_B, target_device_id: DEV_B, sentence: "ran a task" }),
    auditLine({ ts_ms: NOW_MS - 65_000, tool: "", kind: "member", outcome: "ok", device_id: DEV_A, target_device_id: DEV_A, sentence: "member event" }),
    auditLine({ ts_ms: NOW_MS - 125_000, tool: "token.list", kind: "call", outcome: "refused", refusal_kind: "scope", device_id: DEV_B, target_device_id: DEV_B, sentence: "token denied" }),
    auditLine({ ts_ms: NOW_MS - 185_000, tool: "files.read", kind: "call", outcome: "ok", device_id: DEV_A, target_device_id: DEV_A, sentence: "read a file" })
  ];
}

function activityAuditBody(lines: unknown[], over: Record<string, unknown> = {}) {
  return auditBody(lines, { window: { limit: 200, returned: lines.length }, ...over });
}

describe("DGroupActivity", () => {
  it("groups real audit rows by day with honest category counts, filters, search and reachability", async () => {
    const { handlers, calls } = renderPage("activity", {
      routes: { "GET /api/group/audit?limit=200": () => reply(200, activityAuditBody(activityRows())) }
    });
    await waitForEl("[data-lf-activity-row]");

    // Rows, newest first, with the real tool/kind in each title and the real category on each row.
    expect(qa("[data-lf-activity-row]")).toHaveLength(4);
    expect(qa(".d-group-trow-title").map((element) => element.textContent)).toEqual([
      "调用 runs.exec · attic",
      "member · workshop",
      "调用 token.list · attic",
      "调用 files.read · workshop"
    ]);
    expect(qa("[data-lf-activity-row]").map((row) => row.getAttribute("data-lf-group-activity-category"))).toEqual([
      "task",
      "group",
      "access",
      "task"
    ]);
    expect(qa("[data-lf-group-activity-day]").length).toBeGreaterThanOrEqual(1);

    // Category counts are derived from the loaded rows, never hard-coded.
    expect(q('[data-lf-group-activity-count="all"] .d-group-chip-count').textContent).toBe("4");
    expect(q('[data-lf-group-activity-count="task"] .d-group-chip-count').textContent).toBe("2");
    expect(q('[data-lf-group-activity-count="group"] .d-group-chip-count').textContent).toBe("1");
    expect(q('[data-lf-group-activity-count="access"] .d-group-chip-count').textContent).toBe("1");

    // Reachability and the partial-fanout warning are explicit.
    expect(q("[data-lf-group-activity-reachable]").textContent).toBe("来自 2 台可达机器");
    expect(q("[data-lf-group-activity-unreachable]").textContent).toContain("loft");
    expect(q("[data-lf-group-activity-unreachable]").textContent).toContain("可能缺失");
    expect(q("[data-lf-group-activity-range]").textContent).toBe("已显示全部 4 条 · 来自 2 台可达机器（loft 当前离线）");

    // Online panel: full activity for reachable machines, paused for the unreachable one.
    expect(qa("[data-lf-group-online-member]")).toHaveLength(3);
    const selfRow = q(`[data-lf-group-online-member="${DEV_A}"]`);
    expect(selfRow.getAttribute("data-lf-group-online-state")).toBe("online");
    expect(selfRow.textContent).toContain("在线");
    expect(selfRow.textContent).toContain("本机");
    expect(selfRow.textContent).toContain("活动完整");
    const atticRow = q(`[data-lf-group-online-member="${DEV_B}"]`);
    expect(atticRow.textContent).toContain("群组直连");
    expect(atticRow.textContent).toContain("活动完整");
    const loftRow = q(`[data-lf-group-online-member="${DEV_C}"]`);
    expect(loftRow.getAttribute("data-lf-group-online-state")).toBe("offline");
    expect(loftRow.textContent).toContain("活动暂停");
    expect(loftRow.textContent).toContain("离线");
    expect(q("[data-lf-group-online-unreachable]").textContent).toContain("loft");

    // Filter by category.
    fireEvent.click(q('[data-lf-group-activity-filter="group"]'));
    await waitFor(() => expect(qa("[data-lf-activity-row]")).toHaveLength(1));
    expect(q("[data-lf-activity-row]").textContent).toContain("member · workshop");
    expect(q('[data-lf-group-activity-filter="group"]').getAttribute("aria-pressed")).toBe("true");
    expect(q('[data-lf-group-activity-filter="all"]').getAttribute("aria-pressed")).toBe("false");
    expect(q("[data-lf-group-activity-range]").textContent).toContain("已显示 1 / 4 条");
    fireEvent.click(q('[data-lf-group-activity-filter="all"]'));
    await waitFor(() => expect(qa("[data-lf-activity-row]")).toHaveLength(4));

    // Free-text search across titles, actors, tools and outcomes.
    const search = q("[data-lf-group-activity-search]") as HTMLInputElement;
    fireEvent.change(search, { target: { value: "token.list" } });
    await waitFor(() => expect(qa("[data-lf-activity-row]")).toHaveLength(1));
    expect(q("[data-lf-activity-row]").textContent).toContain("调用 token.list · attic");
    fireEvent.change(search, { target: { value: "zzz-no-such-activity" } });
    await waitForEl("[data-lf-group-activity-no-match]");
    expect(q("[data-lf-group-activity-no-match]").textContent).toContain("没有匹配的活动");
    expect(qa("[data-lf-activity-row]")).toHaveLength(0);
    fireEvent.click(q("[data-lf-group-activity-clear]"));
    await waitFor(() => expect(qa("[data-lf-activity-row]")).toHaveLength(4));
    expect(search.value).toBe("");
    expect(q('[data-lf-group-activity-filter="all"]').getAttribute("aria-pressed")).toBe("true");
    expect(q("[data-lf-group-activity-range]").textContent).toContain("已显示全部 4 条");

    // Navigation callback and read boundary.
    fireEvent.click(q("[data-lf-group-open-machines]"));
    expect(handlers.onOpenMachines).toHaveBeenCalledTimes(1);
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({ method: "GET", url: "/api/group/audit?limit=200" });
    expectNoWrites(calls, ["/api/group"]);
  });

  it("says there is no activity only after an empty read, refreshes audit plus fleet, and hides the machines link when not supplied", async () => {
    const { handlers, calls } = renderPage("activity", {
      props: { onOpenMachines: undefined },
      routes: { "GET /api/group/audit?limit=200": () => reply(200, activityAuditBody([], { partial: true })) }
    });
    await waitForEl("[data-lf-group-activity-empty]");
    expect(q("[data-lf-group-activity-empty]").textContent).toContain("还没有群组活动");
    expect(document.querySelector("[data-lf-group-activity-no-match]")).toBeNull();
    expect(qa("[data-lf-activity-row]")).toHaveLength(0);
    expect(q("[data-lf-group-activity-reachable]").textContent).toBe("来自 2 台可达机器");
    expect(q("[data-lf-group-activity-range]").textContent).toBe("已显示全部 0 条 · 来自 2 台可达机器（loft 当前离线）");
    expect(document.querySelector("[data-lf-group-open-machines]")).toBeNull();

    const auditCalls = () => calls.filter((call) => call.url === "/api/group/audit?limit=200").length;
    expect(auditCalls()).toBe(1);
    fireEvent.click(q("[data-lf-group-activity-refresh]"));
    expect(handlers.onRetryFleet).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(auditCalls()).toBe(2));
    await waitForEl("[data-lf-group-activity-empty]");
    expectReadOnly(calls);
  });

  it("states activity and fleet read failures separately, then retries into real rows", async () => {
    let attempts = 0;
    const fleetFailure: HostlessRead<HostlessFleet> = { kind: "failed", status: 503, reason: "fleet down", code: "fleet_down", retryAfterMs: null };
    const { handlers, calls } = renderPage("activity", {
      fleetRead: fleetFailure,
      routes: {
        "GET /api/group/audit?limit=200": () => {
          attempts += 1;
          return attempts === 1
            ? reply(503, { error: { code: "busy", message: "busy" } })
            : reply(200, activityAuditBody([auditLine({ ts_ms: NOW_MS - 1_000 })]));
        }
      }
    });
    await waitForEl('[data-lf-group-error="activity"]');
    await waitForEl('[data-lf-group-error="activity-fleet"]');
    expect(q('[data-lf-group-error="activity"]').textContent).toContain("群组活动读取失败");
    expect(q('[data-lf-group-error="activity"]').textContent).toContain("群组服务暂时不可用");
    expect(q('[data-lf-group-error="activity-fleet"]').textContent).toContain("在线状态读取失败");
    expect(q("[data-lf-group-activity-reachable]").textContent).toBe("读取失败");
    expect(q("[data-lf-group-activity-range]").textContent).toBe("活动尚未读取；请重试。");
    expect(q("[data-lf-group-online-audit-missing]").textContent).toContain("活动完整/暂停");
    expect(document.querySelector("[data-lf-group-activity-empty]")).toBeNull();
    expect(qa("[data-lf-activity-row]")).toHaveLength(0);

    const auditCalls = () => calls.filter((call) => call.url === "/api/group/audit?limit=200").length;
    expect(auditCalls()).toBe(1);
    fireEvent.click(q('[data-lf-group-retry="activity-fleet"]'));
    expect(handlers.onRetryFleet).toHaveBeenCalledTimes(1);
    expect(auditCalls()).toBe(1);

    fireEvent.click(q('[data-lf-group-retry="activity"]'));
    await waitForEl("[data-lf-activity-row]");
    expect(auditCalls()).toBe(2);
    expect(handlers.onRetryFleet).toHaveBeenCalledTimes(2);
    expect(document.querySelector('[data-lf-group-error="activity"]')).toBeNull();
    // The fleet read still failed; the page keeps saying so while the audit now supplies reachability.
    expect(document.querySelector('[data-lf-group-error="activity-fleet"]')).not.toBeNull();
    expect(q("[data-lf-group-activity-reachable]").textContent).toBe("来自 2 台可达机器");
    expect(qa("[data-lf-group-online-member]")).toHaveLength(3);
    expectReadOnly(calls);
  });

  it("keeps unknown audit kinds visible with their raw name and classifies them honestly", async () => {
    const rows = [
      auditLine({ ts_ms: NOW_MS, tool: "", kind: "mystery", device_id: DEV_A, target_device_id: DEV_A, sentence: "tool-less oddity" }),
      auditLine({ ts_ms: NOW_MS - 1_000, tool: "custom.act", kind: "mystery", device_id: DEV_B, target_device_id: DEV_B, sentence: "unknown tool" })
    ];
    renderPage("activity", {
      routes: { "GET /api/group/audit?limit=200": () => reply(200, activityAuditBody(rows)) }
    });
    await waitForEl("[data-lf-activity-row]");
    expect(qa(".d-group-trow-title").map((element) => element.textContent)).toEqual([
      "mystery · workshop",
      "调用 custom.act · attic"
    ]);
    const rendered = qa("[data-lf-activity-row]");
    expect(rendered.map((row) => row.getAttribute("data-lf-group-activity-category"))).toEqual(["access", "task"]);
    expect(rendered[0].getAttribute("data-lf-audit-tool")).toBe("");
    expect(rendered[1].getAttribute("data-lf-audit-tool")).toBe("custom.act");
    expect(rendered[1].getAttribute("data-lf-audit-outcome")).toBe("ok");
    expect(q('[data-lf-group-activity-count="access"] .d-group-chip-count').textContent).toBe("1");
    expect(q('[data-lf-group-activity-count="task"] .d-group-chip-count').textContent).toBe("1");
  });

  it("renders English chrome with no leftover Chinese text across all three pages", async () => {
    setLocale("en");
    const overview = renderPage("overview", {
      status: parsedStatus({ sync: { pendingProposals: 1 }, recovery: { needed: true, reason: "anchor_required" } }),
      routes: {
        "GET /api/group/proposals": () => reply(200, proposalsBody([pendingProposalRaw])),
        "GET /api/group/audit?limit=20": () => reply(200, auditBody([auditLine()], { window: { limit: 20, returned: 1 } }))
      }
    });
    await waitForEl("[data-lf-group-pending-item]");
    await waitForEl("[data-lf-group-recent-row]");
    expect(q('[data-lf-group-pending-item="prop-1"]').textContent).toContain("Promote attic to admin");
    expect(q("[data-lf-group-all-machines]").textContent).toContain("All machines");
    expect(q("[data-lf-group-pending-review]").textContent).toContain("Review & confirm");
    expect(q('[data-lf-group-notice="recovery-needed"]').textContent).toContain("anchor-signed recovery");
    expectNoCjk();
    overview.unmount();

    const machines = renderPage("machines", {
      routes: {
        "GET /api/group/invites": () => reply(200, invitesBody()),
        "GET /api/group/recovery": () => reply(200, recoveryBody())
      }
    });
    await waitForEl("[data-lf-group-invite-link]");
    await waitForEl("[data-lf-group-pending-empty]");
    expect(q("[data-lf-group-readonly]").textContent).toContain("Group pages are read-only");
    expect(q("[data-lf-group-invite-manage]").textContent).toContain("Group management");
    expect(q("[data-lf-group-invite-link]").textContent).toContain("summrise://join?");
    expectNoCjk();
    machines.unmount();

    const activity = renderPage("activity", {
      routes: { "GET /api/group/audit?limit=200": () => reply(200, activityAuditBody(activityRows())) }
    });
    await waitForEl("[data-lf-activity-row]");
    expect(q("[data-lf-group-activity-reachable]").textContent).toContain("From 2 reachable machines");
    expect(q("[data-lf-group-activity-range]").textContent).toContain("Showing all 4");
    expectNoCjk();
    activity.unmount();
  });
});

// ── Read-only boundaries across the pages ────────────────────────────────────────────────────

function pageText(): string {
  const attrs = Array.from(document.querySelectorAll("[aria-label],[title],[placeholder]"))
    .map((element) =>
      [element.getAttribute("aria-label"), element.getAttribute("title"), element.getAttribute("placeholder")]
        .filter((value): value is string => value !== null && value !== "")
        .join(" ")
    )
    .join(" ");
  return `${document.body.textContent ?? ""} ${attrs}`;
}

function expectNoCjk(): void {
  expect(pageText()).not.toMatch(/[\u3400-\u9fff]/);
}

describe("read-only boundaries", () => {
  const forbiddenControls = /允许|拒绝|暂停|接管|结束任务|Approve|Deny|Pause|Takeover|End task/i;

  it("never renders task controls or writes; absent onOpenMachines hides the shortcuts", async () => {
    // Overview with pending and recovery.
    const overview = renderPage("overview", {
      status: parsedStatus({ sync: { pendingProposals: 1 }, recovery: { needed: true, reason: "anchor_required" } }),
      props: { onOpenMachines: undefined },
      routes: {
        "GET /api/group/proposals": () => reply(200, proposalsBody([pendingProposalRaw])),
        "GET /api/group/audit?limit=20": () => reply(200, auditBody([auditLine()], { window: { limit: 20, returned: 1 } }))
      }
    });
    await waitForEl("[data-lf-group-pending-item]");
    expect(document.querySelector("[data-lf-group-all-machines]")).toBeNull();
    for (const button of qa("button")) {
      const name = `${button.textContent ?? ""} ${button.getAttribute("aria-label") ?? ""}`;
      expect(name).not.toMatch(forbiddenControls);
    }
    expectReadOnly(overview.calls);
    expectNoWrites(overview.calls, ["/api/group"]);
    overview.unmount();

    // Machines with a live invite and recovery ready.
    const machines = renderPage("machines", {
      routes: {
        "GET /api/group/invites": () => reply(200, invitesBody()),
        "GET /api/group/recovery": () => reply(200, recoveryBody())
      }
    });
    await waitForEl("[data-lf-group-invite-link]");
    await waitForEl("[data-lf-group-pending-empty]");
    for (const button of qa("button")) {
      const name = `${button.textContent ?? ""} ${button.getAttribute("aria-label") ?? ""}`;
      expect(name).not.toMatch(forbiddenControls);
    }
    expectReadOnly(machines.calls);
    expectNoWrites(machines.calls, ["/api/group"]);
    machines.unmount();

    // Activity with rows.
    const activity = renderPage("activity", {
      routes: { "GET /api/group/audit?limit=200": () => reply(200, activityAuditBody(activityRows())) }
    });
    await waitForEl("[data-lf-activity-row]");
    for (const button of qa("button")) {
      const name = `${button.textContent ?? ""} ${button.getAttribute("aria-label") ?? ""}`;
      expect(name).not.toMatch(forbiddenControls);
    }
    expectReadOnly(activity.calls);
    expectNoWrites(activity.calls, ["/api/group"]);
    activity.unmount();
  });
});

describe("DGroupActivity diagnostics and older pages", () => {
  it("shows token name, duration and failure/denial reasons, then loads an older page", async () => {
    const ts = NOW_MS;
    const members = [
      { id: DEV_A, name: "workshop", reachable: true, rows: 1 },
      { id: DEV_B, name: "attic", reachable: true, rows: 3 }
    ];
    const newest = [
      auditLine({
        ts_ms: ts - 1_000,
        tool: "runs.exec",
        outcome: "error",
        device_id: DEV_B,
        target_device_id: DEV_B,
        caller_device_id: DEV_B,
        credential_name: "work-dsh-mcp",
        error_kind: "executed_failure",
        run_id: "run-0123456789abcdef",
        exit_code: 1,
        duration_ms: 3_400
      }),
      auditLine({
        ts_ms: ts - 2_000,
        tool: "runs.exec",
        outcome: "sent_unacked",
        refusal: "timeout",
        device_id: DEV_B,
        target_device_id: DEV_B,
        caller_device_id: DEV_A,
        credential_name: "work-dsh-mcp",
        duration_ms: 8_900
      }),
      auditLine({
        ts_ms: ts - 3_000,
        tool: "task.end",
        outcome: "refused",
        refusal: "tool_not_permitted",
        device_id: DEV_B,
        target_device_id: DEV_B,
        caller_device_id: DEV_A,
        credential_name: "local-dsh-mcp",
        duration_ms: 28
      })
    ];
    const older = [
      auditLine({
        ts_ms: ts - 10_000,
        tool: "runs.exec",
        outcome: "ok",
        device_id: DEV_B,
        target_device_id: DEV_B,
        caller_device_id: DEV_B,
        credential_name: "work-dsh-mcp",
        duration_ms: 155_193
      }),
      auditLine({
        ts_ms: ts - 11_000,
        tool: "runs.exec",
        outcome: "error",
        device_id: DEV_B,
        target_device_id: DEV_B,
        caller_device_id: DEV_B,
        credential_name: "work-dsh-mcp",
        error_kind: "run_timeout",
        duration_ms: 60_000
      })
    ];
    const initialBody = auditBody(newest, {
      window: { limit: 200, returned: 200, has_more: true, oldest_ms: ts - 3_000 },
      members,
      partial: false,
      unreachable: []
    });
    const olderBody = auditBody(older, {
      window: { limit: 200, returned: 2, has_more: false, oldest_ms: ts - 11_000 },
      members,
      partial: false,
      unreachable: []
    });
    const { calls } = renderPage("activity", {
      routes: {
        "GET /api/group/audit?limit=200": () => reply(200, initialBody),
        [`GET /api/group/audit?limit=200&before_ms=${ts - 3_000}`]: () => reply(200, olderBody)
      }
    });
    await waitForEl("[data-lf-activity-row]");

    const rows = qa("[data-lf-activity-row]");
    expect(rows).toHaveLength(3);
    expect(rows[0].textContent).toContain("群组令牌 work-dsh-mcp");
    expect(rows[0].textContent).toContain("耗时 3.4 s");
    expect(rows[0].textContent).toContain("运行 …456789abcdef");
    expect(rows[0].textContent).toContain("失败 · 退出码 1");
    expect(rows[1].textContent).toContain("已发送，未确认 · 超时");
    expect(rows[2].textContent).toContain("已拒绝 · 当前权限不允许");
    // The raw code stays in the audit source, never in the visible sentence.
    expect(rows[2].textContent).not.toContain("tool_not_permitted");

    // The truncation fact is visible above the rows, not only in the foot after 200 rows.
    expect(q("[data-lf-group-activity-window]").textContent).toContain("还有更早记录");
    expect(q("[data-lf-group-activity-older]").textContent).toBe("加载更早");
    fireEvent.click(q("[data-lf-group-activity-older]"));
    await waitFor(() => expect(qa("[data-lf-activity-row]")).toHaveLength(5));
    expect(calls.some((call) => call.url === `/api/group/audit?limit=200&before_ms=${ts - 3_000}`)).toBe(true);
    const loaded = qa("[data-lf-activity-row]");
    expect(loaded[3].textContent).toContain("耗时 2m 35s");
    expect(loaded[4].textContent).toContain("失败 · 超时");
    await waitFor(() => expect(q("[data-lf-group-activity-window]").textContent).toContain("已加载全部 5 条"));
    expect(document.querySelector("[data-lf-group-activity-older]")).toBeNull();
  });
});
