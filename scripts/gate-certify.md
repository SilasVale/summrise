# gate-certify — certify a console gate on a quiet host

`scripts/gate-certify.sh` wraps a heavy console gate (or screenshot) so a result can be attributed
to the code instead of the host:

- **load guard** — reads `load1` and the core count and refuses to start (exit 3, named `SKIP` line)
  when the load is above `--load-max` / `CONSOLE_GATE_LOAD_MAX`; unset means no guard (CI unchanged).
  It is evaluated before queuing, again before each attempt, and at the actual start after the lock
  and memory wait, so a queued run or a retry cannot begin on a host that has since become busy; the
  `SKIP` line and the evidence carry the load at which it refused;
- **one at a time** — runs the command through `scripts/gate-resource-guard.sh --lock <lock>`, so
  only one browser/motion/destructive gate or screenshot owns the slot;
- **whole-gate retries** — `--attempts N` retries a failed gate (not exit 3) with a fresh artifact
  directory per attempt; partial/from-the-middle resume is deliberately not offered;
- **evidence** — records the root, `git -C <root> rev-parse HEAD`, `dist/index.html` sha256, the
  wrapper-start load, cores, `MemAvailable`, start/end times, the per-attempt table and the load at
  each attempt's actual start (`load1-at-start`) in the attempt log and in `--summary`.

The wrapper never writes into the tested worktree (artifacts go to `--artifacts` / the tmp dir, and a
`--summary` or `--artifacts` path inside `--root` is refused), never pushes, and does not change the
gates, `package.json`, or `.github/workflows/ci.yml`.

## When to run

The thresholds are the same as `browser-gate-load-analysis.md` §5 (2026-12-15): on this 6-core host
the browser gate failed 20+ times at load1 28–105 and passed at load1 0.2–0.4.

| load1 (6 cores) | verdict | use |
|---|---|---|
| ≤ 6 (≤ 1× cores) | **certification run** | the only basis for "the gate is green" |
| 6–12 (>1×, ≤2×) | diagnostic run | may inform, must be labelled non-certifying |
| > 12 (> 2×) | refuse | do something else; do not spend the time |
| any load with another gate/chrome running | refuse | serialise first; the `--lock` waits for the slot |

The `--load-max` value is a hard guard, not a classifier: pass the certification limit (`--load-max 6`
here, or `--load-max 12` for a diagnostic). `--load-max=` / `--load-max ""` / an empty
`CONSOLE_GATE_LOAD_MAX` are refused (exit 2), never treated as "no guard". A passing run reports the
load it actually saw at start (`load1-at-start`, after the lock wait), and that is the reading the
certification criterion uses; the wrapper-start `load1` stays in the summary for comparison.

### 30-second preflight (same as the analysis §5.2)

```bash
uptime; nproc; free -g; df -h /dev/shm
pgrep -af 'browser-gate|motion-gate|destructive-journey|screenshot\.mjs' || echo 'no other gate'
pgrep -fc chrome || echo '0 chrome'
```

Require: load1 ≤ the limit you are about to pass; no other gate running; `MemAvailable` ≥ 4 GB;
`/dev/shm` free ≥ 1 GB. Set the node toolchain and clock for the gate, and drop the DSH preload:

```bash
export PATH="$HOME/.nvm/versions/node/v22.23.1/bin:$HOME/.cargo/bin:$PATH"
export TZ=UTC
unset NODE_OPTIONS
```

## Usage

```text
scripts/gate-certify.sh [--root DIR] [--label NAME] [--attempts N] [--load-max X] \
  [--lock NAME] [--min-mib N] [--timeout S] [--artifacts DIR] [--summary FILE] -- <command...>
```

Run it from the worktree/branch that carries the wrapper (e.g. `fix/gate-certify`, or `main` once it
lands) and point `--root` at any worktree you want to certify. **The command runs with `--root` as its
working directory**, so relative paths below (`device/console-page/web`, `npm run …`) refer to the
tested tree, not the wrapper's tree.

