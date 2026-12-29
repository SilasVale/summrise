# Navigation redesign: four labelled destinations and inline pages (2026-12-21)

> **Status: historical navigation record — implemented and released in v2.2.8 (2026-12-22),
> carried through v2.2.15 (hardening), and its page shape was superseded by the v2.2.18
> foolproof pages ([2026-12-28-foolproof-pages.md](2026-12-28-foolproof-pages.md)). The current
> page is the two-rail 工作台 / 设置 one-task page (the four-destination rail and inline
> 本机/群组/接入与策略 pages below are the v2.2.8–2.2.15 page); the current release is v2.2.20
> ([RELEASE.md](../RELEASE.md)) and current page truth is [PRODUCT.md](../PRODUCT.md).** The navigation redesign landed on
> `main` at feature commit `95336984` (2026-12-21) with the labelled rail and inline pages. The
> 2.2.8 page-design completion rebuilt the page bodies the redesign had only reused: 本机 · 工具/机器,
> 群组 · 总览/机器/活动, 接入与策略 and the local-tools drawer, and closed the design audit's P0/P1
> findings. Operator-approved design artifacts:
> `/mnt/build/lanes24/lf-evidence/nav-redesign-20261221/` (`DESIGN.md`, `00-overview-board.png`,
> `01`–`10` PNGs, `mockups/design.html` + `design.css`). This file is the in-repo record of the
> approved IA, its final implementation truth, and where it deliberately differs from the mockups.
> It does not change the Task API, MCP contract, group state, approvals or observation rules
> (`docs/design/2026-12-18-mcp-api.md` remains the contract home).
>
> **Implementation evidence:** `docs/RELEASE.md` (v2.2.8) and
> `/mnt/build/lanes24/lf-evidence/page-design-optimization-20261222/` (`PLAN.md`, `AUDIT.md`,
> `EVIDENCE.md`, `gate-full/`); the earlier navigation evidence is
> `/mnt/build/lanes24/lf-evidence/nav-redesign-20261221/` (`EVIDENCE.md`, `gate-full/`).

> **2.2.9 follow-up (2026-12-22):** the task Run window now merges a finished call's `run_id`,
> its run task session and its observed frame into one compact `运行 #N` tab (tabs wrap; the
> selected tab stays in view; a running call shows its command and says output appears when the
> run finishes), and a flat AI-ops call feed lists newest-first with top follow; planned steps
> keep plan order and list unplanned calls newest-first. No route, IA or MCP change. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.9-release/`; release state in `docs/RELEASE.md`.

> **2.2.10 follow-up (2026-12-22):** a read-only 84T MCP query showed the AI-ops `Denied` cards were
> executed failures (`executed_failure`, exit 1) mislabelled by the live `call.denied` reducer; the
> page now maps closed failure reasons (`executed_failure`, `arguments`, `internal`, `timeout`) to
> `Failed` (matching the snapshot) and keeps approval/policy denials `Denied` and pause/end/handover
> refusals `Refused`. No route, IA or MCP change. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.10-release/` and
> `/mnt/build/lanes24/lf-evidence/84t-mcp-investigation-20261222/FINDINGS.md`; release state in
> `docs/RELEASE.md`.

> **2.2.11 follow-up (2026-12-22):** the AI-ops sidebar now shows the task's session attribution
> against the 128-session per-task cap (`Sessions N/128`), warns from 80% (103) and at the cap
> shows a full notice with an end entry on the local page (never on remote read-only observation).
> Automatic tasks explain that the next session call rotates to a fresh task; explicit tasks that
> they must be ended and a new one begun. No route, IA, or MCP protocol change. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.11-release/` (including `gate-full/`); release state in
> `docs/RELEASE.md`.

> **2.2.12 follow-up (2026-12-24):** 群组 · 活动 now shows per-row duration, token display name
> (when the row carries it), failure class/exit code/run id and the transport refusal reason
> (`已发送，未确认 · 超时`, `已拒绝 · tool_not_permitted`), with the 200-row cap visible above the
> list and a `加载更早` control that walks older pages via `GET /api/group/audit?limit=200&before_ms=`.
> The 任务 filter bucket is labelled `调用`/`Calls` (it counts calls). 接入与策略 shows each fleet
> token's tool count against the current default and warns when a token's mint-time scope snapshot
> is stale (missing/extra tools), with re-mint guidance; new tokens default to the 60 AI tools
> without the four internal controls. The Activity source is still group-scope direct-MCP call
> rows only; group/admin/token-lifecycle events remain absent from the feed. No route or IA
> change. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.12-release/`; release state in
> `docs/RELEASE.md`.

