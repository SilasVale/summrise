# Legacy retirement and deprecation inventory (v2.2.16)

**Status:** v2.2.16 workstream C2/C5, carried into v2.2.17 (which retired the legacy 9VH console
kit and its static guards; the remaining legacy hub-entry/approval-viewer surface below is
unchanged). v2.2.16 **does not** delete the retained hub-entry
runtime or the legacy approval viewer; the operator plan allows "remove or mark deprecated with
owners and a date". This file is the inventory and the deprecation record. The v2.2.16 product
path is the one local page (`#home` + `#settings/{access,update,devices,advanced}`) and the local /
group AI doors; the files below are either shared runtime pieces or retained legacy code that is
not mounted by the new page. Removal requires its own change and tests; this record makes the
remaining surface honest and assigns an owner and a gate.

Plan: [2026-12-28-phase2-iteration-plan.md](2026-12-28-phase2-iteration-plan.md) §5.

## 1. What v2.2.16 changed on the product path

- The local page no longer mounts the four-rail page or `DAccess`: `LocalApp` now renders
  `DShell` (2 destinations: 工作台 / 设置), `DHome` (one task, one thread), `DSettings` (AI 接入 /
  更新与回滚 / 设备与群组 / 高级), the invite/DSH-connect and rollback panels, and the 2.2.14
  read-only workbench as a full-screen "展开实时画面" overlay. The old hub-entry page and old-mode
  tests stay in the tree (below).
- `scripts/gate-local.mjs` is the v2.2.16 real-browser gate for the new page; the old
  four-rail/D2-workbench expectations are replaced by the new shell, settings, overlay, connect,
  rollback, read-only and no-overflow checks.
- The page-managed DSH connect and rollback use local page routes (`POST /api/local/connect`,
  `GET /api/local/update`, `POST /api/local/update/rollback`); they do not add a second console.
- The `member_page_destructive` default is false (opt-in) and the page's remote machine view is
  read-only; see [2026-12-28-isolation-and-trust.md](2026-12-28-isolation-and-trust.md).

## 2. Deprecated, not removed in v2.2.16

Owner for the rows below: **runtime/page lane (Lead)** unless noted. Deprecated on
**2026-12-28 (v2.2.16)**; target removal gate: the **first release after v2.2.16** (there is no
separate 2.2.17 release in this plan; the removal must land with its own tests and a doc update).

| Area | Retained files / surface | Why it is still here | Removal gate |
|---|---|---|---|
| Legacy hub-entry page | `device/console-page/web/src/App.tsx`, `main.tsx` hub branch, `api.ts`, `entryIdentity.ts`, `AccountMenu.tsx`, `navigation.ts`, `app.css`, `Rail.tsx`, `dist/index.html` built bundle | `main.tsx` still selects the hub page when the origin is not the local entry; old-mode tests and the hub-origin rollback path exercise it. The local entry returns `LocalApp` before the hub gate. | Remove the hub branch and old-mode tests, regenerate `dist/index.html`, update `scripts/check-no-console.mjs`. |
| Legacy hub-entry runtime / auth | `device/device/src/entry/{auth,door,identity,sessions}.rs`, `entry/routes/matrix.rs`, `hub.rs`, `hub/**`, `ceremony.rs`, `main.rs` hub boot, `config/role_file.rs`, `config/parse.rs`, `device/control/src/{identity/**,config.rs,mint/**,serve/handlers/{mint,health,routes}.rs}`, `device/console-page/src/{static_page,lib}.rs`, `device/desktop-electron/src/hub-entry.js` | Some are shared router pieces; the hub-entry operator routes and cookie/session stores are retired in product but still compile and are allowlisted. | Split shared router/matrix code from the hub-entry-only routes; delete the operator login/cookie/session stores; update the allowlist; keep the local loopback/same-origin gates. |
| Legacy approval viewer | approval-capable `/events` viewer path and approval pending/allow/deny flow in `device/device/src/http`/`mcp`/`observe` and page tests | The 2.2.14+ page declares `approval_ui=0`; with only non-approval viewers an Ask fails fast `approval_unavailable`. Legacy viewers and their tests remain for the old `/events` API. | Remove the approval viewer/API path once no supported client uses it; keep the fast-fail `approval_unavailable` and the policy warnings. Owner: runtime + page. |
| Old page components | `device/console-page/web/src/local/DAccess.tsx`, `LocalFleet.tsx` (no longer imported by the product page; tests `DAccess.test.tsx`, `LocalFleet.test.tsx` remain), plus old four-rail components used only by old-mode tests | Their capabilities moved into `DInviteAccess`, `DUpdateRollback`, settings and the overlay. `DGroupPages`, `DGroupPanel`, `LocalGroup` and `DMachinePages` are still used by the new settings/advanced path. | Delete the unused components and their tests (or move only the still-needed helpers); update `scripts/check-no-console.mjs` and `localDesign.test.ts`. |
| `txn.*` internal tools | `device/device/src/mcp/operator.rs`, `txn.*` registry rows and legacy transaction machinery | Never advertised to AI or shown on the page; still used by retained internal tests, legacy doors and existing data. | Remove only with a compatibility decision; no AI/page aliases may reappear. |
| Legacy page/legacy doors | `/api/local/mcp`, `/api/group/mcp`, grant/principal/legacy console doors, `approval_ui`/legacy `/events` | The local page uses `/api/local/mcp` and `/api/group/mcp`; legacy doors are retained for compatibility tests and older clients. | Remove per door after a compatibility window; keep the page's loopback/same-origin contract. |

