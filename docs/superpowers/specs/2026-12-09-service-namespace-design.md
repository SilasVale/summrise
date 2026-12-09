# ADR: the service namespace `mcp://` and `panel://` (v1)

Status: **ACCEPTED** - published as a tracked decision record on 2026-12-09, authored by the read-only
lane `arch-a3-namespace-design` on 2026-12-08. The migration in §8 is merged for N1-N5; the B router
is behind `SUMMRISE_P4_ROUTER`, off by default (§8 N5).
Normative for: spec `2026-12-07-console-device-architecture-design.md` §8 A3-A4 and §9; the B migration
plan's P0/P4 (`arch-b-migration-plan.md`, approved with "the service-name schema goes through the A3
ADR - no parallel schema").
Sources read for this ADR: `device/protocol/src/service.rs`, `device/console/src/{directory,channels,
http,workspace,mcp,config}.rs`, `device/console/web/src/{DevicePicker,App}.tsx`, `device/device/src/
{http,ops_console,identity}.rs`, `device/shell/src/port.rs`, `docs/ARCHITECTURE.md:41-59`,
`svc-{directory,register,resolve}-slice.md`, `ledger-round22.md` (tail).

Code line citations are as measured on 2026-12-08 and drift as the tree moves; the grammar, decisions
and security rules are the normative part.

## 1. Context, measured

- **A service name is already a validated type.** `ServiceName` (`device/protocol/src/service.rs:35`)
  is 1..=64 bytes of `[a-z0-9.-]`, dot-separated, no empty segment; the only ways in are `parse` and
  the `TryFrom` impls, and serde re-validates on read (`:63-81`, `:171-175`). It is the one name
  schema in the product.
- **Registration is versioned and bounded.** `ServiceRegistration { v, names }` with
  `SERVICE_REGISTRATION_VERSION = 1` (`:28`, `:95-118`), at most `MAX_SERVICES_PER_REGISTRATION =
  64` names (`:25`), carried optionally in the device's status frame; an unknown `v` is ignored whole
  (`understood()`, `:115`).
- **The directory is workspace-scoped, in memory.** `ServiceDirectory` keys rows by
  `(workspace hex, device id)` (`device/console/src/directory.rs:36`), 64 names/device and 4096 total
  (`:23-25`), all-or-nothing registration, and no "any workspace" read: every method takes a
  `&WorkspaceId` (`:71-188`).
- **Routing is one workspace's answer.** `ChannelRegistry::route_service` (`channels.rs:561`) returns
  the online devices of one workspace holding a name, dropping a row whose presence expired; the
  owner is the workspace recorded on the channel at connect, never one a frame names
  (`channels.rs:596-600`).
- **The aggregate `device` argument is polymorphic with a fixed precedence.** `resolve_aggregate_
  device` (`http.rs:6265-6298`): exact device id -> unique device name in the token's scope ->
  unique service in the token's scope -> `Unknown`; several service holders are `AmbiguousService`
  (`:6292`). The service candidates are computed from the workspace-scoped directory and then
  narrowed by the token's allow-list (`http.rs:6626-6638`), and the resolved device passes the
  workspace policy (`:6666-6694`). A bare name that names no machine is a 404 `unknown_device`
  (`:6716-6742`); ambiguity is a 403 `-32001 device_not_permitted` with bounded candidates
  (`:6306-6334`).
- **The page resolves services itself.** `/fleet` carries each live channel's names; `DevicePicker`
  draws them as chips under the machine (`DevicePicker.tsx:155-218`) and refuses a name with two
  holders in the console's own words (`:63-75`); `App.tsx:544-552` turns a selection into one holder's
  id or no selection at all.
