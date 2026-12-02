> STATUS (2026-12-02): code-complete + APPROVED at 1eeb704d; gate PASS; unpushed/unmerged.

# Local Workspace Trust Boundary Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give the single-operator console one workspace-ownership check shared by every server entry (devices, enrollment codes, tokens, captures, streams, audit/journal and MCP proxying), and prove with a server-side two-workspace denial matrix that a guessed, stale or replayed credential/address cannot reach another workspace's device or data — while the operator's existing local path stays byte-for-byte unchanged.

**Architecture:** Design-first. Task 1 writes the required design doc and lands the `workspace.rs` contract (a persisted random local `WorkspaceId`, a `Principal`, and named denial codes); Tasks 2–7 add an *additive* `*_for(...)` ownership-aware API to each existing module and keep the old signature as a thin wrapper that supplies the local workspace, so each task compiles and tests on its own before the router is rewired; Task 8 switches the console's HTTP handlers to the owned APIs, adds the end-to-end denial matrix in `device/console/tests/`, and runs the Node/browser parity gates. This is deliberately **local trust only** — no hosted signup, no multi-tenant onboarding, no Cloudflare deploy, no claim of M1 hosted readiness.

**Tech Stack:** Rust 2021 (`summrise-console`, axum/tower, serde, rand_core, sha2), in-process HTTP tests with `tower::ServiceExt` and a real loopback WebSocket for the device channel, Node `vitest`/`tsc` + `scripts/check-console-logic.mjs` + `device/console/web/scripts/browser-gate.mjs` for page parity.

**Spec:**
- `docs/superpowers/plans/2026-11-23-user-first-product-roadmap.md` — Task 2 (`:49-59`), Global Constraints (`:18`) and Review Focus #2/#4 (`:29`, `:31`): "所有服务端入口共享工作空间归属检查"; the two-workspace refusal cases; "不以同进程两个列表代替隔离证明".
- `docs/PRODUCT.md:19-27,92-103` — one operator, a handful of real machines, explicitly **not** multi-tenant/hosted; design rules 7 and 10 (a refusal names the next step; every addition names what it replaces).
- `docs/superpowers/specs/2026-11-28-autonomous-project-loop-goal.md:45-52,58-66` — priority #1 is "安全、隔离、授权、密钥与数据边界"; hard constraints forbid deploying, merging, leaking secrets and reporting unknown as success.
- **Produced by Task 1:** `docs/superpowers/specs/2026-12-01-local-workspace-trust-boundary-design.md` — the design artifact the roadmap names at `:51`, re-scoped to local trust. Executors read it together with this plan before Task 2.

## Workstream choice and evidence

**Picked: scout candidate 3 (rank 3), re-scoped to LOCAL workspace trust.** Ranks 1 and 2 are in flight and out of scope: Panel Stage 3 is `.superpowers/worktrees/panel-stage3` (Tasks 1–6 approved, Task 7 in flight; `V1-CLOSURE-SUMMARY.md:87-95`), and helper H1 is the helper lanes + `helper-integration` @`023eb142` (`2026-12-01-next-workstream.md`). The remaining scout candidates are quick wins (QW1 launch fix is a one-commit S task with a test already sitting in the dirty main tree; QW2 is ledger rulings with **no code**) or debt already parked with an explicit ruling (`final-review-2.md` residuals; canary Task 8 is NO-GO pending four operator confirmations, `V1-CLOSURE-SUMMARY.md:32-45`). None of them is a 6–10 task workstream. Rank 3 is the only remaining candidate that changes a security boundary — the loop's #1 priority.

