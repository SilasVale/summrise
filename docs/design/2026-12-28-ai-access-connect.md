# One-button AI access (2026-12-28)

Status: **operator-approved 2026-12-28; shipped in v2.2.18, carried in v2.2.19 and v2.2.20; page and
behavior evidence is recorded in §Verification.** This record supersedes the page-access interaction in
[2026-12-28-one-task-one-thread.md](2026-12-28-one-task-one-thread.md) §5. The task, token,
MCP, group and approval contracts are unchanged; only how the operators connect an AI and how the
page presents/revokes that connection change.

## Problem

The 2.2.17 AI access page (settings → AI 接入) is an administrator token console, not a
connection guide. Its six blocks make the operator learn internal mechanisms before they can let
an AI work:

- `This machine AI · Connect DSH` shows DSH/MCP/profile/endpoint/token fallback language and
  covers only the local install-token path.
- `AI clients` shows `install_token`, `fleet_token`, `Standard tools`, `Offline` and `Last seen`
  as read-only rows; it is not the same list as the revocable tokens below.
- `Invite another AI client` requires a name (`Invite for`), then offers only 30 minutes, this
  machine, standard tools and non-destructive access. That cannot express the long-lived,
  operating connection an operator actually needs (for example work.saisi.online).
- `Active invites for this machine` labels multi-machine, no-expiry fleet tokens as invites.
- `Manual MCP setup` and `About approvals and emergency stop` are technical reference material at
  the same visual level as the main action.
- The optional QR code belongs to the invite only and is not consumable by DSH; text copy is the
  real path.
- A non-admin member has no honest local-only path in the page: minting fails and the page shows a
  token-service error rather than a next step.

The page therefore asks the operator to choose a credential kind, a scope, a lifetime, a tool
profile, an endpoint and a display format. The common intention is only **“let an AI connect to
this computer.”**

## Decision

The page answers one question at the first level: **connect an AI**. The common path is one
button, zero inputs and a default connection that can operate this computer until it is
disconnected. Exceptions live behind an explicit second level; reference prose lives behind a
third.

```
第一层  点「连接 AI」 → 连接码（自动复制 + 二维码） → 已连接的 AI [断开]
第二层  高级选项：临时只读、手动配置、审批与急停说明
第三层  连接码只显示一次、群组策略变更等帮助说明
```

The main action never asks for a client name, a device scope, a lifetime, a tool profile, a
permission level, an endpoint or a token type.

### Main page

Initial state (joined or standalone):

```
连接 AI
点一下，生成连接码。把它发给 AI，AI 就能查看和操作这台电脑，直到你断开。
[ 连接 AI ]
```

After the button:

- The connection code is generated and copied automatically; if the browser blocks clipboard
  writes, the result says so and the primary button becomes `复制连接码`.
- The QR code is shown by default. It is the same connection as the text, not a second flow.
- The result states the actual default in one sentence: `AI 可以查看和操作这台电脑，直到你断开。`
  A temporary/read-only code says `AI 只能查看，不能操作；30 分钟内有效。`
- `连接另一个 AI` mints a new connection without changing the existing ones.

`已连接的 AI` is one list below the card. Each row has a name, a plain status, a plain scope /
permission line and `断开`:

- name: the client's reported name when one exists, otherwise the generated `AI <n>` or `本机 AI`;
- status: `已连接`, `等待连接` or `最近使用 HH:MM` (never `Offline`);
- scope: `仅这台电脑` or `N 台电脑`; `长期有效` or `30 分钟内有效`; `可操作` or `只读`;
- `断开` opens a short inline confirmation, then revokes/rotates the credential. No `Refresh`
  button: the list is read on mount, after every page action, and when the tab regains focus or
  visibility. There is no timer and no heartbeat.

### Advanced (closed by default)

- `临时只读连接（30 分钟）`: one button, no name input; mints a this-machine, core-tools,
  non-destructive, 30-minute fleet token; auto-copies and shows its QR in the advanced block.