| option | default | meaning |
|---|---|---|
| `--root DIR` | `$PWD` | tested worktree: evidence root and command cwd |
| `--label NAME` | root basename | label in the artifact dir and summary |
| `--attempts N` | `1` | whole-gate attempts; CI-like single run by default |
| `--load-max X` | unset (env `CONSOLE_GATE_LOAD_MAX`) | reject load1 > X; CLI beats the env var; empty (`--load-max=`, `--load-max ""`, `CONSOLE_GATE_LOAD_MAX=`) is a usage error (exit 2) |
| `--lock NAME` | `gate` | slot for `gate-resource-guard.sh`; `gate` is the shared gate/screenshot slot |
| `--min-mib N` | `1536` | `MemAvailable` floor passed to the guard |
| `--timeout S` | `600` | seconds the guard waits for memory |
| `--artifacts DIR` | `${TMPDIR:-/tmp}/gate-certify` | root for per-attempt output |
| `--summary FILE` | — | write the evidence summary |

### `gate:browser` (certification run)

```bash
WT=/mnt/build/wt-int1
scripts/gate-certify.sh \
  --root "$WT" --label "stage1-$(git -C "$WT" rev-parse --short HEAD)" \
  --attempts 2 --load-max 6 --lock gate \
  --summary /tmp/gate-certify-stage1.summary \
  -- bash -c 'cd device/console-page/web && npm run gate:browser' \
  2>&1 | tee /tmp/gate-certify-stage1.log
echo "EXIT=${PIPESTATUS[0]}"
```

`PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` is optional; the gate finds Playwright's installed Chromium or
the newest intact revision under `~/.cache/ms-playwright` itself.

### `gate:device` (device-origin gate)

```bash
export SUMMRISE_CONSOLE_GRANT_KEY=48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd
export GATE_DEVICE_BIN="$WT/device/target/debug/summrise-device"   # built with the pin
export PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH="$HOME/.cache/ms-playwright/chromium-1228/chrome-linux64/chrome"
scripts/gate-certify.sh --root "$WT" --label "device-gate-$(git -C "$WT" rev-parse --short HEAD)" \
  --attempts 2 --load-max 6 --lock gate --min-mib 1536 --timeout 600 \
  --summary /tmp/gate-certify-device.summary \
  -- bash -c 'cd device/console-page/web && npm run gate:device' \
  2>&1 | tee /tmp/gate-certify-device.log
echo "EXIT=${PIPESTATUS[0]}"
```

The gate boots its own throwaway hub and local fixtures under `CONSOLE_GATE_ROOT` (gate-certify
exports a fresh directory per attempt), so it needs no console binary and no host action. It prints
`GATE:DEVICE FAIL <leg>:<phase> <reason>` on failure and leaves `failure-<leg>.json`/`.png` plus the
server logs in the attempt's artifacts directory; `GATE:DEVICE OK` is the pass line. A pass in
`gate:certify`'s summary carries the attempt's `load1-at-start` like the other gates.

### `gate:motion` / `gate:destructive` / `screenshot.mjs`

```bash
# motion gate
scripts/gate-certify.sh --root "$WT" --label "stage1-motion" --attempts 2 --load-max 6 --lock gate \
  --summary /tmp/gate-certify-motion.summary \
  -- bash -c 'cd device/console-page/web && npm run gate:motion'

# destructive journeys (six operator journeys; local only)
scripts/gate-certify.sh --root "$WT" --label "stage1-destructive" --attempts 2 --load-max 6 --lock gate \
  --summary /tmp/gate-certify-destructive.summary \
  -- bash -c 'cd device/console-page/web && npm run gate:destructive'

# rendered gallery (tag is the first argument to screenshot.mjs)
scripts/gate-certify.sh --root "$WT" --label "stage1-shot" --attempts 1 --load-max 6 --lock gate \
  --summary /tmp/gate-certify-shot.summary \
  -- bash -c 'cd device/console-page/web && node scripts/screenshot.mjs stage1-7e318a39'
```

