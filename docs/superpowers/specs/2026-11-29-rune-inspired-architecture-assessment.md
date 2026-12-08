# Rune-inspired architecture assessment

**Date:** 2026-11-29  
**Status:** assessment only; no product code or dependency changes  
**Decision owner:** Summrise architecture / device-panel workspace

## Intent

Assess which parts of [opencode-rune](https://github.com/anomalyco/opencode-rune) are useful to Summrise without importing its stack or weakening Summrise's security model. The questions are:

1. Can the device panel and React console share a Session/Activity Timeline **projection, state, and render contract** rather than merely sharing colours?
2. Can Terminal, Browser, and Files sit behind one narrow **LiveResourceHost** without putting authorization or audit policy in UI components?
3. Can Rune's `--tree` / `--script` / `--snap` acceptance model improve Summrise's existing browser gates?
4. Is an on-demand Browser sidecar worth a later spike?

The recommended first slice is deliberately smaller than the target architecture: extract the existing bounded workspace projection into a pure Rust module, version its JSON shape, and prove that shape with shared fixtures and TypeScript types. It must ship by itself, with no visible panel or console change and no change to any authorization, audit, token, route, registry, or capability behavior.

## Evidence and reference boundary

Rune was inspected on 2026-11-29 at its moving `main` branch:

- [README](https://github.com/anomalyco/opencode-rune/blob/main/README.md): four progressive-disclosure tiers; embeddable `session-view`; lazy CEF Browser sidecar; offscreen `--snap`, semantic `--tree`, scripted `--script`; explicit no-automated-test policy.
- [ARCHITECTURE](https://github.com/anomalyco/opencode-rune/blob/main/ARCHITECTURE.md): decoupled feature crates, object-safe host boundaries, downward-only dependencies, `session-view`/`opencode-ui`/`opencode-kit` separation, and `apps/browser-engine` outside the workspace.
- [`session-view` library](https://github.com/anomalyco/opencode-rune/blob/main/crates/session-view/src/lib.rs): `ViewState`, `TimelineHost`, `poll`, `read_only`, `timeline_area`, and overlays.
- [Composable host traits](https://github.com/anomalyco/opencode-rune/blob/main/crates/session-view/src/traits.rs): `TranscriptSource`, `TimelineStateAccess`, `TimelineActions`, and `TimelineClock`.
- [Standalone read-only example](https://github.com/anomalyco/opencode-rune/blob/main/crates/session-view/examples/read_only.rs): a host with no server, fixture-driven scenes, and headless capture.

Borrow the **seams and evidence model**, not Rune's implementation. Summrise is a device/control-plane product with existing authorization and audit invariants; Rune is an AI-client desktop shell. Rune's “zero tests” policy is specifically not adopted.

## Current architecture

### Product and security invariants

The canonical product model is in [PRODUCT.md](<../../../docs/PRODUCT.md#L29-L71>): Capability → Tool → Call → Record, with Session as the live object and Record as the audit plus token scope. The panel is the local, loopback-only brake; the console is the remote operator surface. The console is React built at build time into one HTML file, not a Node/Electron runtime ([PRODUCT.md](<../../../docs/PRODUCT.md#L92-L103>).

The current security chain is already layered:

- The device listener binds loopback and protects panel routes with a per-boot panel token; protected JSON also checks the peer address ([http.rs](<../../../device/device/src/http.rs#L204-L267>), [http.rs](<../../../device/device/src/http.rs#L449-L534>)).
- `/api/panel/workspace` checks loopback plus `x-summrise-panel`, then projects facts ([http.rs](<../../../device/device/src/http.rs#L776-L805>).
- MCP calls resolve the caller, registry destructive flag, grant/token policy, and transaction scope before execution. `authorize` runs before dispatch; the audit `begin` must be writable before the capability runs; the `end` follows the result ([mcp.rs](<../../../device/device/src/mcp.rs#L987-L1194>).
- The console authenticates the operator session, checks tool scope, records the proxy exchange, and forwards a signed grant or token scope to the device ([console http.rs](<../../../device/console/src/http.rs#L4334-L4428>), [console http.rs](<../../../device/console/src/http.rs#L4789-L4839>), [channels.rs](<../../../device/console/src/channels.rs#L649-L714>)). The device checks again.
- Resource invariants live below UI: file roots and canonical confinement in [files.rs](<../../../device/device/src/capabilities/files.rs#L1-L11>) and [files.rs](<../../../device/device/src/capabilities/files.rs#L968-L1037>); terminal state/audit locking in [terminal.rs](<../../../device/device/src/capabilities/terminal.rs#L1092-L1224>); lazy Chrome and target ownership in [browser.rs](<../../../device/device/src/capabilities/browser.rs#L1688-L1856>).

Any host or contract refactor must preserve those layers. UI may transport a request; it must not become the authority that permits it.

### Activity data flow today

There are three related but non-identical views:

1. **Device AI workspace.** [panel_workspace.rs](<../../../device/device/src/panel_workspace.rs#L8-L103>) pairs the bounded audit tail into `WorkspaceView`: selected Session or Machine work, up to 50 events, whole-filtered-window counts, explicit missing/unreadable/truncated states. It excludes polling reads and derives natural summaries ([panel_workspace.rs](<../../../device/device/src/panel_workspace.rs#L210-L355>). The same view drives Maud and `/api/panel/workspace` ([panel_workspace.rs](<../../../device/device/src/panel_workspace.rs#L524-L675>).
2. **Device Activity document.** [activity.rs](<../../../device/device/src/activity.rs#L535-L653>) has `ActivityRow` and `ActivityPage`, including source sequence, late-end updates, turns, receipts, and orphan ends. Its paging contract is boot-scoped and handles an end arriving after newer calls ([activity.rs](<../../../device/device/src/activity.rs#L722-L788>), [activity.rs](<../../../device/device/src/activity.rs#L988-L1051>). It shares `panel::call_pairs` with the workspace ([panel.rs](<../../../device/device/src/panel.rs#L943-L981>).
3. **Console Activity and Session rail.** The console has its own audit/live window, machine-journal joins, caller buckets, and time semantics in [api.ts](<../../../device/console/web/src/api.ts#L482-L545>), [activityMerge.ts](<../../../device/console/web/src/activityMerge.ts#L1-L88>), and [activitySummary.ts](<../../../device/console/web/src/activitySummary.ts#L1-L164>). The active Session rail independently narrows live lines, coalesces typed writes, and withholds unattributed calls in [sessionActivity.ts](<../../../device/console/web/src/sessionActivity.ts#L346-L449>). [sessionSpine.ts](<../../../device/console/web/src/sessionSpine.ts#L1-L127>) groups session → transaction → call, and [ActivityRail.tsx](<../../../device/console/web/src/ActivityRail.tsx#L168-L244>) renders it.

These views must not be flattened into one list. They answer different questions over different windows:

| View | Source | Order/cursor | Identity | Important omissions |
|---|---|---|---|---|
| Device workspace | bounded device audit tail | newest-first full snapshot, 50-event cap | audit call id | polling reads; unknown Session is not guessed |
| Device Activity | bounded device audit tail | oldest-first transcript, boot + sequence cursor | call id + begin/end sequence | late ends remain updates; orphan ends are explicit |
| Console Activity | console audit + live stream + machine journal | newest-first fetched/live merge, day counts separate | console line/trace plus machine sequence | channel boundaries, polls, repeats, unread machines are named |
| Console Session rail | live machine-wide window | newest-first per active Session | live line/running-call id | sessionless calls withheld and counted; no invented history |

A shared contract should share **event semantics and state vocabulary**, not force these profiles to share paging or counts.

### Shared UI today

[summrise-ui](<../../../device/ui/src/lib.rs#L1-L14>) owns the palette, type/spacing scale, shared shell components, and Maud primitives. React's [tokens.css](<../../../device/console/web/src/tokens.css>) is generated from it and checked by [tokens.rs](<../../../device/console/tests/tokens.rs#L1-L11>) and [tokens.rs](<../../../device/console/tests/tokens.rs#L96-L106>). This is a good visual-token boundary.

It is not an activity-state boundary. `summrise-ui` has no Session model, projection, reducer, or React implementation, and [the architecture gate](<../../../scripts/check-architecture.mjs#L45-L69>) intentionally keeps it a leaf. Putting device policy or a second UI framework there would be an inversion.

### Existing acceptance machinery

Summrise already has much of Rune's practical acceptance loop:

- [device-ui-browser.mjs](<../../../scripts/device-ui-browser.mjs#L12-L65>) validates a Rust-owned fixture manifest.
- [device-ui-a11y.mjs](<../../../scripts/device-ui-a11y.mjs>) captures accessibility/layout facts.
- [device-ui-browser.mjs](<../../../scripts/device-ui-browser.mjs#L648-L772>) runs fixed-width fixture passes, keyboard/focus checks, forced colors, reduced motion, zoom, screenshots, and live scripted interactions, then writes sanitized evidence.
- [the ignored Rust browser test](<../../../device/device/src/http.rs#L6527-L6644>) owns the loopback server, real temporary PTY/browser fixture, security prechecks, cleanup, and evidence directory.
- The React side already has Playwright, Testing Library, and Vitest ([package.json](<../../../device/console/web/package.json#L7-L35>)); [browser-gate.mjs](<../../../device/console/web/scripts/browser-gate.mjs#L1-L18>) drives the built page through an echo MCP fixture, and [screenshot.mjs](<../../../device/console/web/scripts/screenshot.mjs#L1-L23>) captures routed fixtures without a live console.
- CI already runs architecture, Rust, layout, device-browser, React type/test/build, and React browser gates ([ci.yml](<../../../.github/workflows/ci.yml#L42-L56>), [ci.yml](<../../../.github/workflows/ci.yml#L162-L178>), [ci.yml](<../../../.github/workflows/ci.yml#L220-L249>).

The Rune-inspired improvement is to add a stable semantic-tree artifact and declarative scenario input to this machinery, not to create a parallel test stack.

## Approaches and tradeoffs

### Approach A — contract-first extraction in the existing device crate (recommended)

Create a pure `activity_contract` module inside `summrise-device`. Move pairing, Session attribution, status/group/summary rules, filtering, counting, and workspace projection there. Keep `PanelFacts`, HTTP, Maud, and the console as adapters. Pin the wire shape with a small language-neutral JSON schema/fixture set and mirror the types in TypeScript.

**Advantages**

- Smallest blast radius; no new crate, dependency, runtime, route, or build artifact.
- Removes real duplication now: `panel::call_pairs`, workspace attribution/status, and transcript row construction can share primitives.
- Independently shippable and reversible: existing wrappers keep current callers working.
- Gives React a typed, fixture-proven target before any console rendering changes.
- Preserves Summrise's existing security gates and browser acceptance.

**Costs**

- Rust and TypeScript are not literally the same executable code; the schema/fixtures are the compatibility contract.
- The first slice does not yet make the console render from the shared projection.
- A later second native consumer may justify extracting a crate.

### Approach B — dedicated leaf crate now

Create `device/activity/` as `summrise-activity`, depending only on serde/chrono-like leaf facilities, and let device and console depend on it. A later WASM build could run the same projection in React.

**Advantages**

- Compile-time reuse between device and console; standalone headless examples; dependency direction enforced by Cargo and the architecture gate.
- Closer to Rune's embeddable `session-view` shape.
- Easier to fuzz/property-test the projection without the device binary.

**Costs**

- Workspace, manifest, CI, public API, and compatibility work arrive before there is a second production consumer.
- serde/chrono/build-tool choices become crate policy; WASM adds a committed artifact and source-stamp workflow.
- It still does not make React consume Rust without a server projection or WASM boundary.
- Larger than the minimum shippable seam.

Choose this only after the console actually needs the same projection in Rust or the fixture contract shows sustained cross-surface semantic drift.

### Approach C — Rune-style view/host/acceptance/sidecar refactor in one program

Introduce an embeddable timeline renderer, broad host traits, semantic driver, and Browser sidecar together.

**Advantages**

- Strong long-term conceptual symmetry with Rune.
- One architecture review covers rendering, host capabilities, and acceptance.

**Costs**

- Highest security and regression risk; touches every current surface at once.
- Conflates Summrise's three activity profiles and two authorization doors.
- A CEF sidecar is not justified by current evidence and may conflict with the user-session Chrome/helper model.
- Violates the requirement that the first slice be independently shippable with current behavior preserved.

Reject as a first step. Its useful pieces are already represented by Approaches A and B and by the staged host/acceptance work below.

## Recommended target contract

The target has three separate layers. They share vocabulary, not authority.

### 1. Projection contract

A language-neutral `ActivityContractV1` should describe:

```text
ActivityEventV1
  key                 stable source/boot + call identity; never a display string
  source_boot         source process/boot identity; required for device call rows
  call_id             source call id when present
  source_seq          begin order within the source
  end_seq             optional end order for late-result updates
  at_ms / ended_at_ms  epoch milliseconds; renderers format local time
  tool                source tool name
  group               terminal | browser | files | runs | other
  summary             source-derived human sentence
  status              running | ok | failed | refused | unknown
  session?            proven Session id only
  txn?                proven transaction id only
  args_summary?       bounded/redacted source summary
  outcome_summary?    bounded source outcome
  actor?              console | client | session | unknown, with attribution only

CanonicalActivityRecordV1
  event: ActivityEventV1
  decision? / transport?       exact source spellings for legacy profile rows
  args / outcome               bounded source strings
  error_kind? / run_id?
  duration_ms
  started                       exact UTC display spelling, formatted by the adapter

SessionV1
  id, kind, shell, holder
  state               created | idle | working | closed | unknown
  goal?               text + author; a claim, never an instruction
  open_txn? / open_purpose?
  started_at_ms / last_call? / last_call_at_ms?
  alive

ActivityPageV1
  schema_version = 1
  profile            device-workspace | device-transcript | console-live
  source             source/boot identity, cursor policy, unreadable/truncated facts
  selection          requested/selected Session, Machine work, missing Session
  sessions
  events
  counts             calls/failures/refusals/unknown over the named window
  page               limit/returned/more; profile-specific semantics
```

Rules:

- Epoch milliseconds and source sequence are authoritative; preformatted `time` is a compatibility/display field, never identity.
- Missing attribution stays missing. A token is a credential, not proof of a person or model.
- `refused` is not `failed`; a missing end is `running`, not failure.
- Unknown tools/statuses remain visible and counted as unknown.
- Device call identity is `(source_boot, call_id)`. `WorkspaceEventV1.key` is the serialized spelling `"{source_boot}:{call_id}"`; the fixture checker rejects duplicate keys in one snapshot. Console-only lines use their source/trace identity; no fake call id is invented.
- Cross-snapshot React reconciliation must use `key`, never bare `id`. The panel keeps `data-event-id` for compatibility and adds `data-event-key` for reconciliation. A payload without `source_boot` and `key` is not a valid v1 workspace event.
- Each profile documents its window and cursor. A count from a 1,000-line console window must not be presented as a whole-day count.

For the first slice, `WorkspaceViewV1` keeps every existing field from [panel_workspace.rs](<../../../device/device/src/panel_workspace.rs#L53-L64>) and adds `schema_version`; each `WorkspaceEventV1` also adds `source_boot` and `key`. The HTTP adapter takes `source_boot` from the router's existing `AppState.boot` ([http.rs](<../../../device/device/src/http.rs#L178-L188>)). Existing clients may ignore the additive fields, but no v1 consumer may use bare `id` as a cross-snapshot key. No existing field is renamed or removed.

#### Profile adapters preserve today's wire and DOM vocabulary

The pure contract uses closed semantic enums, serialized in lowercase:

```text
ResourceGroup = terminal | browser | files | runs | other
CallStatus   = running | ok | failed | refused | unknown
```

The existing surfaces do not currently map those enums identically. Versioned profile adapters own the translation; the first slice must not silently change either wire:

| Canonical fact | Workspace adapter → existing `WorkspaceEventV1` | Activity adapter → existing `ActivityRow` |
|---|---|---|
| `browser.*` group | `group: "browser"` ([panel_workspace.rs](<../../../device/device/src/panel_workspace.rs#L291-L303>)) | `group: "other"` ([activity.rs](<../../../device/device/src/activity.rs#L680-L690>)) |
| begin decision `deny` / `ask` | `status: "refused"` ([panel_workspace.rs](<../../../device/device/src/panel_workspace.rs#L305-L320>)) | retain `decision`, but an ended false call maps to `status: "failed"`; decision is not consulted by `call_row` ([activity.rs](<../../../device/device/src/activity.rs#L799-L862>)) |
| end `ok: true` | `status: "ok"` | `status: "ok"` |
| end `ok: false` without refusal | `status: "failed"` | `status: "failed"` |
| no end | `status: "running"` | `status: "running"` |

`WorkspaceProfileAdapter` and `ActivityProfileAdapter` are explicit, pure functions from `CanonicalActivityRecordV1` to their legacy row DTOs. The workspace adapter uses the shared event plus the injected formatter for `time`; the Activity adapter additionally reads the record's exact `decision`, `transport`, bounded `args` / `outcome`, `error_kind`, `run_id`, `duration_ms`, and UTC `started` spelling. Activity keeps its `verb`, `decision`, `caller`, turn, receipt, and orphan-end fields; turn assignment remains in the transcript profile after row adaptation. The console-live adapter likewise keeps its existing caller buckets, `SessionRow.tone`, and spine outcome; it does not inherit the device Activity mapping by accident.

Add separate profile fixtures rather than one ambiguous “browser refusal” case:

- `workspace-browser-refused.json`: canonical group `browser`, canonical status `refused`, workspace wire `browser` / `refused`.
- `activity-browser-refused.json`: the same canonical record, Activity wire `other` / `failed`, with `decision: "deny"` retained.
- `workspace-browser-failed.json` and `activity-browser-failed.json`: canonical and both wires use `failed`, proving refusal is not folded into ordinary failure by the workspace adapter.
- `workspace-terminal-refused.json` and `activity-terminal-refused.json`: the same status split with group `terminal`, proving group and status adapters are independent.

The fixture checker validates the canonical record and each adapter's expected legacy row. Changing either legacy mapping requires a new fixture and an explicit compatibility decision, not a shared-helper edit.

#### Serializable input and deterministic time

`activity_contract` must not accept the token-bearing `PanelFacts`. Define the minimal serializable input it actually needs:

```text
WorkspaceFactsV1
  source_boot: String
  now_ms: u64
  sessions: Vec<SessionFactsV1>
  txns: Vec<TxnFactV1>
  audit: Option<Vec<AuditLineV1>>
  audit_truncated: bool

WorkspaceQueryV1
  requested_session: Option<String>
  limit: usize

SessionFactsV1
  kind, shell, id, holder
  goal?, goal_by?
  open_txn?, open_purpose?
  last_call?, last_call_at_ms?
  alive

TxnFactV1
  id, purpose, author, session?, state, reason?
  started_at_ms, ended_at_ms?
  calls, failures, refusals, duration_ms
  retained

AuditLineV1
  id, ts_ms, event
  tool?, decision?, transport?, args?, txn?
  ok?, outcome?, error_kind?, run_id?
```

`AuditLineV1` ignores additional audit fields for forward compatibility. `PanelFacts` remains in [panel.rs](<../../../device/device/src/panel.rs#L329-L361>) and is mapped to `WorkspaceFactsV1` by the device adapter; `panel_token`, release facts, paths, enrollment state, and every other credential or machine-management field stay outside the contract.

Move the existing pure selection rule from [activity.rs](<../../../device/device/src/activity.rs#L1393-L1445>) into the contract:

```rust
pub(crate) fn select_session(
    sessions: &[SessionFactsV1],
    txns: &[TxnFactV1],
    requested: Option<&str>,
) -> Option<String>;
```

It preserves the current order exactly: explicit known Session; newest live Session with an open transaction; newest live Session; newest transaction-only Session. An unknown explicit id selects nothing. `activity::select_session` becomes a compatibility wrapper, and `panel_workspace::project` delegates to the contract.

Time formatting is injected, not discovered inside the pure module:

```rust
pub(crate) trait TimeFormatter {
    fn time(&self, at_ms: u64) -> Option<String>;
    fn date_time(&self, at_ms: u64) -> Option<String>;
}

pub(crate) fn project(
    facts: &WorkspaceFactsV1,
    query: &WorkspaceQueryV1,
    time: &dyn TimeFormatter,
) -> WorkspaceViewV1;
```

The production `PanelTimeFormatter` wraps the existing machine-local `panel::local_at`; UTC spelling remains the adapter/store concern. The contract emits authoritative epoch milliseconds and uses the formatter only for compatibility display fields such as `WorkspaceEventV1.time`. It does not call `Local`, `Utc`, `SystemTime::now`, or read `TZ`.

Canonical fixtures provide a `time_labels` map from epoch milliseconds to fixed `time` / `date_time` strings, and the Rust fixture test constructs a `FixtureTimeFormatter` from it. Therefore expected output is deterministic on every host without adding `chrono-tz` or changing the process timezone. Any future field that needs elapsed time reads `WorkspaceFactsV1.now_ms`, never the wall clock.

### 2. State contract

A pure `TimelineStateV1` reducer owns view state only:

```text
selected_session      Session id | machine | missing
selected_event_key
expanded_event_keys   stable set
follow_latest         boolean
filter                group/status/query, no authorization meaning
connection            connecting | live | offline
```

```text
reduce(state, event) -> (new_state, effects)
events: select_session, select_event, toggle_expanded, set_filter,
        set_follow, connection_changed, projection_applied
```

The reducer performs no I/O, holds no credential, and writes no audit. Rust and React may each have a thin reducer implementation over the same fixture table. The first slice reserves this shape but does not move current panel interaction state.

### 3. Render contract

Share semantics, not HTML. `TimelineRenderModelV1` is a small tree of roles, names, values, and states:

```text
SemanticNodeV1
  id                   stable semantic id
  role                 heading | list | listitem | tab | tabpanel | button |
                       status | alert | group | region | ...
  name                 accessible name
  value?               form/control value
  selected? / expanded? / checked? / disabled? / hidden?
  live?                off | polite | assertive
  focusable?
  children?

TimelineRenderModelV1
  schema_version = 1
  route / profile / viewport
  state
  nodes
```

Maud and React remain separate renderers. They must produce the same semantic tree for the same fixture and state. Canvas-only surfaces such as xterm and the Browser frame may expose a named region plus a stable data hook; scripts should not pretend the pixels are DOM.

## LiveResourceHost boundary

### Rust application-service seam

Add a later `device/device/src/live_resource.rs` containing a concrete `LiveResourceHost`, not a broad plugin host and not a UI trait:

```rust
pub(crate) struct LiveResourceHost {
    terminal: Arc<PtyRegistry>,
    browser: Arc<BrowserRegistry>,
    files_root: PathBuf,
    files_shared_root: Option<PathBuf>,
}

pub(crate) struct ResourceContext<'a> {
    pub holder: &'a Holder,       // attribution, derived after authentication
    pub session: Option<&'a str>,// proven resource scope, not permission
}

pub(crate) enum TerminalCall {
    Create(/* existing typed target + grid */),
    Write(SessionId, Vec<u8>),
    Read(SessionId, cursor, limit),
    Resize(SessionId, rows, cols),
    Close(SessionId),
    List,
    Screen(SessionId, lines),
    Goal(/* existing goal operation */),
}

pub(crate) enum BrowserCall {
    List,
    Open { url: String, owner: Option<String> },
    Navigate { target: String, url: String, owner: Option<String> },
    Eval { target: String, expression: String },
    Screenshot { target: String, owner: Option<String> },
    Cast { target: String, owner: Option<String> },
    Close { target: String, owner: Option<String> },
    Shutdown,
}

pub(crate) enum FilesCall {
    List { root: FilesRoot, path: String },
    Read { root: FilesRoot, path: String, encoding: FileEncoding },
    Write { root: FilesRoot, path: String, content: String, encoding: FileEncoding },
    Mkdir { root: FilesRoot, path: String },
}

impl LiveResourceHost {
    pub(crate) async fn terminal(&self, ctx: &ResourceContext<'_>, call: TerminalCall)
        -> Result<Value, ToolError>;
    pub(crate) async fn browser(&self, ctx: &ResourceContext<'_>, call: BrowserCall)
        -> Result<Value, ToolError>;
    pub(crate) fn files(&self, ctx: &ResourceContext<'_>, call: FilesCall)
        -> Result<Value, ToolError>;
}
```

The host owns resource dispatch and existing resource invariants. It does **not**:

- authenticate a caller, compare tokens, mint grants, or decide destructive permission;
- open/close audit records or invent transaction policy;
- accept raw CDP, arbitrary absolute file paths, or a caller-supplied root outside the configured roots;
- expose a generic `execute_anything` method;
- know about React, Maud, panel tokens, console cookies, or HTTP status mapping.

Authorization and audit remain above it:

- MCP: [mcp.rs](<../../../device/device/src/mcp.rs#L987-L1194>) keeps caller resolution, `authorize`, transaction admission, audit-before-dispatch, and audit-after-result. `DeviceServer` receives an `Arc<LiveResourceHost>` for the three live-resource families.
- Panel: [http.rs](<../../../device/device/src/http.rs#L1687-L1803>) keeps loopback/panel-token checks, panel transaction admission, and `panel_call_begin` / `panel_call_end`. The panel adapter keeps its narrower allowlist: no SSH create and no arbitrary Browser eval/CDP.
- Console: [console http.rs](<../../../device/console/src/http.rs#L4789-L4839>) remains the remote door. The device still verifies the forwarded grant/token. There is no new console-to-device registry route.
- Files confinement stays in [files.rs](<../../../device/device/src/capabilities/files.rs#L968-L1037>); Browser target ownership stays in [browser.rs](<../../../device/device/src/capabilities/browser.rs#L1688-L1856>); terminal lifecycle/state locking stays in [terminal.rs](<../../../device/device/src/capabilities/terminal.rs#L1092-L1224>).

Wiring should construct one `Arc<LiveResourceHost>` beside the existing registries in [http.rs](<../../../device/device/src/http.rs#L128-L188>) and share that exact instance with MCP and panel handlers. A test should assert pointer identity, as the current Browser fixture already does.

### React client port

Add later `device/console/web/src/liveResource.ts` with a transport-neutral port:

```ts
export type LiveResourcePort = {
  terminal: {
    create(input: TerminalCreateInput): Promise<TerminalSession>;
    write(session: string, data: string): Promise<void>;
    read(session: string, cursor: number): Promise<TerminalReadResult>;
    resize(session: string, rows: number, cols: number): Promise<void>;
    close(session: string): Promise<void>;
    list(): Promise<TerminalSession[]>;
  };
  browser: {
    list(): Promise<BrowserTarget[]>;
    open(url: string): Promise<BrowserTarget>;
    navigate(target: string, url: string): Promise<void>;
    capture(target: string): Promise<BrowserCapture>;
    close(target: string): Promise<void>;
    stop(): Promise<void>;
  };
  files: {
    list(root: FilesRoot, path: string): Promise<FileEntry[]>;
    read(root: FilesRoot, path: string): Promise<FileReadResult>;
    write(root: FilesRoot, path: string, content: string): Promise<void>;
    mkdir(root: FilesRoot, path: string): Promise<void>;
  };
};
```

`consoleLiveResource.ts` implements it with the existing cookie-authenticated `/mcp` transport and terminal SSE. It may know the selected device and legacy grant envelope; components may not. [TerminalWorkspace.tsx](<../../../device/console/web/src/TerminalWorkspace.tsx#L733-L807>), [BrowserPane.tsx](<../../../device/console/web/src/BrowserPane.tsx#L71-L130>), and [FilesPage.tsx](<../../../device/console/web/src/FilesPage.tsx#L41-L80>) receive the port instead of importing `callTool` or carrying `Grant`. [terminal.ts](<../../../device/console/web/src/terminal.ts#L101-L153>) remains a transport adapter, not policy.

The panel has a separate loopback adapter around its existing token-bearing fetch in [panel-workspace.js](<../../../device/device/assets/panel-workspace.js#L57-L91>) and terminal glue. Both adapters implement the same semantic operations; neither implements authorization.

## Semantic-tree and scripted-input acceptance

Extend the existing device and console drivers with three stable artifacts.

### `--tree`

Add `semanticTree()` to [device-ui-a11y.mjs](<../../../scripts/device-ui-a11y.mjs>) and emit `SemanticTreeV1` JSON beside each fixture result. React's Playwright gate can use the same shape via its accessibility snapshot support or the same small DOM walker. The tree includes roles, accessible names, selected/expanded/disabled/hidden/live state, and focusability; it excludes token values, raw terminal bytes, and page contents.

Golden scenarios should cover:

- Session selected, Machine work, missing Session, unreadable audit, empty audit, bounded window;
- running → failed update without changing event identity;
- refused versus failed; unknown tool retained;
- Terminal/Browser tab selection and Follow current;
- console caller buckets, sessionless withholding, and session spine grouping.

### `--script`

Accept a declarative JSON scenario rather than adding more hard-coded CDP branches:

```json
{
  "schema_version": 1,
  "name": "workspace-session-switch",
  "steps": [
    {"op":"goto","path":"/panel?session=session-1"},
    {"op":"assertTree","contains":[{"role":"heading","name":"AI activity"}]},
    {"op":"click","role":"tab","name":"Browser"},
    {"op":"waitFor","role":"tabpanel","name":"Browser"},
    {"op":"snap","file":"workspace-browser-1280.png"}
  ]
}
```

Allowed operations: `goto`, `click`, `fill`, `press`, `waitFor`, `assertTree`, `assertAudit`, and `snap`. Selectors use role + accessible name; stable semantic ids are the fallback for xterm/Browser canvas regions. Scripts are fixture-only and run under the existing network boundary and owned-session cleanup. Controlled failures are labeled as fixtures, never reported as operator successes.

### `--snap`

Keep screenshots as evidence, not truth. Reuse the existing fixed viewport, forced-colors, reduced-motion, zoom, and screenshot code in [device-ui-browser.mjs](<../../../scripts/device-ui-browser.mjs#L704-L760>) and [screenshot.mjs](<../../../device/console/web/scripts/screenshot.mjs>). A snapshot pass must name its fixture, viewport, semantic-tree hash, and source build so two surfaces can be compared without pretending pixel identity is required.

## Browser sidecar assessment

**Recommendation: no sidecar work now; allow a measurement-driven spike later.**

Rune's [README](https://github.com/anomalyco/opencode-rune/blob/main/README.md) describes a lazily fetched, isolated CEF sidecar excluded from the workspace, and [ARCHITECTURE](https://github.com/anomalyco/opencode-rune/blob/main/ARCHITECTURE.md) separates the pure-Rust client, shared Browser policy, and engine binary.

Summrise already gets much of the startup benefit: [BrowserRegistry](<../../../device/device/src/capabilities/browser.rs#L1688-L1817>) starts Chrome only on the first call that needs it, supports managed/system Chrome or Chromium/Edge, chooses its debug port/profile, and shuts the process tree down. It can also launch through the per-user helper so the Browser uses the logged-in user's session and profile. Replacing that with CEF would be a product change, not an architecture cleanup.

A later spike is worthwhile only if measurements show persistent problems that the managed Browser pack, lazy launch, and helper cannot solve: version skew, discovery failure, crash recovery, profile isolation, update/signing burden, or service/session interaction. The spike must prove:

- no Browser process or large engine payload at device startup;
- time-to-first-frame and memory are no worse than the current managed Chrome path;
- the user's network, cookies/profile, visible takeover, and Web Serial behavior still work;
- offline install/repair and signed update paths work on Windows;
- crash/restart cannot leave an unowned Browser or debugger endpoint;
- existing tool results, target ownership, audit, and console behavior remain compatible.

Until those questions have measurements, a sidecar adds a second Browser lifecycle, binary/update surface, and signing story without a demonstrated user benefit. WebView2/Chrome replacement is explicitly out of scope.

## Recommended smallest first slice

### Scope

1. Add `device/device/src/activity_contract.rs` as a pure module. It may use `std`, serde, and serde_json already in the crate; it may not import chrono, Maud, Axum, `AppState`, registries, tokens, audit, or UI assets.
2. Register `mod activity_contract;` in [main.rs](<../../../device/device/src/main.rs#L20-L48>). This is the only module-root change in the slice.
3. Move reusable primitives from [panel.rs](<../../../device/device/src/panel.rs#L943-L981>) and [panel_workspace.rs](<../../../device/device/src/panel_workspace.rs#L8-L355>): call pairing, Session attribution and selection, closed semantic status/group rules, source summaries, filtering, counts, and `WorkspaceViewV1` projection.
4. Keep `panel_workspace::project` as a compatibility wrapper and keep its Maud renderer. Keep the Activity transcript's turns, receipts, orphan ends, and boot/sequence paging in [activity.rs](<../../../device/device/src/activity.rs#L535-L1051>), but call the shared primitives and the explicit `ActivityProfileAdapter`.
5. Add `device/activity-contract/v1/workspace.schema.json`, `activity.schema.json`, `fixtures/manifest.json`, the fixture files, and `device/activity-contract/README.md`. This directory is data, not a Cargo crate.
6. Add `device/console/web/src/activityContract.ts` and `activityContract.test.ts` with TypeScript types and a runtime guard over the same fixtures. No React component changes in this slice.
7. Add the additive `schema_version`, `WorkspaceEventV1.source_boot`, and `WorkspaceEventV1.key` fields to `/api/panel/workspace`; retain every existing field, cap, route, header, peer check, and panel DOM hook. Fill `source_boot` from `AppState.boot`.
8. Update [panel-workspace.js](<../../../device/device/assets/panel-workspace.js#L147-L197>) to reconcile by `data-event-key` while preserving `data-event-id` and all existing classes/labels. A missing key is a fixture/protocol error, not permission to fall back to bare id across snapshots.
9. Add the dependency-free fixture/schema checker and source-import checker described below, their unit tests, and CI steps. No package or Cargo dependency changes.

### Explicitly not in the slice

- No `LiveResourceHost`, React port, semantic-tree driver, new MCP tool, new route, new crate, WASM artifact, or Browser sidecar.
- No console visual or interaction change.
- No change to token/grant scope, audit shape, transaction policy, path confinement, target ownership, or terminal lifecycle.
- No attempt to make the console read the loopback panel endpoint.
- No change to the existing Activity wire mapping for Browser group or refused/failed status; only its adapter and separate fixtures are added.

### Acceptance criteria

- Existing panel HTML, JSON, projection, Activity, security, and layout tests pass without behavior changes.
- Every workspace event has a unique `(source_boot, call_id)` key; a restart fixture with a repeated call id produces a different key, and running → finished updates retain the same key.
- Shared profile fixtures prove empty versus unreadable, Machine versus Session, missing Session, polling exclusion, whole-window counts, truncation, refused versus failed, Browser group differences, running updates, unknown tools, and deterministic ordering.
- The canonical fixture loader, schema checker, consistency checks, Rust projection tests, and TypeScript guard all accept the same manifest; mutation tests prove malformed identity, enum, count, cap, adapter mappings, and invalid nested Session/txn/audit/event array elements fail.
- Fixture output is identical under different host timezones because the formatter is injected; no contract test reads `Local`, `Utc`, `SystemTime`, or `TZ`.
- The source-import checker rejects every forbidden UI/HTTP/auth/audit/registry import, all I/O/environment/process/network `std` modules, and every `super::` / `crate::` reference; its own tests prove both accept and reject cases.
- `/api/panel/workspace` remains loopback + panel-token only; no token appears in its JSON or evidence.
- The architecture gate still reports zero upward dependencies.
- The slice can be reverted independently; no console or device consumer must upgrade in lockstep.

## Exact file and interface boundaries

### New files — first slice only

| Path | Responsibility | Must not contain |
|---|---|---|
| `device/device/src/activity_contract.rs` | serializable input/output DTOs, pure selection/projection, semantic enums, profile adapters, injected formatter trait | HTTP, Maud, chrono, auth, audit, registries, wall clock, UI copy beyond source summaries |
| `device/activity-contract/v1/workspace.schema.json` | workspace v1 wire schema, including `schema_version`, `source_boot`, and `key` | credentials, real device ids, personal paths |
| `device/activity-contract/v1/activity.schema.json` | canonical activity record + legacy Activity adapter fixture schema | a changed Activity wire contract |
| `device/activity-contract/v1/fixtures/manifest.json` | canonical sorted fixture list, profile, and schema assignment | generated code or runtime data |
| `device/activity-contract/v1/fixtures/*.json` | projection facts/query/fixed `time_labels`/expected view, or canonical record/expected profile rows | terminal payloads, tokens, live host data |
| `device/activity-contract/README.md` | profile/window/identity/formatter/compatibility rules | implementation policy duplicated from source |
| `device/console/web/src/activityContract.ts` | TS v1 types and runtime guard | fetch, React, authorization, projection duplication |
| `device/console/web/src/activityContract.test.ts` | fixture compatibility and mutation tests | live network or real device calls |
| `scripts/check-activity-contract.mjs` | canonical manifest loader, small schema validator, cross-field consistency checks, and source-import guard | npm dependencies, network, generated artifacts |
| `scripts/check-activity-contract.test.mjs` | validator and source-import accept/reject tests | live device calls, product source edits |

### Existing files — first-slice allowlist

| Path | Allowed boundary |
|---|---|
| [main.rs](<../../../device/device/src/main.rs#L20-L48>) | add `mod activity_contract;` only |
| [panel.rs](<../../../device/device/src/panel.rs#L329-L361>) | keep token-bearing `PanelFacts` outside; map it to `WorkspaceFactsV1`; re-export/delegate `call_pairs`; no new policy |
| [panel_workspace.rs](<../../../device/device/src/panel_workspace.rs#L53-L103>) | keep `project` wrapper and Maud rendering; map adapter facts/query/formatter into the pure contract |
| [activity.rs](<../../../device/device/src/activity.rs#L535-L1051>) | keep transcript rows/paging/ledger and legacy wire; delegate selection/pairing/semantic mapping through `ActivityProfileAdapter` |
| [http.rs](<../../../device/device/src/http.rs#L776-L805>) | keep route, peer/token checks, fact assembly, and response mapping; pass `AppState.boot`; expose only additive v1 identity fields |
| [panel-workspace.js](<../../../device/device/assets/panel-workspace.js#L147-L197>) | reconcile by `data-event-key`; preserve `data-event-id`, classes, labels, escaping, and polling behavior |
| [ci.yml](<../../../.github/workflows/ci.yml#L42-L56>) | run fixture/schema/import checks before compilation; no product runtime change |

### Existing or new files — reserved for later phases

| Path | Reserved boundary |
|---|---|
| [api.ts](<../../../device/console/web/src/api.ts#L482-L545>) | Phase 4: import canonical event types; do not replace audit transport in the first slice |
| [sessionActivity.ts](<../../../device/console/web/src/sessionActivity.ts#L346-L449>) | Phase 4: adapt `LiveLine`/`StartedCall`; keep write coalescing/jump behavior as view logic |
| [sessionSpine.ts](<../../../device/console/web/src/sessionSpine.ts#L1-L127>) | Phase 4: consume canonical event/txn fields; do not infer missing attribution |
| [ActivityTimeline.tsx](<../../../device/console/web/src/ActivityTimeline.tsx#L775-L1064>) and [ActivityRail.tsx](<../../../device/console/web/src/ActivityRail.tsx#L168-L244>) | Phase 4: remain renderers; no direct audit/security policy |
| [summrise-ui](<../../../device/ui/src/lib.rs#L1-L14>) | unchanged; visual tokens/components only |
| [device-ui-browser.mjs](<../../../scripts/device-ui-browser.mjs>) and [device-ui-a11y.mjs](<../../../scripts/device-ui-a11y.mjs>) | Phase 2: semantic-tree/scenario/snapshot artifacts; keep existing gates |
| `device/device/src/live_resource.rs` | Phase 3: resource dispatch only; no auth/audit/UI |
| `device/console/web/src/liveResource.ts` and `consoleLiveResource.ts` | Phase 3–4: client port + existing transport adapter; no policy |

### Canonical fixture loading and schema validation

The fixture directory has one canonical manifest and two explicit fixture kinds:

```text
fixtures/manifest.json
  schema_version: 1
  fixtures: [{file, kind, profile, schema}]   // sorted by file, no duplicates

projection fixture
  schema_version, profile: "workspace", source_boot
  facts: WorkspaceFactsV1
  query: WorkspaceQueryV1
  time_labels: {"<epoch_ms>": {time, date_time}}
  expected: WorkspaceViewV1

adapter fixture
  schema_version, profile: "workspace" | "activity"
  source_boot
  canonical: CanonicalActivityRecordV1
  expected_workspace?: WorkspaceEventV1
  expected_activity?: LegacyActivityRow
```

`scripts/check-activity-contract.mjs` is the canonical loader/checker. It:

1. Reads `fixtures/*.json` with Node built-ins, sorts filenames, excludes the manifest, and requires exact set equality with the manifest—missing, extra, duplicate, or unsorted entries fail.
2. Parses each fixture and validates it against the manifest-selected schema. The checker implements a deliberately small JSON Schema subset (`type`, `required`, `properties`, `additionalProperties`, `enum`, `const`, numeric/array bounds, `minItems`, `maxItems`, `uniqueItems`, `items`, `prefixItems`, `pattern`, and local `$ref`) and fails on an unsupported schema keyword rather than silently skipping it. `items` validates every array element; when `prefixItems` is present, `items` validates only the elements after the positional prefix, and `items: false` forbids extras. Nested `sessions`, `txns`, `audit`, and `events` arrays therefore cannot pass with an invalid element merely because the outer property is an array.
3. Checks contract consistency without reimplementing the projection: non-empty `source_boot`; `key == "{source_boot}:{call_id}"`; unique event keys; closed group/status enums; `events.len <= limit <= 50`; `counts.calls >= events.len`; failure/refusal counts within total; truncation agrees with the audit cut or capped result; missing-Session/Machine selection invariants; every displayed timestamp has a matching fixed `time_labels` entry; and the exact legacy Browser/refused adapter mappings.
4. Emits no generated code or runtime artifact. Rust and TypeScript consume the same JSON fixtures.

The Rust fixture test uses `include_str!` for the manifest and every listed fixture, deserializes them through the real DTOs, builds `FixtureTimeFormatter` from `time_labels`, runs `project` / the profile adapters, and compares complete serialized output. It also asserts that its compiled fixture list exactly matches the manifest. The TypeScript test loads the same manifest/files with `readFileSync`, runs the runtime guard, and repeats the mutation cases. `scripts/check-activity-contract.test.mjs` proves the checker accepts a valid fixture and rejects missing identity, duplicate keys, invalid enums, count/truncation inconsistency, cap violations, missing time labels, wrong profile-adapter output, and invalid nested array elements: a non-string Session id, a non-numeric transaction count, an audit line with a non-numeric call id, and an event with a missing `source_boot` or invalid status. It also tests `prefixItems` positionally and `items: false` against an extra element.

No new runtime dependency is introduced: there is no Ajv, schemars, zod, chrono-tz, code generator, or WASM step. Node is already a CI/build tool, and serde/serde_json already exist in the Rust crate.

### Source-level purity gate

`node scripts/check-architecture.mjs` validates Cargo package edges; it cannot see imports between modules inside `summrise-device`. The canonical `scripts/check-activity-contract.mjs` gate therefore also checks the production source text, using only Node built-ins.

The checker strips comments/string literals, inspects `use` / `::` references, and enforces a positive allowlist rather than treating all of `std` as safe:

- allowed external roots: `serde` and `serde_json`; `serde_json::from_reader` / `to_writer` and other reader/writer-based I/O helpers are denied;
- allowed `std` modules only: `collections`, `cmp`, `convert`, `error`, `fmt`, `iter`, `marker`, `mem`, `num`, `ops`, `option`, `result`, `slice`, `str`, `string`, and `vec`; safe prelude types such as `String`, `Option`, `Result`, and `Vec` are allowed unqualified;
- the only allowed parent/crate reference is `self::...`; every `super::...` and `crate::...` reference is rejected, including unlisted parent modules;
- every unlisted `std` module is denied, explicitly including `fs`, `net`, `process`, `env`, `time`, `io`, `thread`, `sync`, `path`, `ffi`, and `os`;
- forbidden external/runtime facilities: `maud`, `axum`, `tokio`, `chrono`, `summrise_ui`, `SystemTime`, `Instant`, `Local`, `Utc`, and environment/timezone access;
- forbidden credential/audit identifiers: `panel_token`, `AppState`, `Audit`, `PtyRegistry`, `BrowserRegistry`, `TxnRegistry`, `Holder`, and `Grant`.

`scripts/check-activity-contract.test.mjs` feeds the combined checker allowed snippets and one fixture for every forbidden class, including a comment/string false-positive case. Deny fixtures explicitly cover `std::fs::read`, `std::net::TcpStream`, `std::process::Command`, `std::env::var`, `std::time::SystemTime`, `super::fsutil`, `super::identity`, an otherwise-unlisted `super::some_module`, `crate::panel`, source/file inclusion macros, and `#[path = "..."]` attributes. CI runs the combined canonical fixture/import gate and its tests in the device job before cache, build, or compilation. This is intentionally a source boundary test, not a second dependency graph; the existing Cargo architecture gate remains in force.

## Migration steps

### Phase 0 — baseline and freeze behavior

1. Record current projection fixtures and commands for [panel_workspace.rs](<../../../device/device/src/panel_workspace.rs#L738-L1458>), [activity.rs](<../../../device/device/src/activity.rs>) tests, panel JSON/security tests in [http.rs](<../../../device/device/src/http.rs>), React activity tests, layout, and device/console browser gates.
2. Write down the three profile windows and identity rules from this document. Do not “unify” cursors or counts.

**Ship gate:** baseline is green and the only intended behavioral change is none.

### Phase 1 — first slice

1. Add `activity_contract.rs`, register it in `main.rs`, and add the canonical manifest, schemas, fixtures, fixed formatter, and source-import checker without changing callers.
2. Move pairing, Session attribution/selection, semantic enums, and workspace projection into the contract; map token-bearing `PanelFacts` to `WorkspaceFactsV1`; make `panel_workspace::project` delegate with the production formatter.
3. Make Activity row construction use shared pairing and `ActivityProfileAdapter` while retaining its legacy Browser/status wire, turns, receipts, orphan ends, and paging.
4. Add `source_boot` / `key` to the workspace wire from `AppState.boot`; add `schema_version`; update panel reconciliation to `data-event-key` without changing existing DOM hooks.
5. Add TypeScript types/guard and fixture tests only; add the canonical checker/import checker tests and CI commands.
6. Run the full relevant Rust/React/architecture/fixture/layout/browser gates.

**Ship gate:** the acceptance criteria above; no user-visible panel or console behavior/security change, and only additive v1 identity fields on the workspace wire.

### Phase 2 — semantic acceptance

1. Add `SemanticTreeV1` capture to the existing device accessibility helper and React Playwright gate.
2. Add declarative scenario validation and role/name execution to the existing drivers.
3. Add golden trees for the shared projection fixtures and the three activity profiles.
4. Keep screenshots and existing CDP interaction coverage; do not replace them.

**Ship gate:** the same fixture yields the same semantic tree on panel and console where the profile promises parity; scripts fail on role/name/state drift and never leak credentials or terminal payloads.

### Phase 3 — LiveResourceHost, one resource at a time

1. Add the concrete host with Terminal only; share the exact registry instance between MCP and panel.
2. Route MCP and panel Terminal operations through it while leaving their existing auth/audit wrappers in place.
3. Add Browser, preserving panel's no-eval/no-raw-CDP restrictions and target ownership.
4. Add Files, preserving configured roots, canonical confinement, byte caps, and no delete/rename behavior.
5. Add the React `LiveResourcePort` and inject it into Terminal, Browser, and Files components one at a time.

**Ship gate after each resource:** existing capability, authorization, audit, ownership, and browser acceptance tests pass; no UI component imports policy or credential types.

### Phase 4 — console projection adoption

1. Adapt console `LiveLine`/`StartedCall` and machine-journal rows into `ActivityEventV1` without inventing Session attribution.
2. Keep console-specific merge, day counts, caller buckets, and search in view adapters unless a fixture proves they belong in the shared projection.
3. If the console server needs the same Rust projection, evaluate Approach B. If only the browser needs it, keep the server-produced JSON boundary rather than adding WASM.

**Ship gate:** console Activity and Session rail preserve their current windows, counts, labels, evidence, and keyboard behavior.

### Phase 5 — optional crate and Browser spike

Only after Phases 1–4 show real reuse, consider a leaf crate/WASM build. Only after measured Browser pain, run the sidecar spike described above. Neither is required for the first slice.

## Test strategy

| Layer | What it proves | Existing/new evidence |
|---|---|---|
| Canonical fixtures/schema | manifest completeness, nested array schema conformance, identity/count/cap/time/adapter consistency | `scripts/check-activity-contract.mjs`; nested-element and `items` / `prefixItems` mutation tests in `scripts/check-activity-contract.test.mjs`; Rust and TS load the same manifest |
| Pure projection | pairing, attribution, selection, status/group/summary, filtering, counts, cap, ordering, unknown handling | Rust unit/property tests over `device/activity-contract/v1/fixtures/*.json`; no I/O |
| Deterministic time | expected display strings do not depend on host timezone | `FixtureTimeFormatter` + `time_labels`; no wall-clock/environment access in the contract |
| Identity | repeated call ids after restart do not collide; running → finished keeps one key | Restart fixture; `(source_boot, call_id)` uniqueness; panel `data-event-key` reconciliation |
| Wire compatibility | additive `schema_version`, `source_boot`, and `key`; old fields/DOM hooks unchanged | Axum `/api/panel/workspace` tests; TS runtime-guard fixture tests |
| Profile semantics | workspace/Activity keep their different Browser and refused/failed wire mappings; console-live stays separate | Separate workspace/Activity adapter fixtures; existing [activity.rs](<../../../device/device/src/activity.rs#L3124-L3225>) late-end tests and [activityMerge.ts](<../../../device/console/web/src/activityMerge.ts>) tests |
| Import purity | `activity_contract` cannot reach UI, HTTP, auth, audit, registries, wall clock, I/O, environment, process, network, source/file inclusion, or any parent/crate module | `scripts/check-activity-contract.mjs`; positive `std` allowlist and inclusion/`#[path]`/filesystem/network/process/environment/`super::` deny tests |
| Security | loopback/token/session/scope/destructive/audit-before-dispatch still hold | Existing device MCP/panel tests and console proxy tests; no policy in contract/host |
| Resource invariants | terminal identity/lifecycle, Browser ownership/lazy launch, Files confinement/caps | Existing capability tests; later host integration tests using the same registries |
| Semantic render | roles/names/state match across surfaces | New `SemanticTreeV1` goldens in device and React browser gates |
| Scripted input | selection, tabs, evidence, filters, failure states work through real interaction | Extend [device-ui-browser.mjs](<../../../scripts/device-ui-browser.mjs>) and [browser-gate.mjs](<../../../device/console/web/scripts/browser-gate.mjs>) with declarative scenarios |
| Visual/layout | no clipping, overflow, focus, contrast, motion regressions | Existing [layout-gate.mjs](<../../../scripts/layout-gate.mjs>), [screenshot.mjs](<../../../device/console/web/scripts/screenshot.mjs>), token/contrast tests |
| Architecture | no upward dependency or UI-policy inversion | `node scripts/check-architecture.mjs` plus the intra-crate source-import checker |

Commands for the first implementation slice:

```sh
node scripts/check-activity-contract.mjs
node --test scripts/check-activity-contract.test.mjs
cargo test --manifest-path device/Cargo.toml -p summrise-device activity_contract::tests
cargo test --manifest-path device/Cargo.toml -p summrise-device panel_workspace::tests
cargo test --manifest-path device/Cargo.toml -p summrise-device activity::tests
cargo test --manifest-path device/Cargo.toml -p summrise-device http::tests
cargo test --manifest-path device/Cargo.toml -p summrise-console
cargo test --manifest-path device/Cargo.toml -p summrise-ui
node scripts/check-architecture.mjs
npm --prefix device/console/web test
npm --prefix device/console/web run typecheck
npm --prefix device/console/web run build
npm --prefix device/console/web run gate:browser
SUMMRISE_PANEL_DIR=/tmp/summrise-panel-review \
  cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device \
  -- --ignored render_panel_for_review
node scripts/layout-gate.mjs /tmp/summrise-panel-review 390 1280
SUMMRISE_DEVICE_UI_OUT=/tmp/summrise-device-ui-review \
  cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device \
  device_ui_browser_acceptance -- --ignored --nocapture
```

The semantic-tree/scenario tests supplement these commands; they do not replace unit, security, or real-browser tests.

## Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| One contract falsely unifies three windows | Wrong counts, cursors, or attribution on one surface | Explicit `profile`; fixture each window separately; keep console day counts and device transcript paging outside the shared core |
| Audit rows lack Session/evidence | Guessed ownership and misleading activity | Optional fields only; missing stays unknown/withheld; reuse existing no-guess rules |
| Call id reuse across boots | Row identity collision | Required `source_boot` + `key`; restart fixture; preserve existing boot+sequence cursor rules |
| Host-timezone drift | Fixture or display output changes by machine | Injected `TimeFormatter`; fixed `time_labels`; no clock/environment access in the pure module |
| Console merge identity differs from device call identity | Duplicate or lost rows | Profile-specific source identity; never synthesize a call id; keep merge adapter outside projection |
| Status/group vocabulary drift | Browser or refusal appears differently than the existing wire | Closed semantic enums plus explicit workspace/Activity adapters and separate profile fixtures |
| Schema/TypeScript drift | Runtime parse failures or silent field loss | Canonical manifest, dependency-free schema checker, mutation tests, shared Rust/TS fixtures, additive changes only |
| Intra-crate import inversion | Pure contract reaches HTTP/UI/auth/audit despite a clean Cargo graph | Source-level import checker with allow/deny tests in CI |
| Host becomes a bypass | UI or a new route executes without auth/audit | Host has no credential/policy/audit API; existing wrappers remain mandatory; integration tests assert audit-before-side-effect |
| Browser host exposes too much | Arbitrary CDP or cross-Session target access | Typed allowlist; panel adapter excludes eval; ownership checks stay in `BrowserRegistry` |
| Files host accepts arbitrary roots | Sandbox escape | Root enum, configured paths only, canonical checks and caps stay in `files.rs` |
| Semantic snapshots become brittle | Tests fail on harmless markup changes | Assert roles/names/state, not class names or full HTML; pixels remain secondary evidence |
| Acceptance artifacts leak data | Token/terminal/profile disclosure | Sanitized tree/report; no token values, raw terminal bytes, or personal paths; existing owned fixture/network boundary |
| New crate/WASM too early | Build/update overhead and public API burden | Stay with Approach A until a second consumer proves value |
| Browser sidecar duplicates lifecycle | Version/update/signing/profile regressions | No sidecar now; measurement-driven spike with explicit success criteria |

## Non-goals

- Replacing WebView2, Chrome, Chromium, Edge, the per-user helper, or the managed Browser pack now.
- Moving authorization, token/grant minting, destructive policy, transaction admission, or audit into React, Maud, a render model, or `LiveResourceHost`.
- Adding a new MCP tool, remote panel route, generic resource executor, raw CDP surface, file delete/rename, or UI approval queue.
- Turning Summrise into an agent orchestrator, conversation-thread product, cloud IDE, or multi-tenant service.
- Sharing HTML or a UI framework between Rust and React; the shared render contract is semantic.
- Replacing Summrise's automated tests with Rune's no-test policy.
- Changing current panel copy, layout, interaction, security, or console visuals in the first slice.
- Adding runtime Node/Electron, a new dependency, a WASM artifact, or a Cargo workspace member in the first slice.

## Decision

Proceed with **Approach A**. The first slice is a pure, versioned workspace projection plus shared fixtures and TypeScript types, shipped behind unchanged panel routes and security. It creates the seam required for later semantic acceptance and a narrow LiveResourceHost without making the console, Browser engine, or authorization model part of the same change.
