# Local Workspace Trust Boundary — Design

**Date:** 2026-12-01
**Artifact:** produced by Task 1 of `docs/superpowers/plans/2026-12-01-next-next-workstream.md`; the design the roadmap names at `2026-11-23-user-first-product-roadmap.md:51`, re-scoped to local trust.
**Status:** adopted before source work; Tasks 2–8 consume the contract defined here.

## Purpose

The single-operator console currently keeps every server entry as one global map: `http.rs` holds global `devices`, `tokens`, `codes`, `captures` and `channels`; `auth.rs` documents one token and one session with no workspace on the session; `access.rs` reads a verified Access `email` claim but never turns it into a principal. A valid cookie plus a guessed device id, capture id, journal cursor or MCP device argument is therefore enough to read another device's data.

This work gives all server entries one shared ownership check. It is **local trust**: the operator's existing local path stays byte-for-byte unchanged, and the proof produced at the end is a server-side two-workspace denial matrix at the console edge.

## The seven rulings

The following seven rulings are recorded verbatim before source work continues. Each is binding on Tasks 2–8; a task that contradicts one is a finding, not a variant.

### (a) Local trust is the whole scope, hosted/M1 stays a separate product ruling

> local trust is the whole scope, hosted/M1 stays a separate product ruling

`PRODUCT.md:25-27,96` excludes multi-tenant teams and hosted sandboxes; the product is one operator with a handful of deliberately enrolled machines. The roadmap's Task 2 is an *official hosted* gate whose required design doc does not exist. This design therefore lands the local ownership seam only: no hosted signup, no multi-tenant onboarding, no Cloudflare deploy, and no claim that the M1 hosted gate is met. Hosted onboarding remains a separate product ruling and milestone. If the controller rules that even the local seam is out of scope, Task 1 is the stop point: hand back this design doc and do not continue into source edits.

### (b) Request-level principal, not a second process

> request-level principal, not a second process

Isolation is expressed as a `Principal { workspace: WorkspaceId }` derived per request from the verified session or token, and compared by `owns(&Principal, &WorkspaceId)` at each server entry. There is no second OS process, no second listener, no per-workspace daemon and no per-workspace network boundary. Every existing module gains an additive `*_for(..., &WorkspaceId)` API; its old signature remains a thin wrapper that supplies the single local workspace. This is what keeps intermediate trees compiling and the operator's local path unchanged.

### (c) A verified identity is required, an unverified Access email never selects a workspace

> a verified identity is required, an unverified Access email never selects a workspace

The principal comes only from a verified credential: the existing session cookie, `--operator-token-file`, `--trusted-proxy` or a signature-verified Cloudflare Access JWT. The Access `email` claim is not a routing key. An unverified or missing assertion selects no workspace and leaves the refusal unchanged; a verified email still does not select a workspace, because the local workspace is the single persisted one and the email is never used as an id. No self-reported claim, hostname or email becomes a `WorkspaceId`.

### (d) Personal workspace has one member

> personal workspace has one member

The local workspace is the operator's personal workspace and has exactly one member: the operator behind the verified local credential. There is no invite, no role, no membership list and no multi-user sharing surface. Every device, code, token, capture and audit row in it belongs to that one operator. The single-operator path — session cookie, `--operator-token-file`, `--trusted-proxy`, Access sign-in — keeps working unchanged.

### (e) The two-workspace denial matrix is server-side proof at the console edge, explicitly NOT a hosted-isolation proof (roadmap `:59`)

> the two-workspace denial matrix is server-side proof at the console edge, explicitly **not** a hosted-isolation proof (roadmap `:59`)

Task 8 drives an in-process router with real cookie/token headers and a fake device on the loopback WebSocket to prove that a guessed, stale or replayed credential/address cannot cross from workspace A to workspace B: each refusal has the expected 403/404 status, the exact `workspace_*_denied` error code, zero B bytes in status/body/headers, and a successful A-path twin in the same test. This is proof about the console's own edge only. It is not proof of hosted multi-tenant isolation, and the review note records hosted/multi-tenant deployment and Access-on-a-real-edge as `unexecuted`. It never replaces the process/network boundary a hosted product would require.

