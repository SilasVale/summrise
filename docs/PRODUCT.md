# The product

> **This file is the canonical statement of what Summrise is.** The landing page, the README and the
> design records point here instead of restating it, because a product story told in four places is
> four stories that drift. The approved architecture that makes this statement true is
> `docs/design/2026-12-18-hostless-group-architecture.md` (operator decisions 2026-12-18); its local
> page and product rules build on `docs/design/2026-12-17-local-first-group-architecture.md`. The
> final MCP/UI design is `docs/design/2026-12-18-mcp-api.md` (rewritten 2026-12-19 under operator
> decision D11); it amends the page/visual shape of those records while their local-first, no-login
> and hostless group rules remain. The navigation shape is amended by
> [design/2026-12-21-navigation-redesign.md](design/2026-12-21-navigation-redesign.md).
>
> **2026-12-21 navigation redesign; page design completed in v2.2.8 (2026-12-22).** The page has
> four labelled rail destinations — **AI 工作台**, **本机**, **群组** (only while joined) and
> **接入与策略** — with 本机, 群组 and 接入与策略 rendered as inline pages in the main shell, not
> page-like overlays. The brand and machine selector stay in the topbar; the old `…` menu, Fleet
> sheet, Access sheet and Tools/Machine auxiliary sheet are gone. 本机 · 工具 lists the real tool
> catalogue with search and counts, installs/inspects/reads logs for plugins, and searches, adds,
> edits and deletes long-term memory through the real `memory.*` tools; 本机 · 机器 shows service/
> update/host/group status, update checks and restart, real host facts with data directory and
> page address, network & reachability, recent operations with a bounded log, protected processes
> and confirmed kill; 群组 · 总览/机器/活动 are read-only pages over the real group reads (invite
> link only from the raw code + hints; audit rows only from the real `/api/group/audit` call
> feed); 接入与策略 is the full page-mode Access surface with status strip, copy-all endpoints,
> header refresh and real install-token section; the local-tools drawer has its own chrome, focus
> trap and handed-over behaviour. The approved IA, route table, page scope and implementation
> deviations (editable memory, remote read-only notice, real-data-only machine cards, the audit
> source limit for 群组/接入 activity) are in
> [design/2026-12-21-navigation-redesign.md](design/2026-12-21-navigation-redesign.md); release
> state remains in `docs/RELEASE.md` and the status doc, not here.
>
> **2026-12-20 v2.2.3 update (shipped; supersedes the 2.2.1 defaults below).** The operator directed
> full automation and a real operation desktop on 2026-12-20. The next candidate therefore:
> (1) defaults routine MCP calls (terminal, files, runs, browser and other token-authorized tools)
> to **automatic execution** — `ask_tools` defaults to empty and no per-call `允许一次` click is
> required; token scope / destructive consent remains the standing authorization gate, and an
> operator-configured ask policy or `browser_actions=ask` still creates a local-page approval card;
> (2) defaults the local page to **English with a 中/EN switch** (both locales keep the same Option
> D visual system and technical nouns); (3) renders a **real operation desktop** where windows are
> created only from actual task calls/sessions, with drag/clamp, focus/z-order, minimize, maximize,
> close/restore from the Dock and Mission Control over real windows — never fabricated Browser or
> Terminal windows and never the local session manager inside the AI stage; (4) fixes the page so
> a new task takes over from a stale ended selection. The hostless cutover was executed on
> 2026-12-20 (3/3 online, own `/mcp/all` and `/api/group/mcp` working). Full acceptance remains
> **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN); the 2026-12-20 verification is in
> `docs/design/2026-12-20-next-step-plan.md`. **`v2.2.3` is now the published release and live
> canary pointer** (source `8bb34136`, release `489790859`, installer `50592567070`; 9VH/84T on
> 2.2.3 with `<install>\data`, 84T broker at `E:\SummriseBroker`; pointer `3134f4cb…`, rollback
> 2.2.1). `v2.2.2` was withdrawn after its real 9VH upgrade exposed the pointer-ACL bug; 2.2.3
> carries the same feature set plus the fix. Statements below that say the page chrome is
> Chinese-only, that approvals are the default for routine calls, or that the hostless cutover was
> not executed are the 2026-12-19 record.
>
> **Where it stands (2026-12-19, after the operator-directed 2.2.1 canary).** The **final UI/MCP
> direction** — the Task API, lean AI tool profiles, approvals, read-only observation,
> pause/takeover/handover, the Option D Chinese AI-operations page and Access — shipped in the
> `v2.2.1` canary: release commit `339c84de` with tag `v2.2.1`, release `489217009`. The hostless
> group base merged at `5ef77ce9` is included, but the hostless migration/cutover (R-2/S5) was
> **not** executed, so vm2 stays in legacy host mode until the operator's hostless flag day. The
> acceptance checklist `docs/design/2026-12-19-final-ui-mcp-acceptance.md` remains **PARTIAL / NOT
> RELEASABLE**: local rows are `PASS`/`PARTIAL`, `R-1`..`R-6` are NOT RUN, and the canary did not
> re-verify any row. `v2.2.0` (`b4bf79e1`, release `487308970`) remains in history with its
> mirror/assets for rollback. The live status is `docs/design/2026-12-17-local-first-status.md`,
> the contract home is `docs/design/2026-12-18-mcp-api.md`, and `docs/RELEASE.md` carries the
> release record. Nothing here claims that the hostless cutover ran or that a final-acceptance
> row was re-verified.