Per attempt the wrapper exports fresh, not-yet-created output directories so a retry never collides
with the previous attempt's artifacts (browser-gate and motion-gate call `mkdir(OUT)` without
recursive, so the path must not exist):

| variable | value | consumer |
|---|---|---|
| `CONSOLE_GATE_ROOT` | `<run>/attempt-N/artifacts` | `browser-gate.mjs`, `motion-gate.mjs` (profile, `inputs.json`, screenshots) |
| `DESTRUCTIVE_OUT` | `<run>/attempt-N/artifacts/destructive` | `destructive-journey.mjs` |
| `CONSOLE_SHOT_ROOT` | `<run>/attempt-N/artifacts/shots` | `screenshot.mjs` (gallery at `<root>/<tag>`) |
| `GATE_CERTIFY_RUN_DIR`, `GATE_CERTIFY_ATTEMPT` | run dir, 1-based attempt | diagnostics / custom commands |

`CONSOLE_GATE_ROOT` is overridden even if the caller set it: each attempt must own a fresh
directory. (The defaults outside the wrapper are unchanged: browser-gate still puts its profile on the
roomiest tmpfs when `CONSOLE_GATE_ROOT` is unset, and `screenshot.mjs` still writes
`/tmp/console-react-shot/<tag>/`.)

## Exit codes and retry semantics

| exit | meaning |
|---|---|
| command's exit code | a successful attempt (0), or the **last failed attempt** when every attempt fails |
| `3` | **SKIP**: the load guard refused an attempt before the command started (wrapper start, after the lock wait, or before a retry), or the command itself exited 3 (e.g. its own load guard) — never retried |
| `2` | usage/configuration error (bad option, missing root, summary inside root, …) |

On a load-guard SKIP the command does not run and the wrapper prints the exact line

```text
gate-certify: SKIP — host load <load1> on <cores> cores exceeds <X>
```

and exits 3. `<load1>` is the reading at which the guard refused: the wrapper-start reading (no
artifact directory is created — `artifacts=not-created`, `attempts-run=0`), the per-attempt reading
before a retry, or the reading at the actual start after the lock and memory wait (a run directory
already exists and the refused attempt is recorded as `gate-certify: attempt N skipped=load-guard
load1-at-start=… load1-at-start-source=…`). A load-guard SKIP is never retried. `attempts-run`
counts only attempts whose command actually began. A failed attempt (any exit other than 0 and 3) is
retried with a fresh artifact directory until `--attempts` is exhausted; the summary records every
attempt and every refused attempt.

## Reading the summary

`--summary FILE` receives the evidence block (also kept at `<run>/summary.txt`, and the header is
written at the top of every `<run>/attempt-N/attempt.log`). Every line is `gate-certify: key=value`:

| line | meaning |
|---|---|
| `root`, `head`, `html-sha256` | tested worktree, `git -C <root> rev-parse HEAD`, `device/console-page/web/dist/index.html` sha256 (`unavailable` when absent/not a repo) |
| `load1`, `load1-source`, `cores`, `cores-source`, `mem-available-mib` | readings at wrapper start (`proc`/`uptime`/`nproc`/…, or `env`/`file` for the test overrides) |
| `load1-at-start`, `load1-at-start-source` | the load at the actual start (after the lock and memory wait) of the last attempt whose command ran, or the load at which the guard refused an attempt before it started; source `env`/`file`/`proc`/`fallback`, or `pre-lock` if the guard stopped before the start shim could record. **This is the certification reading.** |
| `load-max`, `load-max-source` | effective limit and whether it came from `cli` or `env`; `unset` means no guard |
| `attempts`, `attempts-run` | budget and how many attempts actually ran |
| `lock`, `min-mib`, `guard-timeout`, `guard` | values passed to `gate-resource-guard.sh` |
| `started`, `ended`, `duration` | UTC timestamps and wall-clock seconds |
| `artifacts` | run directory (`not-created` on a load-guard SKIP) |
| `attempt N exit=… wait=… run=… duration=… load1-at-start=… load1-at-start-source=… ended=… console-gate-root=… log=…` | attempt table. `wait` is the time before the command actually started (lock queue + guard memory wait); `run` is the command's time; `load1-at-start`/`load1-at-start-source` are the load read and its origin when the command actually began, after waiting; `ended` is the attempt's UTC end time; `log` is the captured attempt log |
| `attempt N skipped=load-guard load1-at-start=… load1-at-start-source=…` (plus `wait`/`duration`/`log` when the attempt had already queued) | an attempt the guard refused before the command started (a busy lock wait or a retry); `attempts-run` does not count it |
| `reason`, `result`, `exit` | `ok` / `attempts-exhausted` / `load-guard` / `command-exit-3` / `signal`; `PASS`/`FAIL`/`SKIP`; process exit |

