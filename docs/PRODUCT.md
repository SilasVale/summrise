# The product

> **This file is the canonical statement of what Summrise is.** The landing page, the README and the
> design records point here instead of restating it, because a product story told in four places is
> four stories that drift. The approved architecture that makes this statement true is
> `docs/design/2026-12-18-hostless-group-architecture.md` (operator decisions 2026-12-18); its local
> page and product rules build on `docs/design/2026-12-17-local-first-group-architecture.md`. The
> final MCP/UI design is `docs/design/2026-12-18-mcp-api.md` (rewritten 2026-12-19 under operator
> decision D11); it amends the page/visual shape of those records while their local-first, no-login
> and hostless group rules remain. The current page shape (2.2.18–2.2.20) is owned by
> [design/2026-12-28-foolproof-pages.md](design/2026-12-28-foolproof-pages.md) and
> [design/2026-12-28-one-task-one-thread.md](design/2026-12-28-one-task-one-thread.md); the
> [design/2026-12-21-navigation-redesign.md](design/2026-12-21-navigation-redesign.md) is the
> earlier navigation record.
>
> **Current page shape (2.2.20 one-task page; one-button AI access and foolproof pages shipped in 2.2.18; the quiet task thread, browser-language default and clear-test-tasks pass added in 2.2.19; 2.2.20 reconciles the task list against authoritative reads):** the rail is
> **工作台** / **设置**; 设置 has tabs **AI 接入**, **更新**, **设备与群组** and **高级**
> ([design/2026-12-28-one-task-one-thread.md](design/2026-12-28-one-task-one-thread.md),
> [design/2026-12-28-foolproof-pages.md](design/2026-12-28-foolproof-pages.md)). The
> AI access interaction below follows
> [design/2026-12-28-ai-access-connect.md](design/2026-12-28-ai-access-connect.md), which
> supersedes §5.1 of that record (one-button connection, merged connected list, advanced
> temporary/manual/reference). The workbench's primary body is the task-thread record plus a
> `本机工具` drawer; update check, restart and rollback are in 更新; program/device technical
> facts fold behind explicit details. A running task carries the read-only `操作显示` card in
> its thread (what the AI is doing now, the current step, an honest live/paused/disconnected
> badge, the newest real browser/terminal/run frame, and one `放大` view with
> `画面/终端/命令` tabs); it adds no pause/approval/end control. Since 2.2.19 the task thread is
> quiet (no `· 只读` suffix or `只读记录` footer, no bookkeeping activity rows, `runs.exec` args
> not repeated), first-visit language follows the browser (`zh` → 中文, else English; a stored
> manual 中/EN wins), and Tasks offers `清除测试任务 (N)` for ended release/acceptance test
> records via `POST /api/local/operator/tasks/clear-tests {}`. Since 2.2.20 the page ignores
> replayed `/events` history for AI task state and reconciles each `/api/local/tasks` read, so a
> cleared test task cannot come back as a ghost row. The 2.2.14 desktop workbench
> (formerly reached from the home live-view overlay) is no longer on the first level: that view
> remains only under 高级 → 旧版桌面视图（调试）. Earlier paragraphs in this file that describe the 2.2.8
> four-destination rail, 本机/群组/接入与策略 as inline pages, the old approval/policy cards or
> the 2.2.14 workbench as the primary workbench describe earlier surfaces and are not the
> current page.
>
> **2026-12-29 v2.2.20 task-list ghost-fix patch update — cleared test tasks stay cleared.**
> `v2.2.20` is a patch release on 2.2.19 with **no protocol, topology, group-state, data-layout,
> token-format or page-layout change**. The local `/events` stream opens with a bounded replay
> of the newest 64 journal rows; the page's AI state used to rebuild tasks from the replayed
> `task.started`/`task.ended` rows, and `GET /api/local/tasks` only merged into state, so a test
> task that `clear-tests` (or a restart) had removed could come back as a ghost row; clicking it
> hit `404 task_unknown` and 2.2.19's 404 handling dropped just that row. Now opening-tail
> `device` frames carry `"replay": true` and the page ignores replayed rows for AI state (the
> activity rail still draws them as history); the page applies the live `operator.tasks_cleared`
> event by removing its `task_ids`; and every authoritative task-list read
> (`GET /api/local/tasks?limit=64`) reconciles the list — rows absent from it are dropped unless
> a live event added them after the read began or they are the selected task, and newer event
> rows win over older read rows. Switching machines creates no task. The 2.2.19 page-fix features
> (quiet task thread; browser-following first-visit language; `清除测试任务 (N)` / `Clear test
> tasks (N)` calling `POST /api/local/operator/tasks/clear-tests {}` and `summrise-ops
> release-cleanup` clearing ended test records), the 2.2.18 page-fix features, the 2.2.17 fixes
> and the 2.2.16 AI door / Attribution & Trust rules stand; `approval_ui=0` stays and the page
> renders no human controls.
> **Release:** `v2.2.20` — source `main` `475c0616743e1a9309a28ef7f95868ab0f056c5a`, release `502181504`, 22 assets, E2a
> internal-trust signed only (E2b public trust, B4 external pilot, E1 landing deploy, E3 macOS
> and E4 cadence remain OWNER/open); rollback **`2.2.19`**; hub + 9VH/84T on 2.2.20,
> group `Local` 3/3 (oracle target `100.85.163.159:38732` -> `100.85.163.159:48477`); backup `/var/backups/summrise-pre-2.2.20-20261229T100232Z`;
> cleanup `9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 9 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0; page 200 and panel 2.2.20; receiver stopped and probe token revoked (API revoked=True, local file missing); no MCP target call after cleanup; the unrelated real work task (`work.saisi.online`) expired by the 30-minute idle rule before the drill and was not cleared (see EVIDENCE)`; live verify `LIVE_VERIFY PASS (hub 2.2.20 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false)`; D2 `D2 both PASS (9VH 19.18 s / 62 product-browser calls; 84T 30.36 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors)`; device rollback
> `9VH and 84T PASS: official page rollback 2.2.20 -> 2.2.19 then roll-forward with the verified 2.2.20 Setup (9VH 52.1 s, 84T 39.1 s); data/ACL/keys preserved, E2a verified; both rollback POSTs returned a transport error (WinHttpReceiveResponse 0x80072EFE on 9VH, 0x80072EE2 on 84T) while wait_version confirmed 2.2.19; 84T drill ran after the unrelated real work task expired by idle timeout; see EVIDENCE`; R-3 2.2.20 rerun `PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=24, r3=21, task_rows=20, target=20, probe=0, gaps=0)`; evidence `/home/zss/lf-evidence/2.2.20-release/`; release truth
> [RELEASE.md](RELEASE.md). Acceptance remains as signed on 2026-12-20: **accepted canary,
> PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20; the signed 2026-12-20 R-3 row stays NOT RUN);
> the [2026-12-29 v2.2.20 addendum](design/2026-12-29-acceptance-addendum-v2.2.20.md) records the
> 2.2.20 facts and is not a new sign-off. See [docs/RELEASE.md](RELEASE.md) and the 2026-12-29
> v2.2.20 addendum.

