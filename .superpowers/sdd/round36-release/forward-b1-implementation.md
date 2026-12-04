# Forward B1 — implementation evidence (task-429)

Date 2026-12-04. Implementer `forward-b1`. Taskbook: `.superpowers/sdd/round36-release/taskbook-supervised-forward-b.md` (rev2 APPROVED), B1 section only (lines 253–257).

## Base / isolation

- Base: `origin/main` = `681185e72f91ea8d1d3181b8273bd031f79b71a8` (verified at start; `936e9d01` is its ancestor, so the taskbook's rev2 anchors hold).
- Worktree: `.superpowers/worktrees/forward-b1`, branch `feat/forward-b1`; SINGLE writer on `device/` in this scope. No push.
- Task-429 claimed at revision 1 → owner `forward-b1` (revision 2). Overlap with task-425 is only advisory: task-425 writes `panel.rs`/`panel_workspace.rs`/`assets/*` (B2); this change does not touch them.

## TDD: RED → GREEN (watched, not asserted)

1. `forward_events::tests::a_cancellation_suppresses_a_failure_and_yields_one_stopped_row`: with the pre-B1 precedence (a failure with a cancellation still emitted) RED = `left: Some((Failed, Cancelled))`, `right: None`. Restoring the precedence rule → 5/5 GREEN.
2. `event_log::tests::rotation_keeps_one_generation_under_the_cap`: with rotation disabled RED = `left: "{\"n\":1}\n{\"n\":2}\n"`, `right: "{\"n\":2}\n"`. Restored → 3/3 GREEN (a too-large test cap was also corrected: 18 bytes fit under 20, cap changed to 15).
3. `forward_allowlist::tests` (3 tests): with fail-open `permits()` RED = 3 failed (absent/malformed, listed-IP, future-version). Restored fail-closed → 3/3 GREEN.

## What B1 delivered

- **Closed sets + 8-key row** (`capabilities/forward_events.rs`): 6 events / 4 health / 12 reasons (incl. `policy`); all 8 keys present, `run_id: null`; unknown future reason → `unspecified`, `policy` never collapses; no `via`/`target`/`auth`/`host_key`/`last_error` in the log. `EmissionGate` = one row per `(event, health, restarts)` change; typed `ProbeVerdict` carries the observed failure half; `resolve()` gives cancellation precedence (one `stopped`/`cancelled`, no `failed`/`cancelled`).
- **Process-wide append lock + synchronous write** (`event_log.rs`): one mutex across rotate/open/one `write_all`; forward and update writers routed through it (other writers are B2 hardening). `stop_all()`/`remove()`/mid-loop cancel write `stopped` synchronously before any token cancel and before the composed hook returns; gate makes it one row per generation; an already-`failed` rule emits none. `restart::run_steps` made crate-visible so the composed priority-0 step can be run in-process without exiting the test process.
- **Allowlist + real target dial + hand-edit validation** (`capabilities/forward_allowlist.rs`, `forward.rs`): `<data>/forward-allowlist.json`, owner intent, version 1, literal IPs only; absent/unreadable/malformed/future = empty (fail closed); loopback always allowed. Checked at add, on load (row displayed with `last_error`, never dialed) and again before each dial; `health.target` checked with the same list so a divergent target is refused with typed `policy`. A divergent `health.target` is dialed through its own bounded `direct-tcpip` channel inside one timeout/cancel `select!`, with typed transport/auth/host_key/timeout/probe verdicts; a `#[cfg(test)]` gate lets CI observe the verdict without sshd (real sshd remains the authority).
- **Prefix reader + surfaces** (`store.rs`, `capabilities/state.rs`, `http.rs`): `Store::tail_events_with_prefix(prefix, limit)` with a thin update wrapper; additive `forwardEvents` in `state.get` and `/api/panel`, `null` on unreadable log; legacy rows untouched. PanelFacts HTML field is B2 visibility and was NOT touched (also task-425's file).
- **B0 wire shape** (`forwardApi.ts`, `ForwardRules.test.tsx`, `browser-gate.mjs`, `motion-gate.mjs`): canonical flat array of flat rows, `{rules:[{state:{…}}]}` tolerated without inventing fields; schema test pins both shapes and rejects `{}`; old test that asserted a flat array was unreadable was updated to the canonical contract.

## Changed files

`device/device/src/capabilities/{forward.rs,forward_events.rs(new),forward_allowlist.rs(new),mod.rs,state.rs}`, `device/device/src/{event_log.rs(new),main.rs,restart.rs,store.rs,http.rs}`, `device/console/web/src/{forwardApi.ts,ForwardRules.test.tsx}`, `device/console/web/scripts/{browser-gate.mjs,motion-gate.mjs}`, this evidence file. No `panel.rs`, no `core/src/state.rs`, no launch/nginx/bridge/journal, no state migration.

## Gates (exact commands, results)

| Gate | Result |
|---|---|
| `cargo test … -p summrise-device --lib` | exits 101: "no library targets found" — this crate is a binary (`#[cfg(test)]` in `main.rs`). The taskbook's named gate cannot apply; real unit target used below. |
| `cargo test --manifest-path device/Cargo.toml -p summrise-device --offline -j2 forward` | **50 passed, 0 failed** (30 existing forward + 14 B1 + 5 event-schema + 3 allowlist + prefix-reader test). One `half_dead_restart_is_bounded…` timing flake observed once under load; rerun clean. |
| Full `cargo test` (via `scripts/check.sh`) | **1201 passed, 19 failed, 2 ignored**; all 19 are Chrome-launch tests (`capabilities::browser::*`, `http::tests::panel_browser_api::*`, `mcp::tests::browser_tools_round_trip…`), failing with `chrome … SIGABRT … credentials.cc:131 Check failed: . : Permission denied`. Verified identical at base `681185e7` → pre-existing environment limit, not B1. |
| `cargo fmt … --all -- --check` | exit 0 (after `cargo fmt … --all` applied formatting). |
| `cargo clippy --offline -j 2 --manifest-path device/Cargo.toml -p summrise-device --all-targets -- -D warnings` | exit 0. |
| `npm --prefix device/console/web test` | **1922 passed, 0 failed** (94 files). |
| `npm --prefix device/console/web run typecheck` | exit 0. |
| `npm --prefix device/console/web run gate:browser` (with installed Chromium, after `npm run build`) | **PASS — 283 steps**, no secret, flat fixture row drawn. |
| `node --test scripts/panel-workspace.test.mjs scripts/device-ui-semantic.test.mjs` | fails at base too (`document.addEventListener is not a function`, 26 occurrences in the pristine `681185e7` checkout) — pre-existing mock gap, no B1 file involved. |
| `cargo test … --test forward_wire -- --ignored` | fails at start: `SUMMRISE_FORWARD_VIA` unset. This is the B2 real-sshd e2e harness; B1 CI uses the mock direct-tcpip gate instead. |
| `scripts/check.sh` | stops at the 19 pre-existing Chrome-launch failures above; fmt/clippy and all non-Chrome device tests passed before that. |

Environment notes: `cargo` needed `$HOME/.cargo/bin` on PATH; console `node_modules` created with `npm ci` plus `npm install-scripts approve esbuild` (the resulting `package.json` change was reverted — environment only). Browser gate needed `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH`; Rust browser tests need a sandbox-capable Chrome (`SUMMRISE_CHROME`) and cannot run in this container, at base or with B1.

## Out of scope (per user / taskbook B2)

Panel/console health chips and S5 tokens, PanelFacts HTML tail, real-sshd e2e with `SUMMRISE_FORWARD_*` env, update/restart/service-stop device proof on DESKTOP-9VH92BJ / 84T, full migration of the other `events.jsonl` writers to the lock, bridge reverse, shared host state, and any `panel.rs`/`state.json` schema change.
