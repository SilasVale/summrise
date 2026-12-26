# Release status

> **2026-12-26 canary release — v2.2.14 (current).** `v2.2.14` is the published release and
> live canary pointer: source `main` `1880701cb7155795e4af8eae15ee64a863bed5de`, annotated tag `v2.2.14`, GitHub release
> `498361205` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.14`, published
> `2026-12-26T11:58:39Z (19:58:39 CST 2026-12-26)`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `51937736578`
> (attempt 1, all five jobs success, 10:56:44–11:21:59Z, run completed 11:22:10Z) and installer run `51940696070` (attempt 1, both jobs success, Linux hub/broker/relay and Windows installer 11:23:42–11:56:36Z, 22 assets in the draft release bundle). The mirror `/installers/releases/v2.2.14/canary/`
> is installed and the pointer is `2.2.14` (`a2eb67618c251d40bee779290eac30db09c22d99450f264cd3f0f2375ae674b3`, 605 bytes; previous `99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f`;
> rollback pointer/mirror **2.2.13**, with 2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> also retained; `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**). **Read-only desktop AI workbench (operator-approved
> A/B/C desktop design):** the AI 工作台 body is one read-only observation desktop — a 320px
> operations sidebar, a main Run/Browser/Terminal window, an up-to-three-card live strip for other
> running tasks (bounded client-side observe tails), an execution film, a task Dock, 窗口总览,
> follow/pin and honest failure/disconnect/idle states. The workbench renders no pause/resume,
> approve/reject, approval cards, takeover/handback, end, cancel or retry control and no
> screen/mouse/keyboard input (no CUA); `Esc` restores follow, never pauses. The backend Task API,
> approval policy, pause, takeover/handover, handback and end routes remain for API compatibility,
> explicit `ask_tools` policies and rollback; the supported default keeps `ask_tools` empty with
> browser actions allowed. `GET /api/local/tasks` adds additive local summary fields `failures`,
> `last_tool` and `active_call` (task.list/MCP summaries unchanged); observation keeps `firstAtMs`
> for first-line latency; a task-list read older than events no longer regresses activity order or
> the C2 extras. The public landing hero and copy are refreshed to the workbench. **No MCP
> protocol version, tool-profile, group-state/schema or data-layout change, no new dependency and
> no DSH restart**; active fleet tokens are unchanged and none was revoked or rotated.
> **Verification:** `cargo fmt --check`; workspace clippy (`-D warnings`); full 18-crate device suite
> 4209 passed / 0 failed across the 18 workspace crates, summrise-device unit suite 2403 passed / 0 failed (serial, matching CI); `cargo xwin check` for Windows; page `npm run typecheck`,
> `TZ=UTC npm test` (208 files; 4893 passed, 2 expected fail), `npm run build` and `./scripts/build-web.sh --check`; real-browser
> `gate:local` (all 7 legs passed); live verification on the hub and both Windows machines (PASS 20:12:02–20:13:28 CST — hub health/panel/page 2.2.14 with all 27 markers, idle page zh/en, C2 mid/after (failures/last_tool/active_call), diagnostics (discover -32601, exit-7, older page), live workbench page + screenshots; 9VH/84T state.get (health/install/baseline 2.2.14), local page + C2 summary, run-output encoding, and live runs.status follow (early-tail) all ok; live-verification-214.json ok=true); static
> gates `check-monolith-ratchet`, `check-architecture`, `check-activity-contract`, `doc-gate-map`,
> `check-no-console`, `check-brand-assets`, `check-hostless-copy`, `check-run-limits`,
> `scripts/check.sh --fast` and `git diff --check` pass. **Rollout:** hub on 2.2.14 `role: node`,
> oracle forward target `100.85.163.159:32789` → `100.85.163.159:34337`, group `Local` 3/3; 9VH upgraded 2.2.13→2.2.14
> (20:00:45–20:01:28 CST); 84T (20:03:03–20:04:42 CST); both preserve data/ACL, relaunch the desktop (5 processes), serve the 2.2.14
> page and keep `2.2.13` as previous. **Post-release cleanup:** 9VH task-4c718d6e44c83388-a9fb64-1 and 84T task-fe209fc2c119e368-fd6e83-1 paused+completed; running_after=[] on both; no MCP target call after
> cleanup. The pre-2.2.14 hub backup is at `/var/backups/summrise-pre-2.2.14-20261226T115911Z`. **Known limits:** the live strip's latest
> lines come from at most three bounded client-side observe streams (no new backend tail endpoint;
> reconnect starts from fresh frames, no replay); a browser-only task honestly shows
> `等待最新输出`; there is no task-level `failed` state and no retry control; a policy that still
> lists `ask_tools` parks a call until timeout because the workbench has no approval card; remote
> non-main live tails are not fetched; the stage is view-only (no dragging/tiling); the landing
> deploy workflow is a separate manual dispatch not run here (the repo copy and CI landing gate are
> updated; the social card is the earlier render); carried from 2.2.13: decoder code-page heuristic
> with lossy fallback, raw-byte history counts, F3 (upgrade probe vs a running browser profile; the
> rollout stops the browser engine first). **Acceptance unchanged from 2026-12-20:** **accepted
> canary, PARTIAL / WAIVED** (R-3 NOT RUN; waivers in the acceptance report); 2.2.14 is a
> page/observation release, not a new R-1..R-6 round. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.14-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs,
> `windows/`, `investigate/`).