Prior release updates and prior-state records (2.2.19 and earlier) are kept in
[docs/history/README.md](history/README.md); the 2026-12-21 navigation redesign, the 2026-12-28 foolproof-pages
record (with the 2026-12-29 operator-feedback passes in §5 and §6) and the 2026-12-26 read-only
desktop workbench remain the design notes.

## One sentence

> **Summrise is the local-first capability hub for AI on your own machines: one MCP endpoint with
> hands that work on install, plugins when one is missing, a local page that shows the AI's Task as
> it runs — the operator watches, switches the view and opens local tools while the AI executes
> automatically — and a private group of your own machines when the work spans more than one
> machine.**

The second half is the product. Every tool in this space can give an agent a shell; what almost none
do is make handing a real machine over **something a person can watch, audit and bound with policy**,
on the operator's own machine and without a public service to log in to. A hub that cannot be
watched is a remote shell with branding; a page that cannot extend the hub is a monitoring page.
Summrise is the two halves in one runtime, installed on every machine it operates.

## Who it is for

One operator, a small number of real Windows machines, and AI clients that need to do work rather
than describe it. The machine may be on a bad network and behind a NAT; the operator may be nowhere
near it. A machine works on its own: opening the app shows its own page. A **group** — the
operator's own machines, each holding the same signed group state and reaching the others directly
over the operator's private network (LAN, VPN, Tailscale, ZeroTier) — puts the operator's other
machines behind the same page. Creating a group requires a recovery-anchor public key generated and
kept offline; the anchor private key never lives on a runtime machine. No vendor account, public
console or cloud is required. The free path must stay free.

**Not for:** multi-tenant teams that need policy and compliance evidence, people who want a hosted
sandbox or a hosted console, or people who want an agent-team, chat or cloud orchestrator that
plans, launches and coordinates agents on their behalf. Those are different products. Summrise does
not plan the work or organize agents/teams; the AI client brings a **Task** with an optional plan,
and Summrise is the operator's AI-operations surface around it.

## The model

```
AI client ── Task (plan, steps, state) ──▶ Calls ──▶ Sessions (windows)
                                              │
                                              ├─ Record (audit + /events)
                                              ├─ Approval (target local page only)
                                              └─ Observation / Pause / Takeover / Handover (target local page only)
```

The original four nouns are kept (Device, Session, Record, Reachability); **Capability** is the
object the hub organizes; the final design adds the operator-facing AI-operations vocabulary.

| noun | what it is | the failure when it is wrong |
|---|---|---|
| **Capability** | a named group of tools with one job: e.g. `terminal`, `files`, `screen`, `browser`, `runs`, `host`, `task`, or a plugin's namespace | a catalogue nobody can explain, or a plugin that is a second product |
| **Device** | a real Windows machine: `summrise-launch` supervises `summrise-device`; it serves its own page and may join one group | an update that cannot be recalled, or a machine that cannot repair itself |
| **Session** | the live object a stateful tool returns and a window shows: a terminal (PTY, SSH, serial), a browser page, or a run | "it said it ran it" with no evidence; or calling a Files/Screen view a Session |
| **Record** | the audit row every call leaves, the token scope that allowed it and the events the page reads; local calls audit at the device, group calls at the caller and target device | an action nobody can attribute, or a permission nobody can revoke |
| **Reachability** | how the operator gets to the device: the local page the machine serves at `127.0.0.1`, and — when joined — the other group machines on the operator's private network. Every group call is direct from caller to target, one hop; no machine is required to be the host. No public origin and no sign-in | a device unreachable exactly when it is wanted, or a page that depends on someone else's server |
| **Task** | one unit of AI work on a machine: `task_id`, title, optional plan, state (`running`, `handed_over`, `completed`, `aborted`, `expired`), holder and AI client. It creates/uses Sessions and contains Calls; approval, observation, pause, takeover and handover are modelled around it at the API level | work that cannot be watched or inspected; the topbar cannot answer "what is the AI doing here?" |
| **Plan / Step** | optional ordered steps (at most 12, each title ≤80 characters) declared by the Task; step 1 may map to several Calls via `_meta.summrise.plan_step`. An AI declaration, not a fact | a fabricated `3/5` or a checklist nobody can check; no plan means no fraction |
| **Call** | one tools/call: one action card and one audit begin/end pair; carries tool, scrubbed argument summary, trace, duration, result, task, session and optional plan step | an action that is invisible until it is too late; or action titles invented by the AI |
| **Client (AI client)** | an AI client connected over MCP (DeepSeek Harness, Claude Desktop, …), identified by `initialize.clientInfo` + token | attributing an action by a display name that a client can claim freely; `clientInfo` is attribution, never identity proof |
| **Holder** | owner of a Task, Session or working transaction: an AI client (token + caller), the local page operator (`panel`), the install door or a mesh peer | one caller reading or closing another's work; the page auto-attaching to a foreign session |
| **Authorization** | standing permission: which tools a token names, which machines it reaches, whether destructive calls are allowed, and policy `Allow / Deny / Ask` | a permission nobody can revoke, or a policy a token can bypass |
| **Approval** | a backend operation on one specific Call (`允许一次` / `拒绝`) on the executing machine's local API, one-time, same arguments, never reusable. The 2.2.14 workbench renders no approval control; the supported automation default keeps `ask_tools` empty so no approval is created. With only non-approval viewers (the 2.2.14+ page), an explicit `ask_tools` policy fails fast with `approval_unavailable`; a legacy approval-capable `/events` viewer keeps the pending/allow/deny flow and the bounded wait | an AI approving itself, an approval replayed or repurposed, or a call silently parked with no confirmation surface |
| **Observation** | a read-only subscription showing an AI Task's Sessions to the local page (and group members' pages); frames are pushed from source events, never a screen-poll loop; nothing persisted | disguising audit summaries as a live screen, or an observation channel that can type, click or take ownership |
| **Pause** | a backend operation on the executing machine's local API pauses a Task or all local AI; new AI Calls are refused with a named error; the operator resumes it through the API, the desktop tray/menu **Resume AI Work**, or `scripts/operator-stop` (subcommand `resume`); break-glass stop (**Stop AI Work** or `scripts/operator-stop` `stop`) pauses all AI work and cancels in-flight calls and pending approvals. The 2.2.14+ workbench renders no pause/resume control | an AI that resumes itself, or an operator who must wait for idle expiry to stop it |
| **Takeover / Handover / Handback** | explicit atomic transfer of selected AI Sessions to the local page holder so the operator continues in the same window; handback returns them; the AI cannot reclaim or self-restore. A backend operation; the 2.2.14 workbench renders no takeover/handback control | "take the keyboard back" only in theory; or two holders driving one Session |
| **Transaction (`txn`)** | internal working/authorization machinery only; **never visible to the AI or the page** and never a client concept | a leaked implementation word confusing users, or legacy compatibility constraining the Task API |

