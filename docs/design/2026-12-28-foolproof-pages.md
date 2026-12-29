# Foolproof pages (2026-12-28)

Status: **operator-directed 2026-12-28; shipped in v2.2.18 (2026-12-29
operator-feedback amendment in §5); the 2026-12-29 v2.2.19 pass is §6; the 2026-12-29
v2.2.20 task-list fix is §7 (no page-shape change).** This
record covers the second pass over the local page's first-level information: the workbench's
live view, onboarding, update/rollback, devices and groups, and the group-management panel. It
supersedes the `展开实时画面` / desktop-workbench entry in
[2026-12-28-one-task-one-thread.md](2026-12-28-one-task-one-thread.md) and the workbench copy in
[docs/PRODUCT.md](../PRODUCT.md). The 2.2.14 desktop workbench ([2026-12-26-desktop-workbench.md](2026-12-26-desktop-workbench.md))
is retained only as an explicit Advanced debug view. The AI-access interaction and the task,
token, MCP, group, approval and safety contracts are unchanged.

The before-state audit is `/home/zss/lf-evidence/page-audit-20261228/audit.md` (screenshots under
`before/`); after-state screenshots are in `/home/zss/lf-evidence/foolproof-pages-20261228/gate-local/`.

## Problem

The 2026-12-28 audit found that the page still asked the operator to learn internal mechanisms
before they could act:

- **Two workbenches.** The task thread already showed plan, calls, output and screenshots; a
  second `展开实时画面` overlay mounted the 2.2.14 Run/Browser/Terminal desktop, which added no
  decision information and could not pause, approve or end anything. A `复制任务 ID` footer and
  `只读工作台` copy served developer needs, not the operator.
- **First-run jargon.** Onboarding led with console address, shared admin confirmation,
  Terminal/Files/Runs, recovery-anchor public keys and `Stop/Resume AI Work`.
- **Update emptiness.** Without a retained previous version the rollback card showed a large
  `无`, a duplicate `无法恢复`, a disabled button and the install path; the same `检查更新`
  appeared again in Advanced → App & updates, while restart existed only there.
- **Technical facts on the first level.** The device card showed machine ID, page URL and data
  directory; the group overview showed an anchor fingerprint card and a full group-information
  block; the group-management panel showed 14 same-weight buttons, group/token/anchor/MCP fields
  and raw proposal enums (`admin_add`, `pending_signatures`) with UTC times.
- **Stale wording.** `接入与邀请` / `接入与策略` remained in copy; `scripts/operator-stop` leaked
  into first-level stop instructions even though the tray is the operator path.

## Decisions

### 1. One workbench and a plain local-tools entry

- The AI 工作台 body is the task list and the selected task's read-only record. The empty state's
  primary action is `连接 AI`; a secondary `本机工具` opens this machine's Terminal/Files/Runs/Screen
  in the existing right-side drawer. The live view and copy-task-ID controls are removed from
  both the empty state and the task footer.
- The `本机工具` drawer mounts at the page root, so it works with or without a task, does not
  change the address, and closes with Esc without touching task state.
- The 2.2.14 desktop workbench is not deleted. It lives under
  `设置 → 高级 → 旧版桌面视图（调试）` behind `打开旧版视图`, labelled as a troubleshooting view and
  opened only by explicit click. Its `[data-lf-overlay]` hooks, read-only shape and absence of
  pause/approval/takeover/end controls are unchanged.
- Task-detail copy names only the desktop tray for stop/resume (`Stop AI Work` / `Resume AI Work`);
  the script break-glass path remains in the advanced/help material. The raw
  `approval_unavailable` code and the `不假装还在跑` / `最后一帧` prose are replaced by plain
  sentences.

### 2. Onboarding and create-group guidance

- Onboarding opens with `仅使用本机（推荐）`; group options are secondary and explain their
  prerequisites in one sentence. The footer gives the local-only exit and the tray stop.
