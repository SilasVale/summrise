# Maintenance runbook (this host)

Product operations (build, install, onboarding, release) are in [OPERATIONS.md](OPERATIONS.md).

Local operational tools on this host (Linux VM `vm2`, `DSH_HOME=/home/zss/dsh-home`,
DSH listening on `127.0.0.1:18081`). This file says **how** to run and roll back each tool.
The **normative** retention policy is `data-retention-policy.md` in the round-18 evidence
directory (that tree has since been pruned on this host; §8 restates its normative short form).
It decides what may be deleted, moved or kept. When this runbook and the policy disagree, the
policy wins.

**Local-only paths (removed 2026-12-17).** Round-18 evidence and scratch tools used to live under
`.superpowers/sdd/round36-release/round18/` and `round18/`; the scratch tree was pruned on
2026-12-15 (archived material remains in `/home/zss/round18-archive-*.tar.zst` and its manifests)
and the remaining `.superpowers/` directory was deleted in the 2026-12-17 cleanup. The paths
starting with `.superpowers/` or `round18/` below are therefore **historical references, not
steps that still exist**; in particular the session-archive and unarchive-restore tools in §1–§2
are no longer on this host. Only the host cron tools in the tool summary and §3 onward are
current.

## Tool summary

| Tool | Path | Schedule | Destructive? | Rollback |
|---|---|---|---|---|
| Session archive (removed 2026-12-17) | `.superpowers/sdd/round36-release/round18/scripts/session-archive.sh` (local-only) | manual window | moves sessions to archive | `restore --manifest FILE --apply` |
| Unarchive-restore plugin (removed 2026-12-17) | `round18/staged-plugins/session-unarchive-restore` (local-only) | not installed | no (renames back) | remove config block + dir, restart |
| Projection-cache GC | `/home/zss/bin/projcache-gc.sh` → `projcache-gc.mjs` | cron Sun 04:30 | no: quarantine only | `rollback.mjs [manifest] [--apply]` |
| relay-tee prune | `/home/zss/bin/relay-tee-prune.sh` | cron every 10 min | deletes old capture files | remove cron line (data is gone) |
| Disk alert | `/home/zss/bin/disk-alert.sh` | cron every 30 min | no: logs and markers only | restore crontab backup |
| Log rotation | `/etc/logrotate.d/dsh-home-logs`, `dsh-opencode-session-header`; pm2-logrotate | daily / weekly | deletes rotated logs | remove configs, restore archives |
| Supervision | pm2 app `dsh` | always-on | restart drops every session | do **not** restart for cleanup |

## 1. Session archive (historical; tool removed 2026-12-17)

**What.** Moves session directories that the product already treats as archived
(`archivedSessionIds`) out of the hot scan root into the archive root, with a verifiable
manifest and automatic rollback on a failed move or verify.
**Where.** Script (local-only): `.superpowers/sdd/round36-release/round18/scripts/session-archive.sh`.
Sessions: `/home/zss/dsh-home/sessions`; archive: `/home/zss/dsh-home/sessions-archive`;
manifests `MANIFEST-<UTC>.tsv` and restore wrappers `RESTORE-<UTC>.sh` in the archive root.
**How.**

```bash
# local-only evidence script, not in the repository:
S=.superpowers/sdd/round36-release/round18/scripts/session-archive.sh
bash "$S" --help                                   # dry run is the default
bash "$S" --manifest-out /tmp/archive-dry.tsv       # dry run, write the manifest
bash "$S" --content-digest --jobs 8 --min-age-min 60 --apply   # move (window only)
bash "$S" verify  --manifest /home/zss/dsh-home/sessions-archive/MANIFEST-<UTC>.tsv
bash "$S" restore --manifest /home/zss/dsh-home/sessions-archive/MANIFEST-<UTC>.tsv           # dry run
bash "$S" restore --manifest /home/zss/dsh-home/sessions-archive/MANIFEST-<UTC>.tsv --apply   # rollback
```

