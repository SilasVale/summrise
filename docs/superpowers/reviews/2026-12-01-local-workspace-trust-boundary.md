# Review note — local workspace trust boundary (Tasks 1–8)

**Scope:** the single-operator local console only. This is a **local console-edge trust boundary**,
not a hosted multi-tenant isolation proof. It does not satisfy, and must not be read as satisfying,
the M1 hosted gate.

- Branch: `feat/console-trust`, worktree `.superpowers/worktrees/console-trust`, base `7d8f78e1`
  (Tasks 1–7 APPROVED).
- Task 8 commit: `feat(console): enforce workspace ownership at every server edge`.
- Implementation evidence: `.superpowers/sdd/console-t8-report.md` (wired-edge checklist, dead-code
  ledger, full counts, concerns).
- Raw logs: `.superpowers/sdd/console-t8-red.log`, `console-t8-green-final.log`,
  `console-t8-green-console.log`, `console-t8-parity.log`, `console-t8-browser-gate.log`.

## Commands actually run (from the worktree)

```
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-console --offline -j 2
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-console --test console --offline -j 2
PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-console --test workspace --offline -j 2
PATH=/home/zss/.cargo/bin:$PATH cargo fmt --manifest-path device/Cargo.toml -p summrise-console -- --check
PATH=/home/zss/.cargo/bin:$PATH cargo clippy --manifest-path device/Cargo.toml -p summrise-console --all-targets --offline -j 2 -- -D warnings
node scripts/check-console-logic.mjs
npm --prefix device/console/web run typecheck
npm --prefix device/console/web test
PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser
```

The plan's bare `cargo fmt --manifest-path device/Cargo.toml -- --check` prints "Failed to find
targets" because `device/Cargo.toml` is a virtual workspace; the equivalent package-scoped command
above was used and is the one reported. The worktree had no `device/console/web/node_modules`; the
main worktree's identical dependencies were symlinked (the path is gitignored in `.git/info/exclude`)
so no lockfile or dependency changed. The default Playwright browser cache had no Chromium, so the
real-browser gate was executed against the installed, owned `/usr/bin/google-chrome` via
`PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH`. No web source changed and `device/console/web/dist/index.html`
was not rebuilt; the browser gate passed against the existing embedded page, so there is no
"source moved without a rebuild" finding.

## Review Focus — one line each

| Focus (plan `:46-50`) | Status | Evidence |
| --- | --- | --- |
| Valid session + guessed device/capture/journal id from B → 403/404 with `workspace_*_denied`, zero B bytes | **PASS** | `a_valid_session_cannot_read_b_devices_captures_or_journal`; `device_for` (registry owner), `captures.get_for`, `journal_read/day/join` guards; exact codes `workspace_device_denied`, `workspace_capture_denied`, `workspace_audit_denied`. |
| Replayed/cross-workspace code, A token used at B, aggregate never names a B device | **PASS** | `an_a_code_cannot_enroll_a_b_device_and_replay_fails` (`consume_for` leaves the code pending at its issuer), `an_a_token_cannot_call_b_mcp` (`find_by_hash_for`), `aggregate_proxy_never_names_a_b_device` (`aggregate_devices_for` before the allow-list). |
| Verified Access JWT email asserted as a workspace principal | **PASS** | `access_email_never_selects_a_workspace`: a real signed assertion with a `workspace-b` email still serves only the local workspace; `AppState::principal()` never reads headers, body or email. |
| Pre-change on-disk registry (no owner field) adopted, B still denied | **PASS** | Tasks 3–6 fixture tests unchanged and green (`a_legacy_device_file_is_adopted_into_the_local_workspace`, token/capture/session adoption); Task 8 adds explicit foreign-owner fixtures that are preserved, not adopted, and then denied. |
| Single-operator regression: session survives restart, routes and embedded page keep working | **PASS** | `every_existing_console_http_test_still_passes` plus the untouched `--test console` suite: 305 passed / 2 ignored; browser gate 281 steps. |

## Denial-matrix status (all seven cases, `device/console/tests/workspace.rs`)

| Case | Status | Refusal asserted | A-path twin asserted |
| --- | --- | --- | --- |
| `a_valid_session_cannot_read_b_devices_captures_or_journal` | PASS | 404 `workspace_device_denied`, **403 `workspace_audit_denied`**, 404 `workspace_capture_denied`, 403 `workspace_device_denied` on a foreign rename; no tools/rows/bytes | `/fleet` lists A only; A's journal door is not denied |
| `an_a_code_cannot_enroll_a_b_device_and_replay_fails` | PASS | 403 `workspace_code_denied` at B; replay 403 `unknown_code`; no token | owner spends the same code successfully |
| `an_a_token_cannot_call_b_mcp` | PASS | 401 `unauthorized` at B, no token/device in body | same bearer answers `ping` at A |
| `aggregate_proxy_never_names_a_b_device` | PASS | B id and B name absent from aggregate `initialize` | A id present |
| `access_email_never_selects_a_workspace` | PASS | B id and B name absent after a verified B-email assertion | A id listed |
| `a_fake_device_admits_before_stream_and_journal_guards` | PASS | 403 `workspace_stream_denied`, 403 `workspace_audit_denied`, no frame/row bytes | A's stream twin emits `event: output` with the admitted device's frame |
| `every_existing_console_http_test_still_passes` | PASS | — (regression witness) | health + fleet + A device |