**A group is not a sixth noun.** A group is a set of machines that share one signed group state
(members, admins, policy, epoch and token metadata), each stored locally and merged peer-to-peer.
No host service, port or address is created. Creating a group requires a recovery-anchor public key
generated and kept offline: the operator generates the key pair with the offline anchor tooling and
runbook, keeps the private key off every runtime machine, and pastes only the public key into the
page; there is no in-page keygen and no create-without-anchor. A machine creates a group (it becomes
the first admin) or joins with an invite link — group id, one-time code and bootstrap hints — from
an admin, and belongs to at most one group. Admins approve administrative changes together: one
admin can remove a non-admin member, admin changes need a quorum, a member is promoted only with
their own acceptance, and every admin change clears outstanding invite codes, which must then be
reissued. Two valid admin changes at the same generation with different eligible signer sets pause
admin changes at the previous group state until an anchor-signed recovery change resolves the
conflict; any changes or invites carried by the retracted change are dropped and must be reissued.
The recovery anchor is the break-glass key: an anchor-signed recovery change resets members and
admins, re-admits removed devices and rotates the anchor; losing the anchor removes break-glass
recovery while normal admin quorum continues, and anchor compromise is root compromise. Only an
anchor-signed change can rotate the anchor; admin quorum cannot.

**The operator boundary is the local OS account.** The page is served on loopback behind a
same-origin gate; there is no operator password, session cookie or login to steal. A device
authorises a group action by its group membership and role, read from this machine's local canonical
group state, not by a browser session; every target verifies the caller's membership and credential
itself. AI tokens are credentials for clients and never grant page access or admin rights. A shared
OS account is a shared operator.

**Tokens are standing authorization; approvals are per Call.** A token names its tools, its
explicit non-empty list of machines (for a fleet token) and whether destructive calls are allowed;
it can be revoked in one action. An install token is this machine's local AI credential; a fleet
token (`srm_…`) is the group credential verified by the target on every call. A Call that hits
`Ask` or the target's approval policy creates a **pending approval on the target machine** without
executing; the backend waits for a one-time decision within a bounded wait. There is no
always-allow or remembered approval, no AI self-approval, and no approval on a group peer's page
for another machine's Call. The 2.2.14+ workbench and the 2.2.18+ page render no per-call
confirmation and expose no approval-policy editor; the supported configuration is the automated
default (`ask_tools` empty) so no call asks. Under 2.2.15 A2 the page declares `approval_ui=0`; a
non-empty `ask_tools` or `browser_actions=ask` with only that page connected fails fast with
`approval_unavailable` instead of parking (the page's 高级选项 explains this posture); a legacy
approval-capable `/events` viewer keeps the pending/allow/deny flow. Token minting does not decide
per-call approval; the record shows every call, decision and handover. Group token metadata does
not track per-call use; Activity is the record of calls.

## The pillars

Six promises, in the order an operator feels them. Each names the code that keeps it.

1. **Hands — the agent operates the real machine.** Terminal, SSH, serial, Chrome on the device's
   own network and profile, files under a declared root, runs, screens. Not a lookalike. *(device
   capabilities; the built-in registry; the lean AI tool surface the device advertises.)*
2. **One door — the hub is extendable without a fork.** One MCP contract with a Task-first API:
   `/mcp` reaches this machine; `/mcp/all` reaches the machines a fleet token names, directly from
   the calling machine to the target with no host in the middle. A call that cannot reach its target
   answers a named error with `Retry-After`; a call that outruns its deadline class returns a
   structured timeout or cancel before the caller's limit — never a gateway 502 while the tool keeps
   running — and `runs.*` uses the 640 s caller floor or an explicit async run. The built-ins come
   first; a missing capability is a plugin away, and its tools appear behind the same doors, under
   the same token scope and approval policy, in the same record. *(the MCP surface; the plugin host;
   `plugins.*`.)*
3. **Record, inspect and bound — handing it over stays governed.** Every Call leaves an audit row
   and an action card; a token names its tools, its machines and destructive consent, and is revoked
   in one action. A Task belongs to its holder; the 2.2.14 workbench lets the operator watch it
   read-only, switch the view and open local tools while the AI executes automatically. The backend
   retains pause, approval, takeover/handover and end operations; the workbench renders no control
   for them and the automated default creates no approval wait. The AI cannot self-approve,
   self-resume or reclaim a Session. Disconnects are detected
   immediately from the connection, not by a heartbeat or a poll; in-flight work and pending
   approvals cancel at once with no side effect, the Task stays resumable, and idle expiry is only
   last-resort cleanup. A Task may attribute at most 128 Sessions (closed records included); a
   bare session-creating call that finds its current automatic Task full retires that Task and
   continues in a fresh automatic one, while an explicit Task refuses with `too_many_sessions`
   and points at ending it and beginning a new one. *(the audit record; token scope; holder
   ownership; approval; observation; the AI-ops page; `MAX_TASK_SESSIONS`; `task_lifecycle`.)*
4. **Operations — the machine maintains itself.** The launcher owns the app binary: verifies at
   boot, repairs what is missing, swaps only against a signed release document. A bad network is a
   design input. *(summrise-launch; release signatures; the repair path.)*
5. **Local first — the page is this machine's.** The app opens the page served by this machine at
   `127.0.0.1`, with no sign-in, operator token, session cookie, public console or vendor cloud in
   the runtime path. AI 工作台 and 设置 work with no group and no network; a local
   page or tab never reads the group to draw itself, and a read that does not answer becomes a
   named error with Retry, never a stuck "Reading the fleet…" skeleton. *(the local entry; the
   embedded React page; the local same-origin gate.)*
6. **One roof — a group is private and stays on your own machines.** A group is the operator's own
   machines sharing signed group state; no machine is the host and no public listener exists. Group
   state and calls travel over the device's mesh session and the operator's private network; no
   browser session, public origin or AI token is involved. The 群组 view in 设置 → 设备与群组
   appears only while joined; when peers are unreachable or the group is out of sync, the page keeps the last
   merged group facts, says so with a named error and Retry, and every local page keeps working.
   Reachability and Activity are advisory — as seen by this machine, from reachable machines only
   — and any target verifies the caller and credential directly. Group member pages observe remote Tasks read-only
   and cannot approve, pause or take over a remote machine. No vendor DNS is required. *(the fenced
   group state; direct peer MCP; the Fleet layer.)*

## The surfaces

There is one operator surface: the **local page**, served by this machine's device runtime at
`http://127.0.0.1:<device-port>/` and loaded by the Electron shell in one window. It is the **Option
D AI-operations workbench** (language follows the browser on first visit since 2.2.19 — Chinese for `zh` browsers, English otherwise — with a persisted 中/EN switch since 2.2.3; the Chinese chrome is
coherent with technical nouns preserved — `Browser`, `Terminal`, `Files`, `Runs`, `Local`, `Group`,
tool names). Mockups: `/mnt/build/lanes24/lf-evidence/final-ui-mcp/design/d-monochrome/board-{1,2}.png`
and the 2026-12-21 navigation redesign under
`/mnt/build/lanes24/lf-evidence/nav-redesign-20261221/`; the navigation shape below is owned by
[design/2026-12-21-navigation-redesign.md](design/2026-12-21-navigation-redesign.md).

**One labelled rail, one topbar, one workspace.** The navigation redesign (2026-12-21) is
recorded in [design/2026-12-21-navigation-redesign.md](design/2026-12-21-navigation-redesign.md);
the page shape is:

- **The rail** carries four labelled destinations: **AI 工作台** (the workbench), **本机** (this
  machine's tools and system pages), **群组** (the group pages, only while this machine has joined
  a group) and **接入与策略** (access and policy, always). It is 68px at desktop with icon and
  label, icon-only at ≤1000px (56px), 48px at ≤860px and 44px at ≤620px. It carries no brand, no
  machine selector, no gear, no Mission Control entry, no `…` menu and no shortcut hint; there is
  no horizontal rail or mobile bottom bar. Exactly one `aria-current="page"` marks the active
  destination; the workbench's window strip is a tablist and never uses it.
- **The topbar** spans the width: brand and machine breadcrumb, a `任务 / <title>` picker when a
  task is selected, one global status chip (`N 个任务运行中`, `AI 正在操作`,
  `1 个任务运行中 · 最近运行失败`, `空闲 · 无任务运行中`, `实时连接中断 · 正在重连`, or the remote
  `只读观察 · …` form), the language switch and the avatar menu. It has no pause, approval, group
  or Local chip; the 2.2.14 workbench removed those controls.
- **AI 工作台** is a read-only operation desktop: one main Run window, an optional right-hand
  live strip of up to three other running tasks, an execution film of the current task's runs and
  a task Dock. The operator observes, switches the view and opens local tools; the AI is
  automatic. The workbench renders no pause/resume, approve/reject, takeover/handback, end,
  cancel or retry control, and it has no screen/mouse/keyboard input (no CUA; the read-only
  Screen view is not a control surface). The backend Task API, approval policy, pause,
  takeover/handover and end routes remain for API compatibility and rollback; the runtime keeps
  the automated policy default (`ask_tools` empty, browser actions allow); under 2.2.15 A2 a
  policy that still lists `ask_tools` fails fast with `approval_unavailable` when only the
  read-only workbench is connected (a legacy approval-capable viewer keeps the pending/allow/deny
  flow), and the page's 高级选项 explains this posture (design record:
  `docs/design/2026-12-26-desktop-workbench.md`). Break-glass stop/resume is outside the
  workbench: the desktop tray/menu **Stop AI Work** / **Resume AI Work** and
  `scripts/operator-stop` call the local operator API. The
  **operations sidebar (320px)** shows the current task (`运行中` / `含失败`), the per-task session
  attribution against the 128 cap (`Sessions N/128`, Chinese `会话 N/128`), the standard plan
  steps (`步骤 3 / 5`; state words, not controls), the calls feed or the three most recent calls,
  and the footer `AI 自动执行 · 操作员仅观察 · 当前无需操作`; a flat (no-plan) feed lists calls
  newest-first. With no running task it shows `空闲`, the recent tasks and `查看接入方式`. It
  never renders approval cards, pause, takeover/handback, end, cancel or retry.
