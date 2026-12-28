# Desktop AI workbench: read-only observation, live strip and honest failure states (2.2.14)

> **Superseded as the primary workbench surface (2026-12-28):** this read-only desktop
> workbench is retained only as 高级 → 旧版桌面视图（调试） and is opened explicitly. The main
> workbench is the task-thread record plus a `本机工具` drawer; see
> [2026-12-28-foolproof-pages.md](2026-12-28-foolproof-pages.md). The read-only and no-human-control
> rules below still describe the retained debug view.

> **Status: implemented in v2.2.14 (2026-12-26; canary release record in `docs/RELEASE.md`).** The desktop AI workbench is the operator's
> read-only observation surface for the Tasks an AI client runs on this machine. The operator
> observes, switches the view and opens local tools; the AI is automatic. The workbench renders no
> pause/resume, approve/reject, takeover/handback, end, cancel or retry control, and it does not
> drive the screen, mouse or keyboard (no CUA). The backend Task API, approval policy, pause,
> takeover/handover and end routes remain for API compatibility and rollback; they are not
> rendered by the workbench.
>
> **Design record (operator-approved):** `/mnt/build/lanes24/lf-evidence/2.2.14-mockup/v2/` —
> `DESIGN-SPEC.md` (729 lines), `MCP-AI-BRIEF.md` (405 lines), `REVIEW.md` (round 2: 10/10, zero
> P0/P1/P2), and the three 1600×896 boards `mockup-multitask-1600x896.png` (A),
> `mockup-single-1600x896.png` (B) and `mockup-states-1600x896.png` (C). The independent reviewer's
> round-1 findings (8/10) and their closure are recorded there. **Implementation evidence:**
> `/mnt/build/lanes24/lf-evidence/2.2.14-implementation/` (`CONTRACT.md`, `GATE-PLAN.md`, `gate/`), plus
> `/mnt/build/lanes24/lf-evidence/2.2.14-release/` and `docs/RELEASE.md` for the release record.
> This file is the in-repo record of what shipped, the decisions taken during implementation, and
> where the page deliberately differs from the mockups.

## What changed

- **One read-only desktop workbench replaces the AI-ops + draggable-window stage.** `LocalApp`
  renders `DDesktopWorkbench` for the AI 工作台 body (topbar + 68px rail + 320px operations sidebar
  + stage); the 本机 / 群组 / 接入与策略 inline pages keep `DWorkbench`'s page shell. The old
  AI-ops/stage/approval/end-dialog bodies were deleted from `DWorkbench.tsx`; no second workbench
  remains.
- **No operator controls in the workbench.** The topbar pause button, pending-approval chip, mode
  chip, Local/group chips and the whole approval/pause/takeover/handback/end/cancel interface are
  gone. `Esc` closes the topmost overlay; with no overlay it restores follow when the stage is
  fixed; it never pauses a task. Backend routes and the policy API stay (see "Decisions").
- **Topbar global status.** One `role="status"` chip states the connection truth and the workbench
  as a whole: `N 个任务运行中`, `AI 正在操作` (one non-failing task), `1 个任务运行中 · 最近运行失败`,
  `空闲 · 无任务运行中`, `实时连接中断 · 正在重连`, or the remote `只读观察 · …` form. It is derived
  from the `/events` feed, the task list and the connection state, never from a poll.
- **A (multi-task):** one main Run window plus a right-hand live strip of up to three other
  running tasks (state + timer, task name, current tool/action, one latest output line, `含失败`);
  `+N · 查看全部` opens the rest. The main task is chosen by follow and held stable (see
  "Follow, pin and fixed"). Clicking a live-strip card selects and pins that task.
- **B (single-task):** main Run window with command, run facts (start, first line, output bytes,
  parsed Playwright passed/total, exit code/duration), streaming tail, a current-action line, an
  execution film of the task's runs, and the Run/record footer. The plan stays in the sidebar;
  every fact appears once.
- **C (failure / disconnect / idle):** a failed run keeps its failure summary and fragment with
  `退出码 1`, while the task remains `运行中` with `含失败` (an ended task with failures reads
  `已中止 · 含 1 次失败`; there is no task-level `failed` state). Disconnect freezes timers, removes
  the green live dot, shows `实时连接中断 · 正在重连` with the last-update age and
  `最后已知 N 个任务运行中`, and reconnects automatically. Idle shows the recent tasks and the
  idle local Dock; a fresh load with no running task is idle, while a task that ends during the
  session keeps its final frame and marks itself ended.
- **Dock and local tools:** the task Dock is `运行` (current task Run) + `窗口总览`, plus
  `Browser`/`Terminal` only when the task has those windows. `本机工具` stays in the stagebar and
  opens the existing right-hand local-tools drawer (Terminal · Files · Runs · Screen). The idle
  Dock is 本机 Terminal / Files / Runs / Screen; Screen is read-only. Local tools are the
  operator's own interactive surfaces, outside the task stage.