> **2.2.14 follow-up (2026-12-26):** the AI 工作台 body is replaced by the operator-approved
> read-only desktop workbench (A multi-task / B single-task / C failure–disconnect–idle boards):
> a 320px read-only operations sidebar beside the stage, a main Run/Browser/Terminal window, an
> up-to-three-card live strip, an execution film, a task Dock, 窗口总览, and idle local tools.
> Every human-control entry is removed from the workbench — no pause/resume, approve/reject,
> takeover/handback, end, cancel or retry, and no screen/mouse/keyboard input (no CUA). The
> operator observes and switches the view; the AI executes automatically. The backend Task API,
> approval policy, pause, takeover/handover and end routes remain for compatibility and rollback
> and are still documented in `docs/design/2026-12-18-mcp-api.md`; they are not rendered by the
> workbench, and the Access page no longer points at a per-call confirmation card. Routes and IA
> are unchanged: the four rail destinations, 本机/群组/接入与策略 inline pages and the topbar
> layout stay as described in this record (the topbar loses the pause/approval/group/Local chips
> and shows one global status chip). Design record:
> [2026-12-26-desktop-workbench.md](2026-12-26-desktop-workbench.md); evidence under
> `/mnt/build/lanes24/lf-evidence/2.2.14-implementation/` and `2.2.14-release/`; release state in
> `docs/RELEASE.md`.

> **2.2.15 follow-up (2026-12-27):** hardening only — no navigation, route or page-shape
> change. A1 break-glass stop/resume lives outside the workbench (tray/menu + `scripts/operator-stop`);
> A2 adds `approval_ui=0` on the page's `/events` viewer and an Access warning on
> `ask_tools`/`browser_actions=ask` (an Ask fails fast `approval_unavailable` with only non-approval
> viewers; a legacy approval-capable viewer keeps the flow); A3 makes `plugins.add`/`remove`/`restart`
> operator-only (the page's 本机 · 工具 plugin install stays; the AI profile is 38 core + 19 full = 57
> advertised + 7 operator-only/internal). Evidence: `/mnt/build/lanes24/lf-evidence/2.2.15-hardening/`; release state in `docs/RELEASE.md`.

## Decision

The old page put **Machine** in the rail as a six-tab workspace and **Fleet** as a second rail
group whose pages opened as a page-sized Fleet sheet; Tools/Machine opened a centred auxiliary
sheet and Access opened a centred sheet from the avatar menu. The operator reviewed the rendered
page and asked for a flatter, labelled navigation:

- **Four labelled rail destinations**, one question each: **AI 工作台** (what is the AI doing now
  and what can I do about it), **本机** (what does this machine offer AI and how is it running),
  **群组** (what is my group doing — only when this machine is joined), **接入与策略** (who may
  connect with which tools under which confirmation policy).
- **Pages live in the main shell**, not in page-like overlays. The rail stays visible and the
  topbar stays the one persistent header; Back returns to the workbench.
- The rail is readable: icon **and** label at desktop width. It drops labels below 1000px.
- Overlays are reserved for transient work: the local-tools drawer, Mission Control, approvals and
  end dialogs, menus, and the group panel.

The design artifacts are the visual reference; this section is the behavioural contract.

## Shape