- **The stage is task-scoped and view-only.** The main window is the task's **Run** (`运行 #N`,
  `只读观察`), with command, run facts (start, first observed output, observed output bytes,
  parsed Playwright passed/total, exit code and duration when known), the current action, the
  bounded live output tail (up to 80 lines / 16 KiB), and the honest footer
  `最近 80 行 / 16 KiB；Runs 只保留运行元数据` + `在 Runs 中查看记录`. The execution film lists the
  task's `runs.exec` runs (`#1`…) and selects an older run in the Run window; Runs keeps run
  metadata only. A task that used Browser/Terminal gets read-only view tabs for those observed
  sessions (no editable input, no takeover/handover). The right-hand **live strip** shows the
  other running tasks (up to three, plus `+N · 查看全部`): state and timer, task name, current
  tool/action, one latest output line, and `含失败` when applicable; a task with no observed text
  line says `等待最新输出` instead of inventing one. The **task Dock** is `运行` + `窗口总览`, plus
  `Browser`/`Terminal` only when the task has those windows; `本机工具` in the stagebar opens the
  existing local-tools drawer (Terminal · Files · Runs · Screen; Screen read-only). The idle Dock
  is 本机 Terminal / Files / Runs / Screen.
- **Follow, fixed and states.** `跟随 AI` (a switch in the stagebar) keeps the main stage on the
  task the AI is working on: a running task with an in-flight call, then newest activity, held
  for three seconds while busy (hysteresis), with manual pinning overriding it. Clicking a
  live-strip card or the task picker selects and pins that task (`固定 · <task>` +
  `恢复跟随`); `恢复跟随` or `Esc` (with no overlay open) returns to follow. `Esc` never pauses
  or changes a task. A selected task that ends during the session keeps its final frame and
  says `已结束`; a fresh load with no running task is idle. Disconnect freezes timers, drops the
  green live dot, shows `实时连接中断 · 正在重连` with the last-update age and
  `最后已知 N 个任务运行中`, and reconnects automatically. A failed run keeps its failure
  summary and fragment (`失败 · 退出码 1`) while the task remains `运行中` with `含失败`; an ended
  task with failures reads `已中止 · 含 1 次失败`; there is no task-level `failed` state.
- **本机** is an inline page on the same shell, with two tabs. **工具** is the tool catalogue (grouped
  by capability, searchable, tagged by default-policy action `需确认` / `修改` / `只读` /
  `未标注`), the installed plugins (list, inspect and logs; add/remove/restart are operator-only on this page because plugin code runs unsandboxed as the device user) and long-term memory (search and
  list, **read-only**: memory is written by AI tools, not from this page). **机器** is the service
  and app status, the app restart behind an explicit consequence confirmation, live `host.facts`,
  and the background process list with protected rows and a confirmed kill. A remote group machine
  shows one read-only notice and makes no API call; its settings and system actions belong to its
  own local page. Manually operating Terminal/Screen/Files/Runs is not a 本机 tab: those are the
  workbench's local tools (the drawer and idle Dock); task windows are read-only observation.
