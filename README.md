<h1 align="center">Summrise</h1>

<p align="center">
  <img src="device/console-page/web/src/logo.svg" width="88" height="88" alt="Summrise"><br>
  <strong>The local-first AI workspace for your real Windows machines.</strong><br>
  An AI client reaches one machine or a private group of your own machines over MCP; work runs on the real machine, appears on a real operation desktop, and leaves a record on this machine's local page.
</p>

<p align="center"><a href="https://github.com/SilasVale/summrise/releases"><img src="https://img.shields.io/github/v/release/SilasVale/summrise?include_prereleases&label=release&color=6f6a60" alt="Release"></a> <a href="https://github.com/SilasVale/summrise/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/SilasVale/summrise/ci.yml?branch=main&label=ci" alt="CI"></a> <a href="https://summrise.saisi.online"><img src="https://img.shields.io/badge/site-summrise.saisi.online-e8590c" alt="Site"></a></p>

<!-- Hero: the landing's labelled design-preview capture, captured from the 2.2.14 real-browser gate
     (multi-task read-only workbench) with test machine label DESKTOP-84T3LIN and fixture tasks
     only. The file is content-addressed; update this src by hand if a preview replacement renames
     it. See landing/README.md. -->
<p align="center"><img src="landing/public/assets/local-page-preview.24694d5c4a.png" width="860" alt="Design preview captured from the 2.2.14 real-browser gate: the read-only AI workbench with a 320px operations sidebar showing the plan for “修复 checkout 布局”, a main Run window with live output, a live strip of three other running tasks, the task Dock and window overview, and the four rail destinations — AI 工作台, 本机, 群组 and 接入与策略 — on test machine DESKTOP-84T3LIN"></p>

An AI client can already talk. Summrise is what lets it **work**: a real Windows machine behind one
MCP door, a local page whose read-only workbench shows the tasks an AI client runs on this machine,
and a complete record on the loopback page. Routine operations run without per-call approval; you
watch the run, switch views and open local tools — the AI workbench itself has no pause,
approval, takeover or end controls.

- **Hands, not a lookalike.** A terminal, files, Chrome, the screen and runs on the machine the work
  belongs to — not a hosted sandbox. Groups are hostless: every member holds the same signed group
  state and no machine is the host.
- **One door, one Task language.** A Task API (`task.begin` → calls → `task.end`) with lean AI
  profiles (core 38 tools), plugin tools behind the same endpoint, and a record of every call. The
  local door is `http://127.0.0.1:<port>/mcp`; a group's `/mcp/all` takes a fleet token and an
  explicit machine list.
- **Automated by default; the token is the boundary.** Routine `terminal.*`, `files.*`, `runs.*` and
  `browser.*` calls execute automatically under the token's scope — no per-call `允许一次` click and
  no operator presence. Token scope / destructive consent remains the standing authorization gate,
  the product default keeps `ask_tools` empty with browser actions allowed, and every call is
  recorded and shown live in the read-only workbench. The backend Task API (pause, approval,
  takeover/handback, end) remains for compatibility and rollback; the workbench renders none of
  those controls, and the AI cannot change policy.
- **A read-only operation desktop.** The local page is English by default with a 中/EN switch and
  keeps four rail destinations — AI 工作台, 本机, 群组 (only while joined) and 接入与策略 — with 本机,
  群组 and 接入与策略 as inline pages. The AI 工作台 is a read-only workbench: a 320px operations
  sidebar with the plan, a main Run/Browser/Terminal window, a live strip of up to three other
  running tasks with their latest output line, an execution film of the task's runs, a task Dock,
  an idle local Dock and honest failure, disconnect and idle states. The operator observes and
  switches views; the workbench has no pause, approve/reject, takeover/handback, end, cancel or
  retry control, and nothing drives the screen, mouse or keyboard. No draggable windows and no
  Mission Control.
- **Local tools stay yours.** Terminal, Files, Runs and read-only Screen are operator-driven local
  tools outside the AI workbench; group pages observe remote Tasks read-only. There is no screen,
  mouse or keyboard automation (no CUA).
- **It maintains itself.** The launcher verifies, repairs and swaps the app only against a signed
  release document, so a bad network or a bad build is a recoverable state.

<table>
<tr>
<td width="50%" valign="top">

**Operate the real machine**<br>
Terminal (PTY, SSH, serial), files, browser with readable `browser.click` / `browser.type`, screen capture, runs and monitors — on the device, under one authorization check.

</td>
<td width="50%" valign="top">

**Extend without forking**<br>
A plugin is an MCP server installed from a directory; its tools appear as `<namespace>.<tool>` behind the same door.

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Automate, watch, switch views**<br>
A read-only desktop workbench: a 320px operations sidebar with the plan, a main Run/Browser/Terminal window, a live strip of up to three other running tasks with their latest output line, an execution film of the task's runs, a task Dock and honest failure, disconnect and idle states. The operator observes and switches views; local Terminal, Files, Runs and read-only Screen tools stay operator-driven.

</td>
<td width="50%" valign="top">