| Destination | Kind | When | Contents |
|---|---|---|---|
| **AI 工作台** | Workbench | Always | Since 2.2.14: the read-only 320px operations sidebar + task-scoped stage (Run/Browser/Terminal windows), live strip, execution film, Dock, 窗口总览, follow/pin. No human controls and no CUA; local tools stay here (`本机工具` with a task, idle Dock without one). The pre-2.2.14 approvals/handover sidebar is gone. |
| **本机 · 工具** | Inline page tab | Always | Tool catalogue grouped by capability with search and default-policy tags (`需确认` / `修改` / `只读` / `未标注`), and the real loaded tool count on the tab; installed plugins (page install/remove/restart are operator-only in 2.2.15; inline **检查** `plugins.inspect` and **日志** `plugins.logs`); long-term memory (search, list, **add, edit, delete with confirmation** through the real `memory.*` tools). The subtitle states the policy composition (`core 38` default + `full` adds 19 management tools = 57 advertised + 7 operator-only/internal); it never claims a loaded total. |
| **本机 · 机器** | Inline page tab | Always | Four real status cards (service, update, host, group), app/update card (`当前版本`, update status, last check, `检查更新`, `重启应用` with confirmation), network & reachability (local page, MCP endpoint, group direct; measured local read only), recent operations from the real event tails with a bounded read-only log dialog, machine facts including data directory and page address, background processes with search, protected rows and confirmed kill. A **remote** group machine shows one read-only notice and makes no API call. |
| **群组 · 总览 / 机器 / 活动** | Inline page tabs | Joined only | New read-only pages over the same group reads: 总览 (four stat cards, member table, pending-change card, group information, recent activity); 机器 (member table, invite link/code when the raw invite carries them, admin co-signing and recovery-anchor cards); 活动 (全部/任务/群组/接入 filters, search, date-grouped timeline, unreachable-machine notice, explainer and machine availability). `群组管理`/`邀请机器`/`查看并确认` open the existing `DGroupPanel`. Nothing on these pages approves, pauses, takes over, ends or kills anything. |
| **接入与策略** | Inline page | Always | The existing `DAccess` surface in page mode: endpoints, AI clients and per-credential tool profile, confirmation policy (CAS), install/fleet tokens with one-time reveal/revoke/rotate, pending approvals where this machine is the target, and history. Admin-only token management remains gated exactly as before. |

### Rail

- Order: **AI 工作台** · divider · **本机** · **群组** (only when joined) · divider ·
  **接入与策略**. One `aria-current="page"` marks the active destination; the workbench and its
  stage windows never carry `aria-current`.
- Desktop width 68px with a 52px pill and a 10px label; the active pill is ink `#121314` with a
  white icon/label. The rail has no brand, no machine selector, no gear, no Mission Control entry,
  no `…` menu and no keyboard-shortcut hint — the brand and machine selector stay in the topbar.
- Breakpoints: **≤1360px** 68px rail + 288px ops; **≤1100px** 68 + 252; **≤1000px** 56px rail
  icon-only (44×44 targets); **≤860px** 48px rail; **≤620px** 44px rail (40px-wide targets). The
  rail remains on the left; it is never a horizontal strip or a mobile bottom bar.
- Rail labels in English are deliberately short — **Workbench · Machine · Group · Access** — while
  the page `h1`/topbar keep the full names (`AI workbench`, `Access & policy`). The 68px rail
  cannot hold "AI workbench" or "Access & policy" without breaking words.
- Hover is a neutral `#f5f6f8` pill; focus is an ink outline; no motion is introduced.

### Pages, Back and pending

- `DPageShell` (`src/local/DNavPages.tsx`) owns the header: eyebrow, `h1`, description, optional
  page action (group page: `群组管理`), a local pending-approval pill when this machine has pending
  approvals, `返回 AI 工作台`, optional tabs (`role="tablist"`, `role="tab"`, `aria-selected`) and
  the page body. Tabs are in-page buttons, not routes created by the shell; the canonical hash is
  still the route (below).
- Back always returns to the workbench for the current machine context (`#machine/<machine>/terminal`).
- The pending chip in a page header counts **local** pending approvals only (a remote machine's
  approvals are shown read-only inside its own workbench/view, never actionable here).
- Hover/focus/selected states are ink/neutral; orange stays reserved for `等待确认` and
  confirm/destructive actions as in Option D.

### Overlays that remain

- **本机工具** — the existing local tools (Terminal, Files, Runs, Screen) restyled as a right-side
  drawer: 900px wide at desktop, full height with 12px inset, full-width at ≤860px. The component
  trees and `data-lf-local-tools*` attributes are unchanged (Files/Runs keep their height-filling
  columns). It is opened only from the workbench (`本机工具` when a local task exists, or the Dock /
  Files-Runs call actions when there is no task).