- **群组** is an inline page only while joined, with **总览**, **机器** and **活动** tabs. It reuses
  the read-only group components: what the group is doing (group facts, machine list with presence
  as observed by this machine, pending changes, recovery state, invite), the members with role,
  presence and reachability, and group activity from reachable machines — not a complete record;
  local-only history stays on the machine. `群组管理` opens the group panel (invites, promote,
  recovery, rename, leave). Group pages observe remote Tasks read-only; the 2.2.14 workbench
  exposes no approve, pause, takeover or end control on any page.
- **设置 → AI 接入** (`#settings/access`, available whether or not this machine is joined)
  answers one question: connect an AI. The first level is one **连接 AI** button with no inputs.
  Joined, it mints a this-machine, long-lived, operating fleet token (`AI <n>`, `device_ids`
  this machine only, `allow_destructive: true`, no expiry or tool restriction); standalone, it
  uses the local install-token connection from `POST /api/local/connect`. The page auto-copies
  one connection code and shows the same connection as a QR code; text copy is the working path
  (`summrise://connect?…` plus plain endpoint, token, client id/name, permission and expiry),
  while a DSH paste/scan consumer is deferred. **已连接的 AI** is one merged list built from the
  local client read and this device's active fleet tokens; a row has a name, a plain status
  (`已连接`, `等待连接` or `最近使用 HH:MM`), scope (`仅这台电脑` / `N 台电脑`), lifetime,
  permission and **断开**. A fleet row revokes its token; the **本机 AI** install row rotates the
  install token through `POST /api/local/install-token/rotate`, so local `/mcp` clients using the
  old install token lose access on their next request. **高级选项** (closed by default) holds the
  30-minute core-tools read-only connection, the manual endpoints/token file/command (local and,
  when joined, group endpoints), and the approval/emergency-stop reference: there is no per-call
  approval card, so a call that needs confirmation fails fast with `approval_unavailable`, and
  the supported configuration is an empty `ask_tools`; stop/resume AI work is the desktop tray or
  `scripts/operator-stop`. The first level asks no client name, scope, lifetime, tool profile,
  endpoint or token type and does not show `install_token`, `fleet_token`, `Offline` or
  `Standard tools`; no token is rendered inline. Fleet-token mint/revoke is admin-only; a member
  sees the next action (ask an admin, or use manual setup) and still sees verified client rows.
  Group policy/epoch changes revoke every existing fleet connection and require a new one.
  The page never edits policy and never opens `/mcp/all`; it remains loopback + same-origin, with
  no login, operator token or cookie.
- **Files and Runs fill their host.** Embedded in a window or the local-tools drawer they are
  height-filling flex panes with independently scrolling columns — a compact Files list and
  workspace (the Add-to-folder controls stay reachable at the bottom), and compact Runs history
  rows (command on one ellipsised line, facts as complete label/value pairs) beside a scrollable
  record detail. Narrow viewports and short windows fall back without horizontal overflow.
- **Onboarding** is a single focused card on first run: **Use this machine only** · **Create a
  group** · **Join a group**. Use this machine only enters AI 工作台 with no 群组 rail entry;
  Create a group makes this machine the first admin and asks for the group name plus the 64-hex
  recovery-anchor public key generated and kept offline; Join a group takes the invite link or
  one-time code from an admin. Create and join stay reachable from the group panel (account menu
  → 群组面板) and the onboarding card. A removed machine keeps its local data and local pages,
  shows a removed notice, and can re-join only with a fresh invite from an admin.
- **Group facts live on the page, not in a separate destination.** The rail's 群组 destination
  and the account menu open the 群组 page; `群组管理` and the account menu open the group panel as
  a sheet: group ID, name, your
  role, admins, members, sync state and last merged time, recovery-anchor fingerprint, token
  epoch, both MCP endpoints, and Invite a machine, Promote member, Admin changes, Recovery, Rename
  group and Leave group. The group panel and its sheets are sheets, not destinations.
- **States, narrow screens and offline:** every state has words and a next action — onboarding,
  local-only, idle, single task, multiple tasks, failed run (`含失败`), disconnect/reconnecting,
  ended, read-only remote, in sync, out of sync, pending change, recovery needed, removed, empty
  error with Retry, token reveal, narrow/offline. The 2.2.14 workbench has no
  waiting-for-confirmation, paused or handed-over operator state; those backend states are not
  presented as controls. At ≤1000px the rail drops its labels and
  narrows to 56px; at ≤860px the rail is 48px and the topbar wraps while the ops column stacks
  above the stage; at ≤620px the rail is 44px. 本机, 群组 and 接入与策略 scroll inside the shell
  beside the rail. No horizontal page scroll, no mobile bottom bar, no second navigation rail and
  no separate Ops tree. Exactly one `aria-current="page"` marks the active navigation item.
- **The route tree.** `#machine/<machine>/<tab>`: `terminal|screen|files|runs` address the
  workbench for that machine (the legacy window deep links); `tools|machine` address the 本机
  page tabs, where `<machine>` is `this` or the short id of a group machine.
  `#fleet/overview|machines|activity` address the 群组 page tabs; `#access` addresses 接入与策略 on
  any machine; `#fleet/access` redirects to `#access`. Task selection and window focus are page
  state (persisted locally), not addresses; the last valid route and selected machine are
  remembered and restored on launch. Group routes are never mounted on a local-only machine; a
  local page or tab never reads the group to draw itself. Unknown or invalid routes fall back to
  this machine's Terminal; legacy addresses resolve to their canonical route (device/overview →
  `#machine/this/machine`, device/memory → `#machine/this/tools`, `access` → `#access`).
- **The window is the desktop shell's.** The Electron main window loads only this machine's local
  page (or the offline page when it does not answer) and uses the native Windows titlebar; the tray
  is minimal and the brand is one mark (rule 18). There is no public console origin for the shell
  to open.

## What the product is not

- **Not a cloud IDE or sandbox.** The work happens on the machine the work belongs to.
- **Not remote desktop.** A person does not watch a person; an AI client brings a Task and the
  operator watches it read-only. The 2.2.14 workbench renders no approve, pause, takeover,
  handback, end or cancel control; the runtime keeps those backend operations for automation
  policy and rollback, not as a page workflow.
- **Not multi-tenant SaaS.** One operator, a handful of machines, each enrolled deliberately.
- **Not a public service or hosted console.** There is no public operator page, public login,
  public MCP origin or vendor-operated control plane. The landing page is distribution and
  marketing only; the runtime never depends on it. A group has no public listener: members reach
  each other directly over the operator's private network, and any broker or relay is untrusted
  transport that carries bytes and never authority.