- **User-visible value now.** The console is one operator's page, but every server entry is a global map with no ownership check: `device/console/src/http.rs:115-161` holds global `devices`, `tokens`, `codes`, `captures`, `channels`; `:319-419` mounts 30+ routes. `device/console/src/auth.rs:1-10` documents a single token and one session, with **no workspace on the session**; `device/console/src/access.rs:31-34` reads a verified Access `email` claim but never turns it into a principal. Today a valid cookie plus a guessed device id, capture id, journal cursor or MCP device argument is enough to read another device's data — the operator's own "watch and take back the keyboard" surface (`docs/PRODUCT.md:61-65`) is wider than the operator intends.
- **Risk.** Lower than the hosted version: no product ruling is needed because the local reframe *is* the product (`PRODUCT.md:21-27,94-103`); there is no network trust anchor to deploy and no new identity provider. The risk is cross-cutting code churn in a single 8,640-line file (`http.rs`) and migration of on-disk registries — bounded by additive `*_for` APIs and the compatibility task below.
- **Effort.** **L** overall (design S/M + six enforcement slices S/M + edge + matrix M), matching the scout's estimate. Each slice is one module and one test target, so a reviewer can reject any one without disturbing the others.
- **Why the reframe is mandatory.** The roadmap's Task 2 is explicitly an *official hosted* gate and its required design doc does not exist; `PRODUCT.md:25-27,96` says the product is not for multi-tenant teams or hosted sandboxes. This plan therefore lands the **local** ownership seam and the **server-side denial matrix** only. It does not trust a self-reported email, does not open an official entry, and does not claim the M1 hosted gate is met. Hosted onboarding remains a separate product ruling and milestone. If the controller rules that even the local seam is out of scope, stop at Task 1 and hand back the design doc — do not continue into source edits.

## Dependency and execution precondition

Written against main HEAD `8a6092cf`. Create a fresh worktree with `superpowers:using-git-worktrees` before Task 1. **Do not touch** `.superpowers/worktrees/panel-stage3`, any `helper-*`, or any `kiln-*` worktree. Do not move the dirty main-tree helper/QW1 WIP; leave `docs/superpowers/plans/2026-12-01-*.md` and the untracked specs alone.

The host is shared with active implementers. Before every cargo command require `ps -eo comm | grep -cE '^(cargo|rustc)$'` = `0`; use `--offline -j 2`, never `--release`. No push, no merge, no deploy, no device upgrade, no Cloudflare change. `http.rs` has **sequential** owners: Task 2 edits `:276` and `:2073-2085`, Task 4 edits the `enroll` handler at `:2739`, Task 8 edits the route/handler block `:319-419` and every handler named in Task 8. Never two writers in that file at once.

## Global Constraints

- One operator, one local workspace by default; the product remains free, local-first and self-hostable (`PRODUCT.md:15,21-23`; roadmap `:15-16`).
- The workspace id is a random 16-byte value persisted once at `<data>/workspace.json` through `store::write_json_atomic_without_backup` (0600 on Unix, **no** `.bak` — a backup would keep a signed-out identity alive); it is not an email, a hostname or a self-reported claim.
- Every server entry uses the same check: fleet/devices, enrollment, tokens/grants, captures, terminal streams, channels, audit/journal/activity and MCP (single/aggregate/standard). A cross-workspace request returns the existing `ApiError::{forbidden, not_found}` shape with a `workspace_*_denied` error code and **no B content** in status, body or headers.
- Historical rows are never silently reclassified: a device/capture/token written before this change is adopted into the single local workspace at load time, and the migration is tested by loading a fixture from the current on-disk format.
- The single-operator path is unchanged: the existing session cookie, `--operator-token-file`, `--trusted-proxy` and Access JWT sign-in still work; existing console HTTP tests and the embedded page artifacts stay green.
- No secret, token, capture byte, file content or command output enters a log, test report or evidence file (loop goal `:60-62`).
- Every Windows/browser case not actually executed is recorded as `unexecuted`, never as green (`PRODUCT.md` rule 11; loop goal `:64`).

## Review Focus

These five inputs are the ones the spec implies but no happy-path test exercises. Each line has the task whose tests pin it.

