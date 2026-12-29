# External pilot kit (B2)

> **2026-12-29 update — v2.2.20 is the current canary.** Task-list ghost-fix patch on 2.2.19:
> the `/events` opening tail is marked as replay and ignored by the page's AI task state, the
> live `operator.tasks_cleared` event is applied, and authoritative task-list reads reconcile the
> list, so cleared test tasks no longer return as ghost rows; protocol, topology, group state,
> data layout, token format and page layout are unchanged. The 2.2.19 page-fix pass (quiet task
> thread, browser-following language, `清除测试任务 (N)`, release-cleanup ended-test clearing) and
> the 2.2.18/2.2.17/2.2.16 rules stand. E2a is **internal trust only** (E2b public trust
> OWNER/open; SmartScreen may still warn without the root); rollback target `2.2.19`; R-3 2.2.20
> rerun PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=24, r3=21, task_rows=20, target=20, probe=0, gaps=0) (the signed 2026-12-20 R-3 row stays NOT RUN). See [RELEASE.md](RELEASE.md), the
> 2026-12-29 v2.2.20 addendum and `/home/zss/lf-evidence/2.2.20-release/`.

**Status:** prepared for the OWNER item **B4 (external pilot and operator sign-off)** and refreshed
for the **v2.2.20** task-list ghost-fix patch release (on 2.2.19) ([iteration plan](design/2026-12-28-phase2-iteration-plan.md)).
**The external pilot has not been run**: it needs a non-owner operator and a spare machine, which
cannot be self-supplied. This kit is the runbook and the record format for that run; it changes
no acceptance verdict.

- Acceptance addenda (what 2.2.14/2.2.15 prove; the 2.2.16–2.2.20 closeout facts, R-3 reruns and
  rollback drills):
  [design/2026-12-29-acceptance-addendum-v2.2.20.md](design/2026-12-29-acceptance-addendum-v2.2.20.md),
  [design/2026-12-29-acceptance-addendum-v2.2.19.md](design/2026-12-29-acceptance-addendum-v2.2.19.md),
  [design/2026-12-29-acceptance-addendum.md](design/2026-12-29-acceptance-addendum.md),
  [design/2026-12-28-acceptance-addendum.md](design/2026-12-28-acceptance-addendum.md),
  [design/2026-12-27-v2.2.16-acceptance-addendum.md](design/2026-12-27-v2.2.16-acceptance-addendum.md),
  [design/2026-12-27-acceptance-addendum.md](design/2026-12-27-acceptance-addendum.md)
- 2.2.16–2.2.20 design records: [foolproof pages](design/2026-12-28-foolproof-pages.md) (§6 is the 2.2.19 pass; §7 is the 2.2.20 task-list fix),
  [one-button AI access](design/2026-12-28-ai-access-connect.md),
  [one task, one thread + AI hard contract](design/2026-12-28-one-task-one-thread.md),
  [isolation/trust + group transport](design/2026-12-28-isolation-and-trust.md),
  [legacy retirement](design/2026-12-28-legacy-retirement.md)
- Signed 2026-12-20 record: `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`
- 2026-12-19 checklist: [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md)
- Product docs: [CONNECT-MCP.md](CONNECT-MCP.md), [QUICKSTART.md](QUICKSTART.md),
  [OPERATIONS.md](OPERATIONS.md), [RELEASE.md](RELEASE.md)
- Evidence reader / report filler: [`scripts/pilot-report`](../scripts/pilot-report) (tests:
  [`scripts/test-pilot-report.py`](../scripts/test-pilot-report.py))

## What this pilot is — and what it is not

The pilot is a **30-minute, hands-on run** of the `v2.2.20` canary on a machine the
operator controls, recorded so the OWNER can decide whether the canary is more than a personal
preview. Its purpose is to produce the first evidence from a non-owner operator and an independent machine.

It is **not**:

- the `R-1`..`R-6` acceptance round — only the operator signs the acceptance, and this pilot does not
  change the 2026-12-20 verdict or any row;
- a substitute for the Lead's **B1 / R-3** run on the deployed machines (a real DSH client against
  the hub/device, recorded under `R-3-20261227/`); a pilot run is one operator's own client on
  their own machine, not an R-3 transcript; the v2.2.20 release includes a separate R-3 rerun;