- **Not a per-device public hostname.** A tunnel per device is the shape this replaces.
- **Not a plugin marketplace.** v1 installs an MCP server from a directory the operator trusts,
  from the local page only: `plugins.add`/`remove`/`restart` are operator-only (not in any AI
  profile), and there is no registry, signature or sandbox — a plugin runs unsandboxed with the
  device user's privileges (SYSTEM when the service runs as SYSTEM); installing is trusting, and
  the product says so plainly.
- **Not an agent-team / chat / cloud orchestrator.** Summrise does not plan, launch, schedule or
  coordinate agents, teams or conversation threads, and has no hosted control plane. The AI client
  brings the Task and its optional plan; Summrise gives the operator a read-only desktop around
  that Task — watch, switch the view, open local tools and read the record of what happened — with
  the AI executing automatically.
- **Not a browser or phone operator page, and not a highly available or multi-group service.** The
  app is the desktop shell; a machine belongs to at most one group. Group state is replicated and
  merged by the members, so no machine is a single point of authority for membership or routing: a
  machine in a partition keeps its last merged state, shows out of sync, and may still be reachable
  until its peers merge a removal. A group runs on the operator's own private network; an
  admin-change conflict or lost-admin state is resolved by an anchor-signed recovery change, and
  removal or leave of an admin advances the token epoch so old tokens are re-minted. No automatic
  recovery or failover ships.
- **No runtime Node on the machine; one desktop shell.** One launcher, one app, one local page, one
  desktop shell. The operator page is React 19 built at build time into one HTML file and embedded
  in the signed runtime artifacts; the device runtime serves it at the local origin, so there is no
  npm install or Node runtime on the machine. The one desktop shell is Electron
  (`SummriseDesktop.exe`, built from `device/desktop-electron`, with its pinned Electron/Chromium):
  one main window on the local page with a native Windows titlebar and a minimal tray, plus the
  helper (`summrise-helper.exe`) it owns as its native child. No WebView2 runtime is required, and
  no Rust desktop shell, window-only fallback or legacy Electron panes and preload bridges ship.
  The 9444 control-door policy stays Rust (`device/summrise-shell-policy`), loaded as wasm by the
  Electron host, which is a client of the loopback route the old shell host used to bind, not its
  listener.

## What is retired

The local-first and hostless designs remove the public console, the two-origin hub console and the
fixed 2.2.0 host role rather than hiding them. These are retired, not optional:

- **The public console.** `console.saisi.online` and any vendor console origin: its operator page
  (the hub-entry page), DNS/nginx/TLS vhost, login, operator session cookies, `/auth`, `/session`,
  `/logout` and `/next` login routes, the login-link-for-page flow and every runtime reference to a
  public console origin. The landing page and installers remain optional distribution; the runtime,
  group, MCP and page never require them.
- **The sign-in wall.** No operator-token entry, password, sign-in page or Account/Sign out flow on
  the page, and no operator session cookie or login link. Tokens shown in the UI are AI-client
  credentials, never a way to enter the page.
- **The separate console service, second operator page and 2.2.0 host role.** No console crate,
  binary, service or route, and no operator web page served by any group member. The hostless group
  has no host service, port or address, no host aggregate/router, no host-minted per-call grant and
  no host-private MCP listener: group state is replicated peer-to-peer and every group call is a
  direct caller→target hop. The 2.2.0 host role and its control store remain only for 2.2.0
  rollback and history, and are never consulted as hostless authority.
- **The five-destination hub console and its two origins.** Overview · Machines · Activity ·
  Access · Device as top-level destinations, the separate hub/console page, the Account menu's
  console URL and sign-out actions, and the old local-versus-hub scope split are replaced by one
  local page with the labelled rail (AI 工作台 · 本机 · 群组 while joined · 接入与策略), the AI-ops
  workspace pane and the inline group/access pages. Group management lives in the group panel, not
  in a destination of its own.
- **The old desktop chrome.** The hidden-titlebar/frameless window overlay and page-drawn caption
  area, the old tray rows (Open local page, Open hub, Browser, Harness, version/status, diagnostics,
  About, data folder) and the old brand mark on tray, taskbar, executable and installer are replaced
  by the native Windows titlebar, the minimal tray and the final brand mark.

## The design rules

The operator asked for the Apple register. These are the rules that register reduces to here — each
one is a constraint on a change, not a mood.

1. **The product is the subject.** A screen shows the machine, the Task, the capability or the call
   before it explains anything about itself. Chrome recedes; group chrome recedes too.
2. **One primary action, one accent.** The ink accent marks the action you want taken. A
   destructive management confirmation is the one reserved exception (orange `#c2410c` with white
   text); the 2.2.14 read-only workbench has no confirmation CTA. If two things carry the accent,
   one of them is wrong. Destructive actions are never the accent fill.
3. **One type scale, one spacing rhythm.** The `--fs-*` scale, 14px body; space comes from a named
   scale, so two screens built at different times still line up.
4. **Progressive disclosure.** 本机 → capability → tool → call, or 群组 → machine → capability →
   tool → call when joined; within a Task: Task → plan/step → Call → result. A first run shows the
   onboarding choice and lands on this machine's workbench; the tool catalogue is on 本机 · 工具,
   and a tool's form appears when asked for. At 1200×800 the first screen already holds the current
   state and the one next action, in at most four blocks, without scrolling.
5. **States are visible without hovering.** Focus, hover, current, disabled, empty, loading,
   idle, single task, multiple tasks, failed run, disconnect/reconnecting, ended, offline,
   local-only, in sync, out of sync, pending admin change, recovery needed, removed, read-only.
   Every state has words and a next action; an empty state teaches the first step; a read that does
   not answer within its bound becomes a named error with Retry, not an unbounded skeleton. The
   topbar states `N 个任务运行中`, `AI 正在操作`, `1 个任务运行中 · 最近运行失败`,
   `空闲 · 无任务运行中`, `实时连接中断 · 正在重连` and `只读观察 · …` immediately from events,
   never from a guess or a poll.
6. **Motion explains change, and nothing else.** 120–180 ms; with `prefers-reduced-motion`, the
   product is still complete.
7. **Copy is the interface.** Verb-first buttons, sentence case, no jargon before it is defined, no
   policy language. An error names the next action. The final page chrome is coherent Chinese with
   technical nouns preserved; one copy table owns the AI-operations strings.
8. **The keyboard is a first-class surface.** Every action is reachable by Tab, focus is visible,
   and Escape closes a sheet or dialog (and restores follow when the stage is fixed, with no
   overlay open; Escape never pauses a task). The page opens keyboard order on **Skip to content**
   (the first Tab stop on onboarding and on the shell; it focuses the main content and leaves the
   hash alone). The window tabs are a tablist; `窗口总览` is a focus-trapped dialog.
