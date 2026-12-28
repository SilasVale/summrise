# One-button AI access Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development
> (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use
> checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the administrator token console on settings → AI 接入 with a one-button,
zero-input connection flow that keeps the existing token/MCP/group contracts and adds a real
disconnect for the install-token row.

**Architecture:** The page mints an existing this-machine fleet token when joined (or uses the
existing local connect response when standalone), builds one connection code/QR from it, and
shows one merged list built from `/api/local/clients` plus `/api/group/tokens`. A new
loopback/same-origin local route rotates the install token so the `本机 AI` row can disconnect.
Advanced keeps the safe temporary/read-only mint, manual MCP facts and approval/emergency-stop
reference.

**Tech Stack:** React 19 + TypeScript (single-file page), Rust/axum device routes, Vitest/jsdom,
Playwright `gate:local`, Rust unit tests.

**Spec:** `docs/design/2026-12-28-ai-access-connect.md`

**Status:** completed 2026-12-28; execution evidence is in the design record §Verification and
`/home/zss/lf-evidence/ai-access-connect-20261228/`.

## Global Constraints

- No new token type, group operation, policy or AI tool; existing `/mcp`, `/mcp/all` and token
  contracts stay as shipped.
- Main level: one primary action, no required inputs, no `install_token`/`fleet_token`/`MCP`/
  `Offline`/`Standard tools` labels, no long policy/approval prose.
- Default: this machine only, no expiry, `allow_destructive=true`; advanced offers 30-minute
  core-tools non-destructive.
- The connection code is never rendered as inline token text; it may be copied and displayed as a
  QR; the page does not persist it.
- No polling/heartbeat: reads happen on mount, after page actions and on focus/visibility.
- Repo prose is English; operator copy is bilingual in the page.
- Do not commit a broken tree; verify with the commands below before each commit.

## Review Focus

- **Mint success / list read failure:** the freshly minted connection must still be visible as
  `等待连接` even when the client/token reads are slow or fail.
- **Clipboard denial:** the code is generated but auto-copy fails; the result must keep a working
  `复制连接码` action and must not expose the token as inline text.
- **Non-admin joined device:** token list/mint is unavailable; the page must name the next action
  rather than dump a token-service error, and must still show verified client rows.
- **Install-token disconnect:** rotation must change the in-memory token and the file while
  preserving the file's permissions; old auth is refused and `/api/local/connect` returns the new
  token.
- **Multi-device token disconnect:** the row says `N 台电脑` and revoking it affects the whole
  token, not just this device.

---

### Task 1: Backend install-token rotation

**Files:**
- Modify: `device/device/src/http/app_state.rs` (token becomes shared mutable state; token file
  path; read/rotate helpers)
- Modify: `device/device/src/http/router.rs` (construct state; mount route; comment)
- Modify: `device/device/src/http/connect.rs` (read shared token; add rotate handler)
- Modify: `device/device/src/http/loopback.rs` (route allowlist/comment)
- Modify: `device/device/src/http.rs` (test `AppState` constructors)
- Test: `device/device/src/http/connect.rs` (rotate success, file update, old/new `/mcp` auth,
  loopback/same-origin gates)

**Interfaces:**
- `AppState::install_token(&self) -> Option<[u8; 32]>`
- `AppState::rotate_install_token(&self) -> Result<[u8; 32], &'static str>` (errors:
  `install_token_unavailable`, `install_token_file_unavailable`,
  `install_token_write_failed`)
- `POST /api/local/install-token/rotate` → `200 {"rotated":true}`, `503` when the token/file is
  unavailable, `500` when the in-place write fails; loopback + same-origin only.
- `dsh_config`/`local_connect` still answer the same shape; `token` value now comes from the
  shared state.

- [x] **Step 1: Write failing Rust tests** for old-token refusal / new-token acceptance and
  rotation gates; run them and confirm red.
- [x] **Step 2: Implement shared token state, route, in-place write and tests.**
- [x] **Step 3: Run `cargo test -p summrise-device connect` and the focused HTTP tests.**
- [x] **Step 4: Commit the backend task.**

### Task 2: Page API and connection-code helpers

**Files:**
- Modify: `device/console-page/web/src/localApi.ts` (`rotateInstallToken`)
- Modify: `device/console-page/web/src/local/accessApi.ts` (only if a parser/export is needed)
- Modify: `device/console-page/web/src/local/DInviteAccess.tsx` (helpers, then component)
- Test: `device/console-page/web/src/local/DInviteAccess.test.tsx`

**Interfaces:**
- `rotateInstallToken(fetchFn?) -> Promise<HostlessActionResult>`
- connection helpers (exported for tests): automatic label selection, joined connection code/URI,
  standalone code from `/api/local/connect`, QR payload, row merge/filter and plain-language
  status/permission/expiry labels.

- [x] **Step 1: Write failing helper tests** for auto naming, URI/text fields, install-vs-fleet
  row merge, status words and temp vs default defaults.
- [x] **Step 2: Add the local API wrapper and helpers; keep the functions pure where practical.**
- [x] **Step 3: Run the new tests.**
- [x] **Step 4: Commit the helper/API task.**

### Task 3: Rewrite `DInviteAccess` main/list/advanced and CSS

**Files:**
- Modify: `device/console-page/web/src/local/DInviteAccess.tsx`
- Modify: `device/console-page/web/src/local/dHome.css` (add/replace the `dinv-` access styles;
  remove unused invite/form styles)
- Test: `device/console-page/web/src/local/DInviteAccess.test.tsx`
- Test: `device/console-page/web/src/local/LocalApp.test.tsx` (access copy pins)

- [x] **Step 1: Write failing component tests** for zero inputs, one primary action, joined mint
  body, auto-copy + QR, standalone connect, temp/read-only advanced, list/disconnect/confirm,
  install rotation, copy failure and error next actions.
- [x] **Step 2: Implement the component; keep `data-lf-invite-access` and add stable
  `data-lf-ai-*` hooks. Remove the old six blocks from the main level.**
- [x] **Step 3: Run Vitest + typecheck; fix copy/tests.**
- [x] **Step 4: Commit the page task.**

### Task 4: Real-browser gate and fixtures

**Files:**
- Modify: `device/console-page/web/scripts/gate-local.mjs` (local and joined access legs; fixture
  install-token state, mint/revoke/rotate clients state, new selectors/screenshots)
- Test: `npm run gate:local`

- [x] **Step 1: Update the fixture to mirror `/api/local/clients`, token mint/revoke and install
  rotation.**
- [x] **Step 2: Rewrite the access assertions for the new page and collect screenshots.**
- [x] **Step 3: Build the page and run `gate:local`; fix any behavior the browser exposes.**
- [x] **Step 4: Commit the gate/evidence task.**

### Task 5: Docs and final checks

**Files:**
- Modify: `docs/PRODUCT.md`, `docs/CONNECT-MCP.md`, `docs/PILOT.md`, `docs/README.md`,
  possibly `docs/QUICKSTART.md`; update this design/plan status.
- Verify: page tests/typecheck/build, `scripts/build-web.sh --check`,
  `cargo test -p summrise-console-page`, `node scripts/doc-gate-map.mjs`,
  `node scripts/check-hostless-copy.mjs`, `git diff --check`, and the relevant docs checks.

- [x] **Step 1: Update the owning docs to the new one-button flow and remove old "required name /
  30-minute invite" instructions from living docs.**
- [x] **Step 2: Run every applicable gate and record the actual results.**
- [x] **Step 3: Commit docs + closeout evidence.**
