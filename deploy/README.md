# Deployment tooling and cutover runbooks (final architecture / M6)

This tree owns the **deployment tooling for the spec-M4 + M6 cutover** (hub on `vm2`, console store
migration, rollback kit/drills, nginx switch, exposure audit, acceptance checks). It is deliberately
separate from the C5e console-deploy scripts, the release lane (`device/release/**`,
`scripts/finalize-release.py`, `scripts/verify-release.py`, ...), and Electron P1 (`device/installer`,
`device/desktop-electron`).

**Nothing here is executed by CI or by a merge.** Every host change is an operator action in the
runbooks; the scripts are read-only unless a runbook says otherwise, and every mutating script has a
`--check-only`/`--dry-run`/`-DryRun`/`-VerifyOnly` mode and refuses unsafe input.

## Map

| Area | Files |
|---|---|
| Units | `packaging/linux/summrise-hub.service` (template with `__RELEASE_*__` placeholders), `summrise-broker.service`, `summrise-relay.service` |
| Role/config | `deploy/hub/role.json.template`, `deploy/hub/README.md` |
| nginx | `deploy/nginx/console-saisi.conf.template`, `summrise-static-artifacts.conf.template`, `README.md`; `scripts/deploy/hub-nginx-switch.sh` |
| Hub install/update | `scripts/deploy/install-hub.sh`, `scripts/deploy/deploy-hub.sh`, `scripts/deploy/lib/hub-unit.sh` |
| Mesh infra | `scripts/deploy/install-mesh-infra.sh` |
| Migration | `scripts/deploy/migrate-control-state.py`, `scripts/deploy/hub-token-proof.py`; `deploy/runbooks/control-store-migration.md` |
| Acceptance/exposure | `scripts/deploy/hub-acceptance.sh`, `scripts/deploy/exposure-audit.sh`, `scripts/deploy/candidate-check.py`; `deploy/runbooks/acceptance.md`, `exposure-audit.md` |
| 9VH rollback kit | `scripts/deploy/backup-console-host.ps1` (full or `-StateOnly`; `%VAR%`-expanding cmd parser, bounded audit export, owner-only kit ACL), `restore-console-host.ps1` (expands real `%DIR%` cmd), `console-retire.ps1`, `verify-rollback-kit.py`; `deploy/runbooks/rollback.md`; real state root `C:\SummriseConsole` (no `data\`), state-only snapshots, 9VH has no Python/SSH |
| Snapshot transfer | `scripts/deploy/snapshot-receiver.py` (one-shot tailnet-only upload receiver for 9VH→vm2; token/allowlist/caps/atomic 0600); `runbooks/rollback.md` §2.2, `m6-cutover.md` E3 |
| Runbooks | `deploy/runbooks/{m6-cutover,candidate-release,control-store-migration,rollback,hub-move,exposure-audit,acceptance}.md` |
| Tests | `scripts/deploy/test-shell-tools.sh`, `scripts/deploy/test-python-tools.py`, `scripts/deploy/tests/` |
| Site values / interfaces | `deploy/site-values.md`, `deploy/interfaces-pending.md` |

## Runbook hierarchy

- `deploy/runbooks/m6-cutover.md` — the executable Phase A–L checklist (the taskbook
  `/mnt/build/lanes24/final-deploy-taskbook.md` remains the design reference; this runbook records
  the repo-tooling deltas).
- `deploy/runbooks/control-store-migration.md` — copy-based console→hub migration and verification.
- `deploy/runbooks/rollback.md` — first-release rollback to live 2.0.50 bytes/setup, Drills A/B,
  later 2.1.x rollback, never-do.
- `deploy/runbooks/exposure-audit.md` / `acceptance.md` — matrix A–F mapping to commands/evidence.
- `deploy/runbooks/candidate-release.md` — candidate-before-pointer release flow.
- `deploy/runbooks/hub-move.md` — clean/compromise hub move (B6).

## Rules

- **No secret ever appears in argv, environment, stdout, logs or evidence**: seeds, `operator.token`,
  `srm_` tokens, token hashes, private keys. Scripts take files/env, never print values, and report
  presence/counts only. Root seed stays with the offline holder; never on the hub.
- **One host truth**: `/var/lib/summrise` is the static mirror root; `/var/lib/summrise-hub` is the
  hub data dir; `install-hub.sh` refuses overlap.
- **One writer**: the hub is the only control writer after cutover; the old console is stopped before
  the hub starts and never runs beside it. The rollback archive is never a live store.
- **Tests never touch hosts**: `scripts/deploy/test-shell-tools.sh` and
  `scripts/deploy/test-python-tools.py` use `mktemp` fixture directories, loopback HTTP servers and
  fake `systemctl`/`nginx`/broker shims only. `--fixture` mode is for tests; deployment mode runs
  real commands and fails closed on missing inputs.
- **Re-verify before cutover**: `deploy/interfaces-pending.md` lists every assumption that waits on
  landed hub-role / M3b / M4 / M5 / C5c / Electron / release code or the Phase 0 survey. Clear or
  update it on the landed trees before Phase C.
- **Hub release facts**: `install-hub.sh` renders the hub unit from the packaging template with
  `--release-version <v> --release-sha <hub sha> --release-channel <ch>`; `deploy-hub.sh` updates the
  installed unit in place and backs it up (`.bak-<prev>`) alongside the binary, restoring both on
  rollback/auto-rollback. The installed unit must never retain `__RELEASE_*__` placeholders;
  `/health.version` comes from `--release-version`, and `hub-acceptance.sh` A11 unit-scan checks the
  flags (A2 checks the health version and any exposed release sha/channel).
- **Candidate contract**: canonical sidecars — extension replaced for `.exe`/`.zip`/`.json`, Linux
  names append — and per-role keys: Windows artifacts verify with the launcher public key, Linux
  artifacts and the release document/inventory with the release public key. `candidate-check.py`
  takes `--launcher-public-key`, `--release-public-key`, `--release-cmd`; `--skip-signature-check`
  is offline-review only (recorded SKIPPED). Default 8 roles/22 assets; D3 fallback 6 roles/18 assets.
- **Handoffs**: live docs (`docs/OPERATIONS.md`, `RELEASE*`, `ENVIRONMENT.md`, `MAINTENANCE.md`,
  `docs/console-deploy.md`) are owned by the docs lane/C5e; CI (`ci.yml`) is owned by its lane; the
  release lane owns asset lists, finalizer/verifier and candidate mode. This lane supplies handoff
  deltas in `/mnt/build/lanes24/deploy-tooling.md`, not edits to those files.
