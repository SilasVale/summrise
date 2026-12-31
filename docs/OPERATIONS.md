# Operations

The current runbook for **v2.2.24** (2026-12-31): build it, test it, install it, update and roll
back a device, operate the hostless hub, read audit/Activity, clean up and cut a release. Release
truth is [RELEASE.md](RELEASE.md); the single design entry is [MASTER-DESIGN.md](MASTER-DESIGN.md);
the implementation map is [ARCHITECTURE.md](ARCHITECTURE.md) and
[`device/README.md`](../device/README.md).

> **Current state (v2.2.24).** `v2.2.24` is the published canary pointer (source `main`
> `20893882`, tag `v2.2.24`, release `505128897`, 22 assets, E2a internal-trust signed), making
> operation records AI-only: the local page has no create/edit/save path, the AI saves through
> `records.save` or `task.end({record})`, and automatic save is stated in the MCP contract. Page
> work-transaction coverage is 35 tools; page markers are 53 keys / 50 required. Hub (vm2) runs
> 2.2.24 `role: node`; group `Local` is 3/3; 9VH and 84T run 2.2.24 (`previous=2.2.23`, rollback
> target **2.2.23**). E2a is internal trust only; E2b public trust is OWNER/open. Acceptance
> remains the signed 2026-12-20 **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN then; the
> 2.2.24 rerun is evidence, not a new sign-off). Evidence root:
> `/home/zss/lf-evidence/2.2.24-release/`.

## 1. Prerequisites and toolchain

- Rust **1.98.1** (`rust-toolchain.toml`); the workspace is `device/Cargo.toml`. Node/npm for the
  local page, Electron desktop and landing checks; Python 3 for release/deploy helpers;
  `cargo-xwin` for the Windows compile check; a Chromium for the page's real-browser gate
  (`tools/playwright`).
- Windows is the target: the lifecycle suite runs on `windows-latest` in CI's `device-windows`
  job. A Linux `cargo test` proves the portable half; `cargo xwin check` proves the Windows-only
  paths compile, not that they pass. The provisional `device-macos` job
  (`.github/workflows/macos-smoke.yml`, `continue-on-error: true`) is smoke evidence only.
- **The disk is the constraint.** `device/target` grows after a full run; clean it.

## 2. Build and test

From the repository root:

```bash
scripts/check.sh              # replays every single-line run: step of CI's `device` job
scripts/check.sh --fast       # skip the cargo test run and the smokes; other gates still run
scripts/check.sh --windows    # also run the Windows cross-check (needs cargo-xwin)
```

`scripts/check.sh` reads the `device` job's single-line steps out of `.github/workflows/ci.yml`:
cargo test, the `./scripts/*` gates and the node/python gates. It does **not** replay multi-line
`run: |` CI blocks or CI's other jobs (`console-web`, `desktop-electron`, `landing`,
`device-windows`). Read the exit code; a green scrolled log is not the verdict.

The static gates (also replayed by `check.sh`):

```bash
node scripts/check-architecture.mjs     # workspace dependency direction
node scripts/check-no-console.mjs       # no retired public console/login/token/sign-in surfaces
node scripts/check-brand-assets.mjs     # one light brand mark across icons/landing/page
node scripts/check-hostless-copy.mjs    # no retired host-shaped copy in current-copy surfaces
node scripts/doc-gate-map.mjs           # paths and gates named in PRODUCT.md / AGENTS.md
```

The local page is **React 19**, built into one HTML file and embedded by `summrise-console-page`:

```bash
cd device/console-page/web
npm ci && npm run typecheck && npm test && npm run build
npm run gate:local              # real-browser gate: 10 legs (local, home, states, layout, access, update, devices, records, workbench, en)
cd ../../..
scripts/build-web.sh --check    # fails when the committed dist/index.html or wasm freshness is stale
```