### (f) Adoption/migration rule for pre-change files

> the adoption/migration rule for pre-change files (`#[serde(default)]`, legacy fixtures)

Devices, tokens, codes, sessions and captures written before this change carry no owner field. Historical rows are never silently reclassified, dropped or quarantined for lacking one: each new owner field is added with `#[serde(default)]`, and at load time a missing owner is adopted into the single local workspace once and then rewritten in the current format. Every affected task pins this with a legacy fixture loaded from the current on-disk format (`a_legacy_device_file_is_adopted_into_the_local_workspace` and its token/session twins). A lost token, a quarantined registry, or a second load that changes an id is a regression that must fail the task. `workspace.json` itself is new: if it exists but is malformed, it is quarantined through `store::quarantine` and a fresh id is minted; if it is absent, exactly one id is minted.

### (g) What each addition replaces — design rule 10 — the implicit global namespace

> what each addition replaces (design rule 10) — here, the implicit global namespace

`PRODUCT.md`'s rule 10 requires every addition to name what it replaces. The `WorkspaceId`, `Principal` and every `*_for` API replace the implicit global namespace: today an entry is found by a bare id in one process-wide map, so any valid session can address any row. After the change the row's owner is explicit and checked against the request's principal; the old global map is reached only through a wrapper that supplies the local workspace, so the operator's own local behaviour is identical while a cross-workspace address has no namespace to fall into.

## Contract landed by Task 1

- `WorkspaceId([u8; 16])`: a random 16-byte value from `auth::random_32()` truncated to 16 bytes (the same OS CSPRNG as sessions, codes and device tokens), `Copy + Eq`, with `as_hex()` and `Display` through `crate::hex::encode`. It is not an email, a hostname or a self-reported claim.
- `Workspace { id, name }` with `local(data: &Path) -> Result<Workspace, StartupError>`: load-or-mint at `<data>/workspace.json`; a loaded id must decode to exactly 16 bytes; a malformed file is quarantined through `crate::store::quarantine` and then reminted; the file is written through `crate::store::write_json_atomic_without_backup` so it is 0600 on Unix and never leaves a `.bak` (a backup would keep a signed-out identity alive).
- `Principal { workspace: WorkspaceId }` and `owns(&Principal, &WorkspaceId) -> bool`: the one check every server entry will use.
- Denial codes `WS_DEVICE_DENIED`, `WS_CODE_DENIED`, `WS_TOKEN_DENIED`, `WS_CAPTURE_DENIED`, `WS_STREAM_DENIED`, `WS_MCP_DENIED`, `WS_AUDIT_DENIED`, each a `workspace_*_denied` wire code used by Task 8's `ApiError::{forbidden, not_found}` mapping with no B content.

## Constraints carried into Tasks 2–8

- No new dependency; `mint()` uses `auth::random_32()` and hex goes through `crate::hex`.
- Additive APIs only; every old signature stays as a local-workspace wrapper.
- An owner is always taken from the caller's principal, never from a request body.
- A refusal names only the denial code, never the workspace id; where PRODUCT.md rule 7 applies it also names the next step (e.g. `--login-link`).
- No secret, token, capture byte, file content or command output enters a log, report or evidence file.
- Every Windows/browser case not actually executed is recorded as `unexecuted`.

## Rulings checklist (review gate)

- [x] (a) local trust is the whole scope, hosted/M1 stays a separate product ruling
- [x] (b) request-level principal, not a second process
- [x] (c) a verified identity is required, an unverified Access email never selects a workspace
- [x] (d) personal workspace has one member
- [x] (e) the two-workspace denial matrix is server-side proof at the console edge, explicitly **not** a hosted-isolation proof (roadmap `:59`)
- [x] (f) the adoption/migration rule for pre-change files (`#[serde(default)]`, legacy fixtures)
- [x] (g) what each addition replaces (design rule 10) — here, the implicit global namespace
