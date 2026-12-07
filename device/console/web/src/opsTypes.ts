/**
 * Ops workspace contract types — the read-only projection of the canonical OpsEvent
 * (ai-ops-ui-design.md §11.3; ai-ops-master-design.md §4.1/§4.2).
 *
 * M0 builds against these types only. The `/ops/*` endpoints may not exist on the target SHA, so
 * nothing here calls them: a caller injects already-redacted, server-grouped events. The client
 * never invents a `kind`, re-derives a group count, or writes a fourth decision value.
 */

/** Exactly 10 renderer values. This is the only switch the client is allowed to make. */
export const OPS_UI_CARDS = [
  "agent_step", "browser", "screenshot", "terminal", "file_diff",
  "screen_op", "file_op", "release_ci", "approval", "decision"
] as const;
export type OpsUiCard = (typeof OPS_UI_CARDS)[number];

/** The closed status set carried on every card. */
export const OPS_STATUSES = ["queued", "running", "ok", "failed", "denied", "cancelled", "timed_out"] as const;
export type OpsStatus = (typeof OPS_STATUSES)[number];

/** Source labelling: `executed` was retired and maps to `recorded`. */
export const OPS_LIFECYCLES = ["recorded", "reported", "relayed"] as const;
export type OpsLifecycle = (typeof OPS_LIFECYCLES)[number];

/** The 18 canonical wire kinds. `ui_card` is derived from these by the server, never here. */
export const OPS_KINDS = [
  "ToolBegin", "ToolEnd", "StdoutChunk", "StderrChunk", "FileOp", "BrowserAction",
  "BrowserFrame", "Screenshot", "Approval", "Decision", "Error", "Metric",
  "TxnBegin", "TxnEnd", "GoalSet", "SessionOpened", "SessionClosed", "Heartbeat"
] as const;
export type OpsKind = (typeof OPS_KINDS)[number];

export const OPS_ACTORS = ["client", "console", "operator", "host"] as const;
export type OpsActor = (typeof OPS_ACTORS)[number];

export const OPS_DECISIONS = ["allow", "deny", "cancel"] as const;
export type OpsDecision = (typeof OPS_DECISIONS)[number];

export interface OpsFrame {
  kind: "viewport" | "screenshot" | "terminal" | "capture";
  id: string;
  seq?: number;
  ts_ms: number;
}

export interface OpsLinks {
  diff?: string;
  evidence?: string;
  run?: string;
  shot?: string;
  journal?: string;
}

/**
 * One typed card's view model. All free text is already redacted and capped by the server
 * (`args_summary` 200 / `result_summary` 160); the UI only renders it.
 */
export interface OpsEventView {
  id: string;
  run?: string;
  txn?: string;
  /** `trace.call` — a join key for one call's begin/end pair, never a container. */
  call?: string;
  session?: string;
  step: number;
  seq: number;
  end_seq?: number;
  /** Cross-source order key; within one source `seq` (then `at_ms`) breaks ties. Server-supplied. */
  source_rank?: number;
  ui_card: OpsUiCard;
  lifecycle: OpsLifecycle;
  status: OpsStatus;
  at_ms: number;
  time?: string;
  duration_ms?: number;
  error_kind?: string;
  actor: OpsActor;
  args_summary: string;
  result_summary: string;
  frame?: OpsFrame;
  links?: OpsLinks;
  /** agent_step */
  step_label?: string;
  goal_ref?: string;
  plan_ref?: string;
  /** browser */
  url?: string;
  frame_id?: string;
  viewport_w?: number;
  viewport_h?: number;
  takeover_state?: "idle" | "you-control" | "released";
  /** screenshot */
  shot_id?: string;
  captured_at_ms?: number;
  size?: string;
  /** terminal */
  session_id?: string;
  command?: string;
  output_summary?: string;
  approval_ref?: string;
  /** file_diff / screen_op / file_op / release_ci */
  path?: string;
  added?: number;
  removed?: number;
  hunks?: number;
  target?: string;
  verb?: string;
  scope?: string;
  pipeline?: string;
  run_id?: string;
  stage?: string;
  conclusion?: string;
  /** approval / decision */
  request_id?: string;
  action?: string;
  rationale?: string;
  decision?: OpsDecision;
  expires_at?: number;
  /** Decision receipt: always a real audited fact, including `cancel`. */
  receipt?: OpsReceipt;
}

export interface OpsReceipt {
  value: OpsDecision;
  by: string;
  at_ms: number;
  audit: string;
}

/** Server-computed counts. The client uses these verbatim and never counts DOM rows. */
export interface OpsGroupCounts {
  sessions: number;
  txns: number;
  calls: number;
  steps: number;
  cap?: number;
}