- visual/a11y sign-off (`R-1`/`R-6`), a 16-member/scale or soak test (`R-5`), a production
  rollback drill, or a security review.

**Current acceptance and waivers (state at preparation).** The 2026-12-20 operator sign-off stands:
**accepted as canary, PARTIAL / WAIVED** — `R-3` NOT RUN on 2026-12-20; `R-1` visual/serial
waived; `R-5` scale/cold/load waived; `R-2` S5.2 pilot waived; the topology and lossy-rollback
residuals are accepted. In 2.2.20 the page is the one-task/settings surface: the quiet task thread
carries a read-only `操作显示` card (honest live/paused badge, newest real frame, one `放大` dialog)
and the `本机工具` drawer, with no `· 只读` suffix or `只读记录` footer, no bookkeeping activity
rows and no repeated `runs.exec` args; first-visit language follows the browser (`zh` → 中文, else
English; a manual 中/EN is stored), and Tasks offers `清除测试任务 (N)` only for ended
release/acceptance test records. It renders no approval card, pause/resume, takeover/handback,
end, cancel or retry control and no screen/mouse/keyboard input (the 2.2.14 desktop workbench is
only a debug view under 设置 → 高级).
The old `R-3` control wording is **re-scoped** in the addendum. Break-glass lives **outside** the
page (desktop tray/application menu, or `scripts/operator-stop`); the drill below uses that
operator path. **E2a** is internal-trust signing only; **E2b** public-trust Authenticode is still
an OWNER item, so SmartScreen may warn on the internal-signed installer — record the warning, do
not treat it as a release failure. The signed 2026-12-20 verdict is not rewritten by v2.2.20.

## Prerequisites

### The operator

- An **external operator** (not the product owner) who can follow this script and take a few
  screenshots; able to run a command prompt as administrator and fill five small JSON files.
- 30–45 minutes for the script, plus about 10 minutes for feedback and upload.
- Not expected to debug: a step that stalls is a stop condition, not homework.

### The machine (OWNER supplies; spare or dedicated strongly preferred)

- Windows 10/11 x64, administrator rights, ~1 GB free disk.
- A **dedicated or rehearsal machine**, or one whose `<install>\data` is backed up. The pilot runs
  real tools, reads real files and opens browser pages **on the device's own browser profile**.
  The AI browser enforces a fresh per-launch browser profile (A4; since 2.2.16), but that is not a multi-tenant boundary
  between OS users and does not limit network egress; do not use a daily driver with personal
  browser logins or irreplaceable data.
- Optional: a second Windows machine on the same private network (LAN, VPN, Tailscale or ZeroTier)
  for the create/join group steps. With one machine, record the group as `standalone` — an honest
  "not covered", not a failure.

### The release

- Install from the **v2.2.20 canary** (published; see [RELEASE.md](RELEASE.md) for the current
  pointer). Do not pin a version from this document. If the machine's current canary is older,
  the one-task page, the AI hard contract, page rollback and the invite/DSH-connect flow are **not
  in it** — wait for v2.2.20 or ask the Lead.
