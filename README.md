<h1 align="center">Summrise</h1>

<p align="center">
  <img src="device/console-page/web/src/logo.svg" width="88" height="88" alt="Summrise"><br>
  <strong>The local-first AI workspace for your real Windows machines.</strong><br>
  An AI client reaches one machine or a private group of your own machines over MCP; work runs on the real machine and leaves a record on this machine's local page.
</p>

<p align="center"><a href="https://github.com/SilasVale/summrise/releases"><img src="https://img.shields.io/github/v/release/SilasVale/summrise?include_prereleases&label=release&color=6f6a60" alt="Release"></a> <a href="https://github.com/SilasVale/summrise/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/SilasVale/summrise/ci.yml?branch=main&label=ci" alt="CI"></a> <a href="https://summrise.saisi.online"><img src="https://img.shields.io/badge/site-summrise.saisi.online-e8590c" alt="Site"></a></p>

An AI client can already talk. Summrise is what lets it **work**: a real Windows machine
behind one MCP door, a local page whose read-only task thread shows what the AI is doing on
this machine, and a complete record on the loopback page. Routine operations run without
per-call approval; you watch the run and use the local tools yourself — the AI workbench
renders no pause, approval, takeover or end controls.

- **Hands, not a lookalike.** A terminal, files, Chrome, the screen and runs on the machine the
  work belongs to — not a hosted sandbox. Groups are hostless: every member holds the same
  signed group state and no machine is a host.
- **One door, one Task language.** A Task API (`task.begin` → calls → `task.end`) with lean AI
  profiles (49 core tools by default), plugin tools behind the same endpoint, and a record of
  every call. The local door is `http://127.0.0.1:<port>/mcp`; a group's `/mcp/all` takes a fleet
  token and an explicit machine list.
- **Automated by default; the token is the boundary.** Routine `terminal.*`, `files.*`, `runs.*`
  and `browser.*` calls execute automatically under the token's scope — no per-call confirmation
  and no operator presence. Token scope and destructive consent remain the standing
  authorization gate; the product default keeps `ask_tools` empty and browser actions allowed,
  and every call is recorded and shown live on the read-only task thread. The backend Task API
  (pause, approval, takeover/handback, end) remains for compatibility and rollback; the page
  renders none of those controls, and the AI cannot change policy.
- **A read-only operation desktop.** The local page has a **工作台** / **操作档案** / **设置** rail: 设置 holds
  **AI 接入**, **更新**, **设备与群组** and **高级**. Running work shows a read-only **操作显示**
  card with the newest real frame and one **放大** dialog, and this machine's **本机工具**
  drawer (终端 / 文件 / 运行 / 屏幕). **操作档案** is this machine's dashboard for the structured
  procedures the AI records and the repro loops that replay them: no review or approval queue and
  no manual write form — the AI is the author, and the page only views, copies as Markdown and
  maintains records (delete to the recycle bin, restore, permanent delete) with one Stop control
  for a running loop. The task thread shows a task's related records as chips and a quiet auto-save
  note when none are linked yet; the AI saves records through MCP, not the page. The 2.2.14
  desktop workbench is only under **高级 → 旧版桌面视图（调试）**. First-visit language follows the browser and a manual
  中/EN switch persists.
  The page has no pause, approve/reject, takeover/handback, end, cancel or retry control, and
  nothing drives the screen, mouse or keyboard.
- **Local tools stay yours.** Terminal, Files, Runs and read-only Screen are operator-driven
  local tools outside the AI workbench; group pages observe remote Tasks read-only. There is no
  screen, mouse or keyboard automation (no CUA).
- **Large folders work.** `files.list` pages with `offset` (up to 1000 entries per page), and
  the Files tab follows `next_offset` up to 5000 displayed entries before naming the total and
  pointing to the terminal or a subfolder. A typed device refusal says so; only a transport
  failure suggests checking whether the machine is online.
- **Procedure memory, no review queue.** The AI automatically saves a non-trivial or repeatable
  procedure as an operation record before `task.end` (the MCP contract says so in its
  instructions, guides and tool descriptions), and can replay a record's repro actions as a
  background loop on this machine. Both stay device-local and are never synced to a group or
  queued for approval; the page's running-loop card has one control, **停止**. A task's thread
  shows its related records as chips and a quiet auto-save note; the page never writes record
  content. Designed page renders (English locale, synthetic data, not real-device captures):
  [Records](docs/assets/operation-records-page.png) and
  [Workbench](docs/assets/operation-records-workbench.png).
- **It maintains itself.** The launcher verifies, repairs and swaps the app only against a
  signed release document, so a bad network or a bad build is a recoverable state.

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