The last stderr line is the one-line verdict, e.g.
`gate-certify: PASS — label=stage1-7e318a39 root=/mnt/build/wt-int1 exit=0 attempts=1/2 duration=145s load1-at-start=0.34 load1=0.34 cores=6 log=…`.
`load1-at-start` is the certification reading; `load1` is the wrapper-start (pre-lock) reading, kept
beside it so a queued run's start-state change is visible. A load-guard SKIP's last line is always
the exact `SKIP — host load … exceeds …` line above.

Only a `PASS` with `load1-at-start ≤ 1× cores` counts as "the gate is green"; the wrapper-start
`load1` is context, not the criterion (a run may start quiet and end busy, or queue on a busy host).
Anything else is `inconclusive (load N)` or a real failure; attribute a low-load failure with the
analysis §5.4 table and keep the attempt log and artifacts (`failure.png`, `rendered.json`,
`inputs.json`).

## Relationship to CI and the other gates

CI is unchanged: the `console-web` job still runs `npm run typecheck`, `npm test`,
`node --test scripts/test-guard.node.mjs`, `scripts/build-web.sh --check` and `npm run gate:browser`
directly. Nothing in CI calls this wrapper. Its defaults mirror a single plain run (`--attempts 1`,
no load limit); the guard only serialises against other runs that use the same lock. The wrapper does
not weaken assertions, does not change wait scaling or the gate scripts, and does not replace the
load-aware hardening on `fix/browser-gate-timeouts` — it makes a run's host conditions explicit so a
red at high load is not misattributed to code.

## Tests

```bash
node --test scripts/gate-certify.test.mjs
```

The regressions use fake gate scripts and the real `gate-resource-guard.sh` (with `--min-mib 0` and a
unique `--lock`); they start no browser. They cover: load-guard SKIP without running the command;
the guard re-evaluated at the actual start after a held lock wait (queued at 0.5, refused at 9, the
command not run, the exact SKIP line and `load1-at-start` in the summary); a retry refused when the
load rose after the previous attempt; env-vs-CLI priority and strict comparison; empty `--load-max=`
/ `--load-max ""` / empty `CONSOLE_GATE_LOAD_MAX` refused with exit 2; retry failure→success and
failure→failure; fresh `CONSOLE_GATE_ROOT` per attempt; exit-code passthrough; exit 3 not retried;
summary evidence (`load1` vs `load1-at-start`, attempt table, skipped attempt); refusal to write
inside the tested root; usage errors; one-at-a-time lock serialisation; and the recorded lock wait.

Test/ops overrides (unset in normal runs, shown in the summary as `load1-source=env` /
`load1-source=file` / `cores-source=env`): `GATE_CERTIFY_LOAD1`, `GATE_CERTIFY_LOAD1_FILE` (read
afresh on every reading — wrapper start, each attempt, and the actual start after the lock wait, so
a test can model a host that becomes busy while queued), `GATE_CERTIFY_CORES`,
`GATE_CERTIFY_GUARD`.
