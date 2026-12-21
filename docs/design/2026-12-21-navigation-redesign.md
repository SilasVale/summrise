# Navigation redesign: four labelled destinations and inline pages (2026-12-21)

> **Status: implemented on `main` (feature commit `95336984`), unreleased.** Operator-approved
> design artifacts: `/mnt/build/lanes24/lf-evidence/nav-redesign-20261221/` (`DESIGN.md`,
> `00-overview-board.png`, `01`–`10` PNGs, `mockups/design.html` + `design.css`). This file is the
> in-repo record of the approved IA, its implementation truth, and where it deliberately differs
> from the mockups. It does not change the Task API, MCP contract, group state, approvals or
> observation rules (`docs/design/2026-12-18-mcp-api.md` remains the contract home), and no release,
> upgrade or live-machine MCP call was made for it.
>
> **Implementation evidence:** `/mnt/build/lanes24/lf-evidence/nav-redesign-20261221/EVIDENCE.md`
> and `gate-full/` (real-browser screenshots + `gate-report.json`).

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
| **AI 工作台** | Workbench | Always | The unchanged 320px AI-ops sidebar + task-scoped stage (Browser, Terminal, Run windows), Dock, Mission Control, follow, approvals, handover. Local sessions/manual operations stay here: the Dock/local tools when there is no task, `本机工具` when a local task exists. |
| **本机 · 工具** | Inline page tab | Always | Tool catalogue grouped by capability with search and default-policy tags (`需确认` / `修改` / `只读` / `未标注`); installed plugins (list, add, remove, restart); long-term memory (search + list, **read-only**). |
| **本机 · 机器** | Inline page tab | Always | Service/status cards, app version and restart with explicit confirmation, live host facts, background processes with protected rows and confirmed kill, related links. A **remote** group machine shows one read-only notice and makes no API call. |
| **群组 · 总览 / 机器 / 活动** | Inline page tabs | Joined only | The existing read-only `DFleetOverview`, `DFleetMachines` and `DFleetActivity` components inside the page shell, plus a `群组管理` action that opens the existing group panel. Nothing on these pages approves, pauses, takes over, ends or kills anything. |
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
3. **本机 · 机器 is a real subset, not invented dashboards.** It shows the current service status
   cards, the app version and restart, live `host.facts` (hostname, OS, arch, CPU, memory, disks,
   launch helper, last boot), and `system.process_list` with `system.process_kill` confirmation and
   protected rows. Network/reachability checks, update checking, "recent operations" and "recent
   activity" from the mockup were **not** built: the page has no such data source and will not
   fabricate it.
4. **Plugins are list/add/remove/restart only.** The plugin API has no enable/disable or inspect
   toggle on this surface; the page does not draw controls the API cannot honour. A restart and a
   remove both confirm/notice their effect; failures stay inline and are not reported as success.
5. **Processes are bounded.** `system.process_list` is filtered to at most 80 rows with a truncation
   notice; system/PID 0/1/4 and the Summrise service/launcher are protected (shown as `受保护`, no
   kill button). Kill success is only reported when `killed` names the PID and `failed` is empty.
6. **App restart is confirmed, never optimistic.** Pressing `重启应用` opens an inline warning
   naming the consequence (interrupts terminals, browser pages and running AI tasks); only a
   `restarting: true` answer counts as requested. Any other answer or transport error keeps the
   panel open with an honest failure message.
7. **群组 pages reuse the existing read-only Fleet components**, not new mockup cards:
   `DFleetOverview`, `DFleetMachines` and `DFleetActivity` are mounted inside the page shell. The
   group panel remains the place for group management (invite/promote/recovery/leave), opened from
   `群组管理` in the page header or the account menu. Group pages stay read-only; machine rows open
   that machine's workbench.
8. **Access reuses `DAccess` in page mode.** The page header owns `接入与策略` and its description;
   `DAccess` draws the status strip (`Local` / `Group` / role / pending) and all cards, with
   `data-lf-access-mode="page"` and `data-lf-access-page="true"`. The local-only case shows the
   same page (group token cards remain gated/empty with the existing explanation). `DAccess` still
   supports its old props for its unit tests and any retained callers, but no sheet mounts it.
9. **The topbar wrap breakpoint stays 860px.** The mockup mentioned a two-row topbar from ≤1000px;
   the shipped topbar/ops layout already wraps at ≤860px and stacks the ops column above the stage
   there. Keeping that avoids a second responsive model; the rail label drop at ≤1000px is what
   changes at that width.
10. **The local-tools drawer keeps the existing component trees and data attributes.** Only its
    presentation changed (right drawer, 900px, full height); Files/Runs layouts and all
    `data-lf-local-tools*` hooks are unchanged so their behaviour and jsdom coverage stay intact.
11. **No new fonts, colours or external requests.** New sheets stay in Option D: white ground, ink
    `#121318`/`#121214` functional, orange `#c2410c` confirmation, amber waiting, green online,
    neutral surfaces. The new CSS is scoped under `.app` / `.d-page` / `.d-machine-*`; it is listed
    in the palette allowance in `src/layoutContract.test.ts` for the same reason as `d.css`.
12. **Route/deep-link semantics changed for `#machine/<m>/tools|machine`.** Those addresses now open
    the 本机 page instead of a Machine-workspace tab; `terminal|screen|files|runs` continue to open
    the workbench (the workbench owns those windows/local tools now). Legacy `device/overview` →
    `#machine/this/machine`, `device/memory` → `#machine/this/tools`.

## Verification

Run on the feature commit `95336984` (pre-docs commit) on 2026-12-21:

| Check | Command | Result |
|---|---|---|
| Typecheck | `cd device/console-page/web && npm run typecheck` | exit 0 |
| jsdom suite | `TZ=UTC npm test` | **199 files / 4723 passed, 2 expected fail**, exit 0 |
| Build | `npm run build` | exit 0; `dist/index.html` rebuilt |
| Freshness | `./scripts/build-web.sh --check` | exit 0 after the commit |
| Browser gate | `node scripts/gate-local.mjs --evidence …/gate-full` | all six legs PASS (`local, ai, layout, access, remote, en`), exit 0 |
| Static gates | `node scripts/check-no-console.mjs`; `node scripts/check-brand-assets.mjs` | exit 0 |

The browser gate now proves, in addition to the prior six legs: the labelled 68px rail at 1600;
icon-only rail + 40px targets + ink pill at 390; inline 本机 工具/机器 pages with real catalogue,
plugins, read-only memory, facts, protected processes and a restart confirmation; inline 群组
overview/machines tabs; inline Access page; the local-tools right drawer; and a remote 本机 page
that makes zero API calls. Full logs and screenshots are in the evidence directory.

**Not run / still open:** operator visual and accessibility sign-off for the redesigned pages;
release/upgrade/canary (this is unreleased on `main`); live-machine MCP reads (none were made for
this work); memory edit/delete, plugin enable/disable, and the machine-page items in deviation 3
(not built, not claimed).