`npm run gate:local` needs the built `dist/index.html` and a Chromium
(`cd tools/playwright && npm ci && npx playwright install --with-deps chromium`). It drives the
page behind a gate-owned loopback fixture and writes screenshots plus `evidence.json` (pass
`--evidence DIR` for the directory). The token/type contract is tested in Rust
(`cargo test --manifest-path device/Cargo.toml -p summrise-console-page`); the signed 2026-12-20
report records `R-6` **SIGNED** (dated, with waivers/known issues), while `R-1` visual/serial and
the independent visual/a11y audit remain limited/waived and no full visual/a11y PASS is claimed.

Other suites: desktop `cd device/desktop-electron && npm ci && npm run typecheck && npm test`;
landing `node landing/check.mjs`, `node --test landing/check.test.mjs`, and
`node scripts/layout-gate.mjs landing/public 390 768 1280`; Windows cross-check from Linux:
`cargo xwin check --workspace --manifest-path device/Cargo.toml --target x86_64-pc-windows-msvc`.

**Retired:** the old public console, hub-entry sign-in, operator session cookie, `/next` login
route and `--login-link` flow; the old page gates (`gate:browser`, `gate:device`,
`gate:destructive`, `gate:flow`, `gate:motion`); and the old Rust desktop shell. Git history
holds those records; do not restore or re-run them.

## 3. Install from a release, silent flags and uninstall

A release is an **8-role / 22-asset** staged bundle. The assets an operator touches:

| Asset | For |
|---|---|
| `SummriseSetup-<version>-<channel>.exe` | installing on a Windows machine |
| `summrise-device-<version>.exe` | the updater's artifact (a device fetches it, not a human) |
| `release-<version>-<channel>.json` | the signed release document |
| `SHA256SUMS`, `READY`, `inventory.json` | verifying the downloaded set |

Install the version the release pointer reports; do not treat a version pinned in a doc as
current — read [RELEASE.md](RELEASE.md) and the configured release source first.

```bat
:: interactive, or silent into a chosen directory (/D= must be last and unquoted)
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall

:: verify — <port> is the value in <data>\device.port
curl http://127.0.0.1:<port>/api/health
summrise-launch.exe --self-check C:\SummriseInstall --data C:\SummriseInstall\data
"C:\SummriseInstall\desktop\SummriseDesktop.exe" --self-check
```

Defaults: install `%ProgramFiles%\Summrise` (or the `/D=` directory), data `<install>\data` since
2.2.3, service `SummriseLaunch`, desktop payload `<install>\desktop\SummriseDesktop.exe` plus the
helper and `resources\app.asar`. **Port:** the authoritative value is `<data>\device.port`; the
installer's default device port is **18080** (the 2.2.24 devices), the hub node uses **7737**, and
the compiled fallback is 7737. Never assume a port; read the file. The tray reads the data file,
then `%ProgramData%\SummriseHelper\device.port`, then the default.

Uninstall from Add/Remove Programs or `uninstall.exe /S`; it removes the service, binaries,
desktop payload, Run entries and scheduled tasks. A **silent uninstall keeps the data directory**
(`<install>\data`); an interactive uninstall asks before deleting data. A reinstall over the same
root preserves data.

**Update source (device self-update).** A device never updates without a verified release
document:

```bat
summrise-device.exe --set-update-source <signed-release-document-url> --channel canary ^
    --interval 21600 --data <data>
```

`--interval` is 300–604800 s (default 21600 = 6 h). The URL is the signed release document
(for the current mirror, under
`https://console.saisi.online/installers/releases/<version>/canary/release-<version>-canary.json`).
`--allow-plaintext` is needed only for a plain-http mirror on a trusted tunnel. A device applies a
release only after checking the signature, artifact SHA-256, channel and revocation list; the
supervisor rolls back to the previous generation if the new one fails its health probe. A manual
one-shot check is `summrise-device.exe --check-update <url> [--channel canary] [--install <install>]
[--data <data>]`.

## 4. Update, restart and rollback

The page's **设置 → 更新** tab owns the operator actions:

- **Read facts:** `GET /api/local/update` → `{current, previous, can_rollback, rollback_version?,
  reason?, install_root}` (no-store). `current`/`previous` come from the launcher's
  `current.txt`/`previous.txt`; `previous` is the recorded previous version, not automatically a
  rollback target (it must be complete and verified).
