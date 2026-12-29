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
- **A read-only operation desktop.** The local page is the one-task/settings surface: rail
  **工作台** / **设置** (tabs AI 接入, 更新, 设备与群组, 高级), the task-thread record with the
  read-only `操作显示` card and the `本机工具` drawer; the 2.2.14 desktop workbench is only
  高级 → 旧版桌面视图（调试）. First-visit language follows the browser since 2.2.19 (`zh` → 中文,
  else English) and a manual 中/EN switch persists; the 2026-12-29 pass also quiets the task
  thread (no `· 只读` suffix or `只读记录` footer, no bookkeeping activity rows, `runs.exec` args
  not repeated) and adds `清除测试任务 (N)` for ended release/acceptance test records. The
  operator observes and switches views; the page has no pause, approve/reject, takeover/handback,
  end, cancel or retry control, and nothing drives the screen, mouse or keyboard.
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
A read-only task thread: the running task's `操作显示` card (honest state badge, newest real frame, one `放大` dialog), the `本机工具` drawer, update/restore in 设置 and one-button connect in 设置 → AI 接入. The operator observes and switches views; local Terminal, Files, Runs and read-only Screen tools stay operator-driven.

</td>
<td width="50%" valign="top">

**Reach your own machines**<br>
The device dials only the machines in its own group over your private network; no public listener. The page is this machine's own at `127.0.0.1`; 工作台, the settings tabs (AI 接入, 更新, 设备与群组, 高级) and the read-only task thread keep working when peers are unreachable or the group is out of sync.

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
::    settings → AI 接入 on the page: this machine's
::    http://127.0.0.1:<port>/mcp with its install token; task.begin -> calls -> task.end.
::    A group's /mcp/all takes a fleet token and an explicit machine list.
```

**Where it stands (2026-12-29).** The **hostless cutover was executed** on 2026-12-20: vm2
(`100.85.163.159`) is a hostless `role: node`, group `Local` 3/3. **2.2.19 is the published
canary** (`v2.2.19`, source `main` `82a0b3d2`, release `501955463`): a page-fix patch on
2.2.18 shipping the 2026-12-29 operator-feedback pass — a quiet task thread (no `· 只读` eyebrow
suffix or `只读记录` footer; lifecycle calls not shown as activity rows; `runs.exec` args not
repeated; clickable other-running indicator; `.dh-thread` 900→1080 px), first-visit language
following the browser (`zh` → 中文, else English; a manual 中/EN switch is stored and wins),
`清除测试任务 (N)` in Tasks calling `POST /api/local/operator/tasks/clear-tests {}`, and
`summrise-ops release-cleanup` clearing ended test records and recording `cleared_tests` — plus
refreshed page markers. The 2.2.18 page-fix features (in-task `操作显示` live card with `放大`
dialog, Chinese `本机工具` drawer, plain-Chinese refusals, same-version rollback state, 390
debug-view overflow fix), the 2.2.17 fixes and the 2.2.16 Attribution & Trust / one-task page /
page access rules stand. Protocol, topology, group state and token format are unchanged. Hub
oracle target `100.85.163.159:44810` -> `100.85.163.159:38732`, group 3/3; 9VH/84T on 2.2.19 with
`<install>\data` preserved and `previous=2.2.18`; rollback **`2.2.18`** with
2.2.17/2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained. E2a is **internal trust only** (E2b public trust is OWNER/open;
SmartScreen may still warn). R-3 2.2.19 rerun: PASS (14/14 checks; target-authoritative merge of 84T local audit after partial 1.5 s /api/group/audit fanout: rows=19, r3=19, task_rows=19, target=19, probe=0, gaps=0; standard fanout audit.json kept FAIL); cleanup: 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 64 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0, total=0; page 200 and panel 2.2.19; receiver stopped and probe token revoked; no MCP target call after cleanup; live verify
LIVE_VERIFY PASS (hub 2.2.19 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false); D2 D2 both PASS (9VH 19.23 s / 62 product-browser calls; 84T 30.0 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors); device rollback 9VH and 84T PASS: official page rollback 2.2.19 -> 2.2.18 then roll-forward with the verified 2.2.19 Setup (9VH 45.9 s, 84T 81.3 s); data/ACL/keys preserved, E2a verified; 84T rollback POST transport timeout recovered (wait_version confirmed 2.2.18), see EVIDENCE; evidence in
`/home/zss/lf-evidence/2.2.19-release/`. Acceptance remains **accepted canary, PARTIAL / WAIVED** (signed
2026-12-20; `R-3` NOT RUN on 2026-12-20); the
[2026-12-29 v2.2.19 acceptance addendum](docs/design/2026-12-29-acceptance-addendum-v2.2.19.md)
records the 2.2.19 rerun and rollback facts without changing that verdict.

## Docs

- **[Quick start](docs/QUICKSTART.md)** — install, use alone or join a group, first call, first plugin.
- **[Product](docs/PRODUCT.md)** — what it is, the Task/Call model, the AI-operations page and the design rules.
- **[Hardening plan](docs/design/2026-12-27-hardening-plan.md)** — the 2026-12-27 hardening program (Phase 1 delivered in 2.2.15: break-glass, approval honesty, operator-only plugin mutations, F3 fix, rollback drill, docs split; Phase 2 delivered in 2.2.16; Phase 3 started in 2.2.17; 2.2.18 and 2.2.19 are page-fix patches).
- **[Acceptance addendum (2026-12-29, v2.2.19)](docs/design/2026-12-29-acceptance-addendum-v2.2.19.md)** — the 2.2.19 page-fix closeout: quiet task thread, browser-language default, clear test tasks + route, release-cleanup ended-test clearing, R-3 rerun and device rollback drill; it does not rewrite the 2026-12-20 operator sign-off.
- **[Acceptance addendum (2026-12-29, v2.2.18)](docs/design/2026-12-29-acceptance-addendum.md)** — the 2.2.18 page-fix closeout: the in-task 操作显示 live card, Chinese 本机工具 drawer, same-version rollback state, refreshed page markers, R-3 rerun and device rollback drill; it does not rewrite the 2026-12-20 operator sign-off.
- **[Acceptance addendum (2026-12-28)](docs/design/2026-12-28-acceptance-addendum.md)** — the 2.2.17 patch closeout: four fixes, Phase 3 start, R-3 rerun and device rollback drill; it does not rewrite the 2026-12-20 operator sign-off.
- **[Acceptance addendum (2026-12-27)](docs/design/2026-12-27-acceptance-addendum.md)** — the 2.2.15 closeout facts, the re-scoped `R-3`/B1 entry and the hub rollback drill; it does not rewrite the 2026-12-20 operator sign-off.
- **[Pilot kit](docs/PILOT.md)** — the 30-minute external-operator pilot (OWNER B4) and the metrics it feeds.
- **[Release tools](tools/release/README.md)** — reusable current-state renderer and evidence-retention helper.
- **[Final MCP/UI design](docs/design/2026-12-18-mcp-api.md)** — Task API, events/connections, lean tools, approvals, observation, pause/takeover/handover, page direction.
- **[Acceptance records](docs/design/2026-12-19-final-ui-mcp-acceptance.md)** — the historical 2.2.1 closeout checklist (PARTIAL / NOT RELEASABLE); the 2026-12-20 acceptance is **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN).
- **[History archive](docs/history/README.md)** — prior release records and prior-state blocks (2.2.18 and earlier) moved out of the living docs, including the 2.2.18, 2.2.17, 2.2.16, 2.2.15 and 2.2.14 release records; historical, not current instructions.
- **[Architecture](docs/ARCHITECTURE.md)** — the runtime's parts, the local page and the repository layout.
- **[Operations](docs/OPERATIONS.md)** — build, test, install, update, onboard, release.
- **[Release](docs/RELEASE.md)** — release truth: 2.2.19 current block, rollback assets, acceptance boundary and tooling/signing notes; prior release blocks (2.2.18 and earlier) in [docs/history](docs/history/README.md).
- **[All documentation](docs/README.md)** — every living document, and the records kept as written.
- **Public site:** <https://summrise.saisi.online>

## License

See [LICENSE](LICENSE).