> **Prior release records (2026-12-26 and earlier; historical, not current):** the 2.2.13–2.2.0
> per-release prior-state blocks, the old "Where the release stands" table, the 2.2.7–2.2.0 canary
> records, the 2.2.1 hostless candidate record, the old release-tooling state and the 2.2.0 canary
> checklist are preserved in
> [docs/history/2026-12-26-release-history.md](history/2026-12-26-release-history.md).

## Where the release stands

| Stream | State |
|---|---|
| **2.2.14 canary (current)** | Published 2026-12-26; source `main` `1880701c`, tag `v2.2.14`, release `498361205`, 22 assets, unsigned R1/D2; hub/9VH/84T on 2.2.14; group `Local` 3/3. Details in the block above. |
| **2.2.13 (rollback)** | Retained pointer/mirror and assets; 2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained. Records: [history archive](history/2026-12-26-release-history.md). |
| **2.2.2 / 2.1.0 / 2.2.0 / 2.2.1** | Withdrawn and deleted, or historical; see the [history archive](history/2026-12-26-release-history.md) and git history. |

**Acceptance (signed 2026-12-20):** **accepted canary, PARTIAL / WAIVED** — not a full `R-1`..`R-6`
PASS (`R-3` NOT RUN; waivers in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`); 2.2.14 is a page/observation
release, not a new acceptance round.

## Release tooling and signing (current)

The release shape is the **8-role / 22-asset** staged bundle: `scripts/stage-release-bundle.py`
stages and verifies it; `scripts/deploy/candidate-check.py`, `scripts/verify-release.py`,
`scripts/deploy/mirror-pointer.py`, the GitHub API (release draft/publish) and the controlled
mirror/pointer steps run the candidate/mirror/pointer/verify flow. The retired 2.1.0 Root finalizer
lane and its history are recorded in the
[history archive](history/2026-12-26-release-history.md).

**Signing exception (operator decision D2; accepted for the 2.2.x canaries through 2.2.14):** the
Actions repository has the Ed25519 release/launcher seeds but no Windows Authenticode certificate;
installers and payloads are unsigned (R1/D2) and Windows may show "Unknown publisher". Each
release record states the unsigned exception; the operator owns any change.

## Adding a new release (2.2.15 closeout)

1. At the top of this file, add the new dated current block (source/tag/release/CI/installer,
   pointer, rollback, verification, rollout, cleanup, known limits, acceptance, evidence) above
   the existing block.
2. Move the superseded current block into
   [docs/history/2026-12-26-release-history.md](history/2026-12-26-release-history.md) (or a new
   dated file linked from [docs/history/README.md](history/README.md)), and update the "Where the
   release stands" rows and rollback assets in the new current block.
3. Update the matching current blocks in `README.md`, `AGENTS.md`, `docs/PRODUCT.md`,
   `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`; keep
   older facts in the archive, not in the current blocks.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