- Mission Control, approve/deny cards, end dialog, task/account menus, and the group panel
  (`DGroupPanel`) remain dialogs/sheets/menus. The Fleet sheet, Access sheet and Tools/Machine
  auxiliary sheet are deleted.
- With no group, **群组** is absent from the rail; joining later is via the account menu's
  `群组面板` and the onboarding card. The topbar group chip remains `null` while local.

## Routes

| Address | Page |
|---|---|
| `#machine/<machine>/terminal\|screen\|files\|runs` | AI 工作台 for that machine; the legacy window deep-link tabs keep resolving to the workbench (`terminal`) rather than inventing a Machine-tab workspace. |
| `#machine/<machine>/tools\|machine` | **本机** page, 工具 or 机器 tab. |
| `#fleet/overview\|machines\|activity` | **群组** page tab (joined only; unjoined falls back to the workbench). |
| `#access` | **接入与策略** page (always available, local or joined). |
| `#fleet/access` | Redirects to `#access`. |
| `access`, `home`, `machines`, `activity`, `device/*`, `capabilities`, `plugins` | Legacy addresses resolve to their canonical route as before (`access` always → `#access`; unjoined Fleet/`home` → the workbench; `device/overview` → `#machine/this/machine`; `device/memory` → `#machine/this/tools`). |
| unknown | Not a route; unknown fragments are left alone (in-page anchors); on boot an unknown fragment falls back to `#machine/this/terminal`. |

The last valid route and selected machine are remembered and restored on launch as before.
`<machine>` is `this` or the first 12 characters of the group machine id.

## Copy

- The workbench rail/page label is **AI 工作台** (`AI workbench`), replacing `AI 操作台` /
  `AI ops desk`. The ops column's own heading stays **AI 操作** (`AI Ops`) and the stage/browser copy
  is unchanged.
- `本机` / `This machine`; `群组` / `Group`; `接入与策略` / `Access & policy`; tabs `工具` /
  `机器` and `总览` / `机器` / `活动`.
- The old Machine six-tab labels (Terminal/Screen/Files/Runs) remain the names of the workbench
  windows and local tools; they are no longer rail or page tabs.
- Existing workbench copy, tool names (`browser.eval`, `runs.exec`, …) and technical nouns are
  unchanged at the product level; mockup wording was illustrative.

## Implementation truth and deliberate deviations

The mockups were a design brief, not a pixel contract for data the product does not have. The
following are the implemented choices; they are recorded here so the next change does not "fix"
them back to a mockup.

1. **Memory is read-only.** `本机 · 工具` reads `memory.list`/`memory.search` and says "这里只读
   检索" / "this view is read-only search"; there is no edit or delete control on the page. The
    `memory.*` write tools remain AI tools only, with their own policy/approval path. The mockup's
    edit/delete affordances were illustrative and were not built (no page write route exists).
2. **Remote machines have no local settings or actions here.** Selecting a remote group machine and
   opening 本机 renders one read-only notice (`data-lf-machine-remote-notice`) and makes no API
   call: no catalogue, plugin, memory, facts, process or restart reads. Its own local page is the
   only place to change those. This mirrors the product rule that approvals/pause/takeover/end are
   target-local-page only.
3. **本机 · 机器 reads real data only, now including the cards the first slice deferred.** The
   page shows four real status cards (service/update/host/group), `检查更新` (one `POST
   /api/panel/update`, a bounded poll of `/api/panel`, and the record it actually observes),
   `重启应用` with explicit confirmation, network & reachability (local page origin and MCP endpoint
   from `/api/panel`, group name/online count from the fleet read; only the measured local read is
   reported, group latency is never invented), recent operations projected from the real `events` /
   `updateEvents` tails (no `txn.*`, unknown rows skipped), and the bounded read-only log dialog.
   "已是最新" requires `phase=idle`, no newer result, no differing target and a check at least 5 s old;
   otherwise the page says 已检查/未知 rather than guessing. Facts add the data directory (from
   `/api/panel`) and the page address. Nothing is fabricated when a read fails.
4. **Plugins are list/add/restart/remove, plus read-only inspect and logs.** `plugins.inspect`
   reads the manifest and `plugins.logs` the last 100 lines, inline per row with loading, error,
   retry and empty states; add, restart and confirmed remove are unchanged. There is no
   enable/disable control because the plugin API does not offer one. Failures stay inline and are
   not reported as success.