- A valid session cookie plus a guessed **device id / capture id / journal cursor** from workspace B → 403/404 with `workspace_*_denied` and zero B bytes → Task 8 `a_valid_session_cannot_read_b_devices_captures_or_journal` (device-level guards pinned in Tasks 3 and 6).
- A **replayed or cross-workspace enrollment code** and a **token minted by A used against B** → refused once, no device registered into B, no grant carried to B's MCP → Task 4 `an_a_code_cannot_enroll_a_b_device_and_replay_fails`, Task 5 `an_a_token_cannot_call_b_mcp`, Task 7 `aggregate_proxy_never_names_a_b_device`.
- A **verified Cloudflare Access JWT** whose email is asserted as a workspace principal → the email alone never selects a workspace; refusal is unchanged for a missing/unverified assertion → Task 8 `access_email_never_selects_a_workspace`.
- A **pre-change on-disk registry** (no owner field) → loaded into the local workspace without data loss, and a second workspace still denied → Task 3 `a_legacy_device_file_is_adopted_into_the_local_workspace`.
- **Single-operator regression** — existing session survives restart, all current routes and the embedded page keep working → Task 2 `a_session_without_an_owner_is_migrated_once`, Task 8 `every_existing_console_http_test_still_passes`.

---

### Task 1: Local trust design and the `workspace.rs` contract

**Files:**
- Create: `docs/superpowers/specs/2026-12-01-local-workspace-trust-boundary-design.md`
- Create: `device/console/src/workspace.rs`
- Modify: `device/console/src/lib.rs` (add `pub(crate) mod workspace;`)
- Test: inline `#[cfg(test)] mod tests` in `workspace.rs`

**Interfaces:**
- Produces: `pub(crate) struct WorkspaceId([u8; 16])` with `mint() -> Self`, `as_hex(&self) -> String`, `Display`, `Copy + Eq`; `pub(crate) struct Workspace { pub(crate) id: WorkspaceId, pub(crate) name: String }` with `local(data: &Path) -> Result<Workspace, StartupError>` (load-or-mint at `workspace.json`, validate 16 bytes, quarantine a malformed file through `crate::store::quarantine`, then mint) and `#[cfg(test)] fn fixture(seed: u8) -> Workspace`; `pub(crate) struct Principal { pub(crate) workspace: WorkspaceId }`; `pub(crate) fn owns(principal: &Principal, owner: &WorkspaceId) -> bool`; denial code constants `WS_DEVICE_DENIED`, `WS_CODE_DENIED`, `WS_TOKEN_DENIED`, `WS_CAPTURE_DENIED`, `WS_STREAM_DENIED`, `WS_MCP_DENIED`, `WS_AUDIT_DENIED`.
- Consumes: `crate::store::{write_json_atomic_without_backup, quarantine}` and `crate::config::StartupError` — unchanged. No new dependency.

The design doc must record these rulings verbatim before source work continues: (a) local trust is the whole scope, hosted/M1 stays a separate product ruling; (b) request-level principal, not a second process; (c) a verified identity is required, an unverified Access email never selects a workspace; (d) personal workspace has one member; (e) the two-workspace denial matrix is server-side proof at the console edge, explicitly **not** a hosted-isolation proof (roadmap `:59`); (f) the adoption/migration rule for pre-change files; (g) what each addition replaces (design rule 10) — here, the implicit global namespace.

- [ ] **Step 1: Write the failing tests.** `a_minted_id_is_random_stable_and_hex`, `local_workspace_is_persisted_once_0600_and_survives_reload`, `a_malformed_workspace_file_is_quarantined_and_reminted`, `two_fixture_workspaces_never_own_each_other`, `legacy_missing_file_mints_exactly_one_id`. Assert the file name `workspace.json`, that a second `local()` call returns the **same** id, that `owns(&Principal{workspace:A}, &B.id)` is false, and that no `.bak` file is created.
- [ ] **Step 2: Run to verify RED.** `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2 workspace` → compile error "unresolved module workspace".
- [ ] **Step 3: Implement `workspace.rs` and add the module line.** No new deps; `mint()` uses `auth::random_32()` truncated to 16 bytes (same CSPRNG as sessions/codes) and `Display` goes through `hex::encode`.
- [ ] **Step 4: Run GREEN.** Same command → PASS (5 tests). Then `cargo fmt --manifest-path device/Cargo.toml -- --check` and `cargo clippy --manifest-path device/Cargo.toml -p summrise-console --all-targets --offline -j 2 -- -D warnings` → 0.
- [ ] **Step 5: Review the design doc** for the seven rulings above, then commit: `git add docs/superpowers/specs/2026-12-01-local-workspace-trust-boundary-design.md device/console/src/workspace.rs device/console/src/lib.rs && git commit -m "docs+refactor(console): local workspace trust contract"`.