Selection: archived id (or an archived root ancestor), minus sessions that are locked/open by
a process or modified within `--min-age-min` (default 60), minus `$DSH_SESSION_ID` and
`--exclude-id`. Manifest columns (tab separated): `MOVE ws dir_uuid du_bytes file_bytes nfiles
list_sha256 content_sha256 newest_mtime root_uuid src_rel dst_rel`.
Exit codes: `0` ok, `2` usage/guard error, `3` archive move failed and was rolled back,
`4` restore failed.
**Cron.** None; runs in a maintenance window.
**Rollback.** `restore --manifest MF --apply` (or `RESTORE-<UTC>.sh`). It runs in reverse
manifest order and stops at the first restore target that already exists, so do not open or
recreate those sessions before restoring. Keep the manifest and restore script for at least
90 days.
**Status.** One full run on 2026-12-06T13:51:47Z moved 1,087 sessions / 545.699 MB; verify
reported 1,087 ok / 0 mismatch / 0 missing and the restore dry run listed 1,087 present.
**Safety.** Never delete the archive: it is on the same filesystem as `sessions/`, so it is a
cold copy, not a backup. Delete archive runs only after a restore drill and an off-box copy.

## 2. Unarchive-restore plugin (historical; tree removed 2026-12-17)

**What.** A `workspace/session-unarchiving` listener that restores the session directory from
the archive before the unarchive write proceeds; if the restore or verification fails, the
unarchive is refused and `workspace.json` is unchanged.
**Where.** Staged tree (local-only) `round18/staged-plugins/session-unarchive-restore`; design
and code in `round18/unarchive-restore-plugin.md`. **Not installed** in the live profile.
**Install** (needs a DSH restart, so only in a maintenance window):

```bash
# local-only evidence tree, not in the repository:
cp -a .superpowers/sdd/round36-release/round18/staged-plugins/session-unarchive-restore \
      /home/zss/dsh-home/plugins/session-unarchive-restore
# append the block from cordis.patch.example.yml to
#   /home/zss/dsh-home/profiles/ssh-ws/cordis.patch.yml  (decide onMissing/verify first)
DSH_HOME=/home/zss/dsh-home dsh --dump-config --profile ssh-ws | grep -A10 session-unarchive-restore
pm2 restart dsh        # out of scope for this round; drops every live session
tail -f /home/zss/dsh-home/logs/unarchive-restore.log
```

**Rollback.** Remove the `session-unarchive-restore` block from `cordis.patch.yml`,
`rm -rf /home/zss/dsh-home/plugins/session-unarchive-restore`, then restart DSH.
**Caveat.** `onMissing: reject` (the default) makes a GUI unarchive fail for archived ids whose
directory exists nowhere (53 ids on this box); `allow` keeps today's silent-stranding
behaviour. Decide before rollout.

## 3. Projection-cache GC

**What.** Quarantines cache entries that belong to sessions that no longer exist and are not
archived or pinned (older than 30 days), plus stale atomic-write `.tmp` files (older than 1 day).
It never deletes bytes: every file is renamed into
`/home/zss/dsh-home/storages/session_projcache-quarantine/<date>/` with a manifest row.
**Where.** `/home/zss/bin/projcache-gc.sh` (finds node) → `/home/zss/bin/projcache-gc.mjs`;
log `/home/zss/dsh-home/logs/projcache-gc.log`.
**How.**

```bash
/home/zss/bin/projcache-gc.sh --dry-run                 # what would move, no writes
/home/zss/bin/projcache-gc.sh                           # real run (takes a lock)
# rollback of a quarantine run (dry run first; a manifest argument is optional):
node /home/zss/dsh-home/storages/session_projcache-quarantine/2026-12-06/scripts/rollback.mjs
node /home/zss/dsh-home/storages/session_projcache-quarantine/2026-12-06/scripts/rollback.mjs --apply
```