- **The panel is a separate, device-local surface.** `summrise-device` serves it on
  `127.0.0.1:<port>` (`device/device/src/http.rs:244-380`), default port **7737**, not 18090
  (`device/shell/src/port.rs:17`; 18090 is historical - the spec's §1 figure is stale). The console
  relays to it through the capability-gated `/ops/frames` WebSocket and its target-list read of
  `/api/panel/browser` (`device/console/src/ops/frames.rs:386-471`, `:677`), configured with
  `--ops-frame-upstream ws://...` and `--ops-frame-device <64-hex id>` (`config.rs:271-289`). The
  panel is loopback-only and has no fleet-wide address.
- **Identity shapes.** A device id is the 64-character lowercase hex Ed25519 public key
  (`device/device/src/identity.rs:132-137`, `public_hex`), which is *exactly* a valid `ServiceName`.
  A workspace id is sixteen opaque bytes, written as 32 lowercase hex (`workspace.rs:27-51`). A device
  *name* is an operator label: trimmed, <=64 bytes, no control characters, otherwise any UTF-8
  (`http.rs:6887-6899`) - **not** a `ServiceName`.

## 2. Decisions

- **D1. Two schemes in v1, in a closed registry: `mcp` and `panel`.** An unknown scheme is refused;
  it is never re-read as a bare name.
- **D2. The authority is the existing `ServiceName` production, unchanged.** No second name schema,
  no extra charset, 1..=64 bytes. `device/protocol` owns it.
- **D3. A workspace id never appears in a service URI - in v1 or later.** Tenancy comes from the
  verified credential; a name that could carry a workspace would be a probe for another one.
- **D4. A device id appears only as the `panel` authority.** The panel is a property of one machine,
  never a fleet capability, so its address is the machine's stable id. `mcp` authorities are service
  names only; a device id there names a *service* that happens to be spelled like one.
- **D5. No path, query, fragment, userinfo, port or percent-encoding in v1.** The authority is the
  whole address; anything after it is refused as reserved, never truncated.
- **D6. The scheme is assigned by the door, never by the device.** A device registers bare
  `ServiceName`s; it cannot claim `panel://` names.
- **D7. `mcp://` is valid only at the MCP door and `panel://` only at the panel door.** A well-formed
  URI at the wrong door is a 400 that says which door it belongs to, never a fallback.
- **D8. A URI is a typed spelling of an existing argument, not a new routing layer.** Resolution order,
  the token allow-list and the workspace policy are the existing ones, applied in the existing order.
- **D9. `://` is the reserved marker.** A value containing it is a URI attempt (so an unknown scheme
  is a parse error, not a device lookup); device names containing it are audited at migration and
  forbidden afterwards.
- **D10. The registration wire does not change.** `ServiceRegistration` stays v1: a URI is a spelling,
  not a new fact, and the panel needs no registration. The new versioned shapes are `ServiceRef v1`
  (error data) and `ResolveRequest/Reply v1` (B's router).
- **D11. A bare name keeps today's meaning, byte for byte.** Every value without `://` takes the
  existing code path; the URI path is additive.

## 3. Grammar (v1)

```
service-uri  = scheme "://" authority
scheme       = "mcp" / "panel"                     ; case-insensitive, canonical lowercase
authority    = service-name                       ; exactly the existing ServiceName
service-name = 1*( %x61-7A / %x30-39 / "-" / "." ) ; 1..=64 bytes, dot segments non-empty
```

- **Canonical form**: lowercase scheme, `://`, then the authority exactly as given (a `ServiceName`
  has no alternate spelling). `MCP://Files` is refused: the scheme normalizes, the authority never
  does (uppercase is not a `ServiceName`).
- **Maximum length**: 71 bytes (7 for `mcp://` + 64).
- **Reserved but not part of v1**: `/`, `?`, `#`, `@`, `%`, `:` inside the authority. A future v2 may
  add a path; a v1 reader refuses it rather than guessing.

| scheme | authority means | resolved by | valid at |
|---|---|---|---|
| `mcp` | a registered MCP service name | `ServiceDirectory` (workspace-scoped) | the MCP door: `/mcp/all`'s `device` argument; the B router |
| `panel` | a device id (64 lowercase hex) | `DeviceRegistry` (workspace-scoped) | the panel door: the `/ops/frames` relay target and page panel links |

Examples: `mcp://terminal`, `mcp://gpu-0.node-1`, `panel://<64 hex device id>`.

## 4. Parsing rules and error kinds

Parsing is pure, allocation-bounded by the input, and does no lookup. In order:

1. **P1 - the marker.** The value must contain `://`; otherwise it is not a URI and the caller keeps
   the legacy bare-name path (`ServiceUriError::NotAUri`).
2. **P2 - the scheme.** Everything before `://`, compared ASCII case-insensitively, must be `mcp` or
   `panel`; else `UnknownScheme { scheme }`.
3. **P3 - the authority.** The rest must be non-empty (`MissingAuthority`).
4. **P4 - reserved parts.** A `/`, `?`, `#`, `@`, `%` or `:` anywhere in the authority is refused as
   `ReservedPart { part }` before the name rule runs, so the message can say "reserved for a later
   version" instead of "typo".
5. **P5 - the name.** The authority is validated by `ServiceName::parse`; a failure is
   `Authority(ServiceNameError)` and keeps that error's own message. This is the *only* name rule.
6. **P6 - the door's own shape.** After parsing, the door validates what the scheme requires: `panel`
   requires the authority to be exactly 64 lowercase hex (`config::validate_device_id` is the
   existing check, `config.rs:493`, already used at `:283`); `mcp` requires nothing beyond `ServiceName`.

```rust
// device/protocol/src/service.rs (additive)
pub enum ServiceUriError {
    NotAUri,
    UnknownScheme { scheme: String },
    MissingAuthority,
    ReservedPart { part: char },
    Authority(ServiceNameError),
}
pub struct ServiceUri { scheme: UriScheme, name: ServiceName }
```

Resolution errors, mapped onto today's answers:

| kind | when | MCP door | panel door |
|---|---|---|---|
| `Malformed` | P1-P5 failed while `://` was present | 400 `-32602`, sentence, `data.device` = as sent | 400 `invalid_service_uri` |
| `WrongDoor` | `panel://` at MCP, `mcp://` at panel | 400 `-32602`: "panel:// addresses the device panel; pass mcp:// or a device id/name" | 400: "mcp:// addresses an MCP service; pass panel:// or a device id" |
| `Unknown` | no holder in this workspace | 404 `-32602 unknown device` (existing shape) | 404 `unknown_device` (existing shape) |
| `Ambiguous` | several holders | 403 `-32001 device_not_permitted`, bounded candidates, `next` | impossible: a device id is unique |
| `OutOfScope` | holders exist but none is in the token's allow-list | collapsed into `Unknown`, exactly as today (`http.rs:6626-6638` filters first) | n/a (the panel door's gate is its session) |
| `Offline` | the row exists but no channel is online | collapsed into `Unknown` for a service (the directory drops the row; §11 open question) | 503 `device not connected`, the existing sentence (`http.rs:7610-7632`) |
| `WorkspacePolicyDenied` | resolved device not admitted by the profile | 403 `-32001 workspace_policy_denied`, existing audit row | n/a |
| `CrossWorkspace` | **never returned as such** | same answer as `Unknown`/`Denied` | same answer as `Unknown` |

`CrossWorkspace` exists in the model only to say it is never surfaced: a distinct answer would
confirm that a name exists elsewhere. This is the same rule the MCP P1 review checked.

## 5. Resolution order (unchanged layers)

At the MCP door, for a value that parses as an `mcp://` URI:

1. **Parse** to `(mcp, name)` (§4).
2. **Resolve in the caller's workspace**: `channels.route_service(&principal.workspace, &name)`
   (`http.rs:6626-6630`) - online holders only, one workspace only.
3. **Narrow by the credential**: keep holders present in `aggregate_devices` (the token's allowed ids)
   - the same filter as today, so the URI adds no reach.
4. **Decide**: 1 holder -> that device; 0 -> `Unknown`; several -> `Ambiguous` with candidates.
5. **Workspace policy** on the resolved device (`workspace.permits_device`, `http.rs:6666-6694`).
6. **Mint the scope and forward** exactly as today.

At the panel door, for a `panel://` value: parse -> validate the 64-hex id -> look it up with
`get_for(id, principal.workspace)` -> offline is the existing 503 -> the route's own gate (session or
loopback) is unchanged. No token allow-list exists on that door today and the URI does not add or
remove one.

## 6. Wire shape and backward compatibility

**`ServiceRef v1`** - one versioned spelling of a service, reused wherever a structured form is
needed:

```json
{ "v": 1, "scheme": "mcp", "name": "terminal" }
```

- **Error data (additive).** Today's refusal carries `{ "device": "<as sent>" }`
  (`http.rs:6323`). v1 adds `"service": { "v": 1, "scheme": "...", "name": "..." }` beside it, only
  when the value parsed as a URI. An old reader reads `device` unchanged; an unknown member is
  ignored, as JSON-RPC error data always has been.
- **Resolve request/reply (B's router, P4).** `ResolveRequest v1` carries one `ServiceRef v1`;
  `ResolveReply v1` carries the bounded holder list `[{ "id", "name"? }]` and which are online. A v1
  reader that receives a request without `scheme` (a legacy bare name) resolves it with today's
  precedence for one release, then the legacy form is deprecated.
- **`ServiceRegistration` stays v1.** No new field: the scheme is the door's (D6), the panel is a
  device property (D4), and a URI is a spelling of the same name. A `v2` is explicitly *not*
  proposed; if a later phase needs scheme-tagged registration it must add a member and keep a v1
  reader.
- **Backward compatibility.** Values without `://` -> the legacy path, unchanged. Values with it ->
  the URI path. A page deployed against an older console checks the capability first (§8 N3) rather
  than sending a URI that console cannot understand.
- **Forward compatibility.** An unknown scheme is refused, never re-read as a name; a v2 path is
  refused as reserved by a v1 reader, never truncated.

## 7. Security

- **S1. No cross-workspace address exists.** A URI cannot name a workspace (D3), and both resolvers
  are keyed by the caller's workspace. The strongest form of §9's isolation: what cannot be named
  cannot be probed.
- **S2. The allow-list and policy run after resolution.** The URI changes how a target is spelled,
  not which layers admit it (§5 steps 3 and 5).
- **S3. Errors do not disclose.** One answer for "not here" and "elsewhere" (`Unknown`/`Denied`), no
  cross-workspace "did you mean", and ambiguous candidates are in-scope devices only, bounded at 10
  (`mcp::device_list_bounded`).
- **S4. No path means no traversal.** The panel serves file routes; the URI carries no `/`, `..` or
  percent-decoding, so the panel's own path validation remains the only path authority.
- **S5. No smuggling.** `@`, `:`, `%` are not name characters, so no host, userinfo or encoding can
  hide in an authority.
- **S6. Bounded work before lookup.** At most 64 authority bytes, one pass, no allocation beyond the
  input's length, no unbounded candidate list.
- **S7. The wrong door is refused before any lookup**, so `panel://` on the MCP door is not an oracle
  for the panel's device set.
- **S8. The device never chooses its scheme** (D6): a compromised device cannot register a name that
  the operator's UI will present as a panel address.
- **S9. Audit stays one row per call, same fields.** A successful call records the resolved device id;
  a refusal records the value as sent (today's rule). No new audit field; a parse refusal may say
  `service_uri` in `detail`.
- **S10. The legacy path is not weakened.** The URI branch is entered only on `://`; everything else
  is the reviewed code path, unchanged and still covered by its tests.

## 8. Migration phases (no break at any step)

- **N0 (read-only lane).** ADR in evidence, then published as this tracked record (2026-12-09). No code,
  no wire. Rollback: none needed.
- **N1 - protocol type, inert.** Add `UriScheme`, `ServiceUri`, `ServiceUriError`, `ServiceRef` to
  `device/protocol`; no caller. Tests: grammar accept/refuse per §3-§4, serde re-validation, and
  golden fixtures (`device/protocol/tests/fixtures/service_uri.json`). Rollback: revert the commit;
  nothing on the wire changed. **Merged:** PR #233 `0c41da8b`.
- **N2 - MCP door.** Parse a `://` value at the aggregate `device` argument; `mcp://` resolves as §5;
  `panel://` is the wrong-door 400; `ServiceRef v1` in the refusal data. Precondition: a read-only
  scan of `devices.json` for names containing `://` (expected none; if any, they are renamed by the
  operator first). Tests: one holder routes, two holders are ambiguous, unknown is 404, wrong door is
  400, bare id/name/service tests unchanged, and a token-scope test proves no new reach. Rollback:
  revert; no state was written. **Merged:** PR #242 `86bee0d3`.
- **N3 - the page.** A shared `service-uri.ts` (parse/format, golden cases mirrored from N1), the
  picker emitting `mcp://<name>` for a service chip, `App.tsx` resolving holders from the parsed name,
  and a capability check: `GET /health` gains `features: { "service_uri": 1 }` and the page uses URIs
  only when present, else the bare name. Tests: `service-uri.test.ts`, `DevicePicker.test.tsx`,
  `App.test.tsx` (capability absent -> bare). Rollback: redeploy the previous `dist` (A1, no restart);
  the console-side capability is harmless. **Merged:** PR #250 `f507c8d9`; the `/health` capability
  PR #253 `dd32387a`.
- **N4 - panel door.** `panel://<id>` accepted where the ops-frame target is read (config keeps the
  bare id too) and in the page's panel links; `mcp://` is the wrong-door 400. Tests: id shape,
  unknown, offline 503, wrong door, and a cross-workspace id answering exactly like an unknown one.
  Rollback: keep the existing config value; no wire. **Merged:** PR #265 `226e0a21`.
- **N5 - B router.** `ResolveRequest/Reply v1` carrying `ServiceRef v1`, dual-read of the legacy bare
  name for one release, then URIs become canonical in the docs. Tests: workspace isolation with the
  same name in two workspaces, stale epoch, bounded ambiguity, zero cross-workspace disclosure.
  Rollback: the legacy flag; no schema is removed. **Merged (code, behind the flag):** Resolve v1 wire
  types PR #263 `8258b7b5`, router seam PR #268 `cf96b4b4`, router decision module PR #272 `e7207c7f`,
  aggregate-door integration PR #275 `8ba6d7bd`. **B router status (2026-12-09):** `SUMMRISE_P4_ROUTER`
  is off by default; P4-4 acceptance is in progress and the P4-5 enable window has not run (read-only
  runbook `p4-5-enable-prep.md`). The live 2.0.49 console advertises `features.service_uri: 1` but no
  `features.resolve`.

## 9. Dispatch-ready implementation briefs

Each brief is one lane: branch, single writer, evidence at
`.superpowers/sdd/round36-release/round18/r48-<lane>.md`.
All five were dispatched and merged: B1 #233, B2 #242, B3 #250 (+#253), B4 #265, B5 #268 (+#263,
#272, #275); shas in §8.

**B1 - `r48-ns-protocol` (size S, no dependency).**
Files: `device/protocol/src/service.rs`, `device/protocol/src/lib.rs`,
`device/protocol/tests/golden.rs`, `device/protocol/tests/fixtures/service_uri.json`.
Changes: `UriScheme { Mcp, Panel }` with `as_str`/`parse`; `ServiceUri::parse/authority/scheme/
as_str/Display`; `ServiceUriError`; `ServiceRef` (`v: u8 = 1`, serde). Serde for `ServiceUri` is the
bare string, re-validated on read, exactly `ServiceName`'s pattern.
Tests: each accept and each refuse row of §3-§4; scheme case; 64/65-byte authority; `a..b`, `.a`,
`a.`, `A`, `%2e`, `mcp://`, `mcp://x/y`, `http://x`, `ServiceRef` round-trip and unknown-`v` read.
Acceptance (from `device/`): `cargo test -p summrise-protocol` 0 failed; `cargo fmt --check`;
`cargo clippy -p summrise-protocol --all-targets -- -D warnings`.
Evidence: `r48-ns-protocol.md` in the round18 evidence root.
Do not touch: any console or device crate (inert by design).

**B2 - `r48-ns-mcp-door` (size M, depends B1).**
Files: `device/console/src/http.rs`, `device/console/src/mcp.rs`,
`device/console/tests/console.rs`, unit tests in `http.rs`.
Changes: at `resolve_aggregate_device`'s caller (`http.rs:6600-6640`), branch on `://`; `mcp://`
takes the service-only path (no id/name fallback); `panel://` is the wrong-door 400; refusal data
gains `ServiceRef v1`; the legacy branch is byte-identical.
Tests: `a_service_uri_routes_to_the_one_machine_offering_it`,
`a_service_uri_offered_by_several_machines_is_ambiguous_and_bounded`,
`a_service_uri_names_no_machine_when_nobody_offers_it`,
`a_panel_uri_at_the_mcp_door_is_refused_with_the_door_that_serves_it`,
`a_service_uri_adds_no_reach_beyond_the_tokens_allow_list`; the existing
`an_aggregate_device_argument_routes_a_service_name` and its neighbours must stay green unchanged.
Acceptance: `cargo test -p summrise-console` 0 failed; `cargo fmt --check`;
`cargo clippy -p summrise-console --all-targets -- -D warnings`.
Evidence: `r48-ns-mcp-door.md` in the round18 evidence root.
Do not touch: `device/protocol` (B1 owns it), the directory's presence rule.

**B3 - `r48-ns-page` (size M, depends B2).**
Files: `device/console/web/src/service-uri.ts` (+ test), `DevicePicker.tsx` (+ test), `App.tsx`,
`App.test.tsx`, `api.ts` (the `features` field), `device/console/src/http.rs` (the `/health`
`features` member).
Changes: the capability member; service chips select `mcp://<name>`; the selection resolves through
the shared parser; every other selection stays a bare id. No resolution logic in the page - it only
displays and forwards.
Tests: `service-uri.test.ts` mirrors B1's golden cases; picker chip value; ambiguous chip still
refused; capability absent -> the bare name is sent.
Acceptance (from `device/console/web/`): `npm run test:vitest -- src/service-uri.test.ts
src/DevicePicker.test.tsx src/App.test.tsx` 0 failed; `npm run typecheck`; `npm run build`; then from
`device/`: `cargo test -p summrise-console-page` 0 failed.
Evidence: `r48-ns-page.md` in the round18 evidence root, with the vitest and typecheck output.
Do not touch: the picker's refusals or the console's resolution.

**B4 - `r48-ns-panel-door` (size S/M, depends B1; shares B2's helper).**
Files: `device/console/src/http.rs`, `device/console/src/ops/frames.rs`,
`device/console/src/config.rs`, `device/console/web/src/` (panel link, if one is drawn).
Changes: resolve `panel://<id>` to a panel origin for the relay target; the config flag keeps a bare
id and gains the URI spelling; `mcp://` is the wrong-door 400.
Tests: a valid id resolves; an unknown id is 404; a device with no channel is the existing 503; a
foreign workspace's id answers exactly like an unknown one; `mcp://` is 400.
Acceptance: `cargo test -p summrise-console` 0 failed; fmt; clippy.
Evidence: `r48-ns-panel-door.md` in the round18 evidence root.
Do not touch: the panel's own routes or its loopback gate.

**B5 - `r48-ns-router-wire` (size M, depends B1, B2; B's P4).**
Files: `device/protocol/src/service.rs`, `device/console/src/http.rs` (or the new router module),
`device/console/tests/console.rs`.
Changes: `ResolveRequest/Reply v1` with `ServiceRef v1`; dual-read of a bare name for one release.
Tests: two workspaces holding the same name never see each other; a stale epoch is refused; holders
are bounded; no error text carries another workspace's name.
Acceptance: `cargo test -p summrise-console -p summrise-protocol` 0 failed; fmt; clippy.
Evidence: `r48-ns-router-wire.md` in the round18 evidence root.
Do not touch: `ServiceDirectory`'s keying or `ServiceRegistration`.

## 10. Alternatives considered, rejected

- **Authority = device reference for both schemes** (`mcp://<device>/<service>`). Rejected: it
  reintroduces the two-dimensional precedence the URI exists to remove, and it puts device names
  (mutable labels, arbitrary UTF-8) into an address.
- **Authority = service name for both, the panel registering its page names.** Rejected: every device
  offers the same panel pages, so every panel address would be ambiguous by construction; and it
  spends the 64-name registration budget on a device property.
- **A workspace id in the URI** (`mcp://<32 hex>/terminal`). Rejected: tenancy is the credential's;
  naming it repeats a fact that can disagree and invites cross-workspace probes.
- **Device names in the URI.** Rejected: a label is not an address - it is mutable, not
  `ServiceName`-shaped, and a rename would break saved URIs.
- **Scheme-tagged registration** (`ServiceRegistration v2` with `scheme` per name). Rejected for v1:
  the device must not choose its scheme, and no fact would be added.
- **No scheme; keep the polymorphic bare name only.** Rejected: it cannot tell "the service named X"
  from "the device named X", which is exactly the confusion a router must not inherit.

## 11. Consequences and open questions

- The legacy polymorphic form stays indefinitely (a client with a saved device name must keep
  working); the URI is the form the page and the router use. Documentation will say so once N5's
  router is enabled (it is merged behind the flag).
- `mcp://` keeps the directory's presence rule, so an offline holder reads as `Unknown`, not
  `Offline`. A `last_seen` tombstone would separate them but changes the directory's state; **not in
  v1** - Lead may open it later.
- The panel scheme's first consumer is one relay target; a general panel proxy is B's later work.
- `panel://` accepts a device id only. If an operator-facing label form is wanted, it should be a
  display concern that never reaches the wire.
- The spec's §1 panel port (`18090`) is stale; the canonical port is 7737 (`port.rs:17`). This ADR
  records the measured fact and does not change the spec.
- Decided 2026-12-09: this ADR is tracked at
  `docs/superpowers/specs/2026-12-09-service-namespace-design.md`. The B router's reply shape is the
  merged Resolve v1 (`ResolveReply` with bounded holders and a `truncated` flag, §8 N5).