9. **Trust is stated, not implied.** "Installing a plugin runs its code with this machine's
   privileges" appears where the install happens; installation is operator-only on the local page
   (an AI full token can list, inspect and read logs, not install). The 2.2.15 automated default is
   stated on the Access policy page: `ask_tools` empty and browser actions allowed; the workbench
   has no per-call confirmation, and an `ask_tools` / `browser_actions=ask` policy fails fast with
   `approval_unavailable` while only the read-only workbench is connected.
10. **Deletion is part of the design.** Every addition names what it replaces. The default answer
    to "and also" is no.
11. **Measured, not argued.** Contrast and type are a Rust test for the shared token contract; the
    local page's Option D palette is measured by its palette tests and the independent a11y audit
    (0 contrast failures across its 18 states); the operator visual/a11y sign-off remains R-6
    (NOT RUN — separate gate). Landing is `scripts/layout-gate.mjs`. The
    local page's real-browser proof is `device/console-page/web/scripts/gate-local.mjs`, run by
    `npm run gate:local` in CI's `console-web` job (8 legs since 2026-12-28; the 2.2.14/2.2.15
    releases had 7; evidence paths are in `AGENTS.md`). The real-process `device/device/tests/group_e2e.rs` covers the group path; the
    hostless cutover was executed on 2026-12-20 (vm2 `role: node`, group `Local` 3/3). The old
    five-surface screenshot and legacy gate scripts are retired with the hub page and are not
    current proof; the fixture capture and earlier audit are baseline evidence only. A change that
    moves a page nobody meant to touch is a finding.
12. **One destination, one question.** A destination answers exactly one question its operator
    arrived with, and its name is that question: **AI 工作台** asks what the AI is doing right now
    and how the operator can view it (the 320px read-only operations sidebar beside the stage — a
    workspace pane, not a destination — with the Run/Browser/Terminal task windows and local tools);
    **本机** asks what this machine offers AI and how it is running (tabs **工具** and **机器**);
    when joined, **群组** asks what the group is doing (tabs **总览**, **机器** and **活动**); and
    **接入与策略** asks who may connect, with which tools, under which confirmation policy and
    how. The rail holds exactly these four labelled destinations (群组 only while joined), and
    page-like overlays are not destinations: 本机, 群组 and 接入与策略 render inline beside the
    rail. The AI-ops sidebar and the stage windows never take a rail seat. The counts and labels
    are pinned in `device/console-page/web/src/local/localRoutes.test.ts`, the page shell/tab
    tests in `device/console-page/web/src/local/LocalApp.test.tsx` and
    `device/console-page/web/src/local/DMachinePages.test.tsx`, and the shape in
    `docs/design/2026-12-21-navigation-redesign.md`.
13. **A common task is three steps.** From the destination where a common task starts to the
    result the operator wanted, the count is at most three actions: one to open, one to choose,
    one to confirm. Typing is not a step but submitting is, a sheet is the step that opened it,
    and a jump to another destination is a step.
14. **One intention, one path.** A task has exactly one way in, and the path is one of three
    shapes: finish in place, expand in place (sheet, drawer, inline), or jump to a destination
    that offers a one-click return. A second path to the same task is deleted, not documented; a
    legacy address may resolve to the canonical one, but it is never a second control on screen.
    `device/console-page/web/src/surfaceLinkWasm.test.ts` holds the canonical address round-trip.
15. **White ground; ink is the functional accent, orange is brand and semantic warning only.**
    (Operator decision D1, Option D.) The page ground is `#ffffff` with neutral lines and
    `#fafafa`/`#f3f4f6` surfaces. **Ink `#121214` is the functional accent**: AI running/active/
    selected/focus, progress, non-destructive primary buttons, active navigation/window/tab, AI
    cursor and labels, selected step, `窗口总览` ring. The Summrise **light mark's orange arc
    `#e8590c` is brand only** (logo). The 2.2.14 workbench has no confirmation CTA; orange/amber is
    reserved for the stale/reconnecting and failure badges, always with text, and failure red is a
    labelled semantic colour. Small semantic colours (online/live green, stale amber, failure red)
    appear only where meaning requires and always with text labels; state is never encoded by
    colour alone. There is **no blue functional accent and no blue-purple stage**: the stage is
    neutral silver/white glass, the Dock is monochrome ink/grey, and real Browser/Terminal/Files/
    Runs content keeps its own colours. Focus ring is ink 2px + offset; the active card is an ink
    border with neutral tint + `进行中`; selected `窗口总览` is an ink border + ink ring. No beige, no
    new brand tint, no dark mode, no dark tile. The earlier orange-functional palette and the
    blue-white C reference are superseded; Access policy controls keep their existing management
    styling.
16. **The page is local; there is no sign-in.** The operator page is served on loopback by this
    machine and gated to its own origin; the local OS account is the operator boundary. There is
    no sign-in page, operator token, operator session cookie, public console origin or vendor cloud
    in the runtime path. Tokens shown on the page are AI-client credentials, never an operator
    login.
17. **The group is a layer, not a second product.** One page and one rail: AI 工作台, 本机 and
    接入与策略 always; 群组 only while joined. Group facts live on the page or in the group panel
    (rail destination, panel, 群组 总览/机器/活动, 接入与策略), and the group panel is the only place
    for group management. The local page never reads the group when not joined; a failed group
    read never blanks a local page or tab, and a group state that is out of sync or does not answer
    becomes a named state or error with Retry — never an unbounded "Reading the fleet…" skeleton.
    The page calls a target directly; it never opens `/mcp/all` and never uses an AI token. Group
    member pages observe remote Tasks read-only; no page in 2.2.14 renders approve, pause, takeover
    or end controls; a remote machine's 本机 page is a read-only notice.
18. **The desktop shell stays the OS's.** The main window uses the native Windows titlebar — drag,
    minimise, maximise, close and resize are the OS's, and page content starts below the caption
    area; no page-drawn caption or hidden-titlebar overlay. The tray is minimal — Open Summrise ·
    New ▸ (New Terminal, New SSH Connection…, New Serial Connection…, New Browser Session…) ·
    Stop AI Work · Resume AI Work · Check for updates… · Quit Summrise — with
    `Summrise <version> · <group state> · <health>` in the tooltip, where the group state is
    `Local`, `Group: <name>`, `Group: <name> (out of sync)` or `Group: <name> (recovery needed)`;
    About, version, diagnostics and data folder live in the application menu, which also carries
    the AI section **Stop AI Work** / **Resume AI Work** (no accelerator; both call the local
    operator API). The final brand mark ships on tray, taskbar, executable, shortcuts, installer
    and landing favicon.

## How we know it works

Numbers read from the world, not from the repository:

- minutes and steps from a clean machine to a first successful MCP Task `task.begin` → working Call
  → `task.end`, alone and in a group;