Options: `--min-age-days N` (default 30), `--tmp-age-days N` (default 1). A single-run lock
(`gc.lock`) prevents overlap. Rollback restores only when the original path is free, the
quarantine copy still exists and its sha256 matches the manifest.
**Cron.** Weekly, Sunday 04:30: `30 4 * * 0 /home/zss/bin/projcache-gc.sh >> /home/zss/dsh-home/logs/projcache-gc.log 2>&1`.
**Rollback.** `rollback.mjs [manifest] [--apply]`; nothing is deleted.
**Safety.** Quarantine only. There is no automatic expiry of the quarantine yet; it grows slowly.

## 4. relay-tee retention

**What.** Deletes regular files directly in `/home/zss/dsh-home/relay-tee` whose mtime is older
than `RETENTION_MINUTES` (default 240 = 4 h). At the observed write rate this caps the
directory at roughly 4.5 GB instead of growing ~25 GB/day. It never touches `tee.log`
(the running tee holds it open) and never follows symlinks or leaves the directory.
**Where.** `/home/zss/bin/relay-tee-prune.sh`; log `/home/zss/dsh-home/relay-tee-prune.log`
(truncated above 10 MiB); lock `relay-tee-prune.lock`.
**How.**

```bash
DRY=1 /home/zss/bin/relay-tee-prune.sh                    # dry run: count and bytes
/home/zss/bin/relay-tee-prune.sh                          # what cron runs
RETENTION_MINUTES=30 DRY=1 /home/zss/bin/relay-tee-prune.sh   # shorter window for testing
tail -5 /home/zss/dsh-home/relay-tee-prune.log
du -sh /home/zss/dsh-home/relay-tee
```

**Cron.** Every 10 minutes: `*/10 * * * * /home/zss/bin/relay-tee-prune.sh`.
**Rollback.** Remove the cron line; deleted captures cannot be recovered, so copy evidence out
with a hash *before* the window closes. Change the window via `RETENTION_MINUTES`.

## 5. Disk-capacity alert

**What.** Reads `df -P /`, compares the use% with thresholds, and appends one line to the alert
log only when the level changes (`ok` < 85% ≤ `warn` < 92% ≤ `crit`). A state file deduplicates
an ongoing condition; the sizes of `relay-tee`, `sessions` and the projection cache are written
with each alert line. It never deletes data and never frees space.
**Where.** `/home/zss/bin/disk-alert.sh`; outputs `/home/zss/dsh-home/logs/disk-alert.log`
(1 MiB cap), `disk-alert.state`, markers `/home/zss/dsh-home/notes/DISK-ALERT-{warn,crit}`
(renamed to `DISK-ALERT-resolved-<level>-<UTC>` on recovery, never removed).
**How.**

```bash
/home/zss/bin/disk-alert.sh                               # what cron runs
DISK_ALERT_FORCE=1 /home/zss/bin/disk-alert.sh            # log even if the level is unchanged
DISK_ALERT_WARN_PCT=80 /home/zss/bin/disk-alert.sh        # threshold override
cat /home/zss/dsh-home/logs/disk-alert.log
```

**Cron.** Every 30 minutes: `*/30 * * * * /home/zss/bin/disk-alert.sh >/dev/null 2>&1`.
**Rollback.** Restore the pre-install crontab backup
`/home/zss/dsh-home/notes/crontab.bak-20261206T140144Z-before-disk-alert`, then optionally move
the script and artifacts aside. No DSH restart is needed.
**After an alert.** Follow the emergency procedure in section 7 of the retention policy.

## 6. DSH supervision and port checks

**Current state.** DSH runs under pm2, app `dsh` (`/home/zss/dsh-wrapper.sh --profile ssh-ws
--host 127.0.0.1 --port 18081 --no-open`). There is no systemd unit (`systemctl is-active dsh`
→ `inactive`, `is-enabled` → `not-found`); the systemd plan in `round18/supervision-prep.md`
was not executed (the plan note lived in the removed scratch tree).