- Verify `SHA256SUMS` before running the installer. Rollback target for v2.2.20: **2.2.19**
  (confirm the rollback target, the previous version and the pre-upgrade backup in RELEASE.md and
  on the page's 设置 → 更新 panel).
- The Setup upgrade probe (2.2.15 D4/F3) skips the live `chrome-profile` at the data root, so the
  rollout no longer pre-stops the browser engine. Stopping the browser engine before an upgrade
  remains a safe step.
- **E2a internal-trust root:** on a managed canary device the Lead installs the internal root
  once through the native `summrise-ops` (`cert install-root` + `trust verify`, driven by the
  rollout's `e2a_trust.py`), with no PowerShell or command host involved. On an external pilot
  machine, either install that root with the Lead's guidance or record that the installer is
  signed by an untrusted internal CA; never call it public-trust signed.
- **Plugin and browser-profile trust (A4/A5):** plugins run **unsandboxed** code as the device
  user (SYSTEM when the service runs as SYSTEM); install only trusted code from the local page
  (never from an AI client), and the add form warns before install. Every browser launch gets a
  fresh profile directory; that isolates browser state between tasks, but the OS account — not
  the browser profile — is the trust boundary, and a page can reach any network the device can.

### The AI client

- An MCP `2025-06-18` Streamable HTTP client that can `initialize` (with `clientInfo`),
  `tools/list`, `tools/call`, and `task.begin` / `task.end`. DeepSeek Harness is the reference
  client; the configuration pattern is in [CONNECT-MCP.md](CONNECT-MCP.md) ("A fixed DeepSeek
  Harness configuration").
- The **AI hard contract** (since 2.2.16): every `tools/call` on `/mcp` and `/mcp/all` must send
  `X-Summrise-Client-Id` and `X-Summrise-Client-Name` (optional `X-Summrise-Client-Version`);
  `initialize` and `tools/list` work without them. A missing/invalid header is refused
  `client_identity_required`. Work calls need a running task: call `task.begin` with a non-empty
  `title` (plan optional) and end with `task.end` + `outcome`; otherwise the call is refused
  `task_required` before any side effect. Ambient read-only calls (`state.get`, `runs.list/get`,
  `plugins.list`, `task.list/status`, ...) need no task but still need identity. There is no
  per-call approval surface: an Ask fails fast `approval_unavailable`.
- You configure the endpoint and the install token yourself. The token is read on the machine and
  is never recorded (see [Privacy](#privacy)).

## The 30-minute script

Work on the pilot machine. Record local timestamps with the timezone (ISO-8601, e.g.
`2026-12-27T10:02:00+08:00`, or epoch milliseconds). Put each result in `checks.json` as `true` /
`false` (or `null` = not attempted), each tool call in `calls.json`, and the raw evidence in
`evidence/`. Run `scripts/pilot-report --sample <dir>` to see a complete example of the five JSON
files. The clock is a guide; a stalled step is a stop condition.

### 0–2 min — Pre-flight

- Create the evidence directory `pilot-<alias>-<YYYY-MM-DD>/` (alias, not a real name, e.g.
  `pilot-ext-01-20261227`).
- Record in `versions.json`: OS edition, `port` from `<data>\device.port`, the version before the
  change (`<data>\previous` or the page panel), the rollback target from RELEASE.md, and the
  client name/version; note whether the machine is spare/dedicated in `feedback.notes`.
- Open the page `http://127.0.0.1:<port>/`; take a "before" screenshot of 设置 → 更新
  (version and update card) if this is an upgrade. Note the data directory file count/size.
- **Pass:** you know the port, the before version, the rollback target and where the data lives.

### 2–6 min — Install or upgrade

- Fresh install: `SummriseSetup-2.2.20-canary.exe /S /D=C:\SummriseInstall` (verify `SHA256SUMS`
  first).
- Upgrade from 2.2.19: close the AI client, run Setup `/S`, relaunch the desktop; stopping the
  browser engine remains a safe fallback. If Setup exits non-zero on a locked `chrome-profile`,
  stop the browser engine and retry; record that it happened.
- Record `timings.json`: `upgrade_start` / `upgrade_end` (or `install_start` / `install_end` for a
  fresh install).
- Verify: `curl http://127.0.0.1:<port>/api/health` reports `version: 2.2.20` and `status: ok`; the
  page loads; 设置 → 更新 shows 2.2.20 and `previous` = the old version; the data
  directory's file count/size is preserved (upgrade); the desktop/tray process is up.
- **Pass:** health and page show 2.2.20, `previous` is the old version, data is still present.
- **Record:** `checks.json`: `install_ok`, `data_preserved_ok`; the timings.

### 6–10 min — Local page and group

- Page: choose **Use this machine only** on the onboarding card (single machine), or the group path
  below. No login, token or cookie may be asked for. Check the two rail destinations (工作台 and
  设置), the idle `工作台` (`#home`) with recent tasks and an empty thread, and the settings tabs
  (AI 接入 / 更新 / 设备与群组 / 高级). Confirm first-visit language follows the browser (`zh`
  opens 中文, otherwise English; a manual 中/EN persists), the task thread has no `· 只读` suffix
  or `只读记录` footer when a task runs, and `清除测试任务 (N)` appears only for ended
  release/acceptance test records.
- Group (if a second machine is available): on machine 1 choose **Create a group** — creation asks
  for a **64-hex recovery-anchor public key** generated and kept offline (see
  [QUICKSTART.md](QUICKSTART.md) §2; the private key never goes on a runtime machine). Create an
  invite; join from machine 2 with the invite link or code over the private network.
- **Pass:** the page shows the expected version and `Use this machine only`; for the group path,
  both machines appear in 设置 → 设备与群组, a remote machine's view is read-only, and the group
  policy shows `member_page_destructive` as **not allowed** (the v2.2.16+ default).
- **Record:** `checks.json`: `page_ok`, `group_mode` (`standalone` / `create` / `join`),
  `group_ok` (`true` only if the group path ran and worked; `false` if it ran and failed; omit
  for standalone). Never record the invite code/link, the anchor key or peer ids.

### 10–14 min — Connect the AI client

- Open 设置 → AI 接入. Since 2.2.18 the first level is one **连接 AI**
  button with no fields. On a standalone machine it calls `POST /api/local/connect` and turns
  the install-token connection into one connection code; in a joined group it mints a
  this-machine, long-lived, operating fleet token. The code is auto-copied (and can be re-copied
  with **复制连接码**) and the same connection is shown as a QR code; text copy is the working
  path because DSH does not yet consume the QR/URI. Send the code to the AI; the page does not
  write the DSH profile. The connection code carries the endpoint, bearer token, client
  id/name, permission and expiry; the manual block under **高级选项** shows the endpoint, token
  file/command and, when joined, the group endpoint. The default connection is this machine,
  long-lived, `可操作`; **高级选项 → 临时只读连接** mints a 30-minute, core-tools, read-only one.
  **已连接的 AI** is the one list: use **断开** to revoke a fleet connection or, for the
  **本机 AI** row, rotate the install token. No token is shown inline as a long secret outside
  the copy action. *(2.2.17 and earlier showed the previous layout: **复制 DSH 接入配置**, required-name
  **接入别人** with a fixed 30-minute read-only invite, and no install disconnect.)*
- Local door: `url: http://127.0.0.1:<port>/mcp`, `Authorization: Bearer <install token from
  <data>\token>` plus the identity headers above. Group door: `url:
  http://127.0.0.1:<port>/mcp/all` with a fleet token (`srm_…`) minted/revoked in 设置 → AI 接入
  / 设备与群组; each call names its `device` unless the token names exactly one machine.
- `initialize` with `clientInfo` (`name`, `version`) and the identity headers; `tools/list`
  advertises the core profile (38 tools by default; the full profile adds management tools) with
  canonical dotted names and never `txn.*`. `plugins.add` / `plugins.remove` /
  `plugins.restart` are never advertised to an AI token. After the hard contract, check a call
  **without** the identity headers is refused `client_identity_required` and a work call without
  a task is refused `task_required`; then add the headers / `task.begin` and retry. Audit rows and
  the client list should show client id/name/version and the task ownership.
- **Pass:** the client connects with the credential; no login/token prompt appears on the page; no
  secret was typed into a note or screenshot.
- **Record:** client name/version in `versions.json`; `checks.json`: `client_connected`; the tool
  count and profile in `feedback.json` (question `client`).

### 14–21 min — A task with a plan, observed live

- `task.begin` with a 3–5 step plan, e.g. `{"title":"Pilot: inspect and run","plan":[{"title":"Read host facts"},{"title":"Read a file"},{"title":"Run a short command"},{"title":"Report"}]}`.
- Note `task.begin` answers the work badge: `task_id`, `title`, `state`, `plan` (null when no
  plan), `client`, `idle_timeout_ms`, `idle_expires_at_ms` and `next` guidance. Work calls run
  under this current task without repeating `task_id`.
- Calls: `host.facts` or `files.read`; a `runs.exec` that runs ~15–45 s and prints early and late
  lines so you can watch the live tail; optionally another `files.read`; `task.end` with
  `outcome: "completed"` and a reason.
- While the longer run is in flight, watch `工作台`: one task, one thread — header/status, optional
  plan block, calls with inline output/screenshots/files, the read-only/stop note, and the
  "另外 N 个任务在运行" line if another task runs. Click **展开实时画面** to open the retained
  2.2.14 read-only workbench overlay (main Run window, live strip, Dock, execution film); `Esc`
  closes the overlay. Take `screenshot-thread-live.png` and, if useful,
  `screenshot-workbench-live.png`.
- **Pass:** what the page shows matches what the client sent; plan steps keep their order; the
  live tail follows the running command; the page shows **no** user/assistant chat bubbles and
  **no** pause / approve / takeover / end / retry / input control; the overlay is read-only; `Esc`
  closes overlays (or restores follow) and never pauses.
- **Record:** `checks.json`: `first_task_ok`, `thread_live_ok`, `workbench_overlay_ok`;
  `timings.json`: `task_begin`,
  `first_success` (the first successful tool result after `task.begin`); each call in `calls.json`
  with outcome `success`.

### 21–24 min — Failure and disconnect recovery

- **Failure:** `runs.exec` a command that exits non-zero, e.g. the installed
  `<install>\summrise-ops.exe` with args `["probe", "echo", "--text", "boom", "--exit-code", "7"]`.
  Expect the thread/overlay to show
  `失败 · 退出码 7` (or `退出码未确认` when the record has no exit code), the error tail and the
  failed step; the task stays `运行中` (or `已中止` once ended) and there is no retry/cancel
  button. Record that call as `outcome: "failure"` in `calls.json`; then continue the plan — a
  failed run is not a stop condition.
- **Disconnect:** with a run in flight, stop the AI client (or cut its network) while the page
  stays open. Expect a frozen last-known frame and timer, no green live dot, the reconnect/
  disconnected state and the last-update age. Restart/reconnect the client; expect live state to
  recover without reloading the page, and a fresh `task.list`/`task.status` to reattach the task.
  Record `disconnect_at` and `recovery_at`.
- **Pass:** the failure state is honest (no retry/approval/pause surfaced); the disconnect state is
  honest and recovery works; nothing hangs silently.
- **Record:** `checks.json`: `failure_state_ok`, `disconnect_recovery_ok`; the timings.

### 24–28 min — Break-glass stop and resume (outside the page)

- Start a long-running call (e.g. a `runs.exec` sleeping ~30 s) in an active task, then stop all
  AI work:
  - desktop: tray or application menu → **Stop AI Work**; or
  - CLI: `scripts/operator-stop stop --port <port>` (run `--help` for the exact flags on this
    build; the hub default is `:7737`, a device passes `--port <port>` from `<data>\device.port`).
- Expect: the in-flight call is cancelled (the client gets a structured cancel/refusal, not a
  silent hang), a new AI call is refused `operator_paused`, pending approvals are cancelled (none
  under the default empty `ask_tools`), an operator-stop audit row is written, and the page
  reflects the pause honestly while still rendering no control. Take `screenshot-break-glass.png`;
  record `stop_start` / `stop_end` and the counts the UI or CLI reported.
- Resume: **Resume AI Work** (tray/menu) or `scripts/operator-stop resume --port <port>`; verify a
  new task/call succeeds. Record `resume_start` / `resume_end`.
- Optional single-task check: `scripts/operator-stop stop --task <task_id> --port <port>` pauses
  only that task; `resume --task <task_id>` resumes it.
- **Pass:** one operator action stops new AI work and cancels the in-flight call; resume restores
  service; the page itself never offers a stop/pause control.
- **Record:** `checks.json`: `break_glass_stop_ok`, `break_glass_resume_ok`; the timings; the
  refusal error code in `calls.json` (`outcome: "refusal"`).

### 28–30 min — Rollback readiness and data preservation

- Read (do **not** execute on a production-like machine): the rollback target `2.2.19`, the
  pre-upgrade backup path and `previous` version; confirm `<install>\data` is intact (file
  count/size against the pre-upgrade record), ACL/settings preserved, health and page still 2.2.20,
  and that the update source can roll back. Take a screenshot of 设置 → 更新.
- Rollback path: `GET /api/local/update` and `POST /api/local/update/rollback` (page
  **恢复到上一版**) were added in 2.2.16; 2.2.17 fixes the page action (`--install-version ...
  --restart`); 2.2.18 refreshes the page markers and generalizes `release-cleanup`; 2.2.19 quiets the task thread, follows the browser language on first visit, adds `清除测试任务 (N)` and makes `release-cleanup` clear ended test records; 2.2.20 is a task-list ghost fix with no rollback-path change. It verifies the previous pointer/version/sidecar/artifact, audits
  `update.rollback_requested` and hands off to the existing restart/swap; the page shows
  "正在切换，随后刷新" and re-reads the version. Workspace data, tokens and group state are kept;
  AI tasks are not replayed. Refusals are explicit (`no_previous_version`, sidecar/artifact
  mismatch). A browser retry of the POST while the restart drops the response is deduplicated
  server-side (one page action causes at most one handoff and one audit row).
- Full rollback drill — **only on a rehearsal machine in an OWNER window**: use the page or the
  prepared drill to go 2.2.20 → 2.2.19, verify `/health` reports 2.2.19, group 3/3 and the page is
  reachable, then roll forward to 2.2.20 and verify again. Record timings and `rollback_drill:
  true` (or `false` on failure). On any machine with real data, record `rollback_drill: null`
  ("not attempted") and do the readiness check only.
- **Pass:** rollback target, backup and previous version are present and match RELEASE.md; data is
  preserved.
- **Record:** `checks.json`: `rollback_ready_ok`, `rollback_drill`, `data_preserved_ok`.
- The hub rollback drill is a separate Lead-run item (recorded in the acceptance addendum at the
  release closeout); a pilot readiness check does not replace it. The v2.2.20 release also runs
  its own device rollback drill and R-3 with a real DSH client; the pilot does not replace them.

### 30 min — Feedback and upload

- Fill `feedback.json` (form below), then run `scripts/pilot-report <evidence-dir>` (use `--dry-run`
  to preview, `--out PATH` to choose the report path, `--strict` to exit 1 on missing evidence).
  Read the generated `PILOT-REPORT.md` and fix whatever it flags.
- Review the evidence for secrets and private data ([Privacy](#privacy)), then give the directory
  to the Lead. The Lead stores it outside the repo under
  `/mnt/build/lanes24/lf-evidence/2.2.20-release/pilot-<alias>-<date>/` (host alias
  `/home/zss/lf-evidence/...`). Do not commit it.

## Success metrics

The pilot has **no numeric pass thresholds**: it records readings. A reading only counts when the
evidence is complete; the operator's sign-off (B4) decides whether the readings support a fuller
acceptance or keeping the personal-preview label.

| Metric | Definition | Recorded in | Reported as |
|---|---|---|---|
| Time to first successful task | `task.begin` sent → first successful tool result after it (not the begin call itself) | `timings.task_begin`, `timings.first_success` | seconds |
| Call success / failure / refusal counts | One entry per tool call. `success`: normal result. `failure`: the tool ran and reported failure (e.g. non-zero `runs.exec` exit). `refusal`: rejected before execution (policy, authorization, pause, approval, scope; no side effect). `error`: deadline, timeout, transport or unclassified | `calls.json` | `N total — s success, f failure, r refusal, e error` |
| Recovery after disconnect / failure | The failure state is honest and the next step works; the disconnect state is honest and live state recovers after reconnect | `checks.failure_state_ok`, `checks.disconnect_recovery_ok`; `timings.disconnect_at` / `recovery_at` | ok/FAILED (+ recovery seconds) |
| Upgrade result and time | Install/upgrade outcome, duration, transition and data preservation | `checks.install_ok`, `checks.data_preserved_ok`; `timings.upgrade_start/end` (or `install_*`) | outcome, transition, seconds |
| Operator confidence | 1–5: 1 = not usable for real work; 5 = confident for real daily work | `feedback.confidence` | `N / 5` |
| Break-glass drill result | Stop cancels the in-flight call and pauses new AI work; resume restores service; one operator action each | `checks.break_glass_stop_ok` / `break_glass_resume_ok`; `timings.stop_*` / `resume_*` | stop/resume ok/FAILED (+ seconds) |
| One-task thread / overlay | The page matched the client's plan/calls/tail, showed no chat bubbles or human controls, and the overlay stayed read-only | `checks.thread_live_ok`, `checks.workbench_overlay_ok`; screenshots | ok/FAILED |
| AI hard contract | Identity headers were required (`client_identity_required`), work needed a task (`task_required`), `task.begin` answered the work badge, and `task.end` was recorded | `checks.contract_identity_ok`, `checks.contract_task_ok`; redacted transcript | ok/FAILED |
| Group create / join | Create or join on a private network, or `standalone` with one machine | `checks.group_mode`, `checks.group_ok` | ok (mode) / not covered (standalone) / FAILED |

## Record and upload

Evidence directory: `pilot-<alias>-<YYYY-MM-DD>/`. `scripts/pilot-report --sample <dir>` writes a
complete example of all five JSON files; the tool reads only those five files.

```text
versions.json   pilot_version, install_from (absent/null for a fresh install), rollback_target,
                client {name, version}, os, port, recorded_at
timings.json    ISO-8601 or epoch ms: upgrade_start/upgrade_end (or install_start/install_end),
                task_begin, first_success, disconnect_at, recovery_at, stop_start/stop_end,
                resume_start/resume_end — omit what did not happen
calls.json      {"calls": [{"tool": "...", "outcome": "success|failure|refusal|error",
                "label": "...", "error": "..."}]} — one entry per tool call in the transcript
checks.json     install_ok, page_ok, client_connected, group_mode, group_ok, first_task_ok,
                thread_live_ok, workbench_overlay_ok, contract_identity_ok, contract_task_ok,
                failure_state_ok, disconnect_recovery_ok,
                break_glass_stop_ok, break_glass_resume_ok, rollback_ready_ok,
                rollback_drill (null = not attempted, true/false = ran), data_preserved_ok
feedback.json   confidence (1–5), would_recommend, stop_condition_hit, answers {…}, notes
evidence/       screenshots, redacted transcript, audit excerpt, version/health captures
PILOT-REPORT.md produced by scripts/pilot-report (do not hand-edit; fix the JSON and rerun)
```

`evidence/` (not read by the tool; listed in the report):

- Screenshots: `screenshot-thread-live.png`, `screenshot-settings-update.png` before/after,
  `screenshot-workbench-live.png` if you opened the overlay, `screenshot-failure.png`,
  `screenshot-disconnect.png`, `screenshot-break-glass.png`, and `screenshot-overview.png` if you
  opened 窗口总览.
- `transcript-redacted.*`: the client's JSON-RPC calls and results, enough to map the
  `calls.json` entries; redact arguments, output and headers.
- `audit-redacted.json`: audit rows for the pilot task (page Activity or audit export; rows carry
  no payloads — verify before uploading).
- Version/health captures: `/api/health` before and after, `<data>\device.port`, the page panel,
  and a redacted install log if the upgrade needed the F3 workaround.

Upload the evidence directory and `PILOT-REPORT.md` to the Lead, plus a short note of anything
unusual (F3 workaround, stop condition, timings). The external pilot is the B4 OWNER item; its
evidence feeds the addendum's "external pilot pending" line only after the run has actually
happened.

## Privacy

Never record or upload: the install token (`<data>/token`), a fleet token (`srm_…`), cookies,
`Authorization` headers, an invite code/link, the recovery-anchor private key, bootstrap hints or
peer ids, machine hostnames or Windows user names, IP addresses, personal file contents or browser
profile data. Do not upload the raw `data/` directory, `token`, `console.json`,
`workspace-pin.json` or your client configuration.

Before uploading:

- Replace machine names and user names with roles (`pilot-machine-1`, `pilot-machine-2`) in notes,
  and crop or blur them in screenshots (title bars, tray tooltips, path bars).
- In the transcript, replace tokens and headers with `<redacted>`; review run output and file reads
  for paths, names or data that should not leave the machine.
- `scripts/pilot-report` scans the five evidence files and top-level `transcript*`/`audit*` files
  for secret-like keys and values, warns, and replaces any matched value with `<redacted>` in the
  report. It is a tripwire, not a guarantee: review the evidence yourself.

## Stop conditions

Stop the clock, make the machine safe and report — do not debug inside the pilot window — if any
of these happens:

- The install/upgrade fails, data is missing or changed after the upgrade, or you cannot get the
  machine back to a working version.
- The page is unreachable, asks for a login/token/cookie, or shows a different version than
  `/api/health`.
- The AI client cannot connect with the install token, or a page prompt asks for a secret.
- An ask policy is configured and a call **waits** for approval on the new page instead of failing
  fast with `approval_unavailable` (record the wait; this is a finding, not a pass).
- Break-glass **Stop AI Work** does not cancel the in-flight call or does not stop new AI calls;
  resume does not restore service; or a call keeps running after Stop.
- The page or overlay renders a pause/approve/takeover/end/cancel/retry control or
  screen/mouse/keyboard input, or shows fabricated chat bubbles (v2.2.20 must not).
- An AI call without `X-Summrise-Client-Id` / `X-Summrise-Client-Name` is accepted, or a non-ambient
  call without a running task is accepted (`client_identity_required` / `task_required` expected).
- The page cannot generate or copy a connection code, cannot disconnect a connection or rotate
  the local install token, or exposes the token outside the copy/QR action.
- The page or MCP endpoint is unexpectedly reachable from another machine when no group is set up.
- You find a secret in the evidence (stop sharing; redact and re-check).
- Machine instability, data loss, or any step stuck for about 10 minutes without a clear cause.

On a stop: set `feedback.stop_condition_hit` to `true`, write what happened and when in `notes`,
record the last timings and a screenshot, stop AI work / close the client, and send the Lead the
redacted evidence. If Stop did not work, say so plainly — that is the finding.

## Feedback form

Fill `feedback.json`; `scripts/pilot-report` renders the answers into the report.

| Key | Question |
|---|---|
| `install` | Did the install/upgrade succeed and preserve your data and previous version? How long did it take; did you stop the browser engine or retry (F3)? |
| `group` | If you created or joined a group: did it work on your private network? If not, what error and step? If standalone, say so. |
| `client` | How did you connect the AI client? What tool count/profile did `tools/list` show? Any friction? |
| `first_task` | What did you ask the AI to do? How long until the first successful result; did the plan make sense? |
| `workbench` | Did the workbench honestly show what the AI was doing (plan, calls, live output, film, strip)? Was there any moment you could not tell live / failed / disconnected? |
| `failure` | Did the failure state match what happened? Could you continue the task? |
| `disconnect` | Did the disconnect state match? After reconnect, did live state recover without reloading; how long? |
| `break_glass` | Did Stop AI Work stop new work and cancel the in-flight call? Did resume restore service? How did you trigger it (tray/menu/CLI)? |
| `rollback` | Is a rollback target and backup present and clear? Did you attempt the drill (rehearsal machine only)? Was data preserved? |
| `privacy` | Did anything ask you for a token, cookie, login or secret? Did you find any secret in the evidence? |
| `improvements` | What must change before this is more than a personal preview? |

Also set `confidence` (1–5), `would_recommend` (true/false; put "conditional" and why in
`notes`), `stop_condition_hit` (true/false) and `notes`.

## What this kit does not cover

- `R-1` native Windows visual/tray/serial sign-off and `R-6` visual/a11y sign-off.
- A full `R-2` three-member group pilot or operator click-through (the workbench has no operator
  controls; the group path here is a smoke).
- A real joined-group browser run (`R-4`) unless you perform it; a pilot run does not claim it.
- `R-5` scale: 16-member fan-out, pure-cold, approval/observation load or soak.
- A rollback drill on a machine with real data (readiness check only; the D3 hub drill is the
  Lead's).
- Approval cards, pause/resume, takeover/handback, end or retry in the workbench (deliberately
  removed; the legacy backend paths and break-glass remain). Plugin/browser-profile trust (A4/A5),
  signing (E2), macOS (E3), landing (E1), diagnostics/soak (D5/D6).
- Any change to the 2026-12-20 acceptance verdict: only the operator can revise it.

## Changelog

- 2026-12-27 — created for the 2026-12-27 hardening cycle (B2/B4) with `scripts/pilot-report` and
  its sample fixture/test; the external pilot run itself is pending (OWNER).