/** The closed 7-key empty-state set. There is no eighth key. */
export const OPS_EMPTY_KEYS = ["E1", "E2", "E3", "E4", "E5", "E6", "E7"] as const;
export type OpsEmptyKey = (typeof OPS_EMPTY_KEYS)[number];

export interface OpsEmptySpec {
  key: OpsEmptyKey;
  trigger: string;
  message: string;
  action: string;
  announce: "status" | "alert";
}

/** Exact copy from ai-ops-ui-design.md §6. Do not invent near-synonyms. */
export const OPS_EMPTY_SPECS: Readonly<Record<OpsEmptyKey, OpsEmptySpec>> = {
  E1: {
    key: "E1", trigger: "no-calls",
    message: "No call has been recorded on this machine yet.",
    action: "Open Activity", announce: "status"
  },
  E2: {
    key: "E2", trigger: "host-reported-only",
    message: "Only steps the machine reported itself. No calls through the console were recorded in this window.",
    action: "Show reported only", announce: "status"
  },
  E3: {
    key: "E3", trigger: "record-unreadable",
    message: "The activity record could not be read. Nothing is shown until it is available.",
    action: "Retry", announce: "alert"
  },
  E4: {
    key: "E4", trigger: "cap-reached",
    // O10: the cap is a server number (counts.cap) and the timeline says "steps"; a hardcoded 200
    // "records" was a third name for the same quantity.
    message: "Showing the newest steps · older not retained",
    action: "Open full audit", announce: "status"
  },
  E5: {
    key: "E5", trigger: "filter-empty",
    message: "No steps match these filters.",
    action: "Clear filters", announce: "status"
  },
  E6: {
    key: "E6", trigger: "no-managed-chrome",
    message: "No managed Chrome pack on this machine. Install the pack to see a live viewport.",
    action: "How to install", announce: "status"
  },
  E7: {
    key: "E7", trigger: "no-session",
    message: "No live session on this machine. Open a pty or serial session to start.",
    action: "New session", announce: "status"
  }
};

/** Runtime banners are not empty states and carry their own copy. */
export const OPS_BANNER_KEYS = [
  "connecting", "relay-lost", "frame-overrun", "frame-stale", "replay", "ended", "unassigned"
] as const;
export type OpsBannerKey = (typeof OPS_BANNER_KEYS)[number];

export interface OpsBannerSpec {
  key: OpsBannerKey;
  message: string;
  action?: string;
  announce: "status" | "alert";
}

/** Defaults match the documented strings; callers may supply live values for the dynamic parts. */
export const OPS_BANNER_SPECS: Readonly<Record<OpsBannerKey, OpsBannerSpec>> = {
  connecting: { key: "connecting", message: "Connecting to this machine…", announce: "status" },
  "relay-lost": {
    key: "relay-lost", message: "Live relay lost. Last known view from 14:01:58 (not live).",
    action: "Reconnect", announce: "alert"
  },
  "frame-overrun": {
    key: "frame-overrun", message: "Encoded frame exceeds 2 MiB · last good frame from 14:01:50",
    action: "Load last good frame", announce: "alert"
  },
  "frame-stale": {
    key: "frame-stale", message: "Frame stale · last 14:01:58 · waiting…",
    action: "Refresh frame", announce: "status"
  },
  replay: { key: "replay", message: "Replay · frame 31 of 200 · 14:02:11", action: "Exit replay", announce: "status" },
  ended: { key: "ended", message: "Work session ended at 14:05:02 · 3m 21s.", action: "View summary", announce: "status" },
  unassigned: { key: "unassigned", message: "Unassigned · machine scope (2)", announce: "status" }
};

/** One artifact shown in the right pane (or the 390 bottom sheet). */
export interface OpsArtifact {
  id: string;
  kind: "viewport" | "screenshot" | "terminal" | "diff" | "log" | "frame";
  title: string;
  frame?: OpsFrame;
  href?: string;
  summary?: string;
  deleted?: number;
  inserted?: number;
}

/** Master §6 `/ops/query` response slots the UI must accept verbatim when M0-T4 lands. */
export interface OpsGap {
  from?: string;
  to?: string;
  lost?: number;
  reason?: string;
}

export interface OpsSourceStates {
  device?: "up" | "down";
  relay?: "up" | "down";
  host?: "up" | "unavailable" | "stale";
}

export interface OpsTakeoverRequest {
  target: string;
  lease_ms?: number;
}

export interface OpsQuerySlice {
  events?: readonly OpsEventView[];
  counts?: OpsGroupCounts;
  next?: string | null;
  more?: boolean;
  gaps?: readonly OpsGap[];
  source_states?: OpsSourceStates;
}