## One sentence

> **Summrise is the local-first capability hub for AI on your own machines: one MCP endpoint with
> hands that work on install, plugins when one is missing, a local page that shows the AI's Task as
> it runs and lets its owner approve one call, pause it or take the keyboard back, and a private
> group of your own machines when the work spans more than one machine.**

The second half is the product. Every tool in this space can give an agent a shell; what almost none
do is make handing a real machine over **something a person can watch, approve and reverse**, on the
operator's own machine and without a public service to log in to. A hub that cannot be watched is a
remote shell with branding; a page that cannot extend the hub is a monitoring page. Summrise is the
two halves in one runtime, installed on every machine it operates.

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
| **Task** | one unit of AI work on a machine: `task_id`, title, optional plan, state (`running`, `handed_over`, `completed`, `aborted`, `expired`), holder and AI client. It creates/uses Sessions and contains Calls; approval, observation, pause, takeover and handover revolve around it | work that cannot be watched, approved, paused or handed back; the topbar cannot answer "what is the AI doing here?" |
| **Plan / Step** | optional ordered steps (at most 12, each title ≤80 characters) declared by the Task; step 1 may map to several Calls via `_meta.summrise.plan_step`. An AI declaration, not a fact | a fabricated `3/5` or a checklist nobody can check; no plan means no fraction |
| **Call** | one tools/call: one action card and one audit begin/end pair; carries tool, scrubbed argument summary, trace, duration, result, task, session and optional plan step | an action that is invisible until it is too late; or action titles invented by the AI |
| **Client (AI client)** | an AI client connected over MCP (DeepSeek Harness, Claude Desktop, …), identified by `initialize.clientInfo` + token | attributing an action by a display name that a client can claim freely; `clientInfo` is attribution, never identity proof |
| **Holder** | owner of a Task, Session or working transaction: an AI client (token + caller), the local page operator (`panel`), the install door or a mesh peer | one caller reading or closing another's work; the page auto-attaching to a foreign session |
| **Authorization** | standing permission: which tools a token names, which machines it reaches, whether destructive calls are allowed, and policy `Allow / Deny / Ask` | a permission nobody can revoke, or a policy a token can bypass |
| **Approval** | the local operator's decision on one specific Call — `允许一次` or `拒绝` — decided only on the executing machine's local page; one-time, same arguments, never reusable | an AI approving itself, an approval replayed or repurposed, or a token silently waiving the operator's confirmation |
| **Observation** | a read-only subscription showing an AI Task's Sessions to the local page (and group members' pages); frames are pushed from source events, never a screen-poll loop; nothing persisted | disguising audit summaries as a live screen, or an observation channel that can type, click or take ownership |
| **Pause** | the local operator pauses a Task or all local AI; new AI Calls are refused with a named error; only the operator resumes | an AI that resumes itself, or an operator who must wait for idle expiry to stop it |
| **Takeover / Handover / Handback** | explicit atomic transfer of selected AI Sessions to the local page holder so the operator continues in the same window; handback returns them; the AI cannot reclaim or self-restore | "take the keyboard back" only in theory; or two holders driving one Session |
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
executing; the local page shows a `等待确认` card and the operator chooses `允许一次` or `拒绝` within
a bounded wait. There is no always-allow or remembered approval, no AI self-approval, and no
approval on a group peer's page for another machine's Call. Token minting does not decide per-call
approval; the record shows every call, decision and handover. Group token metadata does not track
per-call use: Access says "Not tracked — see Activity".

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
3. **Record, approve and brake — handing it over stays reversible.** Every Call leaves an audit row
   and an action card; a token names its tools, its machines and destructive consent, and is revoked
   in one action. A Task belongs to its holder; the local operator can watch it read-only, approve
   one waiting Call, pause it, take the keyboard over through an explicit handover, hand it back or
   end it; the AI cannot self-approve, self-resume or reclaim a Session. Disconnects are detected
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
   the runtime path. AI 工作台, 本机 and 接入与策略 work with no group and no network; a local
   page or tab never reads the group to draw itself, and a read that does not answer becomes a
   named error with Retry, never a stuck "Reading the fleet…" skeleton. *(the local entry; the
   embedded React page; the local same-origin gate.)*