### Task 2: Sessions carry a workspace, legacy sessions migrate once

**Files:**
- Modify: `device/console/src/auth.rs:31-40,104-148` (`Session`, `StoredSession`, `load_sessions`, `save_sessions`)
- Modify: `device/console/src/store.rs:74-133` (add `spend_login_code_for`; keep `spend_login_code` as a wrapper)
- Modify: `device/console/src/http.rs:276,2073-2085` (session load/mint call sites only)
- Test: `device/console/src/auth.rs` inline tests + `device/console/tests/console.rs`

**Interfaces:**
- Consumes: Task 1 `Workspace`, `WorkspaceId`, `Principal`.
- Produces: `Session { token_hash, expires_at_ms, csrf, workspace: WorkspaceId }`; `pub(crate) fn load_sessions_for(data: &Path, now_ms: u64, workspace: &WorkspaceId) -> Vec<Session>` with `load_sessions(data, now_ms)` kept as a wrapper using `Workspace::local(data)`; `save_sessions` writes `workspace` as hex (new field is `#[serde(default)]` on read); `pub(crate) fn spend_login_code_for(data: &Path, code: &str, now_ms: u64, workspace: &WorkspaceId) -> Result<(), String>` with the old `spend_login_code` delegating to the local workspace. `LoginCode` gains `#[serde(default)] workspace: Option<String>`; `None` is adopted into the caller's workspace once, then rewritten.

- [ ] **Step 1: Write the failing tests.** `a_session_without_an_owner_is_migrated_once` (write a `sessions.json` in the current format, load with a fixture workspace, assert the returned `Session.workspace` equals it and a second load is stable), `a_session_from_b_is_not_reused_by_a` (load with A and with B; B's session is dropped when loading with A), `a_login_code_is_spent_in_its_workspace_only` (A's code spent with A succeeds, replay and B fail), `a_token_hash_still_walks_all_32_bytes` (unchanged existing test must still pass).
- [ ] **Step 2: Run to verify RED** → the new fields/functions do not exist.
- [ ] **Step 3: Implement** the additive APIs and the three call sites. `new_session` takes the console's workspace from `AppState` (added in Task 8; until then pass `Workspace::local(&app.data)` — no router change yet).
- [ ] **Step 4: Run GREEN.** `cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2 auth` and `cargo test --manifest-path device/Cargo.toml -p summrise-console --test console --offline -j 2` → PASS; fmt/clippy 0.
- [ ] **Step 5: Commit** `git add device/console/src/auth.rs device/console/src/store.rs device/console/src/http.rs && git commit -m "refactor(console): bind sessions and login codes to a workspace"`.

### Task 3: Device registry ownership and adoption

**Files:**
- Modify: `device/console/src/devices.rs:31-67,80-316` (`Device`, `StoredDevice`, `register`, `get`, `list`, `rename`, `remove`, `verify_token`)
- Test: inline `#[cfg(test)] mod tests` in `devices.rs`

**Interfaces:**
- Consumes: Task 1 `Workspace`, `Principal`, `WS_DEVICE_DENIED`.
- Produces: `Device` gains `pub(crate) owner: WorkspaceId`; `pub(crate) fn register_for(&mut self, device: Device, workspace: &WorkspaceId) -> Result<(), RegisterError>`; `pub(crate) fn get_for(&self, id: &str, workspace: &WorkspaceId) -> Option<&Device>`; `pub(crate) fn list_for(&self, workspace: &WorkspaceId) -> Vec<Device>`; `pub(crate) fn remove_for`, `rename_for`, `verify_token_for` with the same extra `&WorkspaceId` argument and identical return types. Every existing method is kept as a wrapper supplying `Workspace::local(data)`-derived owner (registry stores the local workspace at `load` time on `DeviceRegistry`). A `RegisterError::WorkspaceDenied(&'static str)` variant is added; the old variants are unchanged.

