# Bold — remove the Rust server-rendered console shell shadow implementation

- Worktree: `/home/zss/wt-bold-noshell` from main `3d2dbbc919b6351f4518563f7a7e16f35418c36e`, branch `chore/remove-rust-shell` (created for this task; no subagents derived, no MCP/device tools used). Target dir: `CARGO_TARGET_DIR=/home/zss/.cache/bold-noshell-target`. Commit made, not pushed.
- Authority: React page is the sole operator surface (C-1 device-mounted React route); the flag-gated Rust shell in `device/console/src/http/shell.rs` was a shadow implementation.

## Deletions and changes (6 files, `git diff --stat`: 9 insertions, 1040 deletions, before this report)

| File | Change |
|---|---|
| `device/console/src/http/shell.rs` | **Deleted** (431 lines): `SHELL_PATH`/`SHELL_LOGIN_PATH`/`SHELL_LOGOUT_PATH`, `render_shell`, `csrf_matches`, `shell_page`, `shell_login`, `shell_logout`, and its 5 unit tests. |
| `device/console/src/http.rs` | Removed `mod shell;`, the `Inner.rust_shell` field (was line 209–211), the `SUMMRISE_CONSOLE_RUST_PAGE=1` env read at load (was line 378–379), the `rust_shell,` init field, and the flag-gated router mount of the three `/shell` routes (was lines 689–697). 17 lines removed. All helpers the shell imported (`operator_from_credentials`, `new_session`, `cookie_session`, `end_session`, `clear_session_cookie`, `session_cookie`, `sign_in_origin_refused`, …) are still used by `/auth`/`/logout` — verified by clippy below. |
| `device/console/Cargo.toml` + `device/Cargo.lock` | Removed the shell-exclusive `maud = "0.26"` dependency (only `shell.rs` used it). `summrise-ui` kept: `device/console/tests/tokens.rs` still uses `summrise_ui::TOKENS`. |
| `device/console/tests/console.rs` | Removed the `ShellEnv`/`shell_flag` helper and lock, the `/shell` arm in `verify_public`, the `/shell/auth` arm in `verify_credential_in_body`, `shell_flag(true)` from both route-matrix tests, the `shell_path()` helper and `shell::` branch in `every_registered_route_path_is_documented`, and the whole trailing Rust-shell section (helpers `shell_login_request`/`shell_logout_request`/`shell_csrf_from`/`shell_csrf_hex`/`unhex_32`/`session_authenticated` plus 8 tests). Route counts in comments/asserts updated: documented pairs 73 → **70**, registered paths 69 → **66**. |
| `docs/CONSOLE-ROUTES.md` | Intro recount: 73 → **70 pairs** (68 → **65** control-role, 5 page-role), flag-gated rows: four → **one** (C1 mint only), with a removal note and no flag name. Deleted the “Rust shell (3, flag-gated)” section and the `GET /shell` / `POST /shell/auth` rows in “Public and unauthenticated routes”. |
| `docs/ENVIRONMENT.md`, `docs/console-deploy.md` | **No change needed**: whole-tree grep (below) showed no `SUMMRISE_CONSOLE_RUST_PAGE` mention in either file before or after. |

Dedicated tests deleted (13): unit — `http::shell::tests::{csrf_matches_only_the_owning_sessions_value, shell_escapes_every_interpolated_value, shell_html_is_a_full_document_with_the_design_tokens, shell_signed_in_shows_the_csrf_hidden_field_and_no_session_token, shell_signed_out_shows_a_login_form_and_no_csrf_field}`; integration — `rust_shell_is_absent_when_its_flag_is_off`, `rust_shell_serves_the_document_and_refuses_framing_when_flag_on`, `shell_login_form_sets_the_session_cookie_and_a_bad_token_sets_none`, `shell_login_origin_gate_refuses_cross_origin_and_named_fetch_sites`, `shell_logout_without_or_with_a_wrong_csrf_is_refused_and_the_session_survives`, `shell_logout_with_the_session_csrf_ends_the_session`, `a_csrf_value_from_another_session_does_not_log_this_session_out`, `the_react_page_and_events_are_unchanged_with_the_rust_shell_on`.