**Reach your own machines**<br>
The device dials only the machines in its own group over your private network; no public listener. The page is this machine's own at `127.0.0.1`; 本机, 接入与策略 and the read-only AI 工作台 keep working when peers are unreachable or the group is out of sync.

</td>
</tr>
</table>

## Quickstart

```bat
:: 1. install (Windows 10/11; the current published installer is on the releases page)
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall
:: 2. open Summrise on this machine's local page: use it alone, or create/join a group
::    (no browser console and no public console origin; a join uses an invite link from an admin)
:: 3. connect a client and begin a Task
::    MCP access on the page (avatar menu; 接入与策略 when joined): this machine's
::    http://127.0.0.1:<port>/mcp with its install token; task.begin -> calls -> task.end.
::    A group's /mcp/all takes a fleet token and an explicit machine list.
```

**Where it stands (2026-12-26).** The **hostless cutover was executed** on 2026-12-20: vm2 runs
the hostless hub (`role: node`), group `Local` has 3/3 machines online (hub, `DESKTOP-84T3LIN`,
`DESKTOP-9VH92BJ`), the own `/mcp/all` fleet door returns the 38-tool core profile per machine and
the page-to-member hop `/api/group/mcp` works; rollback material remains under
`/mnt/build/lanes24/lf-evidence/hostless-cutover-20261220/`. **2.2.14 is the published canary**
(`v2.2.14`, source `main` `1880701c`, release `498361205`): the operator-approved read-only desktop AI
workbench replaces the AI-ops + draggable-window stage. The AI 工作台 is one observation desktop —
a 320px operations sidebar, a main Run/Browser/Terminal window, a live strip of up to three other
running tasks, an execution film, a task Dock, 窗口总览, follow/pin, and honest failure, disconnect
and idle states. The workbench renders no pause/resume, approve/reject, approval cards,
takeover/handback, end, cancel or retry control and no screen/mouse/keyboard input; the operator
observes and switches views, local tools stay operator-driven, and the AI executes automatically.
The backend Task API, approval policy, pause/takeover/end routes remain for compatibility and
rollback; the supported default keeps `ask_tools` empty with browser actions allowed.
`GET /api/local/tasks` adds `failures`, `last_tool` and `active_call`; no MCP protocol/tool-profile
change, group-state/data-layout migration, new dependency or DSH restart; existing tokens are
unchanged. It carries 2.2.13's output decoding, live Run follow and quiet `server/discover` probe,
2.2.12's Activity diagnostics/token-scope work, 2.2.11's session-cap and automatic-task rotation,
2.2.10's call-state labels, 2.2.9's Run-window feed, 2.2.8's page-design completion and earlier
page fixes. vm2 runs 2.2.14 `role: node`, oracle target `100.85.163.159:32789` → `100.85.163.159:34337`, group 3/3; 9VH/84T run
2.2.14 with `<install>\data` preserved and `previous=2.2.13`. Canary acceptance for `R-1`..`R-6`
remains **accepted as canary, PARTIAL / WAIVED** (`R-3` NOT RUN; waivers in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`); 2.2.14 is a page/observation
release, not a new acceptance round. Earlier records (`docs/design/2026-12-19-final-ui-mcp-acceptance.md`,
`docs/design/2026-12-20-next-step-plan.md`, `docs/design/2026-12-20-data-layout.md`) and the prior
release blocks (2.2.13 and earlier) are kept as history in
[docs/history/README.md](docs/history/README.md). See [Release](docs/RELEASE.md),
[Operations](docs/OPERATIONS.md) and [Quick start](docs/QUICKSTART.md).

## Docs

- **[Quick start](docs/QUICKSTART.md)** — install, use alone or join a group, first call, first plugin.
- **[Product](docs/PRODUCT.md)** — what it is, the Task/Call model, the AI-operations page and the design rules.
- **[Hardening plan (current working plan)](docs/design/2026-12-27-hardening-plan.md)** — safety, acceptance/pilot, current-truth convergence, reliability and productisation after 2.2.14.
- **[Final MCP/UI design](docs/design/2026-12-18-mcp-api.md)** — Task API, events/connections, lean tools, approvals, observation, pause/takeover/handover, page direction.
- **[Acceptance records](docs/design/2026-12-19-final-ui-mcp-acceptance.md)** — the historical 2.2.1 closeout checklist (PARTIAL / NOT RELEASABLE); the 2026-12-20 acceptance is **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN).
- **[History archive](docs/history/README.md)** — prior release records and prior-state blocks (2.2.13 and earlier) moved out of the living docs; historical, not current instructions.
- **[Architecture](docs/ARCHITECTURE.md)** — the runtime's parts, the local page and the repository layout.
- **[Operations](docs/OPERATIONS.md)** — build, test, install, update, onboard, release.
- **[Release](docs/RELEASE.md)** — release truth: 2.2.14 current block, rollback assets, acceptance boundary and tooling/signing notes; prior release blocks in [docs/history](docs/history/README.md).
- **[All documentation](docs/README.md)** — every living document, and the records kept as written.
- **Public site:** <https://summrise.saisi.online>

## License

See [LICENSE](LICENSE).
