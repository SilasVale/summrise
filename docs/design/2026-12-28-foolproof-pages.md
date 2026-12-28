# Foolproof pages (2026-12-28)

Status: **operator-directed 2026-12-28; implemented on `main` (unreleased after v2.2.17).** This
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
- Group member rows on the overview still show a short machine ID; the full ID is in the group
  details. The group-info tag still shows `epoch N`.
- Restart is offered for this machine's Update page only; a remote machine's settings stay
  read-only.
- Narrow (390 px) checks cover the existing layout gate; no new phone-specific workflow was
  added.

## Verification

Local page (`device/console-page/web`), with the built `dist/index.html`:

- `npm run typecheck` — pass.
- `npm test` — 213 files, 4939 passed, 2 expected fail (baseline was 213 files / 4939 passed /
  2 expected fail). Update-tab tests cover the compact no-previous state and the restart
  confirm/failure paths; workbench tests open the legacy view through Advanced; group tests pin
  the folded details and proposal labels.
- `npm run build` — pass.
- `npm run gate:local -- --evidence /home/zss/lf-evidence/foolproof-pages-20261228/gate-local` —
  8/8 legs pass (`local, home, states, layout, access, update, devices, en`). New gate coverage:
  onboarding recommendation and create-group guidance (`onboarding.png`,
  `onboarding-create-group.png`), task thread with `本机工具` drawer and Esc close
  (`home-local-tools.png`), legacy overlay from Advanced (`settings-advanced-legacy.png`), update
  tab with restart and compact no-previous (`settings-update.png`,
  `settings-update-no-previous.png`), folded device/group details
  (`settings-devices-overview.png`, `settings-devices-overview-details.png`), machines/activity
  (`settings-devices-machines.png`, `settings-devices-activity.png`), and the group panel before
  and after unfolding (`group-panel.png`, `group-panel-details.png`).
- **Real-device check (2026-12-29):** rebuilt `summrise-device` from this tree and ran a temporary
  instance on a fresh data directory (`--port 18080`); drove it in Chromium: onboarding, create-group
  guidance, use-alone home, `本机工具` drawer, 更新 (compact no-previous state), 高级 (legacy entry,
  no duplicate check/restart), the legacy debug overlay and the devices card all rendered as
  specified. Screenshots: `/home/zss/lf-evidence/foolproof-pages-20261228/live-device/`. The running
  v2.2.17 vm2 page (`127.0.0.1:7737`) still serves the old UI until a release embeds this build
  (`live-vm2-current.png`). The temporary instance was stopped and removed.
- `scripts/build-web.sh --check` — run at commit time over the committed page bundle.
- `cargo fmt --all --check`, `git diff --check`, and the static docs gates
  (`node scripts/doc-gate-map.mjs`, `node scripts/check-hostless-copy.mjs`,
  `node scripts/check-no-console.mjs`, `node scripts/check-brand-assets.mjs`,
  `python3 scripts/check-monolith-ratchet.py`) — see the commit evidence in the handoff.