- share of Calls bound to a Task (explicit or auto ad-hoc) rather than an unattributed action;
- share of Sessions that end with a recorded Call rather than an unattributed action;
- plugin installs that reach a healthy `tools/list`, and the time to get there;
- backend pause/takeover operations and whether they took effect (not exposed by the 2.2.14
  workbench; expected to stay at zero under the automated default);
- approvals: allowed-once, denied, expired, cancelled and unavailable counts; whether an allowed
  Call ran exactly once with the same arguments, and whether any Call ran after a denial or a
  disconnect. Under the automated default (`ask_tools` empty) no approval wait is created;
- observation: how often a page watched a Task read-only, frame lag/drop (`observe.lagged`), and
  whether any frame stream outlived its page, task, session or holder;
- disconnects: how quickly `实时连接中断 · 正在重连` appeared and whether in-flight work and
  approval waits stopped without side effects; how often resume (`task.list` / `_meta.task`)
  succeeded; how often idle expiry or capacity eviction (not user action) ended a Task;
- install and upgrade success on a real machine, and incidents within 24 h of an upgrade;
- how many devices run the current release, and how many can say what they run;
- audit completeness: calls that left a row, and calls that did not — including group calls that
  left both a caller and a target row;
- remote MCP calls that answer inside their deadline class or return a structured timeout/cancel —
  never a gateway failure while the tool keeps running — with `runs.*` surviving the 640 s caller
  floor or returning an async run id, and a page that stops and backs off on a foreign session;
- local-only pages that reach a first call with no group and no network, and group pages that keep
  cached group facts and show out of sync while a peer is unreachable, then recover when it comes
  back.

The free path stays free, and no process listens on a non-loopback socket on a development box; a
group member's backend listens only on loopback and the operator-configured mesh endpoints, never a
public listener.

## Where the words live

- **This file** — the product, its model, its pillars, its surfaces and its rules.
- `docs/design/2026-12-18-mcp-api.md` — the final MCP/UI design and contract home: Task language,
  Task API, events and connections, lean tool profiles, approvals, observation,
  pause/takeover/handover, the page direction and the delivery boundary.
- `docs/design/2026-12-28-foolproof-pages.md` — the 2026-12-28 first-level simplification pass:
  one task-thread workbench + `本机工具`, the onboarding recommendation and create-group guidance,
  the consolidated 更新 page (check/restart/rollback), folded device/group details, the group
  management panel and plain proposal labels, and the residual legacy/debug surfaces.
- `docs/design/2026-12-26-desktop-workbench.md` — the 2.2.14 read-only desktop workbench record:
  the A/B/C boards, the operations sidebar, live strip, execution film, Dock, follow/pin, the
  removal of every human-control entry from the workbench, and the C1b/C2 data decisions. Since
  2026-12-28 this view is retained only as 高级 → 旧版桌面视图（调试）.
- `docs/design/2026-12-19-final-ui-mcp-acceptance.md` — the historical 2.2.1 closeout final
  acceptance checklist (local `PASS`/`PARTIAL`, `[R]` rows `NOT RUN`; overall PARTIAL / NOT
  RELEASABLE; the 2.2.1 canary did not re-verify any row). The later 2026-12-20 acceptance is
  signed **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN).
- `docs/design/2026-12-18-system-design.md` — the system consolidation and traceability.
- `docs/design/2026-12-18-hostless-group-architecture.md` — the approved hostless architecture
  (operator decisions 2026-12-18): fenced group state, direct peer MCP, anchors and migration.
- `docs/design/2026-12-17-local-first-group-architecture.md` — the local-first principles; its
  fixed-host parts are superseded by the 2026-12-18 design and its page/visual shape is amended by
  the final design.
- `docs/design/2026-12-17-local-first-status.md` — the living handoff: the 2.2.20 task-list ghost-fix
  release block, what is landed, open defects and known limits; its 2.2.19-and-earlier prior blocks are
  retained history.
- `docs/CONNECT-MCP.md`, `docs/ARCHITECTURE.md`, `docs/mcp-endpoint.md`, `docs/QUICKSTART.md` —
  client contract, engineering map, door map and first-run guide.
- `docs/RELEASE.md` — release truth: the 2.2.20 task-list ghost-fix patch canary (current), the rollback
  assets and the acceptance boundary. Prior release records (2.2.19 and earlier) are in
  [docs/history/README.md](history/README.md), with the 2.2.19 record in
  [docs/history/2026-12-29-v2.2.19-release.md](history/2026-12-29-v2.2.19-release.md).
- `docs/design/2026-12-27-hardening-plan.md` — the 2026-12-27 hardening plan (Phase 1 delivered
  in 2.2.15; Phase 2 delivered in 2.2.16; Phase 3 started in 2.2.17; 2.2.18 and 2.2.19 are
  page-fix patches; 2.2.20 is a task-list fix patch; not an acceptance record), and the acceptance
  addenda filled at the 2.2.15, 2.2.17, 2.2.18, 2.2.19 and 2.2.20 closeouts:
  [design/2026-12-27-acceptance-addendum.md](design/2026-12-27-acceptance-addendum.md),
  [design/2026-12-28-acceptance-addendum.md](design/2026-12-28-acceptance-addendum.md),
  [design/2026-12-29-acceptance-addendum.md](design/2026-12-29-acceptance-addendum.md),
  [design/2026-12-29-acceptance-addendum-v2.2.19.md](design/2026-12-29-acceptance-addendum-v2.2.19.md),
  [design/2026-12-29-acceptance-addendum-v2.2.20.md](design/2026-12-29-acceptance-addendum-v2.2.20.md).
- `docs/PILOT.md` — the external pilot kit (OWNER B4) and its metrics; `tools/release/README.md`
  — the reusable release/current-state and evidence-retention helpers.
- `device/console-page/web/src/local/localRoutes.test.ts`, `device/console-page/web/src/local/LocalApp.test.tsx`
  and `device/console-page/web/src/local/local.css` — the page's route table, shell labels and
  visual system (source of truth; this file states the shape, not pixel values).
- `landing/` — the public page, distribution and marketing only; English in
  `landing/public/index.html`, Chinese in the hashed `assets/lang-zh.js` under
  `landing/public/assets/`, both checked by `landing/check.mjs`.
- `scripts/check-hostless-copy.mjs` — the copy ban-list gate: retired host-shaped wording must not
  return to the product statement, README, quickstart, client/architecture docs or landing copy.
- `README.md`, `docs/QUICKSTART.md`, `docs/CONNECT-MCP.md`, `docs/PLUGINS.md` — how to install,
  connect and write a plugin.
- `device/console-page/web/` — the React page; `device/console-page/` — the embedded static role
  the device entry serves.

When the story changes, it changes here first; everything else points at it.