5. **Processes are bounded.** `system.process_list` is filtered to at most 80 rows with a truncation
   notice; system/PID 0/1/4 and the Summrise service/launcher are protected (shown as `受保护`, no
   kill button). Kill success is only reported when `killed` names the PID and `failed` is empty.
6. **App restart is confirmed, never optimistic.** Pressing `重启应用` opens an inline warning
   naming the consequence (interrupts terminals, browser pages and running AI tasks); only a
   `restarting: true` answer counts as requested. Any other answer or transport error keeps the
   panel open with an honest failure message.
7. **群组 pages are new read-only pages over the same reads.** `DGroupPages.tsx` +
   `groupPageData.ts` replace the reused `DFleet*` bodies inside the inline page. 总览 reads
   proposals + `audit?limit=20`; 机器 reads proposals/recovery/invites (invites only for an admin);
   活动 reads `audit?limit=200` and can load older pages with `before_ms=` (2.2.12). The invite link is built only from a live invite that carries a raw
   `code` and `invite_hints` (`summrise://join?g=…&i=…&c=…&h=…`); without them the card says so and
   offers no fake link. All writes stay in the existing `DGroupPanel`; nothing here approves,
   pauses, takes over or ends a task. **Audit source limit:** the backend `/api/group/audit` fanout
   currently carries group-scope direct-MCP call rows only (plus refusals, which classify under
   接入). Group/admin/token lifecycle events are not in that feed, so 群组 can be empty; the page
   shows the real count and an honest empty/no-match state rather than inventing rows. In the gate
   fixture's six real-shape call rows the counts are 全部 6 / 任务 5 / 群组 0 / 接入 1. If the backend
   later adds event kinds, the existing filter mapping picks them up without a page change.
8. **Access is the full page-mode `DAccess`.** The page header owns `接入与策略`, `刷新`,
   pending and Back; `DAccess` draws the status strip (`Local` / `Group` / role / pending only
   when > 0, plus the local-only edit note), endpoints in a full-width 2×2 grid with `复制全部端点`
   and per-card copy, AI clients with per-credential core/full profiles, confirmation policy with
   CAS and scope tabs, the install-token section (file, read command, setup snippet), approvals and
   history, then group tokens. Copy reports `已复制`/`复制失败` with an aria-live region and a
   visible error; nothing is copied silently. The header `刷新` re-reads the Access-owned documents
   and keeps valid data on failure. Admin/member/local gating is unchanged; the legacy non-page
   DOM stays only for the retained unit tests (`data-lf-access-mode="page"`,
   `data-lf-access-page="true"` in the real page).
9. **The topbar wrap breakpoint stays 860px.** The mockup mentioned a two-row topbar from ≤1000px;
   the shipped topbar/ops layout already wraps at ≤860px and stacks the ops column above the stage
   there. Keeping that avoids a second responsive model; the rail label drop at ≤1000px is what
   changes at that width.
10. **The local-tools drawer is a real component with its own chrome.** `DLocalToolsDrawer.tsx`
    owns the 900px right drawer (eyebrow, title, icon+underline tabs, close, footer keys), ARIA tab
    wiring with arrow/Home/End keys, focus trap, initial focus, Escape and focus return, and the
    handed-over state (Terminal hidden, Files selected without a terminal flash). Files/Runs/Screen
    keep their existing component trees and data attributes; `runsCount` is still passed as `null`,
    so no Runs count is claimed. The old inline JSX and its read-only copy were removed.
11. **No new fonts, colours or external requests.** New sheets stay in Option D: white ground, ink
    `#121318`/`#121214` functional, orange `#c2410c` confirmation, amber waiting, green online,
    neutral surfaces. The new CSS (`dNavPages.css`, `dMachinePages.css`, `dGroupPages.css`,
    `dAccessPage.css`, `dLocalToolsDrawer.css`) is scoped under `.app` / `.d-page` / `.d-group-page`
    / `.d-machine-*` / `.d-access*` / `.d-local-tools*`; those files are listed in the palette
    allowance in `src/layoutContract.test.ts` for the same reason as `d.css`. Where the shared
    `.app button` reset outranks a component class, the page sheets restate the button geometry
    under `.app` so padding and 40px phone targets survive. `design-ratchet.json` records the two new
    non-test tsx files (`DGroupPages`, `DLocalToolsDrawer`) and the 本机 page's grown line count
    with unlocks naming what they replace.
