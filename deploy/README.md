# Deployment tooling and cutover runbooks (final architecture / M6)

This tree owns the **deployment tooling for the spec-M4 + M6 cutover** (console-free hub on `vm2`,
M4a custody ceremony, console store migration, hub-state backup/restore, rollback kit/drills, nginx
switch, mirror pointer checks, exposure audit, acceptance checks). It is deliberately separate from
the release lane (`device/release/**`, `scripts/finalize-release.py`, `scripts/verify-release.py`,
`scripts/rehearse-release.sh`, `scripts/publish-canary.bash`), and Electron (`device/installer`,
`device/desktop-electron`). C5e deleted the old console-deploy scripts and console crate; only the
9VH 2.0.50 rollback-kit tools remain here.

Status at **R1 tip `165becde`** (C5e console retirement and R1 final release shape landed): the
console crate/service/binary/routes are **gone**; the entry serves the embedded page and answers
`/installer*` with a closed 404 (the page's installer action reads failed until the M5/R1 page); the
release map is the **8-role / 22-asset** 2.1.0 set (`launch,device,helper,desktop,hub,broker,relay,
setup`; helper revision-9 `49479614…`, 19,615 B; Linux `hub`/`broker`/`relay` built by the
`linux-artifacts` CI job; `SHA256SUMS` 20 entries). C5e's 3-role/12-asset interim and P2's
4-role/14-asset set are historical. The deploy tools target the final shape (`candidate-check.py`
8/22 default + 6/18 D3 fallback; `mirror-pointer.py` 8/22 default, 6/18 D3, historical C5e 3/12 via
flags).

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
| Custody/ceremony | `scripts/deploy/hub-ceremony.sh` (M4a `--subkey-init`/`--sign-subkey`/`--control-bump-epoch` wrapper, cert install/renewal, `--check`; B-7 stopped-hub `--set-mesh`/`--clear-mesh` for the workspace `mesh` record); `docs/OPERATIONS.md` M4a section and "Setting the workspace mesh record (B-7)" |
| Hub state | `scripts/deploy/hub-state.py` (`backup`/`verify`/`restore`: control store, workspace, role, refresh store, custody certs) |
| Mirror/pointer | `scripts/deploy/mirror-pointer.py` (read-only local mirror + origin: pointer, 8/22 leaves, `READY`/`SHA256SUMS`, retained 2.0.50 16/16, console 404; `--previous-version ""` after pruning) |
| Mesh infra | `scripts/deploy/install-mesh-infra.sh` |
| Migration | `scripts/deploy/migrate-control-state.py`, `scripts/deploy/hub-token-proof.py`; `deploy/runbooks/control-store-migration.md` |
| Acceptance/exposure | `scripts/deploy/hub-acceptance.sh`, `scripts/deploy/exposure-audit.sh`, `scripts/deploy/candidate-check.py`; `deploy/runbooks/acceptance.md`, `exposure-audit.md` |
| Release/candidate | `scripts/deploy/candidate-check.py` (pre-pointer gate: 8/22 default + 6/18 D3, helper rev-9, per-role launcher/release keys); release lane `scripts/rehearse-release.sh`, `scripts/publish-canary.bash`, `scripts/verify-release.py`; `deploy/runbooks/candidate-release.md` |
| Release CI | `.github/workflows/installer.yml`: `linux-artifacts` (role contract + native hub/broker/relay) → `windows-installer` (`needs: linux-artifacts`; builds launch/device/helper, Electron, NSIS; 22-asset draft); `device/console-page/web` `npm run gate:device`/`gate:browser`; see `docs/OPERATIONS.md` |
| Epoch-rotation drill (M5) | `scripts/deploy/c5b-m4m5-drill.sh` (fixture/loopback only; refuses non-fixture-pinned binaries; evidence + `custody-t0.json` readiness); `docs/OPERATIONS.md` "Epoch-rotation drill (M5)" |
| 9VH rollback kit (pre-cutover 2.0.50 only) | `scripts/deploy/backup-console-host.ps1` (full or `-StateOnly`; `%VAR%`-expanding cmd parser, bounded audit export, owner-only kit ACL), `restore-console-host.ps1` (expands real `%DIR%` cmd), `console-retire.ps1`, `verify-rollback-kit.py`; `deploy/runbooks/rollback.md`; real state root `C:\SummriseConsole` (no `data\`), state-only snapshots, 9VH has no Python/SSH. The repo console is gone (C5e): rollback restores the 9VH kit, never a repo build |
| Snapshot transfer | `scripts/deploy/snapshot-receiver.py` (one-shot tailnet-only upload receiver for 9VH→vm2; token/allowlist/caps/atomic 0600); `runbooks/rollback.md` §2.2, `m6-cutover.md` E3 |
| Runbooks | `deploy/runbooks/{m6-cutover,candidate-release,control-store-migration,rollback,hub-move,exposure-audit,acceptance}.md` |
| Tests | `scripts/deploy/test-shell-tools.sh`, `scripts/deploy/test-python-tools.py`, `scripts/deploy/tests/` |
| Site values / interfaces | `deploy/site-values.md`, `deploy/interfaces-pending.md` |

## Runbook hierarchy

- `deploy/runbooks/m6-cutover.md` — the executable Phase A–L checklist (the taskbook
  `/mnt/build/lanes24/final-deploy-taskbook.md` remains the design reference; this runbook records
  the repo-tooling deltas, including the landed M4a ceremony CLI, root anchor in `role.json`,
  hub-state backup/restore and `mirror-pointer.py`).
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
- **Re-verify before cutover**: `deploy/interfaces-pending.md` lists each interface with its
  `165becde` status. B-7 (workspace `mesh` record admin path) and B-11 (release role map) are
  resolved/landed (R1 8/22; D3 6/18 fallback only with recorded Lead approval); B-8 is closed by
  smoke-hub (`smoke-entry-door.sh`/`smoke-enroll-hub.sh`/`mirror-proof-entry.sh` now drive plain-HTTP
  hub entries with `scripts/hub-entry-fixture.sh`; dev/CI smokes, not deployment acceptance). The
  remaining gate is the operator decisions B7-1…B7-10 (see `docs/OPERATIONS.md` deploy section and
  `deploy/site-values.md`).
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
  is offline-review only (recorded SKIPPED). Default 8 roles/22 assets (helper revision-9 pin
  `49479614e46da554677f73f03d9789f7c98d4a7351f8bb4b51114a38a9df5486`, 19,615 B; six release-source
  pins; `SHA256SUMS` 20 entries = 22 assets minus `SHA256SUMS`/`READY`); D3 fallback 6 roles/18
  assets; D16 7 roles/20 assets is a separate option.
- **M4a custody**: `role.json` names `control.root_public_key_file` (`secrets/root.pub`; public
  64-lowercase-hex anchor; `--no-root-anchor` for a build-pin-only deployment). Subkey epoch seeds
  and certificates live under `secrets/` (0600); the certificate JSON is
  `{"epoch","public_key","issued_at_ms","signature"}` and lives at most **7 days**
  (`MAX_SUBKEY_CERT_AGE_MS`); there is no `signed_epoch` JSON field. Renewal = holder `--sign-subkey`
  with `--from-cert <old cert>` + `hub-ceremony.sh --install-cert`; rotation = install pre-signed
  N+1 files, `hub-ceremony.sh --bump --expect-epoch N --apply` (stopped hub, holds `control.lock`),
  restart. `hub-state.py` backs up and restores the hub state including custody/refresh certs.
- **Rollback/retire**: `hub-nginx-switch.sh --to console` returns the origin to the 2.0.50 9VH
  upstream; `deploy-hub.sh --rollback` rolls a 2.1.x binary/unit back; `hub-state.py restore --apply
  --force` restores the hub state (archiving the replaced state to a sibling dir); the 9VH kit and
  console retire remain in `runbooks/rollback.md`.
- **Release shape (landed, R1 `165becde`)**: `device/release` is 8 roles/22 assets; `candidate-check.py`
  defaults to 8/22 with the 6/18 D3 fallback (`mirror-pointer.py` 8/22 + 6/18); the C5e 3/12 interim
  is historical only; rollback keeps the 2.0.50 16/16 mirror. C5e deleted the console crate, routes,
  assets and deploy scripts; entry `/installer*` is a closed 404. The legacy on-disk
  `console.json`/`console-token.json` names are kept for 2.1.0; `--login-link` and
  `--set-workspace-mesh` are device CLI one-shots, not helper revision-9 flags. Do not edit release
  assets here.
- **Handoffs**: live docs (`docs/OPERATIONS.md`, `RELEASE*`, `ENVIRONMENT.md`, `MAINTENANCE.md`) are
  owned by the docs lane; CI (`ci.yml`/`installer.yml`) is owned by its lane; the release lane owns
  asset lists, finalizer/verifier and candidate mode. This lane's handoff/report is
  `/mnt/build/lanes24/c5d-final.md` (final reconciliation; earlier `/mnt/build/lanes24/c5d-deploy.md`).