## 3. `check-no-console` allowlist

`scripts/check-no-console.mjs` still exempts the retained legacy hub-entry code. Each exemption
names the rule and file pattern; the gate fails on a **stale** entry (one that matches nothing), so
removal must shrink the allowlist in the same change. The categories are:

- public-console-origin: `http/gate.rs` and `config/role_file.rs` doc/tests, `entry/origin.rs` old
  allowed-hosts policy, and the release-mirror URL in `.github/workflows/installer.yml`;
- operator-login-route / operator-auth / operator-login-ui: the legacy hub-entry routes, cookie and
  session stores, old page sign-in UI and the retained hub page in `dist/index.html`, plus
  `entryIdentity.ts`/`App.tsx`/`api.ts`/`main.tsx` and the control mint/identity handlers;
- legacy name exceptions: `console.json`, `console-token.json`, `SUMMRISE_CONSOLE_GRANT_KEY` and
  the `console-page`/`console-logic` crate names (not retired services);
- the desktop `hub-entry.js` document allowlist names retired paths only to refuse them.

The v2.2.16 gate proves the local page and active runtime contain no retired console origin,
login route, operator token/cookie store or sign-in UI; the exemptions are the remaining hub-entry
surface and are marked deprecated above.

## 4. Docs and gate follow-up

- Living docs (`PRODUCT.md`, `CONNECT-MCP.md`, `RELEASE.md`, `AGENTS.md`, the status doc) name the
  new page and AI hard contract; historical release blocks stay in `docs/history/`.
- A removal change must: delete or split the code, update the allowlist (no stale entries), update
  `scripts/gate-local.mjs`/old tests, rerun the static gates and docs link scan, and record the
  removal in `docs/history/` rather than rewriting this record.
- The legacy hub origin is not a supported product surface in v2.2.16; `docs/README.md` and the
  status doc say so. The local page remains the only operator surface.

## 5. What is genuinely retired in v2.2.16

- The old four-rail local navigation, the inline `本机`/`群组`/`接入与策略` pages and the old
  workbench as the page body (the workbench is now the "展开实时画面" overlay).
- Page-managed access no longer installs tokens or edits AI client configs from a global
  DAccess editor; the new AI 接入 panel generates/copies an invite/DSH config and revokes tokens
  it owns. (Admin group/token migration surfaces remain in settings/devices and advanced as
  retained functions, not a second product surface.)
- `member_page_destructive` default-allow for page holders.
- Public-console/operator sign-in remains retired (no route, no token input, no cookie).