## Grep-zero evidence (after deletion, in `/home/zss/wt-bold-noshell`)

- `grep -rn --exclude-dir=target --exclude-dir=.git 'SUMMRISE_CONSOLE_RUST_PAGE' .` → **no hits** (dist included).
- `grep -rn 'rust_shell|SHELL_PATH|SHELL_LOGIN|SHELL_LOGOUT|shell_page|http/shell\.rs|"/shell'` over `device/console/src`, `device/console/tests`, `docs/CONSOLE-ROUTES.md`, `docs/ENVIRONMENT.md`, `docs/console-deploy.md` → **no hits**. `device/console/src/http/` now contains only `page_host.rs`.
- Intentional non-hits left alone, different things with the same word: the tray app `device/shell` / `summrise-shell.exe` (e.g. `device/launch/src/lib.rs` `the_rust_shell_is_the_fallback`, desktop-electron `/api/shell/*`) is not the console shell; historical plan archives `docs/superpowers/archive/2026-10-27-console-page-phase-{1,2}.md` still name old `the_rust_page_*` tests (no flag string there) and are retained as dated records.
- Note for integration: the main checkout's local `AGENTS.md` (not in commit `3d2dbbc9`'s tree, so not in this branch) still has the old sentence naming the flag and `http/shell.rs` at its line 48 — delete that clause when integrating; it was not touched here (outside this branch's scope).

## Test comparison — baseline recorded before deletion (`cargo test -p summrise-console -- --list`, `CARGO_TARGET_DIR=/home/zss/.cache/bold-noshell-target`)

| Suite | Before (`--list`) | After (`--list`) | Delta |
|---|---|---|---|
| lib unittests | 656 | 651 | −5 shell unit tests |
| main unittests | (included in total below) | 1 passed at run | — |
| `tests/console.rs` | 377 | 369 | −8 shell integration tests |
| `tests/tokens.rs` | 17 | 17 | 0 |
| `tests/workspace.rs` | 55 | 55 | 0 |
| doc-tests | 0 | 0 | 0 |
| **total `: test` lines** | **1106** | **1093** | **−13 = exactly the dedicated shell tests** |

After-deletion runs:

- `cargo test -p summrise-console` → lib `651 passed`, main `1 passed`, console integration `366 passed; 1 failed; 2 ignored` (369 total = 377 − 8 ✓), then tokens `17 passed`, workspace `55 passed` (run explicitly; cargo stops at the one failure). No `shell` name remains in the after `--list` (0 hits).
- `cargo fmt -p summrise-console -- --check` → exit 0.
- `cargo clippy -p summrise-console --all-targets -- -D warnings` → exit 0 (`Finished`, no warnings).

## Pre-existing failure found (not caused by, and not fixed in, this task)

`every_registered_route_path_is_documented` fails identically **before** deletion: with this branch's changes stashed (`git stash push --keep-index` at `3d2dbbc9`), the single test still fails with the same assertion — the registered set contains `/assets/icon-16.png` and `/assets/icon-32.png` (added by `eb58b7d0` L3045) which have no rows in `docs/CONSOLE-ROUTES.md`. After deletion the only set difference is those two icon paths (the three `/shell` paths are gone from both sides). Left unfixed per “only this task”; the follow-up is mechanical: add the two icon rows (pairs 70 → 72, paths 66 → 68, page-role 5 → 7), extend the `verify_public` favicon/icon arm to the two new paths, and update the two count asserts.

## Evidence

- Branch diff is this commit on `chore/remove-rust-shell` over `3d2dbbc9`; `git diff --stat` at commit time: 6 code/doc files (above) + this report. Not pushed.

verdict: DONE