12. **Route/deep-link semantics changed for `#machine/<m>/tools|machine`.** Those addresses now open
    the 本机 page instead of a Machine-workspace tab; `terminal|screen|files|runs` continue to open
    the workbench (the workbench owns those windows/local tools now). Legacy `device/overview` →
    `#machine/this/machine`, `device/memory` → `#machine/this/tools`.

13. **Overlay keyboard contracts.** The topbar task/account menus open onto their first item,
    support Arrow/Home/End and close on Escape/Tab with focus returned to the trigger; Escape never
    reaches the global pause shortcut while a menu, the log dialog, the group panel or the end
    dialog is open. The group panel traps Tab and returns focus to its opener; the end dialog and
    the machine log dialog do the same. The skip link focuses the active `main` landmark (workbench,
    inline page or onboarding). The 390px gate measures every visible control on the 工具/机器,
    群组, Access and drawer surfaces at ≥40px and fails on a smaller one; the contrast scanner
    (`check_contrast.mjs`) reports no real low pair on the new sheets (the only heuristic lows are
    white on `var(--gi-ink)` / `var(--gi-body)`, measured at 18.5:1 and 10.2:1).

## Verification

Run on the 2.2.8 source (2026-12-22; tree after the page-design completion, before the release tag):

| Check | Command | Result |
|---|---|---|
| Typecheck | `cd device/console-page/web && npm run typecheck` | exit 0 |
| jsdom suite | `TZ=UTC npm test` | **204 files / 4844 passed, 2 expected fail**, exit 0 |
| Build | `npm run build` | exit 0; `dist/index.html` rebuilt (11.08 MB) |
| Freshness | `./scripts/build-web.sh --check` | exit 0 (see release evidence) |
| Browser gate | `node scripts/gate-local.mjs --evidence …/gate-full` | all six legs PASS (`local, ai, layout, access, remote, en`), exit 0 |
| Contrast scan | `node check_contrast.mjs` on the five page sheets | 0 real low pairs; 8 heuristic `var(--gi-ink)` false positives, manually measured |
| Static gates | `node scripts/check-no-console.mjs`; `node scripts/check-brand-assets.mjs` | exit 0 |

The 2.2.8 browser gate adds to the prior six legs: the honest 本机 工具/机器 pages (tool search/group
toggles, real count, plugin inspect + logs, memory edit/add/delete against the real tools, update
check with the 5 s settle rule, network test, recent-operations projection + read-only log dialog,
process kill and restart confirmation, data directory/page address, 40px controls at 390);
群组 总览/机器/活动 (four stats, pending review → group panel → Escape + focus return, invite link
from raw code + hints, co-sign/recovery cards, six-row audit timeline, filters 6/5/0/1, search,
no-match/clear, refresh, unreachable notice, 390 no-overflow); Access (status strip, copy-all and
per-card copy through the real clipboard, header refresh re-reading all four documents, 390 touch
targets); the local-tools drawer keyboard/focus contract; and an English pass over 本机/群组/Access
and the drawer with no Chinese chrome (fixture task titles are data, not chrome). Full logs, the
gate report and screenshots (`group-*`, `machine-tools-*`, `machine-system-*`, `access-*`,
`en-group-activity-*`, …) are in `gate-full/`.

**Honest limits carried in this release:** 群组/接入 activity buckets depend on backend audit
sources that do not exist yet (see deviation 7); memory timestamps depend on the device's record
shape; the invite link/code can be shown only when the raw `/api/group/invites` answer carries them
(only the existing group panel creates invites); `runsCount` in the drawer is not wired; operator
visual sign-off remains a separate acceptance item. These are page/backend boundaries, not
fabricated UI. Rollout and live verification are recorded in `docs/RELEASE.md` (v2.2.8) and
`/mnt/build/lanes24/lf-evidence/page-design-optimization-20261222/EVIDENCE.md`.