```bash
PM2=/home/zss/.nvm/versions/node/v24.21.0/bin/pm2
$PM2 describe dsh            # status/pid/restarts (pm2 list may print only a preload line)
$PM2 jlist | head -c 500      # JSON form
ss -ltnpH 'sport = :18081'    # exactly one listener: the pm2 child
```

**Never stop, restart or kill `dsh` for cleanup** unless a task explicitly says so: every live
session (including this GUI) drops. `pm2 restart dsh` is not a rollback.

**Port guard / health check.** `/tmp/dsh-port-guard.sh [port]` (exit 1 when the port is in use)
and `/tmp/dsh-health-check.sh [url]` (HTTP 200 within 2 s). They are **ephemeral**: `/tmp` is
lost on reboot; their content was recorded in the removed scratch note `round18/supervision-prep.md` §4
(not in the repository — recreate them from this paragraph if needed).

## 7. Log rotation

- `/etc/logrotate.d/dsh-home-logs`: `/home/zss/dsh-home/logs/*.log` daily, `rotate 7`,
  `compress`, `copytruncate`, `maxage 7`, `su zss zss`.
- `/etc/logrotate.d/dsh-opencode-session-header`: weekly, `rotate 4`, `compress`,
  `copytruncate`, `maxage 7`.
- pm2-logrotate 3.0.1 (`~/.pm2`): `max_size 10M`, `retain 7`, `compress`, daily rotation.
- Check a config without rotating anything: `logrotate -d /etc/logrotate.d/dsh-home-logs`.
- Rollback: `gunzip` the archived startup logs, remove the two logrotate configs; for pm2:
  `pm2 uninstall pm2-logrotate` and restore `module_conf.json` from backup.
- Note: `copytruncate` + `notifempty` does not strongly bound one-shot `startup-*.log`;
  `maxage 7` is what expires them.

## 8. Data retention policy (normative)

The full policy (`data-retention-policy.md`: authority per class, never-delete list,
quarterly review, emergency procedure) is local-only round-18 evidence and is not part of the
repository. Its normative short form, the never-delete list:

```
/home/zss/dsh-home/storages/workspace.json
/home/zss/dsh-home/storages/schedule.json
/home/zss/dsh-home/sessions/**/session.v4.jsonl.zstd      # the only copy of a conversation
/home/zss/dsh-home/sessions/**/session.lock               # of a live process
/home/zss/dsh-home/attachments/**
/home/zss/dsh-home/sessions-archive/MANIFEST-*.tsv
/home/zss/dsh-home/sessions-archive/RESTORE-*.sh
/home/zss/dsh-home/relay-tee/tee.log                      # while the tee runs
/home/zss/dsh-home/logs/dsh-web.log
any log younger than 24 h; the newest backup set
```

## 9. Summrise hub on vm2 (2.1.0 installed; 2.2.0 group-host migration pending)

The host currently runs the 2.1.0-era hub as `summrise-hub.service` from
`/opt/summrise-hub/summrise-device` with data `/var/lib/summrise-hub`; the static mirror
`/var/lib/summrise` stays a separate tree and nginx serves the origin from loopback
`127.0.0.1:7736`. The 2.2.0 plan converts vm2 to the loopback-only group host (group control over
mesh RPC; no new nginx vhost in the canary) — see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) and
[RELEASE.md](RELEASE.md). The 2.1.0/M6 procedures were removed from the tree on 2026-12-17 (git
history only); do not run them as the 2.2.0 procedure.