**Watch, don't drive**<br>
The task thread, the read-only `操作显示` card, the `本机工具` drawer, update/restore in 设置 and one-button connect in 设置 → AI 接入. The operator observes and switches views; local Terminal, Files, Runs and read-only Screen tools stay operator-driven.

</td>
<td width="50%" valign="top">

**Reach your own machines**<br>
The device dials only the machines in its own group over your private network; no public listener. The page is this machine's own at `127.0.0.1`; 工作台, the settings tabs and the read-only task thread keep working when peers are unreachable or the group is out of sync.

</td>
</tr>
</table>

## Quickstart

```bat
:: 1. install (Windows 10/11; the current published installer is on the releases page)
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall
:: 2. open Summrise on this machine's local page; use it alone, or create/join a group
:: 3. 设置 → AI 接入: 连接 AI (this machine, long-lived, operating) or the manual endpoint
::    http://127.0.0.1:<port>/mcp with its install token; task.begin -> calls -> task.end.
::    A group's /mcp/all takes a fleet token and an explicit machine list.
```

See [docs/QUICKSTART.md](docs/QUICKSTART.md) for the step-by-step path and
[docs/CONNECT-MCP.md](docs/CONNECT-MCP.md) for the full client contract.

**Where it stands (2026-12-31).** **v2.2.24 is the published canary** (`v2.2.24`, source
`main` `20893882`, release `505128897`): operation records are AI-only — the page has no
save/new/edit control, the AI saves through `records.save` (auto-links the running task, no
`task_id` input) or `task.end({record})`, and the MCP contract asks for that save automatically
before `task.end`; the workbench shows related-record chips or a quiet auto-save note. Page
work-transaction coverage is 35 tools (37 → 35); page markers are 53 keys / 50 required (2.2.23
rollback 56/53). The AI surface stays 49 core + 19 full = 68 advertised + 8 operator-only/internal
(76 registry); no new AI tool and no protocol, mesh-topology, group-state or token-format change;
records and loops remain device-local. Hub (vm2), 9VH and 84T are on 2.2.24, group `Local` 3/3,
rollback target `2.2.23`. The release checks (rollout, Files live 248 / 1,172, the auto-record DSH
proof, D2 browser check, live verify, real-machine records/loops probe, device rollback drills,
R-3 rerun with attempt 2 complete and 15/15 checks, and cleanup) passed and are recorded in
`/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`. Known limits: the workbench may keep a cached
count/chip after a records-page delete/purge until selection change, Retry or reload; on 84T the
Setup restart interrupted a real non-probe operator task (not cleared by cleanup). E2a is
**internal trust only** (E2b public trust is OWNER/open; SmartScreen may still warn). Acceptance
remains the signed 2026-12-20 record: **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN on
2026-12-20; later reruns do not convert that row).

## Docs

The living documentation set is small and current. The **single design document** — requirements,
core entities, API design, high-level architecture diagrams, deep dives and capacity — is
**[docs/MASTER-DESIGN.md](docs/MASTER-DESIGN.md)**.

- **[Quick start](docs/QUICKSTART.md)** — install, use alone or join a group, connect a client, first Task, first plugin.
- **[Master design](docs/MASTER-DESIGN.md)** — the one design entry: Hello Interview six phases, C4-style context/container and task-sequence diagrams, deep dives, capacity and evidence map.
- **[Product](docs/PRODUCT.md)** — what it is, the Task/Call model, the one local page and the design rules.
- **[Architecture](docs/ARCHITECTURE.md)** — the runtime's parts, the local page, the group, the doors and the repository layout.
- **[Connect MCP](docs/CONNECT-MCP.md)** — `/mcp`, `/mcp/all`, Task API, tool profiles, caps, errors and a quick check.
- **[Operations](docs/OPERATIONS.md)** — build, test, install, update, rollback and release.
- **[Release](docs/RELEASE.md)** — current release truth, rollback assets, acceptance boundary and signing/tooling.
- **[Protocol reference](docs/PROTOCOL-REFERENCE.md)** — versioned wire shapes.
- **[Plugins](docs/PLUGINS.md)** — writing, installing and debugging a plugin.
- **[All documentation](docs/README.md)** — the 12-file index, and where removed design/history records live (git history and external evidence).

Repository work follows [AGENTS.md](AGENTS.md). Historical design and release records from
earlier versions are not in the working tree — read them in git history; the 2026-12-20
acceptance report and release evidence stay under `/mnt/build/...` and `/home/zss/lf-evidence/...`.

- **Public site:** <https://summrise.saisi.online>

## License

See [LICENSE](LICENSE).