- [ ] **Step 1: Write the failing tests.** `a_legacy_device_file_is_adopted_into_the_local_workspace` (fixture from the current on-disk format, no owner field → every device reports the local id, nothing is dropped), `an_a_device_cannot_be_listed_got_renamed_or_removed_by_b`, `b_cannot_verify_as_device_owned_by_a`, `two_workspaces_can_hold_the_same_device_short_id_without_mixing` (register the same id under A and B, `list_for(A)` returns only A's row).
- [ ] **Step 2: Run to verify RED.**
- [ ] **Step 3: Implement** the `*_for` APIs and wrappers; persist the owner in `StoredDevice` with `#[serde(default)]` so old files load. Never print the workspace id in an error sentence — only the denial code.
- [ ] **Step 4: Run GREEN.** `cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2 devices` and the full `-p summrise-console` unit suite → PASS; fmt/clippy 0.
- [ ] **Step 5: Commit** `git add device/console/src/devices.rs && git commit -m "feat(console): bind devices to an owning workspace"`.

### Task 4: Enrollment codes carry their issuer

**Files:**
- Modify: `device/console/src/codes.rs:68-194` (`EnrollmentCodes`, `issue`, `consume`, `persist`)
- Modify: `device/console/src/http.rs:2739` (`enroll` passes the session's workspace)
- Test: inline `#[cfg(test)] mod tests` in `codes.rs`

**Interfaces:**
- Consumes: Task 1 `WorkspaceId`, `WS_CODE_DENIED`.
- Produces: `pub(crate) fn issue_for(&mut self, now_ms: u64, workspace: &WorkspaceId) -> Result<(String, u64), IssueError>` with `issue(now_ms)` delegating to the local workspace; `pub(crate) fn consume_for(&mut self, code: &str, now_ms: u64, workspace: &WorkspaceId) -> Result<(), ConsumeError>` with `consume` delegating likewise. `ConsumeError` gains `WorkspaceDenied`; a stored code records its issuer workspace with `#[serde(default)]`. A code is single-use in *its own* workspace and unusable anywhere else.

- [ ] **Step 1: Write the failing tests.** `an_a_code_cannot_enroll_a_b_device_and_replay_fails` (issue under A, consume under B → `WorkspaceDenied` and the code is still pending; consume under A → Ok; second consume under A → already-spent), `a_corrupt_codes_file_still_starts_with_no_pending_codes` (existing test unchanged), `an_old_code_without_an_issuer_adopts_the_local_workspace_once`.
- [ ] **Step 2: Run to verify RED.**
- [ ] **Step 3: Implement** the two `*_for` methods, the persisted issuer field and the `enroll` call-site change. A refusal sentence says "that sign-in code was not accepted; it may have expired, been used, or belong to another workspace" and names the `--login-link` next step (PRODUCT.md rule 7).
- [ ] **Step 4: Run GREEN.** `cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2 codes` + the full unit suite → PASS; fmt/clippy 0.
- [ ] **Step 5: Commit** `git add device/console/src/codes.rs device/console/src/http.rs && git commit -m "feat(console): bind enrollment codes to their issuer workspace"`.

### Task 5: Token and grant ownership

**Files:**
- Modify: `device/console/src/tokens.rs:91-158,263-551` (`Token`, `TokenMeta`, `Tokens`, `create`, `rotate`, `revoke`, `find_by_hash`, `mark_used`)
- Test: inline `#[cfg(test)] mod tests` in `tokens.rs` + `device/console/tests/tokens.rs`

**Interfaces:**
- Consumes: Task 1 `WorkspaceId`, `WS_TOKEN_DENIED`; Task 3 `DeviceRegistry::get_for`.
- Produces: `Token`/`TokenMeta` gain `pub(crate) owner: WorkspaceId`; `pub(crate) fn create_for(&mut self, draft: Draft, workspace: &WorkspaceId) -> Result<Token, TokenError>`; `pub(crate) fn list_for`, `rotate_for`, `revoke_for_owner`, `find_by_hash_for`, `mark_used_for` with the extra `&WorkspaceId`. Existing signatures are wrappers on the local workspace. `TokenError` gains `WorkspaceDenied`. `Draft` gains no new required field; the owner is taken from the caller's principal, never from the request body. The minted token still has the exact `srm_` + 64 hex shape and only its hash reaches disk.

- [ ] **Step 1: Write the failing tests.** `an_a_token_cannot_call_b_mcp` (`find_by_hash_for(hashB, &A)` → `None`; `mark_used_for(hashB, &A)` → false; existing A flows unchanged), `rotating_at_the_cap_keeps_the_count_for_each_workspace`, `a_revocation_by_a_leaves_bs_token_valid`, `the_sixty_fifth_token_is_still_refused`, `an_old_token_file_is_adopted_into_the_local_workspace` (existing on-disk fixture without an owner field).
- [ ] **Step 2: Run to verify RED.**
- [ ] **Step 3: Implement** the `*_for` APIs, owner field with `#[serde(default)]` and the denial variant; keep every existing quarantine/backup/no-`.bak` behavior exactly as it is.
- [ ] **Step 4: Run GREEN.** `cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2 tokens` and `cargo test --manifest-path device/Cargo.toml -p summrise-console --test tokens --offline -j 2` → PASS; fmt/clippy 0.
- [ ] **Step 5: Commit** `git add device/console/src/tokens.rs device/console/tests/tokens.rs && git commit -m "feat(console): bind tokens and grants to an owning workspace"`.

### Task 6: Captures and live streams are device-owner scoped

**Files:**
- Modify: `device/console/src/captures.rs:36-95` (`Captures::remember/get`)
- Modify: `device/console/src/channels.rs:757-821` (`ChannelRegistry::subscribe`/`unsubscribe`)
- Modify: `device/console/src/audit.rs:390` (`Audit::events_after`, the stream/audit cursor handler uses it)
- Test: inline tests in all three modules

**Interfaces:**
- Consumes: Task 3 `DeviceRegistry::get_for`; Tasks 1/5 `Principal`, `WS_CAPTURE_DENIED`, `WS_STREAM_DENIED`, `WS_AUDIT_DENIED`.
- Produces: `pub(crate) fn get_for(&self, device_id: &str, id: &str, workspace: &WorkspaceId) -> Option<Arc<[u8]>>` with `get` as the local-workspace wrapper; `pub(crate) fn remember_for(&self, device_id: &str, encoded: &str, workspace: &WorkspaceId) -> Option<String>`. Capture keys gain the owner id but the PNG bytes and the 32-frame/5-per-device bounds are unchanged. On `ChannelRegistry`: `pub(crate) async fn subscribe_for(&self, device_id: &str, workspace: &WorkspaceId) -> Result<u64, StreamDenied>` with `subscribe` delegating with the local workspace. On `Audit`: `pub(crate) fn events_after_for(&self, device_id: &str, seq: u64, workspace: &WorkspaceId) -> Result<Vec<Value>, AuditDenied>` with `events_after` delegating likewise — this is the cursor behind `/journal/read` and the page's `PageReads::events_after`. `StreamDenied` (in `channels.rs`) and `AuditDenied` (in `audit.rs`) are new `Copy + Eq` enums mapped to `WS_STREAM_DENIED` / `WS_AUDIT_DENIED` by Task 8.

- [ ] **Step 1: Write the failing tests.** `a_capture_is_served_only_to_its_device_owner` and `a_b_session_cannot_subscribe_to_as_stream_or_read_its_events` (a fake device under A, a principal from B: `get_for`/`subscribe_for`/`events_after_for` all refuse with no frame bytes; the same calls from A still work), plus `the_whole_store_never_holds_more_than_thirty_two_frames` unchanged.
- [ ] **Step 2: Run to verify RED.**
- [ ] **Step 3: Implement** the owner key and the guarded channel helpers; no change to frame encoding, eviction or the WebSocket relay.
- [ ] **Step 4: Run GREEN.** `cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2 captures`, `... --offline -j 2 channels` and `... --offline -j 2 audit` → PASS; fmt/clippy 0.
- [ ] **Step 5: Commit** `git add device/console/src/captures.rs device/console/src/channels.rs device/console/src/audit.rs && git commit -m "feat(console): scope captures, streams and audit cursors to the device owner"`.

### Task 7: MCP proxy refuses cross-workspace device arguments

**Files:**
- Modify: `device/console/src/mcp.rs:23-70,105-156,173-283` (`BearerKind`, `bearer_from_headers`, `grant_from_headers`, `DeviceRef`, `filter_tools`, `add_device_argument`)
- Test: inline `#[cfg(test)] mod tests` in `mcp.rs`

**Interfaces:**
- Consumes: Task 5 `Tokens::find_by_hash_for`, Task 3 `DeviceRegistry::get_for`, Task 1 `Principal`, `WS_MCP_DENIED`.
- Produces: `pub(crate) fn device_ref_for(registry: &DeviceRegistry, device_id: &str, workspace: &WorkspaceId) -> Result<DeviceRef, McpWorkspaceDenied>`; `pub(crate) fn aggregate_devices_for(registry: &DeviceRegistry, workspace: &WorkspaceId) -> Vec<DeviceRef>`; `pub(crate) fn filter_tools_for(response: &mut Value, allowed: &[String], workspace: &WorkspaceId)` removes any tool bound to a device the workspace does not own. `McpWorkspaceDenied` maps to `WS_MCP_DENIED` in Task 8. A `grant_from_headers_for(headers, workspace)` wrapper verifies the grant's device is owned by that workspace before returning it; the aggregate `initialize` names only owned devices.

- [ ] **Step 1: Write the failing tests.** `aggregate_proxy_never_names_a_b_device`, `a_grant_for_as_device_is_not_accepted_by_b`, `a_cross_workspace_device_argument_is_removed_from_tools_list`, plus `only_the_allowed_tools_and_the_control_plane_survive_the_filter` unchanged.
- [ ] **Step 2: Run to verify RED.**
- [ ] **Step 3: Implement** the `*_for` helpers and the new error type; no change to JSON-RPC error codes, content-type checks or the `2025-06-18` protocol version.
- [ ] **Step 4: Run GREEN.** `cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2 mcp` → PASS; fmt/clippy 0.
- [ ] **Step 5: Commit** `git add device/console/src/mcp.rs && git commit -m "feat(console): refuse cross-workspace MCP device targets"`.

### Task 8: Wire every console edge, run the denial matrix, parity and review note

**Files:**
- Modify: `device/console/src/http.rs:115-161` (`Inner` gains `workspace: Workspace`), `:276`, `:2073-2085`, `:2739`, `:2889`, `:2966-3193`, `:2368`, `:4789-5232`, `:5533-5627`, `:6025`, `:6110`, `:6543-6807`, `:7183`, `:7713`
- Create: `device/console/tests/workspace.rs`
- Create: `docs/superpowers/reviews/2026-12-01-local-workspace-trust-boundary.md`
- No new production code outside `http.rs`; fixes go back to their owning task.

**Interfaces:**
- Consumes: Tasks 1–7 `Workspace`, `Principal`, all `*_for` APIs and denial codes.
- Produces: `AppState::principal(&self) -> Principal` derived from the verified session/token, never from a request body; one helper `fn owned(app: &AppState, principal: &Principal, owner: &WorkspaceId) -> Result<(), ApiError>` that maps each `WS_*_DENIED` code to `ApiError::forbidden(code)` (or `not_found` for the address-shaped device/capture/journal routes) with no B content. `Console::load_*` loads `Workspace::local(&config.data)` once into `Inner`.

- [ ] **Step 1: Wire the edges.** Replace each handler's global call with its `*_for` counterpart using `app.principal()`. Route list is exhaustive: `/enroll`, `/devices`, `/fleet*` (register/rename/remove/tools/name), `/tokens*`, `/grants`, `/mcp`, `/mcp/all`, `/mcp/:id`, `/terminal/:device/:session/stream`, `/audit*`, `/journal/*`, `/activity/shot/:device/:id`, `/denials`. Login, health, page and logout are unchanged.
- [ ] **Step 2: Write the end-to-end denial matrix** in `device/console/tests/workspace.rs` (in-process router, real cookie/token headers, fake device on the loopback WebSocket): `a_valid_session_cannot_read_b_devices_captures_or_journal`, `an_a_code_cannot_enroll_a_b_device_and_replay_fails`, `an_a_token_cannot_call_b_mcp`, `aggregate_proxy_never_names_a_b_device`, `access_email_never_selects_a_workspace`, `every_existing_console_http_test_still_passes`. Assert each refusal status, exact `error` code, an empty body for B content, and that the A-path twin request still succeeds in the same test.
- [ ] **Step 3: Run RED then GREEN.** RED against the pre-Task-8 tree is recorded in Step 2's first run. GREEN:
  `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2 && cargo test --manifest-path device/Cargo.toml -p summrise-console --test console --offline -j 2 && cargo test --manifest-path device/Cargo.toml -p summrise-console --test workspace --offline -j 2`
  Expected: all PASS, including the untouched `tests/console.rs` suite.
- [ ] **Step 4: Parity and formatting.** `cargo fmt --manifest-path device/Cargo.toml -- --check && cargo clippy --manifest-path device/Cargo.toml -p summrise-console --all-targets --offline -j 2 -- -D warnings && node scripts/check-console-logic.mjs && npm --prefix device/console/web run typecheck && npm --prefix device/console/web test && npm --prefix device/console/web run gate:browser` → 0. A source change that moves the page without a rebuild is a finding, not a silent pass.
- [ ] **Step 5: Write the review note** with evidence paths and exact commands, one line per Review Focus item, the full denial-matrix status table, the migration evidence, and one explicit `unexecuted` line for hosted/multi-tenant deployment and Cloudflare Access-on-a-real-edge. Never claim M1 hosted readiness.
- [ ] **Step 6: Commit** `git add device/console/src/http.rs device/console/tests/workspace.rs docs/superpowers/reviews/2026-12-01-local-workspace-trust-boundary.md && git commit -m "feat(console): enforce workspace ownership at every server edge"`.

---

## Task Ordering and Dependencies

| Task | Depends on | Parallel-safe lane | Reason |
| --- | --- | --- | --- |
| 1 | fresh worktree | A (contract) | Design doc + new file only; everything else consumes its types. |
| 2 | 1 | A (Rust auth) | `http.rs` session lines owned here; must finish before Task 8. |
| 3 | 1 | B (devices) | Disjoint module; no `http.rs` edits. |
| 4 | 1, 3 | B (codes) | `enroll` passes the session workspace; shares lane B with Task 3, sequential. |
| 5 | 1, 3 | C (tokens) | Disjoint module/tests; needs `get_for` for grant checks. |
| 6 | 1, 3 | D (captures/streams) | Disjoint modules; needs `get_for`. |
| 7 | 3, 5 | E (MCP) | Needs owned tokens + device registry. |
| 8 | 1–7 | merge gate | Sole owner of the router/handler block and the edge tests. |

**Dispatch now:** Task 1 alone (one writer). After it is reviewed, Tasks 2, 3, 5 and 6 may start simultaneously in four separate worktrees (A/B/C/D); Task 4 follows Task 3 in lane B, Task 7 follows 3+5 in lane E. Merge lanes before Task 8. Every task has its own RED→GREEN evidence and commit, so a reviewer can reject one without disturbing its neighbours. No dependency changes, so no `device/Cargo.lock` resolution is expected. Every subagent must use `provider=opencode-go-vps`, `model=hy4-flash`, `reasoning_effort=max` (per `V1-CLOSURE-SUMMARY.md:95`); 6 cores / 8 GB, one writer per worktree, no concurrent cargo builds.

## Known Risks

1. **The product ruling could still say no.** `PRODUCT.md:25-27,96` excludes hosted multi-tenancy; this plan stays local, but if the controller reads even the local workspace seam as scope creep, Task 1 is the stop point. Do not begin source edits until the design doc's seven rulings are accepted.
2. **Cross-cutting churn in one 8,640-line file.** `http.rs` has three sequential owners (Tasks 2, 4, 8). Additive `*_for` APIs keep intermediate trees compiling, but a missed handler is a silent hole — Task 8's route list is exhaustive and the denial matrix, not source inspection, is the gate. Hosted-isolation proof remains explicitly out of scope (roadmap `:59`).
3. **On-disk migration and compatibility.** Devices, tokens, codes, sessions and captures written before this change have no owner field. `#[serde(default)]` adoption plus `a_legacy_device_file_is_adopted_into_the_local_workspace` and its token/session twins are mandatory; a silent reclassification is a finding, and a lost token or a quarantined registry is a regression that must fail the task.