A genuine RED was captured against a clean `7d8f78e1` worktree with the exact final test file
(`sha256 23e97c33de33dc355a871ac1b6f82df490831c51e248fc43587b34481d2feb5b`, unchanged through GREEN):
2/7 FAILED **at the denial assertions**, not at fixture setup — B's guessed device id answered
`unknown_device` instead of `workspace_device_denied` (`workspace.rs:471`), and B's stream answered
404 instead of 403 `workspace_stream_denied` (`workspace.rs:810`). The other five cases already hold
on the base tree because Tasks 2–7's local wrappers enforce the same single-workspace property; their
wire mapping is pinned by GREEN. GREEN after wiring: 7/7 pass.

## Test counts

- `-p summrise-console`: 217 passed, 0 failed.
- `--test console`: 305 passed, 0 failed, 2 ignored.
- `--test workspace`: **7 passed**, 0 failed (the loopback-WS case is the seventh).
- Web: 88 files / 1766 tests passed; typecheck 0; logic check `ok`; browser gate PASS (281 steps).
- fmt `--check`: 0. clippy `-D warnings --all-targets`: 0.

## Migration evidence

`Workspace::local(&config.data)` is called once at `Console::load_*` and stored on `Inner`; the
registries resolve the same file at load and adopt ownerless rows into it with `#[serde(default)]`
and an atomic 0600/no-`.bak` rewrite. The denial-matrix fixtures write an **explicit** foreign owner
hex into `devices.json` (field `owner`) and `codes.json` (field `workspace`), plus the channel/audit
owner maps; those rows are preserved and
then refused, never silently reclassified into the local workspace. The write and read sides of each
owner key were switched together (enrollment code, token hash lookup/use, capture remember/get,
channel admit/subscribe, audit admit/cursor, MCP resolution), so a mixed sentinel pair fails closed.

## Unexecuted

- **Unexecuted:** hosted / multi-tenant deployment and onboarding, and Cloudflare Access on a real
  edge — no hosted deployment, no Cloudflare change and no real Access tenant were touched; the
  Access case here is a locally signed JWT against the pinned test JWKS.

## Concerns

1. Commit scope: Task 8 had to add scoped `#[allow(dead_code)]` to legacy compatibility wrappers in
   eight owning modules (captures, codes, channels, devices, tokens, audit, mcp, workspace) — 11
   files in the commit — because wiring every edge to `*_for` leaves those wrappers with no production
   caller, and clippy runs `-D warnings`. The
   temporary allows on wired items (workspace module, five MCP helpers, channels/audit `admit_for`)
   were removed. See the report's dead-code ledger.
2. `register_device` still calls `DeviceRegistry::register` rather than `register_for`, because only
   `register` stores the channel token hash (Task 3 M3 hand-off); ownership is decided at the code
   spend and the registry's load-time workspace equals the principal.
3. **The `owned(...)` helper has a single caller: `device_for`** (`http.rs`), which resolves an
   address-shaped device id against the registry and maps a foreign owner to `ApiError::forbidden(code)`
   or `not_found(code)`. Every other edge maps its owning module's denial enum directly
   (`RegisterError::WorkspaceDenied`, `ConsumeError::WorkspaceDenied`, `TokenError::WorkspaceDenied`,
   `StreamDenied::WorkspaceDenied`, `McpWorkspaceDenied::WorkspaceDenied`): the enum already carries
   the exact `WS_*_DENIED` wire code, so an extra mapping layer would add nothing and could only drift.
   The predicate `principal.workspace == app.workspace.id && owns(principal, owner)` is centralised in
   `owned`; the per-edge arms only translate the enum's code. The helper's explicit fourth argument
   carries that code for the one route that has no enum; the plan's three-argument sketch cannot select
   among seven distinct codes. This is the same kind of documented, necessary deviation as
   `grant_from_headers_for`'s registry argument in Task 7.
4. A re-mint of `workspace.json` by a concurrent CLI rotates the id; `principal()` uses the
   load-time value while login/code paths still re-resolve per request. In normal single-operator
   operation they agree; a re-mint makes previously adopted rows invisible (documented Task 1/2
   tradeoff), never cross-workspace readable.