- **Window frame:** neutral right-hand `— □ ×` controls, view-only; windows are no longer
  draggable/tiled. Close/minimize hides the view and the window can be reopened from the window
  tabs, the task Dock or `窗口总览`. The stagebar keeps window tabs, `跟随 AI` (`role="switch"`),
  `固定 · <task>` + `恢复跟随`, `本机工具` and the fullscreen view toggle.
- **Fonts/visual system:** Option D, white ground, ink as the one functional accent, orange only
  for brand/confirmation, neutral stage, 11px minimum; the new sheets compose the existing Option D
  palette.

## Data and backend additions (C1/C2)

- **C2 (local summary fields).** `GET /api/local/tasks` rows now carry additive, local-page-only
  `failures` (the task counter), `last_tool` (newest call card's tool, null when none) and
  `active_call` (`{tool, title, started_at_ms}` for the in-flight call, null otherwise), derived
  from the call-card ring in `http/tasks.rs`; no persisted state is added. `Task::summary_json`,
  `task.list`, MCP summaries and `/events` snapshots keep their existing shape.
- **C1 (live-strip tail), implemented as the bounded C1b-session-filtered variant.** The design
  recommended a new backend tail-summary stream (C1a) and listed client-side per-task observe
  streams as C1b with a warning about image frames and connection cost. This release implements
  C1b with bounds and session filtering: at most three additional `openObserve` streams (one per
  non-main running task, so at most four observation connections including the main task, below
  the existing eight-connection ceiling); each stream prefers the current call's session/run
  filter, skips browser-only work (so no image frames are pulled for the strip), and keeps only
  the last non-empty line (≤160 chars, ANSI stripped). Frames are latest-wins; there is no history,
  no polling and no new endpoint. A task with no observable text session shows `等待最新输出`
  rather than a fabricated line.
- **First-line latency and run facts.** Observation frames record the session's earliest
  `atMs` (`firstAtMs`, preserved through latest-wins updates); the Run window derives first-line
  time, observed tail bytes (a lower bound when truncated), parsed Playwright `passed/total`
  (null → `—` when the tail does not parse), exit code/duration from `runs.get`, and keeps a
  missing exit code as unconfirmed instead of guessing. Run history metadata is read on demand for
  the selected task's runs; Runs remains metadata-only, so the page says
  `最近 80 行 / 16 KiB；Runs 只保留运行元数据` and links to Runs with `在 Runs 中查看记录`.
- **No MCP/tool change.** No new tool, protocol change, group-state migration or dependency is
  introduced by the workbench. The MCP/AI recommendations (for example `runs.status` wait) remain
  in `MCP-AI-BRIEF.md` as next-version work.

## Decisions taken during implementation

- **Q1 (controls):** the workbench removes the human-control UI; the backend keeps pause, approval,
  takeover/handback, end and cancel, and the policy API keeps working for compatibility and
  rollback. The automated deployment default remains `ask_tools: []` with browser actions allowed.
  A policy that explicitly lists `ask_tools` can still park an approval at the API level, but the
  workbench does not present an approval card; operators should keep the automated default (the
  release runbook checks the policy on the deployed machines). This is the main behavioral change
  of 2.2.14 and is listed in the release notes.
- **Q2 (C1/C2):** C1b-session-filtered as above (a documented deviation from the C1a
  recommendation) plus C2. The design's "one line per task" upper bounds are preserved; the
  connection cost is bounded by the session filter and the three-stream cap.
- **Q3 (fixed state):** fixed/follow state uses the existing selected-task pin plus follow flag
  rather than a new `sessionStorage` key. A fixed task is restored only while it still exists;
  otherwise the page falls back to follow. A fresh load with no running task is idle; a task that
  ends while the page is open keeps its final frame. No backend state is written.
- **Q4 (follow):** follow picks a running task with an in-flight call first, then newest activity,
  then earliest start, and holds a busy/recent main task for 3s (`DESKTOP_FOLLOW_HYSTERESIS_MS`,
  `DESKTOP_FOLLOW_IDLE_MS`). A fixed stage is never moved by follow. Window switching never pins
  or unpins.
- **Q5 (`+N`):** the live strip shows the three most recent other running tasks; the rest are in
  `+N · 查看全部` (with the failure mark when a hidden task has failures).
- **Q7 (idle/ended):** as described above.
- **Q8 (stale data):** disconnect is the connection state; in-connection data staleness uses the
  observed last-frame age and the frozen timer in the stage caption/facts. A run with a live call
  and no recent event does not claim to be live.
- **Q11 (failure wording):** run-level failure with exit code; task remains running with `含失败`;
  ended `已中止 · 含 1 次失败`; topbar `1 个任务运行中 · 最近运行失败`; no backend task state change.
- **Remote:** a remote group machine renders the same read-only desktop shell with `只读观察`
  status and no local-tools writes; observation comes from the group stream and the page never
  offers local controls. Tails for remote non-main tasks are not fetched in 2.2.14 (the strip shows
  `等待最新输出`), which is the honest fallback.

## Files

- Page: `device/console-page/web/src/local/DDesktopWorkbench.tsx` (composition),
  `DDesktopOps.tsx` (A/B/C sidebar), `DDesktopStage.tsx` (stagebar, main Run/Browser/Terminal,
  live strip, film, Dock, 窗口总览, failure/disconnect/idle), `dDesktopModel.ts` (pure derivations
  and follow), `useTaskTails.ts` (bounded C1b), `dDesktopTypes.ts`, `dDesktopShell.css`,
  `dDesktopOps.css`, `dDesktopStage.css`; `LocalApp.tsx` (selection/follow/pin, tails, status,
  render choice), `DWorkbench.tsx` (chrome + inline-page shell only), `localAiModel.ts` (C2 fields
  and event sync), `observeState.ts` (`firstAtMs`).
- Backend: `device/device/src/http/tasks.rs`, `device/device/src/txns/task.rs` (C2 local summary).
- Tests/gates: `device/console-page/web/src/local/*` tests, `scripts/gate-local.mjs` (new
  AI/states/layout/remote/EN legs), `src/layoutContract.test.ts`/`src/design-ratchet.json` updates
  for the new Option D sheets and the replaced AI body.
- Docs: this record, `docs/PRODUCT.md` (AI 工作台 description, states, "what the product is not"),
  `docs/RELEASE.md`, `docs/README.md`, `docs/design/2026-12-17-local-first-status.md`,
  `docs/design/2026-12-21-navigation-redesign.md` (2.2.14 note), `docs/design/2026-12-18-mcp-api.md`
  (local summary fields and page amendment), `docs/ARCHITECTURE.md` (local-page amendment),
  `README.md` and `AGENTS.md` current-state lines, plus a landing refresh: `landing/public/index.html`,
  the Chinese dictionary, the real 2.2.14 gate capture as the hero, `landing/README.md` and the
  `check-brand-assets` hero exemption (the linked fingerprinted hero screenshot is content, not
  brand artwork, and is the only landing PNG exempt from the legacy-palette pixel scan).

## Verification

Recorded in `docs/RELEASE.md` and `/mnt/build/lanes24/lf-evidence/2.2.14-release/` (`EVIDENCE.md`,
logs): `npm run typecheck`; `TZ=UTC npm test`; `npm run build` and `./scripts/build-web.sh --check`;
the local-origin real-browser gate (`npm run gate:local`: local, ai, states, layout, access, remote,
en — all seven legs passed on the committed page); `cargo fmt --check`, workspace clippy
(`-D warnings`), the full 18-crate device suite (4209 passed / 0 failed; the `summrise-device` unit
suite 2403 passed / 0 failed, including the new local-summary C2 test), `cargo xwin check`,
`scripts/check.sh --fast` and the static gates; plus the published release, hub switch, 9VH/84T
rollout and live checks. Screenshots for A/B/C, failure, disconnect, idle, EN and the layout cases
are under `/mnt/build/lanes24/lf-evidence/2.2.14-implementation/gate/` and
`.../2.2.14-release/gate-full/`.

## Known limits and follow-ups

- **Deliberate differences from the mockups** (the boards are the visual reference; the page
  composes with real product data): A's `最近调用` lists the three most recent settled calls
  (the fixture yields `files.read`, `files.read`, `files.write`), not the mockup's hand-picked
  `list/read/write`; a browser-only live-strip task shows `等待最新输出` instead of a fabricated
  browser line (C1b skips image sessions); the Run title uses the task title
  (`运行 #5 — 修复 checkout 布局`) rather than the mockup's action label; failure history includes
  the failed current run (`历史运行 5 条`); `首行输出` is measured from the first observed frame,
  so a fixture that only sends a late frame shows that later latency (the gate fixture sends the
  first frame 0.4 s after start); and the sidebar omits the task timer in A/B (the Run header owns
  it) while failure/disconnect rows show it.
- C1a (backend per-task tail push) is not implemented; the client-side C1b is bounded, not free.
  A reconnect starts from fresh frames (no replay); the strip can briefly show `等待最新输出`.
- A policy with explicit `ask_tools` still parks for approval at the API level, but the workbench
  shows no approval card. Keep the automated default; a future management surface or an explicit
  policy migration is a separate decision.
- `runs.status` still has no wait parameter (Q13, MCP next version).
- The workbench's window frame is view-only: no dragging, tiling or per-window geometry persists.
- Remote non-main live-strip tails are not fetched; the honest fallback is shown.
- Optional P3 observations from the design review (e.g. the idle Dock container's toolbar role,
  wording around read-only Screen) can be picked up in follow-up polish without changing behavior.
- The design boards' exact 1600×896 pixels are the reference; the real page composes with the
  product's existing shell and data. Evidence PNGs capture that composition.