6. **One roof — a group is private and stays on your own machines.** A group is the operator's own
   machines sharing signed group state; no machine is the host and no public listener exists. Group
   state and calls travel over the device's mesh session and the operator's private network; no
   browser session, public origin or AI token is involved. The page gains the 群组 destination only
   while joined; when peers are unreachable or the group is out of sync, the page keeps the last
   merged group facts, says so with a named error and Retry, and every local page keeps working.
   Reachability and Activity are advisory — as seen by this machine, from reachable machines only
   — and any target verifies the caller and credential directly. Group member pages observe remote Tasks read-only
   and cannot approve, pause or take over a remote machine. No vendor DNS is required. *(the fenced
   group state; direct peer MCP; the Fleet layer.)*

## The surfaces

There is one operator surface: the **local page**, served by this machine's device runtime at
`http://127.0.0.1:<device-port>/` and loaded by the Electron shell in one window. It is the **Option
D AI-operations workbench** (English default with a 中/EN switch since 2.2.3; the Chinese chrome is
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
- **The topbar** spans the width: brand and machine breadcrumb, `任务 / <title>` task chip, pending
  chip (`等待确认 N`), status pill, live chip (`AI 正在操作` + elapsed, `AI 已暂停`, `AI 已断开`,
  `只读观察`), pause (`暂停` / `恢复`), group chip and avatar menu.
- **AI 工作台** is the workbench. The **AI-ops sidebar (320px)** is a workspace pane, not a
  destination: task picker/recent tasks, plan and steps (`3/5`, `下一步`; no plan shows
  calls/waiting counts, never `3/5`), Call action cards, approval cards (`等待确认`, argument
  summary, countdown, `允许一次` / `拒绝`, `仅本次调用 · 参数不可改`), pause, `接手操作`,
  handback/end, and AI clients. It also shows the task's session attribution against the
  per-task cap (`Sessions N/128`, Chinese `会话 N/128`): from 80% (103) a near-limit warning
  says whether the next session call rotates an automatic task or that an explicit task must
  be ended and begun anew; at the cap a full notice carries the same guidance and, on the
  local page, an end entry into the end dialog (remote read-only observation never shows the
  end button). A flat (no-plan) call feed lists the newest call first and
  follows the top; scrolling down to read older calls pauses following until the reader returns
  to the top. A plan keeps its planned step order and lists its unplanned calls newest-first
  below it. With **no AI Task** it shows `当前没有 AI 任务` plus recent tasks and `查看接入方式`;
  the Dock is the way into local Terminal/Screen/Files/Runs. With a local AI task, `本机工具`
  opens the local-tools drawer beside the stage.
- **The stage is task-scoped.** For the current AI Task it shows only that task's observable
  objects: **Browser** (a browser page Session), **Terminal** (a terminal Session) and **Run**
  (the task's own `runs.exec` execution), as tabs/windows with a Dock, Mission Control and
  `跟随 AI` follow/lock. Files and Screen are local tools, not task windows: calls such as
  `files.*`, other `runs.*` reads and `screen.*` stay on their call cards, and the stagebar's
  `本机工具` opens the local-tools drawer (Terminal · Files · Runs · Screen; Terminal hidden after
  handover) to operate them beside the task. A task with no observable object keeps an honest
  empty stage and highlights its current call. Observation windows are labelled
  `只读观察 · 终端会话 #1` / `浏览器会话` and have no editable cursor or input; after takeover, the
  handed-over Terminal/Browser window becomes interactive (`你已接手`). A solo task window fills
  the stage; the accepted Browser + Terminal pair keeps its 1600×896 composition, stacks Browser
  over Terminal on a medium-width stage, and becomes a Terminal-above-Browser deck on the narrow
  stacked page. The task **Run** window shows one `运行 #N` tab per `runs.exec` execution (the
  finished call's `run_id`, its run task session and its observed frame are one entry) and the
  task's observed output tail. A running `runs.exec` call is attributed to the task as soon as it
  is accepted: the Run window opens on it, shows its command, and follows the latest observed
  output tail while the command is still running (before the first bytes it says no output yet,
  not that output waits for exit). Call cards distinguish an executed failure from a refusal: a closed
  failure reason carried by a live `call.denied` event (for example `executed_failure` for a
  nonzero `runs.exec` exit) renders as `Failed` / `失败`, matching the task snapshot, while
  approval/policy denials stay `Denied` and pause/end/handover refusals stay `Refused`. The
  local **Runs** page/window is the machine's run history and keeps
  metadata only (it never claims output bodies). Window selection is not navigation, and the
  page has no second nav.
- **本机** is an inline page on the same shell, with two tabs. **工具** is the tool catalogue (grouped
  by capability, searchable, tagged by default-policy action `需确认` / `修改` / `只读` /
  `未标注`), the installed plugins (list, add, remove, restart) and long-term memory (search and
  list, **read-only**: memory is written by AI tools, not from this page). **机器** is the service
  and app status, the app restart behind an explicit consequence confirmation, live `host.facts`,
  and the background process list with protected rows and a confirmed kill. A remote group machine
  shows one read-only notice and makes no API call; its settings and system actions belong to its
  own local page. Manually operating Terminal/Screen/Files/Runs is not a 本机 tab: those are
  workbench windows/local tools.
- **群组** is an inline page only while joined, with **总览**, **机器** and **活动** tabs. It reuses
  the read-only group components: what the group is doing (group facts, machine list with presence
  as observed by this machine, pending changes, recovery state, invite), the members with role,
  presence and reachability, and group activity from reachable machines — not a complete record;
  local-only history stays on the machine. `群组管理` opens the group panel (invites, promote,
  recovery, rename, leave). Group pages never approve, pause, take over or end a remote Task:
  those happen only on the task machine's local page.
- **接入与策略** is an inline page available whether or not this machine is joined. It has four
  parts: **AI clients** (name/version as display attribution, credential kind, last seen, recent
  Task, state), **tokens** (install token path; fleet token mint/reveal/revoke with an explicit
  non-empty machine list, scope, destructive consent, expiry; Access says "Not tracked — see
  Activity"), **tool profile** (`core` default / `full` per AI credential), **confirmation
  policy** (ask tools, browser actions allow/ask/inherit, per client or default; audited; the AI
  cannot change it) and the **four endpoints** (`/mcp`, `/mcp/all`, `/api/local/mcp`,
  `/api/group/mcp`), plus pending approvals where this machine is the target and their history.
  Admin-only token changes stay gated; on a local-only machine the group-token card says why it is
  empty. The avatar menu's `AI 接入与令牌` opens this page. `#fleet/access` redirects to `#access`.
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
- **Group facts live on the page, not in a separate destination.** The topbar group chip opens the
  群组 page; `群组管理` and the account menu open the group panel as a sheet: group ID, name, your
  role, admins, members, sync state and last merged time, recovery-anchor fingerprint, token
  epoch, both MCP endpoints, and Invite a machine, Promote member, Admin changes, Recovery, Rename
  group and Leave group. The group panel and its sheets are sheets, not destinations.
- **States, narrow screens and offline:** every state has words and a next action — onboarding,
  local-only, no task, running, waiting for confirmation, paused, AI detached, handed over,
  ended/expired, read-only remote, in sync, out of sync, pending change, recovery needed, removed,
  empty error with Retry, token reveal, narrow/offline. At ≤1000px the rail drops its labels and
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
- **Not remote desktop.** A person does not watch a person; an AI client brings a Task, a person
  can watch it read-only, approve a Call, pause, and take the keyboard over through an explicit
  handover when needed.
- **Not multi-tenant SaaS.** One operator, a handful of machines, each enrolled deliberately.
- **Not a public service or hosted console.** There is no public operator page, public login,
  public MCP origin or vendor-operated control plane. The landing page is distribution and
  marketing only; the runtime never depends on it. A group has no public listener: members reach
  each other directly over the operator's private network, and any broker or relay is untrusted
  transport that carries bytes and never authority.
- **Not a per-device public hostname.** A tunnel per device is the shape this replaces.
- **Not a plugin marketplace.** v1 installs an MCP server from a directory the operator trusts.
  There is no registry, signature or sandbox, and installing is trusting; the product says so
  plainly.
- **Not an agent-team / chat / cloud orchestrator.** Summrise does not plan, launch, schedule or
  coordinate agents, teams or conversation threads, and has no hosted control plane. The AI client
  brings the Task and its optional plan; Summrise gives the operator the surface around that Task:
  watch, approve one call, pause, take over, hand back, end, and a record of what happened.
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
2. **One primary action, one accent.** The ink accent marks the action you want taken; confirmation
   is the one reserved exception (`允许一次` in orange `#c2410c` with white text on a waiting-confirm
   card). If two things carry the accent, one of them is wrong. Destructive actions are never the
   accent fill.
3. **One type scale, one spacing rhythm.** The `--fs-*` scale, 14px body; space comes from a named
   scale, so two screens built at different times still line up.
4. **Progressive disclosure.** 本机 → capability → tool → call, or 群组 → machine → capability →
   tool → call when joined; within a Task: Task → plan/step → Call → result. A first run shows the
   onboarding choice and lands on this machine's workbench; the tool catalogue is on 本机 · 工具,
   and a tool's form appears when asked for. At 1200×800 the first screen already holds the current
   state and the one next action, in at most four blocks, without scrolling.
5. **States are visible without hovering.** Focus, hover, current, disabled, empty, loading,
   waiting, waiting for confirmation, paused, AI detached, handed over, offline, failed,
   local-only, in sync, out of sync, pending admin change, recovery needed, removed, read-only.
   Every state has words and a next action; an empty state teaches the first step; a read that does
   not answer within its bound becomes a named error with Retry, not an unbounded skeleton. The
   topbar states `AI 正在操作`, `AI 已暂停`, `AI 已断开` and `只读观察` immediately from events,
   never from a guess or a poll.
6. **Motion explains change, and nothing else.** 120–180 ms; with `prefers-reduced-motion`, the
   product is still complete.
7. **Copy is the interface.** Verb-first buttons, sentence case, no jargon before it is defined, no
   policy language. An error names the next action. The final page chrome is coherent Chinese with
   technical nouns preserved; one copy table owns the AI-operations strings.
8. **The keyboard is a first-class surface.** Every action is reachable by Tab, focus is visible,
   and Escape closes a sheet or dialog. The page opens keyboard order on **Skip to content** (the
   first Tab stop on onboarding and on the shell; it focuses the main content and leaves the hash
   alone). The window strip is a tablist; mission control is a focus-trapped dialog; a newly arrived
   pending approval is announced without moving focus.
9. **Trust is stated, not implied.** "Installing a plugin runs its code with this machine's
   privileges" appears where the install happens. Approval says `仅本次调用 · 参数不可改`.
10. **Deletion is part of the design.** Every addition names what it replaces. The default answer
    to "and also" is no.
11. **Measured, not argued.** Contrast and type are a Rust test for the shared token contract; the
    local page's palette is measured by the independent a11y audit and the planned palette test
    (the earlier audit reported 0 contrast failures across its 18 states; the final D palette audit
    and the token-contract extension are recorded in the closeout evidence and acceptance checklist). Landing is `scripts/layout-gate.mjs`. The
    local page's real-browser proof is `device/console-page/web/scripts/gate-local.mjs`, run by
    `npm run gate:local` in CI's `console-web` job; the final AI-operations legs, the 1600×896
    reference comparison and 20+ refreshed screenshots are recorded in the closeout evidence. The real-process
    `device/device/tests/group_e2e.rs` covers the group path, and the hostless acceptance record
    (slice 5) remains a separate group gate (not executed; hostless cutover not executed). The old five-surface screenshot
    and legacy gate scripts are retired with the hub page and are not current proof; the fixture
    capture and earlier audit are baseline evidence only. A change that moves a page nobody meant
    to touch is a finding.
12. **One destination, one question.** A destination answers exactly one question its operator
    arrived with, and its name is that question: **AI 工作台** asks what the AI is doing right now
    and what the operator can do about it (the 320px AI-ops sidebar beside the stage — a workspace
    pane, not a destination — with Terminal/Screen/Files/Runs as its windows and local tools);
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
15. **White ground; ink is the functional accent, orange is brand and confirmation only.**
    (Operator decision D1, Option D.) The page ground is `#ffffff` with neutral lines and
    `#fafafa`/`#f3f4f6` surfaces. **Ink `#121214` is the functional accent**: AI running/active/
    selected/focus, progress, non-confirm primary buttons, active navigation/window/tab, AI cursor
    and labels, selected step, Mission Control ring. The Summrise **light mark's orange arc
    `#e8590c` is brand only** (logo); **orange is reserved for confirmation**: the waiting-confirm
    card's amber/orange tint, the `等待确认` tag, the `允许一次` primary CTA `#c2410c` with white text
    (AA), pending badges and the approve card. Small semantic colours (online/live green, confirm
    amber, failure red) appear only where meaning requires and always with text labels; state is
    never encoded by colour alone. There is **no blue functional accent and no blue-purple stage**:
    the stage is neutral silver/white glass, the Dock is monochrome ink/grey, and real Browser/
    Terminal/Files/Runs content keeps its own colours. Focus ring is ink 2px + offset; the active
    card is an ink border with neutral tint + `进行中`; selected Mission Control is an ink border +
    ink ring. No beige, no new brand tint, no dark mode, no dark tile. The earlier orange-functional
    palette and the blue-white C reference are superseded.
16. **The page is local; there is no sign-in.** The operator page is served on loopback by this
    machine and gated to its own origin; the local OS account is the operator boundary. There is
    no sign-in page, operator token, operator session cookie, public console origin or vendor cloud
    in the runtime path. Tokens shown on the page are AI-client credentials, never an operator
    login.
17. **The group is a layer, not a second product.** One page and one rail: AI 工作台, 本机 and
    接入与策略 always; 群组 only while joined. Group facts live on the page or in the group panel
    (topbar chip, panel, 群组 总览/机器/活动, 接入与策略), and the group panel is the only place
    for group management. The local page never reads the group when not joined; a failed group
    read never blanks a local page or tab, and a group state that is out of sync or does not answer
    becomes a named state or error with Retry — never an unbounded "Reading the fleet…" skeleton.
    The page calls a target directly; it never opens `/mcp/all` and never uses an AI token. Group
    member pages observe remote Tasks read-only and never approve, pause, take over or end a
    remote machine; a remote machine's 本机 page is a read-only notice.
18. **The desktop shell stays the OS's.** The main window uses the native Windows titlebar — drag,
    minimise, maximise, close and resize are the OS's, and page content starts below the caption
    area; no page-drawn caption or hidden-titlebar overlay. The tray is minimal — Open Summrise ·
    New ▸ (New Terminal, New SSH Connection…, New Serial Connection…, New Browser Session…) ·
    Check for updates… · Quit Summrise — with `Summrise <version> · <group state> · <health>` in the
    tooltip, where the group state is `Local`, `Group: <name>`, `Group: <name> (out of sync)` or
    `Group: <name> (recovery needed)`; About, version, diagnostics and data folder live in the
    application menu. The final brand mark ships on tray, taskbar, executable, shortcuts, installer
    and landing favicon.

## How we know it works

Numbers read from the world, not from the repository:

- minutes and steps from a clean machine to a first successful MCP Task `task.begin` → working Call
  → `task.end`, alone and in a group;
- share of Calls bound to a Task (explicit or auto ad-hoc) rather than an unattributed action;
- share of Sessions that end with a recorded Call rather than an unattributed action;
- plugin installs that reach a healthy `tools/list`, and the time to get there;
- calls that needed the operator to take over, and whether the takeover worked (the operator
  continued in the same window and could hand back or end);
- approvals: allowed-once, denied, expired, cancelled and unavailable counts; whether an allowed
  Call ran exactly once with the same arguments, and whether any Call ran after a denial or a
  disconnect;
- observation: how often a page watched a Task read-only, frame lag/drop (`observe.lagged`), and
  whether any frame stream outlived its page, task, session or holder;
- disconnects: how quickly `AI 已断开` appeared and whether in-flight work and approvals stopped
  without side effects; how often resume (`task.list` / `_meta.task`) succeeded; how often idle
  expiry or capacity eviction (not user action) ended a Task;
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
- `docs/design/2026-12-19-final-ui-mcp-acceptance.md` — the closeout final acceptance checklist
  (local `PASS`/`PARTIAL`, `[R]` rows `NOT RUN`; overall PARTIAL / NOT RELEASABLE; the 2.2.1
  canary did not re-verify any row).
- `docs/design/2026-12-18-system-design.md` — the system consolidation and traceability.
- `docs/design/2026-12-18-hostless-group-architecture.md` — the approved hostless architecture
  (operator decisions 2026-12-18): fenced group state, direct peer MCP, anchors and migration.
- `docs/design/2026-12-17-local-first-group-architecture.md` — the local-first principles; its
  fixed-host parts are superseded by the 2026-12-18 design and its page/visual shape is amended by
  the final design.
- `docs/design/2026-12-17-local-first-status.md` — the living handoff: the 2.2.1 canary record,
  what is landed, open defects and the confirmed 2.2.0/2.2.1 canary boundaries.
- `docs/CONNECT-MCP.md`, `docs/ARCHITECTURE.md`, `docs/mcp-endpoint.md`, `docs/QUICKSTART.md` —
  client contract, engineering map, door map and first-run guide.
- `docs/RELEASE.md` — release truth: the operator-directed 2.2.1 canary (including the hostless
  group base and final UI/MCP; hostless cutover not executed), plus 2.2.0 history for rollback.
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
