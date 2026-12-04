# Gate memory and process hygiene

Local/CI runbook for memory-heavy gates on the Summrise host. These helpers wrap
gates; they do **not** change gate semantics or thresholds.

## Why

The host has ~8.8 GiB RAM (3 GiB swap) and the DSH harness itself occupies
~1.4 GB. The main memory risks are concurrent headless Chrome instances and
`cargo` builds. Killing a gate parent with SIGKILL can leave an orphaned Chrome
tree (one observed run: 34 processes, oldest ~6 h, some in `D` state needing a
KILL of the root before its children die).

## Thresholds and defaults

| Setting | Default | Meaning |
| --- | --- | --- |
| `MemAvailable` floor | 1536 MiB | Gate starts only when `/proc/meminfo` reports at least this much. |
| Wait timeout | 300 s | Fail non-zero if the floor is not reached in time. Applies to the memory wait, **not** to acquiring the flock. |
| Poll interval | 2 s | How often `MemAvailable` is re-read while waiting. |
| TERM grace | 5 s | Time between TERM and KILL for stray browser processes. |
| Orphan age | 10 min | `kill-orphan-browsers.sh` only touches browsers older than this. |
| Orphan match | see below | `ppid==1`, exact executable basename, known profile prefix, `etime > 10m`. |
| Real sweep | `--force` | A non-dry run refuses without it; `--dry-run` never signals. |

On timeout the guard prints the current `MemAvailable` line and the whole
`/proc/pressure/memory` (`some`/`full` averages) to stderr before exiting
non-zero — that is the diagnostic to paste into an incident note. Pressure is
informational; the `MemAvailable` floor is the only start condition.

## Serialisation policy

- Default: all memory-heavy work shares `/tmp/summrise-gate.lock` via `flock`.
  Both browser gates and `cargo` builds use that same default lock, so one
  holder at a time. This is the recommended setting on this host.
- `flock` is held while waiting for memory, so a waiter occupies the slot
  rather than letting a second gate race in. The `--timeout` clock starts only
  after the lock is held.
- At most **one browser gate and one cargo build** may run concurrently; with
  the default single lock there is only one memory-heavy gate in flight at all,
  which is the safer interpretation on 8.8 GiB. Verified: two concurrent guards
  with the same lock had zero overlap (cargo ended before browser started).
- `--lock NAME` creates a separate slot (`/tmp/summrise-gate-NAME.lock`) only
  for work that is provably light, or for an explicitly isolated lane. An
  absolute path is used verbatim. Do not use it to dodge the memory floor, and
  do not give a `cargo` build its own lock without accepting the extra memory
  risk.
- If `flock`, `setsid`, `ps` or `sleep` are missing the tools warn and degrade
  to best effort instead of failing with a cryptic error; a missing `flock`
  means there is no serialisation, so treat that as an incident.
- The lock descriptor is closed in the command's wrapper, so an orphaned
  Chrome tree cannot keep the slot locked after the guard exits.

## Orphan sweeper matching

`kill-orphan-browsers.sh` deliberately does **not** match a cmdline substring.
A root must satisfy all of:

1. `ppid == 1` (reparented to init, so no live gate owns it) and not a zombie;
2. the executable basename is exactly `chrome`, `chromium`,
   `chrome-headless-shell` or `chrome.exe` (case-insensitive);
3. if the cmdline carries `--user-data-dir`, its path must begin under a temp
   prefix `summrise`, `ms-playwright` or `gate` (e.g.
   `/tmp/summrise-gate-*`). A profile without such a prefix is skipped — set
   `SUMMRISE_ORPHAN_PROFILE_PREFIXES=panel-label:other-task` (colon-separated)
   to include task-specific profiles such as `/tmp/panel-label-before-profile`;
4. `etime > 10 minutes`.

This closes the observed false positive where the substring `chrome` in
`/tmp/chrome148-cargo-target/debug/summrise-device` made a cargo binary look
like a browser. The same exact-basename rule is used by the guard's in-group
descendant sweep, so a `node`/`bash` process whose script path mentions
`chrome148` survives it.

Always read `--dry-run` first; it prints every candidate and sends no signal.
A real run with candidates requires `--force`; without it the script exits
non-zero and lists nothing to signal (with zero candidates it exits 0, having
done nothing). `--dry-run --force` still sends no signal (dry-run wins).
The first pass TERMs roots, waits up to 5 s, then KILLs survivors and makes one
bounded pass for children newly reparented to init.

## Local use

```bash
# Run a browser gate through the guard (defaults are fine locally):
scripts/gate-resource-guard.sh -- node scripts/device-ui-browser.mjs --acceptance \
  --out .superpowers/sdd/acceptance.json

# A cold cargo build also uses the default shared lock:
scripts/gate-resource-guard.sh --timeout 600 -- cargo test --workspace

# Inspect before reaping stale browsers, then confirm explicitly:
scripts/kill-orphan-browsers.sh --dry-run
scripts/kill-orphan-browsers.sh --force
```

The command runs via `setsid` in its own session/process group. TERM or INT to
the guard is forwarded to that whole group; after the command exits, any
surviving browser process in that group gets TERM, then KILL after 5 s. The
guard's exit status is the command's status. If the command ignores the
forwarded signal, the guard sends a group KILL after the grace window.

## CI use

CI wiring lives in `.github/workflows/` and is owned by a separate task. When
that wiring lands, wrap each memory-heavy step rather than editing the gate:

```yaml
- name: Device UI acceptance gate
  run: scripts/gate-resource-guard.sh -- node scripts/device-ui-browser.mjs --acceptance --out out.json
```

Run `scripts/kill-orphan-browsers.sh --dry-run` then `--force` at job start on a
shared/self-hosted runner to clear residue from a previous hard-killed job.
CI containers without `/proc/pressure/memory` still work: the guard reports
`unavailable` for that line; the `MemAvailable` floor is read from
`/proc/meminfo`. Keep the lock path inside a writable temp dir shared by the
steps that must serialise (set `--lock /path/on/shared/volume` if jobs do not
share `/tmp`).

## Verification

```bash
bash -n scripts/gate-resource-guard.sh scripts/kill-orphan-browsers.sh
command -v shellcheck >/dev/null && shellcheck scripts/gate-resource-guard.sh scripts/kill-orphan-browsers.sh
bash scripts/test-kill-orphan-browsers.sh          # allowlist + --force + detached ppid==1 fakes
scripts/gate-resource-guard.sh --help
scripts/gate-resource-guard.sh --min-mib 999999 --timeout 1 -- true   # rc!=0 + pressure diagnostic
scripts/kill-orphan-browsers.sh                     # rc!=0: refuses without --force
scripts/kill-orphan-browsers.sh --dry-run
scripts/gate-resource-guard.sh -- sh -c 'echo guard-ok; exit 7'       # rc=7
```