| Task | Tool | Notes |
|---|---|---|
| Preflight / custody check | `scripts/deploy/hub-ceremony.sh --check` | flags, role, root anchor, seed/cert modes, cert epoch and 7-day lifetime; never prints secrets |
| Renew epoch certificate (7-day lifetime) | holder `--sign-subkey --from-cert <old cert>` → `hub-ceremony.sh --install-cert --epoch N` | do before expiry; a stale cert fails `--check`, `hub-acceptance` B2 and `hub-state` |
| Rotate epoch | `hub-ceremony.sh --bump --expect-epoch N --apply` with hub stopped | pre-place N+1 seed + holder-signed cert; dry-run first; restores `role.json` on refusal; restart after; no downgrade after any node confirms N+1 |
| Set / clear workspace mesh record (B-7) | `hub-ceremony.sh --set-mesh --broker <url> --pin <hex> [--pin <hex>]` / `--clear-mesh` with hub stopped (offline `--set-workspace-mesh`) | takes `control.lock` (`hub_store_locked` if running), requires hub-bound store, validates through `Workspace::set_mesh` (mesh crate policy, 1-2 pins), persists `workspace.json` atomically + one `workspace.mesh` audit row; no root anchor needed; never hand-edit; migration does not synthesize the record; `hub-acceptance.sh` C1 stays strict and B2 accepts only the verified post-import mesh delta |
| Hub state backup / restore | `scripts/deploy/hub-state.py backup|verify|restore` | backup refuses a running hub (`control.lock`), root seed, unknown custody files, stale cert; restore is dry-run unless `--apply`, `--force` archives replaced state to a sibling dir; kit is secret 0700/0600 |
| Deploy / roll back binary + unit | `scripts/deploy/deploy-hub.sh --deploy` / `--rollback --previous` | backs up binary + unit, updates release facts, polls `/health`, auto-rolls back on failure |
| Origin switch / rollback | `scripts/deploy/hub-nginx-switch.sh --to hub|console` | one active `proxy_pass` line, exact backup, `nginx -t`, reload, probe; `--restore <backup>` |
| Mirror/pointer check (historical 2.1.0) | `scripts/deploy/mirror-pointer.py --version 2.1.0 --origin https://console.saisi.online` | 2.1.0-only; do not run for the 2.2.0 canary; previous 2.0.50 retention; `--previous-version ""` after pruning |
| Acceptance / exposure | `hub-acceptance.sh` / `exposure-audit.sh` (deployment mode) | `--fixture` is test-only, never evidence; 9VH kit tools remain for rollback |
| Release shape (R1) | `device/release` `ROLES`: 8 roles / 22 assets (`launch,device,helper,desktop,hub,broker,relay,setup`); helper revision-9 (`49479614…`, 19,615 B); Linux `hub`/`broker`/`relay` from the `linux-artifacts` CI job | C5e's 3-role/12-asset interim and P2's 4-role/14-asset set are historical; D3 6/18 fallback only with recorded Lead approval; `candidate-check.py` 8/22 + 6/18; rollback keeps 2.0.50 16/16; release lane runs `scripts/rehearse-release.sh` / `scripts/publish-canary.bash` |
| Retire old 9VH console (Phase K) | `console-retire.ps1 -DryRun` / `-VerifyOnly` then `-ConfirmRetire` | only after S6 + soak; deletes the `SummriseConsole` task, moves `C:\SummriseConsole` to `C:\SummriseRollback\retired-<TS>\`, writes `retire.json`; prune `console|shell` mirror leaves and v2.0.50/v2.0.49 dirs only after the rollback window (kit held offline), verify no `summrise-console-staging` unit, then `mirror-pointer.py --previous-version ""`; C5e removed the console crate/scripts from the repo — rollback uses the 9VH kit and the retained 2.0.50 mirror, never a repo rebuild |

Do not restart DSH/cloudflared; do not hand-edit the pointer or a live control store; do not run the
old console and the hub against the same origin/state. C5e deleted the console crate and its routes;
the entry answers `/installer*` with a closed 404 and the page's installer action reads failed until
the M5/R1 page; the legacy on-disk names `console.json` (hub origin + mesh facts) and
`console-token.json` (0600 boot credential) are kept for 2.1.0. Known limits at 2.1.0: no STUN;
certificate renewal needs the holder every 7 days; `mirror-proof-entry.sh`/`smoke-*` are plain-HTTP
hub smokes (no TLS entry).

## Safety rules

1. **Never delete sessions.** `session.v4.jsonl.zstd` is the only record of a conversation.
   Move cold data to the archive with a manifest; delete only later, after a restore drill.
2. **Archive is restored, not re-created.** Roll back with `session-archive.sh restore
   --manifest MF --apply`; keep the manifest and `RESTORE-*.sh` for ≥ 90 days.
3. **Cache GC is quarantine-only.** No tool here deletes projection-cache bytes; rollback is
   `rollback.mjs`.
4. **Verify before delete.** File count, byte count and list hash must match the manifest; no
   manifest, no deletion.
5. **Exact paths only.** No wildcard `rm -rf`; guard variables with `${VAR:?}`; `readlink -f`
   and echo the resolved path before any recursive delete; put `timeout` on scans.
6. **One writer per path.** Take the tool's lock (`flock`) and never overlap archive, GC and
   prune runs on the same directory.
7. **Never restart DSH to clean up.** All readers tolerate missing files.
8. **No secrets in logs.** Do not print tokens or credentials when investigating.

## Release and restart window (2.0.47, 2026-12-06) — historical

Lessons from the 2.0.47 canary release and the DSH restart window. They are kept as host history,
not as the 2.2.0 procedure; the round-18 evidence tree they cite was removed in the 2026-12-17
cleanup (archive: `/home/zss/round18-archive-*.tar.zst`; git history for repository records).

- **Keep `main == tag` from tagging to finalize.** `scripts/finalize-release.py:119` requires
  `main == tag == source == draft_target` from a live GitHub snapshot. v2.0.47 was tagged at
  `99392dd7`; a docs-only PR then advanced main. Main was force-restored to `99392dd7` before
  the finalize, and the docs PR was re-merged afterwards. Do not push or merge to main again
  until the pointer is finalized. [`release-2.0.47-lead-decisions.md` §CRITICAL]
- **A finalize can outlive the 900 s wrapper timeout.** The wrapper was killed during
  public-asset re-verification, before it reported completion. Recover only by invoking the
  finalizer's own `MirrorClient.promote` - never hand-edit the pointer - then write the
  receipts (`result.json` state `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`,
  `pointer-promote.json`, `pointer-public.json`) and retire the stale lock so the next
  finalize is not blocked. [`release-2.0.47-record.md` §3;
  `evidence-2.0.47/release-final-t16ppcvn/result.json`; Lead]
- **pm2 owns DSH; never start a second instance.** DSH is pm2 app `dsh`; run `pm2 save`
  after any change, or a `resurrect` restores a stale definition and a second process fights
  for `127.0.0.1:18081` (`EADDRINUSE` crash loop). `pm2 restart dsh` drops every live session
  and is not a rollback. The 2026-12-06 restart answered HTTP 200 after 13 s, from a detached
  restart+verify+auto-rollback script. [`dsh-supervision-plan.md`;
  `window-execution-20261206.md`]
- **Back up `.git` and the session store before fsck; fsck needs the corrected plan.** The
  window plan was reviewed READY-WITH-FIXES with 6 HIGH issues, among them: the backups sit
  on the same ext4 filesystem being checked, the GRUB rescue entry becomes the boot default,
  and there is no space abort rule. Copy one off-filesystem set (`.git` ~137 MB, session
  store ~610 MB) with a sha256 manifest first; the `.git` restore drill passed for fidelity
  but faithfully reproduced the known corruption. [`fsck-plan-review.md` §0/§2;
  `git-backup-l1.md`; `git-restore-drill.md`; `session-store-backup.md`]
- **The window scripts live in round18, not in the repository.** `window-staging/` (lib
  patches, `finalize-env-2.0.47.sh`, `dsh.service`, `rollback-to-manual.sh`),
  `scripts/session-archive.sh`, `scripts/mask-scan-2047.sh`, `scripts/masking-scan-2047.sh`.
- Retention and disk alert stay as documented in §5 and §8; the normative policy is
  `data-retention-policy.md`.