- **Check for updates:** `POST /api/panel/update` (same-origin form POST) queues a check; it does
  not contact the mirror itself.
- **Restart:** `host.restart`, behind an explicit confirmation in the page.
- **Restore previous version:** `POST /api/local/update/rollback` (loopback + same-origin, no
  bearer) hands the previous version to the launcher's verified handoff
  (`--install-version ... --restart`: re-verify the sidecar, probe on a scratch port, stop the
  owner, move `current.txt`/`previous.txt`, start the older build). Refusals before the switch are
  structured (`409 no_previous_version`, `previous_pointer_unusable`,
  `previous_sidecar_unreadable`, `previous_sidecar_mismatch`, `previous_artifact_missing`, or
  `502 rollback_failed`) and leave `current.txt` untouched; duplicate posts during/after a
  handoff answer `deduplicated: true`.
- **Rollback transport caveat:** the running process may exit while the POST is in flight, so a
  **successful rollback can present as a transport error**. In the 2.2.24 drill both devices
  rolled back and forward on the first attempt: 9VH's POST returned `WinHttpReceiveResponse:
  0x80072EFE` (wall 9.2 s; `rollback_seconds=11.9`, wait 10.0 s) while health/install confirmed
  2.2.23 at 17:22:35 (page 11,438,803 B, 56/53 markers); the roll-forward took 45.9 s
  (`rollforward_seconds=53.4`) to 2.2.24 at 17:23:22 (page 11,412,326 B, 53/53). The roll-forward
  Setup cleanup returned `ok=false` (`task_removed=true`, `setup_removed=null`, `runs.exec` exit 4
  in 68 ms) while the drill passed; the downloaded Setup temp file may remain on 9VH. 84T's POST
  returned `0x80072EE2` (wall 10.3 s; `rollback_seconds=80.3`, wait 75.7 s); 2.2.23 was observed
  at 17:24:51, the roll-forward took 125.1 s (`rollforward_seconds=144.1`) to 2.2.24 at 17:27:00,
  and cleanup was `ok=true` (`task_removed`, `setup_removed` true); 84T's read-back result carried
  a stale timestamp, so the observed transition was used. The drill JSON `wait_2_2_22`/
  `wait_2_2_23` keys are misleadingly named: they record the waits for 2.2.23 and 2.2.24. Data,
  ACL, keys, desktop and E2a were re-checked. Treat "version confirmed" as the outcome, not
  the POST response; do not retry blindly; verify with `curl -s http://127.0.0.1:<port>/api/health`
  and `GET /api/local/update`. Inspect the version promptly after a rollback so an on-start update
  check cannot re-apply the pointer release unnoticed (as 84T did in 2.2.23). A `502
  rollback_failed` naming a locked `record.db-shm` is a retry case (the existing bus SQLite
  file's WAL shm was held while the rollback path copied data); the 2.2.23 drill history: 9VH
  rolled back first try; 84T needed retries (an on-start re-update race, then a locked
  `data\record.db-shm`), ending `current=2.2.23 previous=2.2.22`. Both 2.2.24 drills ended
  `2.2.24 → 2.2.23 → 2.2.24`, and both 2.2.23 drills ended `2.2.23 → 2.2.22 → 2.2.23`, with data,
  ACL, keys, E2a and page markers verified (2.2.23 page 11,438,803 B / 56/53; 2.2.22 48/45;
  2.2.24 page 11,412,326 B / 53/53); start a roll-forward via the verified Setup. (The 2.2.22
  drill `2.2.22 → 2.2.21 → 2.2.22` with roll-forward 51.7 s / 133.6 s is historical.)
- **Assets and states:** rollback target is **2.2.23** (2.2.22 and earlier also retained; mirror's
  previous version directory and pointer). No previous version → honest "cannot restore" card;
  `previous` equal to the running version → same-version notice and no restore button; a failed
  check shows a named error. The launcher alone writes the app binary and pointer files.

**Break-glass stop/resume (A1).** The page renders no pause/approval/takeover/end control.
Operator actions on the local machine only (loopback + same-origin):

- Desktop tray/application menu **Stop AI Work** / **Resume AI Work**.
- `scripts/operator-stop` (`stop|resume|status [--port <port>] [--task <id>] [--reason <text>]`,
  port defaults to 7737; pass the device port e.g. 18080 on a device): stop pauses all AI work
  and cancels in-flight calls/pending approvals; resume calls `POST /api/local/operator/pause`
  `{"scope":"all","paused":false}`; `status` is `GET /api/local/operator`. The routes are
  `POST /api/local/operator/stop` (audit `operator.paused`, reason `operator_stop`) and
  `POST /api/local/operator/pause` (`scope` `all`/`task`, `paused`); backend
  approval/pause/takeover/end routes remain for compatibility and tests, not page controls.

## 5. Hostless hub (vm2, `role: node`) operations and backup

The hub is an **ordinary hostless group node**, not a group authority: signed group state is
replicated on every member, and a call is one direct mesh hop. The 2.2.0 fixed-host role is retired.

Current deployment facts (2.2.24, evidence root `/home/zss/lf-evidence/2.2.24-release/`):

- Host `vm2`; install `/opt/summrise-hub`; data `/var/lib/summrise-hub`; systemd unit
  `summrise-hub.service` with drop-in
  `/etc/systemd/system/summrise-hub.service.d/70-group-host-2.2.24.conf` (the drop-in clears and
  sets one `ExecStart` pointing at `/opt/summrise-hub/summrise-device-2.2.24` with the data,
  port 7737, mesh broker pin/relay/STUN and release facts; exact values are in the evidence file
  `70-group-host-2.2.24.conf`); loopback `http://127.0.0.1:7737`.
- Health: `curl -s http://127.0.0.1:7737/health` → `{"status":"ok","version":"2.2.24",
  "role":"node",...}`. Group view from the hub loopback:
  `curl -sS -H 'Origin: http://127.0.0.1:7737' http://127.0.0.1:7737/api/group/fleet` shows
  `online=3` out of `total=3`; `GET /api/group/status` reads group, role, members, admins, fence.
  Group policy is `member_page_destructive=false`.

**Switch procedure** (performed on the host by root; the 2.2.24 lane scripts are evidence-side
helpers `/home/zss/lf-evidence/2.2.24-release/hub-stage.sh` and `hub-switch.sh`, run through that
lane's `root.sh` — they are not repository scripts):

1. Back up: archive `/opt/summrise-hub`, the systemd unit files and `/var/lib/summrise-hub` and
   write `SHA256SUMS` (mode 700). The 2.2.24 backup is
   `/var/backups/summrise-pre-2.2.24-20261231T090508Z`. Then stage the new verified Linux hub
   binary from the 22-asset bundle's `draft/` (`draft/summrise-hub-2.2.24-canary-linux-x86_64`) as
   `/opt/summrise-hub/summrise-device-2.2.24` (mode 0755; sha256
   `b4cb1ffbed1ac0162493d34ff4bcbe3ec463379ae3ba93dbc70cfc8f4c45d564`, 65,307,208 B).
2. Put the new drop-in in place with a single `ExecStart=` reset plus the new `ExecStart=`;
   `systemctl daemon-reload`; `systemctl restart summrise-hub.service`.
3. Confirm `/health` reports the new version and `role: "node"`.
4. **Re-read and retarget the oracle STUN forward.** The hub opens a fresh UDP STUN socket at
   boot, so its source port changes on every restart: read the new port from the hub's STUN
   binding seen by the oracle and update the oracle's forward target. In 2.2.24 the target moved
   `100.85.163.159:49684` → `100.85.163.159:45162` (2.2.23 moved `:34558` → `:49684`,
   historical). Never retarget from the pre-restart port.
5. Wait for `Local` **3/3** online in `/api/group/fleet`; verify the group/status reads.
6. **Rollback:** restore the previous drop-in (for 2.2.24: `70-group-host-2.2.23.conf`, saved
   before the switch as `70-group-host-2.2.23.conf.before-2.2.24`), point `ExecStart` at
   `/opt/summrise-hub/summrise-device-2.2.23`, `daemon-reload` and restart, then retarget the
   oracle forward to the new boot's STUN port and wait for 3/3. If `/health` is not the new
   version/role, roll back immediately.

Heavy migration/rollback runbooks are not living docs; the 2026-12-20 cutover record is in git
history and the per-release evidence root.

## 6. Mesh transport and offline recovery anchor (essentials)

- **Mesh transport is untrusted.** Broker/relay/STUN carry bytes; they never authorize. The broker
  is trusted by a pinned Ed25519 identity, no CA fallback: mint once
  (`summrise-broker --init-identity <data>/broker.key`, 0600), read the pin from the identity file
  (`summrise-broker --print-pin --tls-identity <data>/broker.key`), and serve with TLS
  (`summrise-broker --bind <addr:port> --tls-identity <data>/broker.key`).
- Current topology: broker `https://100.85.163.159:8443`, relay `100.85.163.159:8444`, STUN
  `100.79.21.110:3479` (oracle forward → the hub's current STUN port, §5). The exact pin and
  `--release-sha` are in the evidence drop-in `70-group-host-2.2.24.conf`; do not copy a pin from
  an old note.
- **Offline recovery anchor.** Generate and keep the key pair on an offline medium, never on a
  runtime machine: `summrise-device hostless-genesis anchor-keygen --out <offline-dir>` (refuses
  a target inside a runtime device data directory); keep `<offline-dir>/anchor.seed` offline and
  paste only the 64-hex public key when creating a group (the page has no in-page keygen and
  refuses create-without-anchor). Recovery is offline: `anchor-head` (a synced member's canonical
  head/proof), `anchor-prepare`, `anchor-sign`, `anchor-verify`, `anchor-blob`; see
  `summrise-device hostless-genesis --help`. Losing the anchor removes break-glass recovery
  (normal admin quorum continues); anchor compromise is root compromise; admin quorum cannot
  rotate the anchor.
- One-shot migration commands (`export-bundle`, `verify-bundle`, `prepare`, `sign`, `build`,
  `verify`, `import`, `rollback-plan`, `rollback-check`) belong to the executed 2026-12-20
  cutover, not daily operations. Group rules are owned by [QUICKSTART.md](QUICKSTART.md) and
  [MASTER-DESIGN.md](MASTER-DESIGN.md).

## 7. Audit, Activity, cleanup and token revocation

**Group audit (hostless, current).** Group-scope direct-MCP calls are not written to `audit.db`.
Each device appends its own rows to `<data>/group-audit.jsonl` with one rotated generation
`<data>/group-audit.1.jsonl` (8 MiB each; over the cap rotates `.1`). Rows join the caller-side
outbound attempt and target-side served row by `trace` (target authoritative within a pair): role,
tool, caller/target, credential kind/id, holder, session, epoch, duration, status, outcome (`ok`,
`error`, `refused`, `sent_unacked`, …), a bounded sentence and diagnostics (`credential_name`,
`error_kind`, `run_id`, `exit_code`). No arguments, output, bearer token or grant signature is
stored. Local `/mcp` calls live in the local `events.jsonl` journal, not the group file.

**Operation records and repro-loop reports.** `<data>/records.jsonl` is an append-only journal of
record operations (save/update/delete/restore/use/purge) replayed on boot; `<data>/loops.jsonl`
holds the newest 50 loop reports (at most 1 MiB). Both belong to the device and are copied with
the rest of `<data>` by a backup/restore; nothing about them is synced to a group. No manual
cleanup is needed: deleted records move to the recycle bin (200 records / 8 MiB) and the oldest
deleted records are evicted automatically; the journal compacts itself atomically when it outgrows
`2 * retained bytes + 1 MiB`, and a failed compaction leaves the old journal in place and retries
on the next write (visible as `compaction_failures` / `compaction_pending` in
`records.search`/`records.list` usage). A corrupt journal line (for example after an unclean
shutdown) is skipped and counted in `usage.skipped_lines`; the valid lines still replay and the
device still boots. `records.manage {id, op:"purge"}` is only the optional operator action for
permanently removing one record already in the recycle bin. Records are written only by the AI
through MCP (`records.save` or `task.end({record})`); the local page reads and maintains them
(delete/restore/purge) and has no create/edit form or save path. Audit rows reference record/loop ids
only — record bodies, action arguments and raw outputs never enter the audit journal or a loop
report. A running loop found at boot is marked `interrupted` and is never resumed; a restart
loses the live loop, not its report.

**Activity (advisory, partial).** The page's group Activity (设置 → 设备与群组 → 活动) reads
`GET /api/group/audit?limit=200`, which fans out to every canonical member with a
**200-row-per-member page, 5 s overall and 1.5 s per-peer budget**. The `window` carries
`{limit, returned, before_ms, oldest_ms, has_more}`; `before_ms=<oldest_ms>` loads strictly older
rows. Unreachable or slow members are labelled, the answer is `partial: true`, and the feed is
direct-MCP call rows only (group/admin/token-lifecycle events are excluded; 群组/接入 can be
empty). **The fanout budget is a product limit, not a defect**; the 2.2.24 R-3 tooling reads
`partial`/`unreachable`/`members` from the answer and retries a partial window or missing target
rows at most 2 times (2 s apart), recording every attempt and never calling a partial window
PASS without an explicit `--extra-raw` target-authoritative merge.

In the 2.2.24 R-3 run (`R3_RUN OK` 2026-12-31; task `task-fe209fc2c119e368-dec587-7` on 84T,
title `R-3 2026-12-31 real DSH attribution probe (2.2.24)`, 17:27:35–17:28:53, 78.5 s, exit 0),
attempt 1 was `partial=true` with 84T `timeout` and `target_rows_missing`; attempt 2 was complete
(`partial=false`, `unreachable=[]`) and the standard window passed with **15/15 checks**
(`rows=21 r3=20 task_rows=19 target=19 probe=0 gaps=0`; no `--extra-raw` merge needed). The
2.2.23 run is history (attempt 2 complete, `rows=23 r3=22 task_rows=21 target=21 probe=0
gaps=0`, 15/15). The 2.2.24 run is an attribution rerun only; the 2026-12-20 signed `R-3` NOT
RUN row is unchanged. The R-3 lane scripts and outputs are under
`/home/zss/lf-evidence/2.2.24-release/R-3-20261231/`; if rows remain missing after retries, read
the target's local audit (`GET /api/group/audit?limit=500` on the target) and merge
target-authoritatively as the explicit fallback. Details in [RELEASE.md](RELEASE.md).

**Release cleanup.** After the rollout and live checks, end release/test probes and clear ended
probe records. `summrise-ops release-cleanup` now **requires `--task-name NAME`** (the actual
registered cleanup task, e.g. `LeadCleanup224`), unregisters that name, sweeps leftover
`LeadCleanup*` scheduled tasks, and posts a result carrying `task_name`, `unregistered`,
`stale_unregistered`, `stale_remaining` and any `unregister_error`/`stale_error`; success
requires its own unregister and `stale_remaining == []`, and the sweep is scoped to
`LeadCleanup*` only (rollback and other tasks are out of scope). On each device the 2.2.24 lane
registered a detached SYSTEM task running:

```text
summrise-ops release-cleanup --cutoff-ms <rollout-start-ms> --label <label> \
  --receiver-url <url> --task-name <name>
```

`--port` defaults to 18080. The command waits ~12 s, probes `/`, `/api/panel` and
`/api/local/tasks`, ends only matching auto tasks at/after the cutoff and release probe tasks
(the `Summrise Release Probe…` client or an `R-3 … probe` title; a bare `Release…` title is not a
marker), then calls
`POST /api/local/operator/tasks/clear-tests {}` (probe-only: clears only *ended* release/acceptance
probe tasks; running tasks, real tasks and audit rows stay), unregisters its own task and sweeps
stale `LeadCleanup*` tasks, and posts the final result JSON (after the unregister/sweep) to the
receiver; it never deletes `summrise-ops.exe`. Self-unregister does **not** end the process
before the POST, so the POST-first fallback was not needed (2.2.23 finding, still true in
2.2.24).

2.2.24 results: cleared 9VH **11** ended probe tasks and 84T **12** (including the R-3 DSH task
`task-fe209fc2c119e368-dec587-7`, matched by title marker); both reported
`task_name=LeadCleanup224`, `unregistered=true`, `stale_unregistered=[]`, `stale_remaining=[]`,
`unregister_error`/`stale_error` null, `leaked=[]`, `preexisting=[]`, `kept_running=0` and
`tasks_after total=0`; the hub loopback below cleared **6** (`ecc5eb-1..6`). Only probe-marked
tasks appear in the cleared lists; no real task was in any cleared list. 84T's pre-existing real
operator task `task-fe209fc2c119e368-d1eda1-39` (started 16:49:50; present in the rollout
preflight `windows/84t-before-224.json`, not the earlier 17:03 capture) had been interrupted by
the Setup restart during rollout and had aged out of the boot-scoped retained list by cleanup,
so it was not cleared (unlike 2.2.23, when a real task was still retained and appeared as
`preexisting`). Retained logs show the 84T delivery tasks `-34` (pre-logo) and `-36` (corrected);
an aborted first attempt `-33` appears only in working notes, not retained logs. Those delivery
tasks and the auto-record probe tasks had also aged out before cleanup. (2.2.23 history: cycle 1
cleared 9VH 10 / 84T 11, swept stale `LeadCleanup217..222`, cycle 2 cleared 6/6, hub 0.)

**Operation-record / loop cleanup.** The records/loops probe (`records_probe_224.py`) created one
test record per device (linked to the running probe task by AI `records.save`, no `task_id`
input), verified it after the rollback/roll-forward (revision 2, `use_count` 4, last loop state
ok, 6 loop reports), then cleaned it: delete → restore → delete, and permanent purge via
`records.manage {op:"purge"}` through the device's local page door in the page's work
transaction (`records.manage` is operator-only; the tool is refused `-32602` on AI doors). Save,
verify and cleanup all passed on both devices (`remaining_probe_records=[]`, `records.get` after
purge not ok). (2.2.23 history: the first cleanup attempt hit `txn_already_open` and the evidence
script was fixed to borrow the page's txn from the error's structuredContent.) Probe tokens were
revoked and the record/task state is gone, but **loop history is not deletable**: each device
keeps 6 bounded benign loop reports in `loops.jsonl` (5 earlier + 1 from 2.2.24; no loop-delete
API). No probe operation records or probe tasks remain.

**Hub clear-tests (vm2 loopback):**

```bash
curl -sS -X POST http://127.0.0.1:7737/api/local/operator/tasks/clear-tests \
  -H 'Origin: http://127.0.0.1:7737' -H 'Content-Type: application/json' -d '{}'
```

**Token revocation.** Fleet tokens are minted/revoked by a group admin in **设置 → AI 接入 →
AI 连接 → 断开** (or the group panel); the next call with a revoked token gets `401` from the
target. The local **本机 AI** row's 断开 rotates the install token
(`POST /api/local/install-token/rotate`), refusing all local `/mcp` clients on their next request.
A policy change or epoch bump revokes existing fleet tokens; reissue them. Release-lane probe
tokens are separate: in 2.2.24 probe token `release-probe-224` was minted 17:03 (14,400 s) and
revoked 17:30:52 (HTTP 200, api `revoked=True`); the local `probe-token.txt` was removed, the
cleanup receiver on `0.0.0.0:18999` was stopped and port 18999 closed, and **no MCP target call
was made after cleanup started**. (2.2.23 history: `436dcc0d…` revoked after cycle 1 and
`8ec44902…` after cycle 2.) The lane's mint/revoke helpers (`probe_token.py`, `run_cleanup.py`)
are evidence-side under `/home/zss/lf-evidence/2.2.24-release/`.

## 8. Cutting a release

Current release truth is [RELEASE.md](RELEASE.md); the 2.2.24 worked example is
`/home/zss/lf-evidence/2.2.24-release/RELEASE-RUNBOOK-2.2.24.md`; helpers are in
[`tools/release/README.md`](../tools/release/README.md).

1. **Change and gates.** Land the change on `main`; set the page marker table if the built page
   changed; run the gates in §2 to exit 0; keep `dist/index.html` fresh.
2. **Source CI and tag.** Push `main`; wait for source CI's five jobs; tag the exact source
   (`v<version>`) and push it. Installer CI builds and E2a-signs the payload and Setup, verifies
   the chain to the committed internal root, and publishes a **draft** release with the **22 assets**.
3. **Candidate gate and publish.** Verify the draft's 22 asset digests; run
   `scripts/deploy/candidate-check.py` (asset set, sidecars, signatures, `SHA256SUMS`, inventory,
   release document, pointer still on the previous version — `--skip-signature-check` is not
   acceptance evidence). Publish as a **prerelease**, install the mirror under
   `/var/lib/summrise/releases/<version>/canary/`, advance the pointer, and run
   `scripts/verify-release.py` (67 checks) plus the origin check.
4. **Roll out.** Switch the hub (§5), roll out devices, run live verification, D2, the Files live
   check, the records/loops real-machine probe when the feature changed, the rollback drill, R-3
   where configured, then cleanup/revocation (§7) with `release-cleanup --task-name <name>`; no
   MCP target call after cleanup. Evidence: `/home/zss/lf-evidence/<version>-release/`.
5. **Docs closeout.** Update the living docs and keep exactly one current block in
   [RELEASE.md](RELEASE.md) (superseded blocks stay in git history); record docs closeout/CI in
   `EVIDENCE.md` (do not invent a hash). The acceptance verdict changes only with a new operator
   sign-off.

Repo tooling: `scripts/stage-release-bundle.py` (stage/verify the 8-role bundle),
`scripts/deploy/candidate-check.py`, `scripts/verify-release.py`,
`scripts/deploy/mirror-pointer.py`, `scripts/rehearse-release.sh` (loopback rehearsal) and
`tools/release/` helpers. The 2.2.24 lane's fetch/finalize/rollout/cleanup helpers are
evidence-side, not repository commands. Do not tag, publish, move the pointer or deploy without
the operator and the gates.

## 9. Where operations live

| Operation | Where |
|---|---|
| Single design entry (requirements, entities, API, HLD, deep dives, capacity, gaps) | [MASTER-DESIGN.md](MASTER-DESIGN.md) |
| Product statement, current page shape, design rules | [PRODUCT.md](PRODUCT.md) |
| Runtime, page, hostless group, doors, release/trust, repository map; page internals and gates | [ARCHITECTURE.md](ARCHITECTURE.md), [`device/README.md`](../device/README.md), `device/console-page/web` (`package.json`, `scripts/`) |
| Client contract: `/mcp`, `/mcp/all`, Task API, profiles, caps, errors | [CONNECT-MCP.md](CONNECT-MCP.md) |
| Versioned wire shapes | [PROTOCOL-REFERENCE.md](PROTOCOL-REFERENCE.md) |
| Plugin contract and examples | [PLUGINS.md](PLUGINS.md), [`examples/plugins/`](../examples/plugins/) |
| Release truth, rollback assets, acceptance boundary, signing; helper tools and evidence retention | [RELEASE.md](RELEASE.md), [`tools/release/README.md`](../tools/release/README.md) |
| Document index and live fixtures | [docs/README.md](README.md), [`docs/contracts/`](contracts/) |
| Electron desktop shell and landing page | [`device/desktop-electron/README.md`](../device/desktop-electron/README.md), [`landing/README.md`](../landing/README.md) |
| Removed design/history/operations/maintenance/pilot records | **git history** only; dated evidence stays under `/home/zss/lf-evidence/...` and `/mnt/build/...` |