- Creating a group keeps the offline recovery-anchor boundary: generate the key pair on this
  machine with `summrise-device hostless-genesis anchor-keygen`, keep the private key in the
  offline directory, and enter only the 64-character public key. The page now explains this in
  plain prose, runs the command in a separate block with a `复制命令` button, and states the
  local-only alternative. No key is generated or downloaded in the page (the audit's option A).

### 3. Update, restart and rollback in one place

- The settings tab is `更新` (`Update`). It owns the current version, the update check, the restart
  action (`POST` via the existing `host.restart` tool door with an explicit confirmation step),
  and restoring the previous version.
- When no previous version exists, the rollback section is one compact card with the honest
  reason and a `不可恢复` tag: no empty previous row, no disabled button, no install path.
- Advanced keeps only a `版本` card (current app version, page snapshot and a pointer to
  `设置 → 更新`). The duplicate update check, update status, error/notice copy and restart
  controls were removed from Advanced; its top `更新` stat card remains a read-only summary.

### 4. Devices, groups and the management panel

- `设置 → 设备与群组` first level: the device card keeps machine name, app version and group;
  machine ID, page URL and data directory fold under `技术信息（机器 ID、页面地址、数据目录）`.
  Group overview shows two stats (在线机器, 我的角色); group name/ID/status/members/recovery anchor
  fold under `查看群组详情` while out-of-sync and recovery-needed alerts stay visible. Pending
  changes keep the numeric count tag and a one-line empty state.
- Group-management panel first level: group name, this machine's role, admin/member counts and
  the member list. `技术信息` folds group ID, sync, token epoch, anchor and status with the MCP
  endpoints. Primary actions are `邀请机器`, `待处理变更`, `恢复`; promotion, removal, rename,
  sync, admin pairing and leaving fold under `更多管理操作` (members see the read-only gate and
  their own actions).
- Pending proposals render human titles and states (`admin_add` → 将 X 提升为管理员,
  `pending_signatures` → 等待共同签署) instead of raw enums. Group moments render in the
  operator's local time (`YYYY-MM-DD HH:mm`) instead of a UTC suffix.
- Group and remote copy uses the shared vocabulary: `N 台电脑在同一个群组里`, `只读查看`, and the
  desktop tray as the stop/resume path; `scripts/operator-stop` no longer appears on these pages.
- Advanced labels that duplicated the new settings names were fixed (`接入与邀请 →` →
  `AI 接入 →`, `查看接入与策略` → `查看 AI 接入`).
- The local tools terminal's unreadable-sessions alert no longer tells the operator to sign in;
  the local page has no sign-in. It says to retry or reload the page.

### 5. Operator feedback (2026-12-29): live display inside the task, no English in the drawer

- Removing the live view went one step too far: the operator needs to see what the AI is doing
  at a glance while reading the task. The `操作显示` card is back as part of the running task
  thread (after banners, before the plan), not as a separate entry or overlay: one action line
  (`AI 正在：<call title>`), the plan step (`第 N 步 / 共 M 步 · <step>`), an honest state badge
  (`实时` / `已暂停` / `已断开` / `正在重连` / `正在连接` / `暂不可用` / `已结束` / `等待中`), the
  real observe frame (browser picture or last 10 lines of terminal/run output), a short
  read-only + tray note, and one `放大` button. A failed step keeps the task running and says
  `最近一步失败`, keeping the failed output visible.
- The card follows the running call's window/tool when that kind has a frame, otherwise the
  newest real frame; it never invents a frame or step. Paused and disconnected keep the last
  frame and say so; no frame shows an honest placeholder. No pause/approval/takeover/end control
  is added.
- `放大` opens a read-only dialog labelled by `操作显示` + the task title. When the task has
  several kinds of frames, tabs switch between `画面` / `终端` / `命令`; a single-kind task gets
  no tab row. Esc closes it, returns focus to `放大`, and a backdrop click also closes it. The
  390 px view has no clipped or overflowing content.
- The old 2.2.14 desktop workbench still lives only under 高级 → 旧版桌面视图（调试）; its 390 px
  overflow (facts row and command row) is fixed and covered by the layout gate.
- The `本机工具` drawer follows the page locale: tabs read `终端` / `文件` / `运行` / `屏幕`, and
  the legacy Terminal/Files/Runs/Screen pages show Chinese chrome (buttons, empty states, errors)
  while tool names, paths, commands and session/run IDs stay as-is; default English stays
  byte-identical. The legacy test suite still pins Chinese globally; the English-asserting
  component tests pin `en` themselves. The terminal workspace's buttons keep their control
  padding inside the drawer.
- Activity rows no longer show raw refusal or error codes: known refusals map to plain Chinese
  (`没有确认`, `当前权限不允许`, `连接凭证已失效`, …), an unknown code leaves the row at `已拒绝` /
  `失败`, and unknown error kinds are not surfaced. The raw code remains in the audit source, not
  in the visible sentence.
- When the update API reports the version just restored as `previous`, the rollback section says
  `当前已经是记录中的上一版，暂时没有其他版本可恢复。` with an `已是上一版` tag and no restore
  button, instead of offering to "restore" the version already running.
- Group member rows name the machine without the `机器 ID …` subline (full ID in the row title
  and details); the group-info tag reads `令牌世代 N`; pending proposals are summarised as
  `有 N 项变更需要其他管理员确认` with a `查看这些变更` action.

### 6. Operator feedback (2026-12-29, v2.2.19): quiet task thread, browser language, clear test tasks

- **First-visit language follows the browser.** When no manual choice is stored
  (`summrise.locale`), a browser whose preferred language starts with `zh` opens the page in
  中文; any other browser keeps English. A manual `中/EN` switch still persists and wins on
  reload. (The 2.2.18 page shipped English-first regardless of the browser.)
- **The task thread stops repeating read-only/completed copy.** The eyebrow is `AI 任务` /
  `历史任务` (`AI task` / `Past task`) without the `· 只读` suffix; the footer `只读记录` note is
  removed; the single read-only explanation stays (a remote machine keeps its stronger remote
  note); the tasks-column footer says only `点一条任务回看记录。` / `Pick a task to review its
  record.`
- **Bookkeeping calls leave the activity list.** `task.begin`, `task.update`, `task.status`,
  `task.end` and `task.list` no longer render as activity rows (their observation frames stay
  matched so no duplicate frame-only row appears). A `runs.exec` row shows its command once in
  the title (`Run <command>`) and no longer repeats `command=…` as a second arg line. Other
  calls keep their args and output.
- **The other-running indicator names and opens the running task.** It is a button that selects
  another running task. When exactly one task is running and it is not the selected one, the
  topbar says `1 个任务运行中` / `1 task running` instead of `AI 正在操作` / `AI is working`;
  when the selected task is the running one, the wording stays `AI 正在操作` / `AI is working`.
- **The thread uses the width.** `.dh-thread` max-width moves from 900 px to 1080 px so a
  1878 px window no longer leaves large empty margins; narrow layouts keep their existing
  breakpoints and no horizontal scroll.
- **Clear test tasks.** The Tasks column offers `清除测试任务 (N)` / `Clear test tasks (N)` when
  `N` ended release/acceptance test records exist (local machine only). It calls
  `POST /api/local/operator/tasks/clear-tests {}`, removes the returned ids from the list (a
  surviving selection stays selected), and shows a failure inline. It never clears running tasks
  or real records; it is not a confirmation dialog.
- **`release-cleanup` clears ended probes too.** After ending its matching running probes,
  `summrise-ops release-cleanup` calls the same route, matches `R-3 … probe` titles and the
  `Summrise Release Probe…` client as well as `Release…` titles, records `cleared_tests` in its
  result document, and does not report `ok` when the clear fails. Ended test records are removed
  from the page's retained task list; their audit rows and transaction records remain.
- **Unchanged:** no pause/approval/takeover/end control is added; `approval_ui=0` and the
  read-only page rules stand; protocol, topology, group state and token format are unchanged.

## 7. Task-list ghost fix (2026-12-29, v2.2.20)

`v2.2.20` is a page/event-stream fix with **no page-shape or marker change**. The local
`/events` stream opens with a bounded replay of the newest 64 journal rows; those rows are
history for the activity rail, but the page's AI reducer used to rebuild tasks from their
`task.started`/`task.ended` payloads. Because `GET /api/local/tasks` only merged into state, a
test task that `clear-tests` (or a restart) had removed could come back as a ghost row; clicking
it hit `404 task_unknown` and 2.2.19's 404 handling dropped just that row. The fix:

- Rust marks opening-tail rows `replay: true` on the `device` frame wrapper (live rows carry no
  flag); `localFeed.ts` ignores replayed rows for AI task/call state while the activity rail still
  draws them as history.
- The page applies the live `operator.tasks_cleared` journal event by removing its `task_ids`.
- `listTasks` reads `GET /api/local/tasks?limit=64`; `aiReconcileTaskList` reconciles each
  authoritative read: rows absent from the list are dropped unless a live event added them after
  the read began or they are the selected task, and newer event rows win over older read rows.
- The page-marker table keeps the same 44 keys / 41 required (only the version field moves to
  2.2.20); no visible page layout changed.

Evidence: `/home/zss/lf-evidence/2.2.20-release/` and the 2026-12-29 v2.2.20 acceptance
addendum.

## Unchanged

- No login, operator token, cookie, public origin or `fleet` route is introduced.
- The local page still declares `approval_ui=0`; there is still no pause, approval, takeover,
  handback or end control on the workbench or group pages. Break-glass remains the desktop tray
  (and the script in advanced material).
- The offline recovery-key boundary, group fencing, direct peer MCP, token semantics and the
  rollback handoff protocol are unchanged.
- The retained legacy components (`DWorkbench`, `DDesktopOps`, `DDesktopStage`, `DAccess`,
  `DFleet`, `LocalGroup*`) stay in the tree and are not mounted as primary destinations.

## Residual

- The legacy components remain until the retirement record's gates are met; only the workbench's
  debug overlay still mounts the 2.2.14 desktop pieces.
- Advanced still shows the raw token list and local token file/command for technical operators
  (with a link to AI 接入). The primary connect/disconnect path is AI 接入; consolidating the raw
  token list is a follow-up.
- Group member rows name the machine only; the full machine ID is in the row title and group
  details, and the group-info tag reads `令牌世代 N`.
- Restart is offered for this machine's Update page only; a remote machine's settings stay
  read-only.
- Narrow (390 px) checks cover the existing layout gate; no new phone-specific workflow was
  added.

## Verification

Local page (`device/console-page/web`), with the built `dist/index.html`:

- `npm run typecheck` — pass.
- `TZ=UTC npm test` — 215 files, 4965 passed, 2 expected fail (2026-12-28 baseline was 213
  files / 4939 passed). New/updated coverage: `dLiveModel.test.ts` and `DLiveDisplay.test.tsx`
  (frame selection, step fallback, placeholder, expand/tabs/Esc/focus/backdrop, no controls),
  the gate's live-display assertions, drawer Chinese-locale cases in the legacy suites,
  group/activity mapping and same-version rollback.
- `npm run build` — pass (`dist/index.html` 11,256.13 kB, gzip 7,371.87 kB).
- `npm run gate:local -- --evidence /home/zss/lf-evidence/foolproof-pages-20261228/gate-local` —
  8/8 legs pass (`local, home, states, layout, access, update, devices, en`). New gate coverage:
  task-attached `操作显示` card on a running task (`home-running.png`), paused/disconnected
  (`home-paused.png`, `home-reconnecting.png`), browser card and single-kind expand
  (`live-card-browser.png`, `live-expanded-browser.png`), three-tab expand
  (`live-expanded.png`) and 390 expand (`live-expanded-390.png`), failure card and honest tail
  (`home-failure.png`), Chinese `本机工具` drawer with button fit and no overflow
  (`home-local-tools.png`), same-version rollback state (`settings-update-switched.png`),
  onboarding/create-group (`onboarding.png`, `onboarding-create-group.png`), legacy overlay from
  Advanced (`settings-advanced-legacy.png`), update tab (`settings-update.png`,
  `settings-update-no-previous.png`), folded device/group details
  (`settings-devices-overview.png`, `settings-devices-overview-details.png`), machines/activity
  (`settings-devices-machines.png`, `settings-devices-activity.png`) and the group panel
  (`group-panel.png`, `group-panel-details.png`). `noClippedBoxes` and
  `noOverflowingContent` now run on the home at 1600/980/760/390, the legacy overlay at
  1600/980/760/390, the live panel at 390, and the terminal drawer.
- **Real-device check:** rebuilt `summrise-device` from this tree and drove a temporary instance
  on a fresh data directory (`--port 18080`); see `/home/zss/lf-evidence/foolproof-pages-20261228/EVIDENCE.md`
  for the 2026-12-29 pass (new page + Chinese drawer); the 2026-12-29 v2.2.19 pass is §6; the
  2026-12-29 v2.2.20 task-list fix is §7. The
  2.2.18 release embedded the §5 build; the 2.2.19 release embeds the §6 build and the live
  canary page serves it.
- `scripts/build-web.sh --check` — passed at commit time over the committed page bundle.
- `cargo test -p summrise-ops release_cleanup` — 5 passed (the cleanup probe rule is now
  version-agnostic); `cargo fmt --all --check`, `git diff --check`, and the static gates
  (`node scripts/doc-gate-map.mjs`, `node scripts/check-hostless-copy.mjs`,
  `node scripts/check-no-console.mjs`, `node scripts/check-brand-assets.mjs`,
  `python3 scripts/check-monolith-ratchet.py`, `python3 scripts/test-release-role-contract.py`)
  — see the commit evidence in the handoff.