- `手动配置 MCP（地址与凭证）`: the existing endpoints and token file/command, unchanged in
  content, moved out of the first level.
- `审批与急停说明`: the no-approval-card posture and the desktop tray / `scripts/operator-stop`
  procedure, shortened and moved out of the first level.
- Help notes: a connection code is shown/copyable once; group policy changes revoke existing
  fleet connections; `断开` is access revocation, not a running-task stop.

## Connection flow

### Joined machine (default path)

`连接 AI` mints one fleet token through the existing `POST /api/group/tokens`:

- name: auto-generated `AI <n>` (next free number from the current active rows);
- `device_ids`: `[this machine]` only;
- `allow_destructive`: `true`;
- no `tools` (default fleet tool set) and no `expires_in_s` (no expiry);
- client identity in the code: `ai-<first 12 hex of the new token id>` and `AI <n>`.

The connection code includes the local/tunnel endpoint (`<page origin>/mcp/all`, which is also
the endpoint work.saisi.online reaches through its reverse tunnel) and the group endpoint
(`/api/group/tokens`' view via the existing status read). The operator sends the code to the AI;
the AI picks the reachable endpoint. No local/remote choice is shown.

The QR payload is a compact `summrise://connect?...` URI carrying the same endpoints, token,
identity, scope and expiry. The copied text begins with that URI and then states the same fields in
plain language:
address, alternate address, token, client id, client name, permission and lifetime. A future DSH
can consume the URI directly; until then, copying and sending the text to the AI is the primary
path, and the QR is a default-presented optional entry.

### Standalone machine

`连接 AI` calls the existing `POST /api/local/connect` and turns the returned endpoint and
install token into the same `summrise://connect` connection code (local `/mcp`, `dsh-local`
identity, `DeepSeek Harness` name); unlike the old button it does not copy the DSH YAML config
block. There is no group token to mint. The install row appears in `已连接的 AI` only after a
local client is connected or this page has generated a local code.

### Temporary / read-only

The advanced button mints with the existing token API: this machine only, `tools =
PINNED_PROFILES.core`, `allow_destructive = false`, `expires_in_s = 1800`, auto-generated name.
It uses the same connection text and QR builders, so there is still only one code shape.

## Defaults and safety

Defaults are chosen for the operator's own AI to do work: **this machine only, long-lived until
disconnected, may view and operate**. The page states that in one sentence; `断开` is always next
to the row; the advanced path offers 30-minute read-only for the rare case.

- A connection code is a credential: it is shown/copied once, is never rendered as inline token
  text, and is not persisted by the page. If it is lost before use, disconnect the waiting row
  and connect again.
- `断开` on a fleet row revokes the token for every device it names; a multi-device token is
  marked `N 台电脑` before the confirmation. A token scoped only to this machine is the only one
  the main flow creates.
- `断开` on the `本机 AI` (install-token) row rotates the device install token through the new
  local route. Every local `/mcp` client using the old install token loses access on its next
  request; this is the install credential's existing meaning and the confirmation says so.
- Group policy/epoch changes still revoke all fleet tokens; this remains in the advanced help.
- `断开` revokes access; it does not stop a task already running. The emergency-stop procedure
  remains the desktop tray / `scripts/operator-stop` in the advanced help.
- The page remains loopback + same-origin, with no login, operator token or cookie.

## Backend

Two additions are needed; token mint/revoke, `/mcp` and `/mcp/all` contracts are unchanged.

1. `POST /api/local/install-token/rotate` (loopback + same-origin page route): requires the current
   install token and an existing token file; generates 32 random bytes, overwrites the token file
   in place (so its existing ACL/ownership is preserved), updates the in-memory install token, and
   returns `{ "rotated": true }` with `Cache-Control: no-store`. No plaintext is returned. The
   in-memory token becomes shared mutable state on `AppState`; `require_install_token`,
   `/api/local/connect` and the rotation route read/update the same value. This is what makes the
   install row's `断开` real rather than cosmetic.
2. Page-side helpers for the connection code/QR, automatic naming, the unified list and the
   install-token rotation call. No new token type, group op or policy is introduced.

`已连接的 AI` is built from `GET /api/local/clients` (install + known fleet credentials with
connected/last-seen/self-reported name) and, while joined, `GET /api/group/tokens` (scope and
expiry metadata). A freshly minted token that has not yet appeared in either read is shown as a
`等待连接` row until the reads catch up. The list never depends on the token list being readable:
a member who cannot read admin token metadata still sees the verified client rows.

## Out of scope for this change

- DSH paste/scan consumption of `summrise://connect`; the text path works now and the QR is
  default-presented for a future client.
- A multi-device scope picker in the page; the default connection is this machine only. Existing
  multi-device tokens are still listed, revoked as a unit, and marked `N 台电脑`.
- A revoked-connection history block; the current page did not expose one either.
- Any approval-policy editor (the product path has none) and any claim that `断开` stops in-flight
  work.

## Verification (2026-12-28)

Implemented and shipped in v2.2.18 and carried in v2.2.19 and v2.2.20 (verified on `main` before the 2.2.18 release). Evidence root:
`/home/zss/lf-evidence/ai-access-connect-20261228/`.

- **Backend:** `cargo test -p summrise-device --bin summrise-device http::connect::tests` →
  **7 passed, 0 failed** (`connect-tests.log`): connect response, rotation (`rotated:true`, no
  plaintext, new file, old token `401` on `/mcp`, new token opens `/mcp`, file mode preserved),
  missing token `503`, missing token file `503`, and loopback + same-origin gates.
- **Full Rust workspace (CI command with the public fixture root pin and `--test-threads=1`):**
  **4331 passed / 0 failed / 1 ignored**, 96 test-result summaries, including `summrise-console-page`
  and `group_e2e` (`cargo-test-full.log`). The permission and missing-file rotation assertions
  were added after that run and are covered by the focused run above; no production code
  changed after the full run.
- **Rust checks:** `cargo fmt --all --check` clean; `cargo xwin check --workspace --target
  x86_64-pc-windows-msvc` exit 0 with `WINDRES=/usr/bin/llvm-windres` (`xwin-check.log`).
- **Page jsdom:** `npm run typecheck`, `npm run build`, `npm test` → **213 files / 4939 passed /
  2 expected fail** (`npm-test.log`); `DInviteAccess.test.tsx` **19 passed**.
- **Real browser:** `npm run gate:local -- --evidence …` → **8/8 legs PASS** (`local`, `home`,
  `states`, `layout`, `access`, `update`, `devices`, `en`; `gate-local/gate-report.json`).
  Screenshots reviewed: `access-list.png`, `access-connected.png`, `access-temp.png`,
  `access-after-disconnect.png`, `settings-access.png`, `settings-access-error.png`,
  `layout-settings-access-390.png` — one primary action, no inputs, QR + copy result, merged
  list with plain labels and `断开`, advanced closed by default, no horizontal overflow at 390px.
- **Embedded page freshness:** `scripts/build-web.sh --check` exit 0 after the page commit
  (`build-web-check.log`); the committed bundle is unchanged by the rebuild.
- **Docs/static:** `node scripts/doc-gate-map.mjs`, `node scripts/check-hostless-copy.mjs`,
  `node scripts/check-no-console.mjs`, their node tests, `python3
  scripts/check-monolith-ratchet.py` and `git diff --check` all exit 0.
- **work.saisi.online:** the 84T-only fleet token, the DSH client headers and a DSH restart were
  verified against `initialize` / `tools/list` / `state.get` with audit attribution; recorded in
  `/home/zss/lf-evidence/work-saisi-online-fix-20261228.md`.

Not verified here: a real DSH turn consuming `summrise://connect` (no consumer yet), the
multi-device picker, or a release/pilot rollout of this page. The 2.2.17 and earlier canaries showed
the old AI access layout; 2.2.18, 2.2.19 and 2.2.20 ship this page.
