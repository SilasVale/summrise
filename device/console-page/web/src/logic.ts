/**
 * The Rust/WASM logic seam.
 *
 * The console page is React for rendering; the decisions are Rust. `device/console-logic` compiles
 * to one wasm module, and this file is the only place the page knows that: it decodes the module
 * bytes once, instantiates them, and exports the functions the components import. There is no fetch
 * and no second artifact — the bytes are inlined into the single HTML the console binary embeds.
 *
 * Top-level await is deliberate: a component must never render with half-loaded logic. The module
 * compiles once at startup; the bundle waits for it, as it waits for its own code.
 */
import init, {
  activity_audit_failed,
  activity_counts_json,
  activity_in_day_window,
  activity_is_channel_boundary,
  activity_is_client_call,
  activity_is_console_read,
  activity_is_poll,
  activity_is_unattributed,
  capability_filter_tools_json,
  capability_groups_json,
  token_merge_rows_json,
  token_scope_json,
  token_scope_label_json,
  age as wasmAge,
  audit_clock_input_json,
  audit_csv_json,
  audit_csv_name_json,
  audit_jsonl_json,
  audit_jsonl_name_json,
  fleet_facts_json,
  surface_hash_json,
  surface_parse_hash_json,
  ops_short_id_json,
  ops_lease_text_json,
  run_link_hash_json,
  run_parse_link_json,
  run_limitation_json,
  run_limit_detail_json,
  token_fact_json,
  token_label_json,
  tools_read_state_json,
  terminal_rename_decision_json,
  terminal_tab_label_json,
  terminal_title_from_input_json,
  terminal_typed_text_json,
  terminal_batcher_after_drain_json,
  terminal_batcher_kick_json,
  terminal_earliest_cursor_json,
  terminal_end_cursor_json,
  terminal_split_bounds_json,
  terminal_stream_path_json,
  terminal_transcript_file_json,
  audit_parse_range_query_json,
  audit_preset_range_json,
  audit_range_query_json,
  audit_range_sentence_json,
  audit_range_text_json,
  audit_source_sentence_json,
  audit_window_span_json,
  cap_activity_json,
  entry_identity_canonical_message,
  epoch_aggregate_control_json,
  epoch_confirmed_text,
  epoch_control_pending_json,
  epoch_duration_text,
  epoch_line,
  epoch_number,
  live_activity_as_device_event_json,
  live_activity_as_line_json,
  live_activity_as_reset_json,
  live_activity_as_started_json,
  live_activity_call_sentence,
  live_activity_device_line_json,
  live_activity_dropped_count_json,
  live_activity_finished_id_json,
  live_activity_running_not_outlived,
  machine_call_rows_json,
  machine_contribution_json,
  machine_counts_json,
  machine_merge_rows_json,
  machine_record_sentence_json,
  machine_row_lines_json,
  machine_sentence_json,
  session_activity_actor_json,
  session_activity_derive_json,
  session_activity_holder_label_json,
  session_activity_outcome_json,
  session_activity_session_of_json,
  session_activity_tone_json,
  session_activity_write_actor_key_json,
  session_list_args_json,
  session_list_interpret_json,
  session_merge_delta_json,
  update_card_rows_json,
  versions_below_json,
  versions_equal_json,
  versions_fleet_newest_json,
  versions_release_target_json,
  versions_relation_json,
  session_spine_build_json,
  session_spine_drift_json,
  session_spine_group_end_json,
  session_spine_group_header_json,
  session_spine_is_unknown_row_json,
  session_spine_receipt_parts_json,
  entry_identity_nonce_decision,
  entry_identity_normalize_host,
  entry_identity_parse_pin,
  entry_identity_pin_decision,
  entry_identity_pin_key,
  entry_identity_signature_decision,
  entry_identity_validate_document_json,
  format_calls_line,
  format_clock_time,
  format_clock_time_seconds,
  format_compact_age,
  format_coverage_clause,
  format_duration_age,
  format_exact_moment,
  format_grouped,
  format_iso_date,
  format_last_heard_ms,
  format_presence_text,
  format_seen_ago,
  format_short_device_name,
  format_span_text,
  principal_accept_assertion_json,
  principal_assertion_message_json,
  principal_assertion_stale,
  principal_canonical_json,
  principal_credential_gate_json,
  principal_holder_proof_message_json,
  api_audit_day_guard_json,
  api_audit_export_error_json,
  api_audit_export_filename,
  api_call_decision_json,
  api_encode_component,
  api_query_json,
  retry_sentence,
  run_bytes,
  run_command_line_json,
  run_exit_chip_json,
  run_exit_sentence_json,
  run_is_terminal,
  run_short_command,
  run_spell_duration,
  run_state_chip,
  run_state_of_json,
  run_state_sentence,
  short_id,
  terminal_classify_body_json,
  terminal_default_delivery,
  terminal_not_json,
  terminal_tool_failure,
  join_counts_json,
  join_kind,
  join_sentence_json,
  join_traces_json,
  merge_activity_report_json,
  merge_activity_window_json,
  process_start_ms_json,
  recovery_story_json,
  started_story_json,
  update_channel_json,
  cap_sentence,
  hub_window_sentence,
  match_clause_json,
  window_loading_sentence,
  service_door_refusal_json,
  service_format_uri,
  service_name_of_json,
  service_parse_uri_json,
  service_uri_sentence,
  fleet_contribution_json,
  merge_fleet_rows_json,
  fleet_day_json,
  fleet_day_note_json,
  fleet_plan_json,
  fleet_sentence_json,
  forward_rule_state_json,
  forward_listen_sentence_json,
  forward_carried_sentence,
  plugin_state_class,
  plugin_tools_text,
  plugin_failure_text,
  device_journal_indexes_json,
  sentence_names_kind,
  machine_label_json,
  bounded_machines_json,
  monitor_aggregate_json,
  ops_health_json,
} from "./wasm/console_logic";
import { CONSOLE_LOGIC_WASM_BASE64 } from "./wasm/console_logic_bg";
import { decodeMany } from "./contract/decode";
import {
  decodeMachineCounts,
  isTerminalDelivery,
  UpdateRowShape,
  type MachineCounts,
  type TerminalDelivery,
  type UpdateRow,
} from "./contract/payload.gen";

// The payload shapes are declared in Rust and generated; every module imports them from here.
export type {
  FrameStreamError,
  FrameTarget,
  FrameTargetControl,
  FrameTargets,
  MachineCounts,
  OpsVirtualWindow,
  TerminalDelivery,
  UpdateRow,
} from "./contract/payload.gen";

/**
 * Decode the build-time base64 into the gzip stream the page decompresses at startup.
 *
 * The `Uint8Array<ArrayBuffer>` spelling is what DecompressionStream's writer accepts; a plain
 * `Uint8Array` may be backed by a shared buffer in the type system.
 */
function base64Bytes(base64: string): Uint8Array<ArrayBuffer> {
  const binary = atob(base64);
  const out = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) out[index] = binary.charCodeAt(index);
  return out;
}

/**
 * Decompress the inlined wasm with the browser's own gzip decoder.
 *
 * The page is one HTML file, so the module travels as text: build.sh inlines base64(gzip(wasm)).
 * `DecompressionStream("gzip")` is the platform's inflate (Chromium 80+, WebView2, Firefox 113+,
 * Safari 16.4+), which is why the page carries no JavaScript decoder of its own. The read side is
 * also the error side: a corrupt stream rejects it, and the boot shell renders that rejection in
 * its failure panel instead of leaving a blank page. A browser without the API gets a sentence
 * naming it, through the same panel.
 */
async function gunzip(compressed: Uint8Array<ArrayBuffer>): Promise<Uint8Array> {
  if (typeof DecompressionStream === "undefined") {
    throw new Error(
      "this browser cannot decompress the console's wasm: DecompressionStream is not available",
    );
  }
  const decompressor = new DecompressionStream("gzip");
  const writer = decompressor.writable.getWriter();
  // The read below observes the same error; this handler only keeps the write side from becoming
  // an unhandled rejection of its own.
  void writer
    .write(compressed)
    .then(() => writer.close())
    .catch(() => {});
  const reader = decompressor.readable.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks.push(value);
    total += value.length;
  }
  const bytes = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.length;
  }
  return bytes;
}

/**
 * The wasm module's one initialization, exposed instead of awaited at module scope.
 *
 * This used to be a top-level `await init(...)`, so the whole module graph waited for wasm decode
 * and compile before `main.tsx` ran: `#root` stayed empty, and an init failure was a blank page no
 * ErrorBoundary could reach. Module evaluation now finishes with this promise pending: `main.tsx`
 * draws a wasm-free boot shell, attaches a handler, and mounts the app only once it resolves.
 * Every function in this file needs the instance, so none may be called before `wasmReady` settles.
 */
export const wasmReady: Promise<void> = gunzip(base64Bytes(CONSOLE_LOGIC_WASM_BASE64))
  .then((bytes) => init({ module_or_path: bytes }))
  .then(() => undefined);

// The boot shell is the one place that displays a failed init. This no-op handler keeps an
// environment that imports logic without awaiting it (a feature module, a unit test) from also
// reporting the same failure as an unhandled rejection.
void wasmReady.catch(() => {});

/** The first twelve UTF-16 code units of an id, with an ellipsis only when something was cut. */
export function shortId(id: string): string {
  return short_id(id);
}

/** How long ago a device was last seen. `null` is the page's "never". */
export function age(ms: number | null): string {
  return wasmAge(ms === null ? Number.NaN : ms, Date.now());
}

/**
 * How long before `nowMs` a timestamp was.
 *
 * The same formatter as [`age`], with the clock supplied instead of read: a paused page stops at the
 * moment it was paused, and its age column must stop with it.
 */
export function ageAt(ms: number | null, nowMs: number): string {
  return wasmAge(ms === null ? Number.NaN : ms, nowMs);
}

/** The one sentence both surfaces use for a link that came back. */
export function retrySentence(attempts: number, reason: string): string {
  return retry_sentence(attempts, reason);
}

// ── Format & age spellings (format.ts / age.ts pure halves) ─────────────────────────────────────
//
// The Rust side (`format_*` in device/console-logic) decides every spelling. What stays at
// this seam is only the platform conversion a wasm module cannot do: reading a JS `Date`'s
// local and UTC components (the browser's timezone calendar, DST and historical offsets
// included — reconstructing local time from `getTimezoneOffset()` would lose its sub-minute
// remainder), throwing the `RangeError` an invalid time throws from `toISOString()`, and
// mapping `undefined` fleet fields to the wasm's `Option`s. `format.ts`/`age.ts` keep the
// public signatures and the `Date.now()` defaults; this file is the only place that knows
// the wasm seam, as for entry identity below.

/** `1,000`: the comma a person reads a count with, without the host's locale deciding it. */
export function grouped(count: number): string {
  return format_grouped(count);
}

/** A clock a person reads on a summary line: HH:MM in the console's own timezone. */
export function clockTime(ts: number): string {
  const at = new Date(ts);
  return format_clock_time(at.getHours(), at.getMinutes());
}

/** A clock for two moments that must be told apart: HH:MM:SS in the console's own timezone. */
export function clockTimeSeconds(ts: number): string {
  const at = new Date(ts);
  return format_clock_time_seconds(at.getHours(), at.getMinutes(), at.getSeconds());
}

/** `2026-11-04`: the console's one absolute date, in the operator's own timezone. */
export function isoDate(ts: number): string {
  const at = new Date(ts);
  return format_iso_date(at.getFullYear(), at.getMonth(), at.getDate());
}

/**
 * The exact moment behind an `isoDate`: local date and clock to the second, with the full
 * UTC ISO instant beside it. An invalid time throws the same `RangeError` `toISOString()`
 * threw when this spelling was TypeScript.
 */
export function exactMoment(ts: number): string {
  const at = new Date(ts);
  if (Number.isNaN(at.getTime())) throw new RangeError("Invalid time value");
  return format_exact_moment(
    at.getFullYear(),
    at.getMonth(),
    at.getDate(),
    at.getHours(),
    at.getMinutes(),
    at.getSeconds(),
    at.getUTCFullYear(),
    at.getUTCMonth(),
    at.getUTCDate(),
    at.getUTCHours(),
    at.getUTCMinutes(),
    at.getUTCSeconds(),
    at.getUTCMilliseconds(),
  );
}

/** The coverage fields a day sentence may state (structural copy of format.ts's `DayCoverage`). */
export interface DayCoverageData {
  since_ms?: number | null;
  bounded?: boolean;
  scan_limit?: number | null;
}

/** The one coverage clause a day sentence appends, or nothing for a whole day. */
export function coverageClause(day: DayCoverageData): string {
  const sinceClock = day.since_ms != null ? clockTime(day.since_ms) : null;
  return format_coverage_clause(sinceClock, Boolean(day.bounded), day.scan_limit);
}

/** A day record with its client-call counts (structural copy of format.ts's callsLine input). */
export interface CallsLineData extends DayCoverageData {
  client_calls: number;
  failed: number;
}

/** The fleet's one sentence about a machine's day, or `null` when the day is absent. */
export function callsLine(day: CallsLineData | null | undefined): string | null {
  if (!day) return null;
  return format_calls_line(day.client_calls, day.failed, coverageClause(day));
}

/** How long ago a moment was, with the clock supplied instead of read. */
export function seenAgo(atMs: number, nowMs: number): string {
  return format_seen_ago(atMs, nowMs);
}

/** The last-heard evidence fields (structural copy of format.ts's device shape). */
export interface LastHeardData {
  last_frame_ms?: number | null;
  last_left_ms?: number | null;
  last_seen_ms?: number | null;
}

/** The moment the console last heard a device, from the newest evidence it has. */
export function lastHeardMs(device: LastHeardData): number | null {
  return format_last_heard_ms(device.last_frame_ms, device.last_left_ms, device.last_seen_ms) ?? null;
}

/** The one reachability phrase a machine's row and Home's attention line both state. */
export function presenceText(device: LastHeardData & { online: boolean }, nowMs: number): string {
  return format_presence_text(
    device.online,
    device.last_frame_ms,
    device.last_left_ms,
    device.last_seen_ms,
    nowMs,
  );
}

/** The part of a machine's name that tells it apart from the rest of the fleet. */
export function shortDeviceName(name: string, fleetNames: readonly string[]): string {
  return format_short_device_name(name, [...fleetNames]);
}

/** `age.ts`'s `age`: "42s", "3m 05s", "2h 10m", "3d 4h" (not the fleet `age` above). */
export function durationAge(ms: number): string {
  return format_duration_age(ms);
}

/** `compactAge`: one unit, no remainder. */
export function compactAge(ms: number): string {
  return format_compact_age(ms);
}

/** `spanText`: how long a slice of the record is. */
export function spanText(spanMs: number): string {
  return format_span_text(spanMs);
}

// ── Activity channel buckets (activitySummary.ts / auditFilter.ts pure halves) ─────────────────
//
// The Rust side decides one line's bucket and a day's counts; this seam maps the page's line
// shapes onto the wasm's primitives. `activitySummary.ts` keeps the local-midnight conversion (a
// JS `Date` calendar fact) and the sentences, and `auditFilter.ts` keeps its filter.

/** The fields the Activity buckets read from one audit line (structural copy of api.ts's AuditLine). */
export interface ActivityLineData {
  ts_ms?: number;
  kind?: string | null;
  caller?: "console" | "client" | null;
  token_id?: string | null;
  tool?: string | null;
  detail?: string | null;
  status?: number;
  ok?: boolean;
  door?: string | null;
}

/** The four buckets and their failures (structural copy of activitySummary.ts's ActivityCounts). */
export interface ActivityCountsData {
  client: number;
  clientFailed: number;
  console: number;
  consoleFailed: number;
  poll: number;
  pollFailed: number;
  unattributed: number;
  unattributedFailed: number;
}

/** Whether a tool name is the console's channel boundary (`device.left` / `device.joined`). */
export function isChannelBoundaryDecision(tool: string | null | undefined): boolean {
  return activity_is_channel_boundary(tool ?? undefined);
}

/** Whether a line's kind is the console's failed poll. */
export function isPollDecision(kind: string | null | undefined): boolean {
  return activity_is_poll(kind ?? undefined);
}

/** Whether a line is a client's call (caller, token, or the machine's loopback door). */
export function isClientCallDecision(line: ActivityLineData): boolean {
  return activity_is_client_call(
    line.caller ?? undefined,
    line.token_id != null,
    line.tool ?? undefined,
    line.kind ?? undefined,
    line.door ?? undefined,
  );
}

/** Whether a line is the console's own read of a machine. */
export function isConsoleReadDecision(line: ActivityLineData): boolean {
  return activity_is_console_read(
    line.caller ?? undefined,
    line.kind ?? undefined,
    line.tool ?? undefined,
  );
}

/** Whether a line belongs to neither the AI nor the console, and is not a poll. */
export function isUnattributedDecision(line: ActivityLineData): boolean {
  return activity_is_unattributed(
    line.caller ?? undefined,
    line.token_id != null,
    line.tool ?? undefined,
    line.kind ?? undefined,
    line.door ?? undefined,
  );
}

/** Whether the exchange failed (status, the device's `ok: false`, or a JSON-RPC error). */
export function auditFailedDecision(
  line: Pick<ActivityLineData, "status" | "ok" | "detail">,
): boolean {
  return activity_audit_failed(
    line.status ?? Number.NaN,
    line.ok === false,
    line.detail ?? undefined,
  );
}

/** Whether a moment is inside the half-open day window `[fromMs, toMs)`. */
export function inDayWindowDecision(tsMs: number, fromMs: number, toMs: number): boolean {
  return activity_in_day_window(tsMs, fromMs, toMs);
}

/** A day's window counted into the four buckets; `[startMs, endMs)` is the day window. */
export function activityCountsDecision(
  lines: readonly ActivityLineData[],
  startMs: number,
  endMs: number,
): ActivityCountsData {
  return json<ActivityCountsData>(activity_counts_json(JSON.stringify(lines), startMs, endMs));
}

// ── Activity window decisions ────────────────────────────────────────────────────────────────
//
// The Rust side merges the fetched window with the live stream, caps it and counts what the cap
// sentence names; this seam parses its JSON. `activityMerge.ts` keeps the public types and the
// sentences.

/** The merged window and the repeats it dropped (structural copy of `activityMerge.ts`'s). */
export interface MergedActivityData<T> {
  lines: T[];
  repeats: number;
}

/** The rows a cap left, and whether it cut any (structural copy of `activityMerge.ts`'s). */
export interface CappedActivityData<T> {
  lines: T[];
  capped: boolean;
}

/** The merged, capped window with the fetch's facts (structural copy of `activityMerge.ts`'s). */
export interface ActivityWindowData<T> extends CappedActivityData<T> {
  atLimit: boolean;
  fetched: number;
  boundaries: number;
  repeats: number;
}

/** The merged window: live lines first, then the fetched ones, one line per identity. */
export function mergeActivityReportDecision<T>(
  audit: readonly T[],
  live: readonly T[],
): MergedActivityData<T> {
  return json<MergedActivityData<T>>(
    merge_activity_report_json(JSON.stringify(audit), JSON.stringify(live)),
  );
}

/** The newest `limit` rows, and whether anything older was dropped. */
export function capActivityDecision<T>(
  lines: readonly T[],
  limit: number,
): CappedActivityData<T> {
  return json<CappedActivityData<T>>(cap_activity_json(JSON.stringify(lines), limit));
}

/** The merged list, capped, with the fetched window's own facts. */
export function mergeActivityWindowDecision<T>(
  audit: readonly T[],
  live: readonly T[],
  limit: number,
): ActivityWindowData<T> {
  return json<ActivityWindowData<T>>(
    merge_activity_window_json(JSON.stringify(audit), JSON.stringify(live), limit),
  );
}

// ── Activity sentence decisions ─────────────────────────────────────────────────────────────
//
// The Rust side words the window sentences; this seam parses its JSON. `activityMerge.ts` and
// `auditTime.ts` keep the public signatures and the defaults.

/** The filter's count beside a window (structural copy of auditTime.ts's `MatchCounts`). */
export interface MatchCountsData {
  matched: number;
  drawn: number;
}

/** What a surface withheld from a fetched window (structural copy of activityMerge.ts's). */
export interface WindowCountsData {
  fetched: number;
  drawn: number;
  boundaries: number;
  repeats: number;
}

/** The hub window's bucket counts (structural copy of activityMerge.ts's `HubWindowCounts`). */
export interface HubWindowCountsData {
  client: number;
  console: number;
  unattributed: number;
  polls: number;
  boundaries: number;
  repeats: number;
  shown: number;
}

/** The filter's count beside the window's, or `null` when every drawn line matches. */
export function matchClauseDecision(match: MatchCountsData | null): string | null {
  return json<string | null>(match_clause_json(JSON.stringify(match)));
}

/**
 * One moment's local calendar fields.
 *
 * The shell reads them with `Date`'s local methods (`getFullYear`, `getMonth`, ...) and the wasm
 * functions decide every word made from them. `month` is zero-based, as `getMonth()` is.
 */
export interface LocalFieldsData {
  year: number;
  month: number;
  day: number;
  hours: number;
  minutes: number;
}

/** What a range's answer proved about its own bounds, as the sentence reads it. */
export interface RangeFactsData {
  /** Where coverage starts, as local fields, or null when the server did not say. */
  since: LocalFieldsData | null;
  bounded: boolean;
  scan_limit: number | null;
  at_limit: boolean;
}

/** The range in the sentence's words, from the two ends' local fields. */
export function auditRangeTextDecision(from: LocalFieldsData, to: LocalFieldsData): string {
  return json<string>(audit_range_text_json(frameJson(from), frameJson(to)));
}

/** The one sentence a range draws, from its ends, count, facts and the filter's counts. */
export function auditRangeSentenceDecision(
  from: LocalFieldsData,
  to: LocalFieldsData,
  count: number,
  facts: RangeFactsData,
  match: MatchCountsData | null,
): string {
  return json<string>(
    audit_range_sentence_json(
      frameJson(from),
      frameJson(to),
      count,
      frameJson(facts),
      frameJson(match),
    ),
  );
}

/** A moment as a `datetime-local` value, from its local fields: local, to the minute. */
export function auditClockInputDecision(fields: LocalFieldsData): string {
  return json<string>(audit_clock_input_json(frameJson(fields)));
}

/** The query part of an Activity range fragment: exact milliseconds. */
export function auditRangeQueryDecision(from: number, to: number): string {
  return json<string>(audit_range_query_json(from, to));
}

/** The range two query params name, or null when they are not one. */
export function auditParseRangeQueryDecision(
  from: string | null,
  to: string | null,
): { from: number; to: number } | null {
  return json<{ from: number; to: number } | null>(
    audit_parse_range_query_json(frameJson(from), frameJson(to)),
  );
}

/** The range a preset names at `now`, from the local day starts the shell read with `Date`, or
 * null for a preset the Time control does not offer. */
export function auditPresetRangeDecision(
  preset: string,
  now: number,
  todayStart: number,
  yesterdayStart: number,
): { from: number; to: number } | null {
  return json<{ from: number; to: number } | null>(
    audit_preset_range_json(preset, now, todayStart, yesterdayStart),
  );
}

// ── Audit source decisions ─────────────────────────────────────────────────────────────────
//
// The Rust side (`audit_*_span/sentence` in device/console-logic) decides the drawn window's
// span and assembles the source sentence, bytes scale included. This seam reads each moment's
// local `Date` components — the browser timezone calendar is a platform service — and hands
// them over as `[year, month0, day, hours, minutes, seconds]`, or `null` for a moment with no
// finite value to spell. The shapes below are structural copies of auditSource.ts's types on
// purpose: logic.ts must not import from a module that imports it.

/** The drawn window's two ends (structural copy of auditSource.ts's `AuditWindowSpan`). */
export interface AuditWindowSpanData {
  oldest_ts_ms: number;
  newest_ts_ms: number;
}

/** The `/audit/source` facts the sentence reads (structural copy of api.ts's `AuditSource`). */
export interface AuditSourceData {
  file?: string | null;
  bytes?: number | null;
  oldest_ts_ms?: number | null;
  rotated?: { oldest_ts_ms?: number | null } | null;
}

/** One moment's local components, or `null` when there is no finite moment to spell. */
function localMomentComponents(
  ts: number | null | undefined,
): [number, number, number, number, number, number] | null {
  if (ts === null || ts === undefined || !Number.isFinite(ts)) return null;
  const at = new Date(ts);
  return [
    at.getFullYear(),
    at.getMonth(),
    at.getDate(),
    at.getHours(),
    at.getMinutes(),
    at.getSeconds(),
  ];
}

/** The oldest and newest finite line moments, or `null` when no line carries one. */
export function auditWindowSpanDecision(
  lines: readonly unknown[],
): AuditWindowSpanData | null {
  const text = audit_window_span_json(JSON.stringify(lines));
  return text === undefined ? null : json<AuditWindowSpanData>(text);
}

/** Which file the window is read from and which span it covers, or `null` for no file. */
export function auditSourceSentenceDecision(
  source: AuditSourceData | null | undefined,
  window: AuditWindowSpanData | null | undefined,
): string | null {
  const moments = {
    oldest: localMomentComponents(source?.oldest_ts_ms),
    rotated_oldest: localMomentComponents(source?.rotated?.oldest_ts_ms),
    window_oldest: localMomentComponents(window?.oldest_ts_ms),
    window_newest: localMomentComponents(window?.newest_ts_ms),
  };
  const text = audit_source_sentence_json(
    JSON.stringify(source ?? null),
    JSON.stringify(window ?? null),
    JSON.stringify(moments),
  );
  return text === undefined ? null : text;
}

// ── Session revision cache decisions ───────────────────────────────────────────────────────
//
// The Rust side (`session_*` in device/console-logic) decides the additive `sinceRev` field,
// the delta merge by session id, and how one list answer reads against a cache (full list,
// delta, or a miss). `sessionRevCache.ts` keeps the transport: the reads in sequence and the
// throw when the second answer is still a miss. Rows cross the seam as JSON values, lossless
// for the JSON-shaped entries the wire carries. The shapes below are structural copies of
// sessionRevCache.ts's types on purpose: logic.ts must not import from a module that imports it.

/** A cached session list as the decision reads it (structural copy of `SessionListCache`). */
export interface SessionListCacheData {
  rev?: number;
  items: readonly unknown[];
}

/** One interpreted answer (structural copy of sessionRevCache.ts's internal reading). */
export interface SessionListInterpretedData {
  cache: SessionListCacheData;
  refetch: boolean;
}

/** The additive request field: `{sinceRev}` once a safe revision is cached, else `{}`. */
export function sessionListArgsDecision(
  cache: SessionListCacheData | null,
): Record<string, unknown> {
  return json(session_list_args_json(JSON.stringify(cache ?? null)));
}

/** A delta merged into its base cache, or `null` when it cannot be paired with the base rev. */
export function sessionMergeDeltaDecision(
  base: SessionListCacheData,
  delta: unknown,
): SessionListCacheData | null {
  const text = session_merge_delta_json(JSON.stringify(base), JSON.stringify(delta));
  return text === undefined ? null : json<SessionListCacheData>(text);
}

/** One list answer read against a cache (or none): the new cache, and whether to refetch. */
export function sessionListInterpretDecision(
  cache: SessionListCacheData | null,
  answer: unknown,
): SessionListInterpretedData {
  return json(
    session_list_interpret_json(frameJson(cache), frameJson(answer)),
  );
}

// ── Audit export decisions ─────────────────────────────────────────────────────────────────
//
// The Rust side (`audit_csv_*` / `audit_jsonl_*` in device/console-logic) decides the CSV's
// column order, quoting and assembly, the JSONL's stable moment order and join, and both
// filenames' spellings. This seam keeps the platform work only the shell can do: each line's
// UTC ISO timestamp (`toISOString`, throwing on an invalid moment exactly where it did), the
// per-line JSON texts (`JSON.stringify`'s key order and number spelling), the local/UTC
// `Date` component reads the filenames consume, and — in `audit-export.ts` — the name
// resolver callbacks, pre-resolved there into per-line arrays for the CSV decision.

/** The audit table as CSV, from the seam's per-line timestamps and pre-resolved names. */
export function auditCsvDecision(
  lines: readonly unknown[],
  deviceNames: readonly (string | null | undefined)[],
  tokenNames: readonly (string | null | undefined)[],
): string {
  const timestamps = lines.map(
    (line) => new Date((line as { ts_ms?: number }).ts_ms as number).toISOString(),
  );
  return audit_csv_json(
    JSON.stringify(lines),
    JSON.stringify(timestamps),
    JSON.stringify(deviceNames),
    JSON.stringify(tokenNames),
  );
}

/** A stable, human-readable CSV filename, from the moment's local components. */
export function auditCsvNameDecision(at: Date): string {
  return audit_csv_name_json(
    JSON.stringify([
      at.getFullYear(),
      at.getMonth(),
      at.getDate(),
      at.getHours(),
      at.getMinutes(),
      at.getSeconds(),
    ]),
  );
}

/** One audit line per line, oldest first, each line's JSON text spelled by the shell. */
export function auditJsonlDecision(lines: readonly unknown[]): string {
  return audit_jsonl_json(
    JSON.stringify(lines),
    JSON.stringify(lines.map((line) => JSON.stringify(line))),
  );
}

/** One moment's UTC components for the compact filename spelling. */
function utcMomentComponents(ts: number): number[] {
  const at = new Date(ts);
  return [
    at.getUTCFullYear(),
    at.getUTCMonth(),
    at.getUTCDate(),
    at.getUTCHours(),
    at.getUTCMinutes(),
    at.getUTCSeconds(),
    at.getUTCMilliseconds(),
  ];
}

/** The window's filename, named by the moments it spans; the Rust side picks the ends. */
export function auditJsonlNameDecision(lines: readonly { ts_ms?: number }[]): string {
  return audit_jsonl_name_json(
    JSON.stringify(lines),
    JSON.stringify(lines.map((line) => utcMomentComponents(line.ts_ms as number))),
    JSON.stringify(lines.map((line) => utcMomentComponents((line.ts_ms as number) + 1))),
  );
}

// ── Fleet facts decisions ──────────────────────────────────────────────────────────────────
//
// The Rust side (`fleet_facts_json` in device/console-logic) computes the fleet's four counts
// in one place: total machines, online among them (the field's JS truthiness), offline as the
// remainder, and distinct problem device ids. No platform half crosses this seam; devices and
// ids travel as their JSON values.

/** The fleet's counts as the wasm reports them (structural copy of fleetFacts.ts's type). */
export interface FleetFactsData {
  total: number;
  online: number;
  offline: number;
  needing: number;
}

/** The fleet's counts, computed once for every surface that reads them. */
export function fleetFactsDecision(
  devices: readonly unknown[],
  problemDeviceIds: readonly unknown[],
): FleetFactsData {
  return json(fleet_facts_json(JSON.stringify(devices), JSON.stringify(problemDeviceIds)));
}

// ── Surface link decisions ─────────────────────────────────────────────────────────────────
//
// The Rust side (`surface_*` in device/console-logic) decides the fragment grammar: writing
// a surface and reading one back, legacy aliases, the retired destinations and the tray's
// one-shot links included. This seam keeps only what other wasm families already own — the
// caller pre-spells the tool's `encodeURIComponent` (via `apiEncodeComponent` above) and the
// Activity range's query text (via auditTime's decision), and dispatches the `#activity?`
// prefix to the auditTime range parser before the grammar decision runs. The Device tab
// list is the rail's (`DEVICE_TABS`), handed in so the route table keeps one list.

/** A surface as the grammar decisions read and report it (structural copy of the TS type). */
export interface SurfaceData {
  page: string;
  tab?: string | null;
  tool?: string | null;
  view?: string | null;
  range?: unknown;
  newSession?: unknown;
  openBrowser?: unknown;
}

/** The fragment for a surface, from the seam's pre-spelled tool encoding and range text. */
export function surfaceHashDecision(
  surface: SurfaceData,
  encodedTool: string | null,
  rangeQueryText: string | null,
): string {
  return surface_hash_json(JSON.stringify(surface), encodedTool, rangeQueryText);
}

/** Read a surface fragment (the `#activity?…` form is the caller's to dispatch first). */
export function surfaceParseHashDecision(
  hash: string,
  machineSelected: boolean,
  tabs: readonly string[],
): SurfaceData | null {
  const text = surface_parse_hash_json(hash, machineSelected, JSON.stringify(tabs));
  return text === undefined ? null : json<SurfaceData>(text);
}

/** The ops sheet's short-id spelling: eight UTF-16 units, ellipsised past twelve. */
export function opsShortIdDecision(id: string): string {
  return ops_short_id_json(id);
}

/** The fragment Activity writes when it opens a run, from the seam's encoded spellings. */
export function runLinkHashDecision(
  deviceId: string,
  runId: string,
  encodedDevice: string,
  encodedRun: string,
): string {
  return run_link_hash_json(deviceId, runId, encodedDevice, encodedRun);
}

/** Read a run link; anything that is not exactly one device and one run is not a link. */
export function runParseLinkDecision(hash: string): { deviceId: string; runId: string } | null {
  const text = run_parse_link_json(hash);
  return text === undefined ? null : json<{ deviceId: string; runId: string }>(text);
}

// ── Tools read and token fact decisions (micro faces) ──────────────────────────────────────
//
// The Rust side (`tools_read_state_json`, `token_*` in device/console-logic) decides the
// tools read's three states and what to call one token. The seam hands over only facts it
// already holds: the tool count and read flags, the name table as a record, and the format
// family's short-id spelling per token id (computed by the caller, as in tokenScopes).

/** The tools read's state from its count and flags: reading, failed, or ready. */
export function toolsReadStateDecision(toolCount: number, loading: boolean, errorIsNull: boolean): string {
  return tools_read_state_json(toolCount, loading, errorIsNull);
}

/** What to call one token: its known name, else the seam's short spelling. */
export function tokenLabelDecision(
  id: string,
  names: Readonly<Record<string, string | null>>,
  shortId: string,
): string {
  return token_label_json(id, JSON.stringify(names), shortId);
}

/** The record's Token fact: its named token, else its audience, else a dash. */
export function tokenFactDecision(
  line: { token_id?: unknown; caller?: unknown },
  names: Readonly<Record<string, string | null>>,
  shortId: string,
): string {
  return token_fact_json(JSON.stringify(line), JSON.stringify(names), shortId);
}

// ── Terminal tab decisions (terminalTabs.ts) ───────────────────────────────────────────────
//
// Rust decides what a tab says, what the rename field means and which tabs a rename lands
// on. The seam hands over only live facts: the tab record, the age spelling the format
// family computed from the page clock (present exactly when the start is a number), the
// raw field value, and the tab list's keys. Rename returns match flags only, so the shell
// applies them to its own tab objects and untouched tabs keep their identity.

/** What a tab says: its name, else kind and seam-spelled age, else kind only. */
export function terminalTabLabelDecision(
  tab: { title?: unknown; kind?: unknown; startedAtMs?: unknown },
  ageSpelling: string | null,
): string {
  return terminal_tab_label_json(JSON.stringify(tab), ageSpelling);
}

/** What the rename field means: trimmed, collapsed, capped — or null for no custom title. */
export function terminalTitleFromInputDecision(value: string): string | null {
  return terminal_title_from_input_json(value) ?? null;
}

/** Which tabs a rename lands on, one match flag per tab, in order. */
export function terminalRenameDecision(tabs: readonly unknown[], key: string): boolean[] {
  return json<boolean[]>(terminal_rename_decision_json(JSON.stringify(tabs), key));
}

/** What a person typed in one write: escapes removed whole, or null when nothing was typed. */
export function terminalTypedTextDecision(input: string): string | null {
  return terminal_typed_text_json(input) ?? null;
}

// ── Run honesty decisions (runHonesty.ts) ──────────────────────────────────────────────────
//
// Rust holds the fixed caveat sentences from the run-limits contract and decides what a
// state carries. The seam hands over only the state name (already a runFormat wasm
// decision); the TS const tables stay as the parity surface the contract gate reads.

/** The limitation a state still carries, or "" once an observed result needs no caveat. */
export function runLimitationDecision(state: string): string {
  return run_limitation_json(state);
}

/** The whole fixed caveat a non-terminal state still carries, in one stable order. */
export function runLimitDetailDecision(state: string): string {
  return run_limit_detail_json(state);
}

/** A lease as a duration: whole seconds read as seconds, everything else as milliseconds. */
export function opsLeaseTextDecision(ms: number): string {
  return ops_lease_text_json(ms);
}

// ── Terminal write batcher rulings (terminalWriteBatcher.ts) ─────────────────────────────────
//
// Rust decides the pump's two flag rulings — start the next write or note that one is owed,
// never two at once, and kick again after a drain when more arrived. The buffer, the
// in-flight promise and the send itself stay in the shell, which hands over only the flags.

/** Start now, note one owed, or nothing to do — from buffered text and the wire state. */
export function terminalBatcherKickDecision(hasBuffered: boolean, inFlight: boolean): string {
  return terminal_batcher_kick_json(hasBuffered, inFlight);
}

/** After a drain, whether another write is owed: a flush was asked for, or text arrived. */
export function terminalBatcherAfterDrainDecision(pending: boolean, hasBuffered: boolean): boolean {
  return terminal_batcher_after_drain_json(pending, hasBuffered);
}

// ── Terminal pump pure helpers (terminalStream/Output/Transcript) ────────────────────────────
//
// Rust decides the stream route with its replay offset, the write slicing that never halves
// a surrogate pair, the two refusal-sentence readings and the transcript file assembly. The
// pumps' stateful bodies stay in the shell; the seam hands over only the ids, the text, the
// sentence, the transcript fields, the already-spelled export timestamp, and the encoded
// path segments (the seam's encoder, as with the surface and run links).

/** The stream route for one session, replay offset floored and clamped at zero. */
export function terminalStreamPathDecision(
  deviceId: string,
  sessionId: string,
  from: number,
  encodedDevice: string,
  encodedSession: string,
): string {
  return terminal_stream_path_json(deviceId, sessionId, encodedDevice, encodedSession, from);
}

/** The UTF-16 end offsets of those slices: the pump slices its own text, moving one copy. */
export function terminalSplitBoundsDecision(text: string, size: number): number[] {
  return json<number[]>(terminal_split_bounds_json(text, size));
}

/** The retained start named by a too-old refusal sentence, or null. */
export function terminalEarliestCursorDecision(sentence: string): number | null {
  return terminal_earliest_cursor_json(sentence) ?? null;
}

/** The session end named by a past-the-end refusal sentence, or null. */
export function terminalEndCursorDecision(sentence: string): number | null {
  return terminal_end_cursor_json(sentence) ?? null;
}

/** The transcript as one file, from its fields and the seam-spelled export time. */
export function terminalTranscriptFileDecision(
  text: string,
  session: string,
  exportedIso: string,
  from: number,
  to: number,
  dropped: number,
  retainedMib: number,
): string {
  return terminal_transcript_file_json(text, session, exportedIso, from, to, dropped, retainedMib);
}

/** The one sentence a capped or full list shows. */
export function capSentenceDecision(
  limit: number,
  machine: string | null,
  fact: "capped" | "at-limit",
  counts: WindowCountsData | null,
  match: MatchCountsData | null,
): string {
  return cap_sentence(
    limit,
    machine ?? undefined,
    fact,
    JSON.stringify(counts),
    JSON.stringify(match),
  );
}

/** The hub's one window sentence. */
export function hubWindowSentenceDecision(counts: HubWindowCountsData): string {
  return hub_window_sentence(JSON.stringify(counts));
}

/** The line shown while a scope change's window is being read. */
export function windowLoadingSentenceDecision(machine: string | null): string {
  return window_loading_sentence(machine ?? undefined);
}

// ── Service namespace decisions ──────────────────────────────────────────────────────────────
//
// The Rust side parses `mcp://<service>` / `panel://<authority>`, checks the door and writes the
// bounded refusal sentences; this seam parses its JSON. `service-uri.ts` keeps the public union
// types and the `isServiceUri` guard.

/** A parsed service address (structural copy of service-uri.ts's `ServiceUri`). */
export interface ServiceUriData {
  scheme: "mcp" | "panel";
  name: string;
}

/** A refusal as the wasm reports it: exactly service-uri.ts's error union. */
export type ServiceUriErrorData =
  | { kind: "unknown_scheme"; scheme: string }
  | { kind: "missing_authority" }
  | { kind: "reserved_part"; part: string }
  | { kind: "authority"; reason: string }
  | { kind: "wrong_door"; scheme: "mcp" | "panel" };

/** What one value read as: no marker, a parsed address, or a refusal. */
export type ServiceUriReadData = ServiceUriData | ServiceUriErrorData;

/** Parse one device argument; `null` means "no `://`", the caller keeps the legacy path. */
export function serviceParseUri(value: string): ServiceUriReadData | null {
  return json<ServiceUriReadData | null>(service_parse_uri_json(value));
}

/** The wrong-door refusal for a parsed scheme at a door, or `null` when it is the right one. */
export function serviceDoorRefusal(
  scheme: "mcp" | "panel",
  door: "device" | "panel",
): ServiceUriErrorData | null {
  return json<ServiceUriErrorData | null>(service_door_refusal_json(scheme, door));
}

/** The name a value resolves as, or `null` when it is a `://` value the page refuses. */
export function serviceNameOfDecision(value: string): string | null {
  return json<string | null>(service_name_of_json(value));
}

/** The canonical spelling: lowercase scheme, `://`, the authority as given. */
export function serviceFormatUri(scheme: "mcp" | "panel", name: string): string {
  return service_format_uri(scheme, name);
}

/** One refusal as a sentence, in the console's bounded voice. */
export function serviceUriSentenceDecision(
  error: ServiceUriErrorData,
  door: "device" | "panel",
): string {
  return service_uri_sentence(JSON.stringify(error), door);
}

// ── Fleet rows decisions ────────────────────────────────────────────────────────────────────
//
// The Rust side decides which fleet machine rows the console's window does not already hold and
// the merged time order; this seam parses its JSON. `fleetRecord.ts` keeps the public signatures.

/** The fleet machine rows the console's window does not already hold. */
export function fleetContributionDecision<T>(
  consoleLines: readonly T[],
  machineRows: readonly T[],
): T[] {
  return json<T[]>(
    fleet_contribution_json(JSON.stringify(consoleLines), JSON.stringify(machineRows)),
  );
}

/** The merged fleet window; an unchanged length means nothing was appended. */
export function mergeFleetRowsDecision<T>(
  consoleLines: readonly T[],
  machineRows: readonly T[],
): T[] {
  return json<T[]>(
    merge_fleet_rows_json(JSON.stringify(consoleLines), JSON.stringify(machineRows)),
  );
}

// ── Fleet plan/day decisions ────────────────────────────────────────────────────────────────
//
// The Rust side decides which machines a fleet window asks, the sum of their direct calls and
// the note and sentence that say what the fan-out did not read; this seam hands it the page's
// shapes as JSON. `fleetRecord.ts` keeps the public signatures, the types and the cap.

/** A fleet window's machines, split by what the page can ask. */
export interface FleetPlanData<T> {
  asked: T[];
  beyond: T[];
  offline: T[];
}

/** The fleet's day, as the machines that answered counted it. */
export interface FleetDayData {
  calls: number;
  failed: number;
  more: boolean;
  unread: number;
}

/** The machines a fleet window asks, the online ones beyond `cap`, and the offline ones. */
export function fleetPlanDecision<T>(
  devices: readonly T[],
  cap: number,
): FleetPlanData<T> {
  return json<FleetPlanData<T>>(fleet_plan_json(JSON.stringify(devices), cap));
}

/** The fleet's day, or `null` when no machine answered at all. */
export function fleetDayDecision<R, P>(
  reads: readonly R[],
  plan: P,
): FleetDayData | null {
  return json<FleetDayData | null>(
    fleet_day_json(JSON.stringify(reads), JSON.stringify(plan)),
  );
}

/** The header's note when the fleet's day is not the whole day, or `null` when it is. */
export function fleetDayNoteDecision<R, P>(
  reads: readonly R[],
  plan: P,
): string | null {
  return json<string | null>(
    fleet_day_note_json(JSON.stringify(reads), JSON.stringify(plan)),
  );
}

/** The footer's fleet sentence, or `null` when there is nothing to say. */
export function fleetSentenceDecision<R, P>(
  reads: readonly R[],
  plan: P,
  contributed: number,
  cap: number,
): string | null {
  return json<string | null>(
    fleet_sentence_json(JSON.stringify(reads), JSON.stringify(plan), contributed, cap),
  );
}

// ── Join marks decisions ──────────────────────────────────────────────────────────────────
//
// The Rust side decides which traces a window asks about, what one answer says about one trace,
// the counts and the sentence; this seam maps the page's shapes onto the wasm's JSON.
// `joinMarks.ts` keeps the public types, the wording constants and the map lookup the rows read.

/** The fields `joinTraces` reads from one audit line (structural copy of api.ts's AuditLine). */
export interface JoinLineData {
  kind?: string;
  trace?: string | null;
}

/** One join answer as the decision reads it (structural copy of api.ts's JoinAnswer fields). */
export interface JoinAnswerData {
  joined?: readonly string[] | null;
  missing?: readonly string[] | null;
  unknown?: boolean;
  journal?: boolean;
  bounded?: boolean;
}

/** The join's three counts and how many calls were asked about. */
export interface JoinCountsData {
  one: number;
  console: number;
  unknown: number;
  asked: number;
}

/** The traces a window asks about: `mcp` rows' own, in draw order, deduplicated, capped. */
export function joinTracesDecision(lines: readonly JoinLineData[], cap: number): string[] {
  return json<string[]>(join_traces_json(JSON.stringify(lines), cap));
}

/** What one answer says about one trace: `one`, `console` or `unknown`. */
export function joinKindDecision(
  answer: JoinAnswerData | null,
  trace: string,
): "one" | "console" | "unknown" {
  return join_kind(JSON.stringify(answer), trace) as "one" | "console" | "unknown";
}

/** The window's counts from its traces and the trace-to-kind map. */
export function joinCountsDecision(
  traces: readonly string[],
  kinds: ReadonlyMap<string, string>,
): JoinCountsData {
  return json<JoinCountsData>(
    join_counts_json(JSON.stringify(traces), JSON.stringify(Object.fromEntries(kinds))),
  );
}

/** The sentence under the window, or `null` when there is nothing to say. */
export function joinSentenceDecision(
  counts: JoinCountsData,
  error: string | null = null,
): string | null {
  return json<string | null>(join_sentence_json(JSON.stringify(counts), error ?? undefined));
}

// ── Start/update story decisions ─────────────────────────────────────────────────────────────
//
// The Rust side decides the start line, the channel the running process started from and the
// process start; this seam parses its JSON. `updateStory.ts` keeps the public types and the
// `exactMoment` title (a JS `Date` conversion), and `Date.now()`'s default.

/** The start story's context as the decision reads it (structural copy of updateStory.ts's). */
export interface StartStoryContextData {
  startedAtMs?: number | null;
  shownVersion?: string | null;
  versionElsewhere?: boolean;
  /** The clock the age is read against; the adapter supplies `Date.now()` when absent. */
  nowMs: number;
  updateShown?: boolean;
}

/** The line the start story draws, before the page turns its moment into a title. */
export interface StartStoryData {
  text: string;
  title_ms: number | null;
}

/** The device's update section as the decision reads it (structural copy of api.ts's DeviceUpdate). */
export interface DeviceUpdateData {
  verdict?: { outcome?: string; detail?: string | null } | null;
  last_update?: { to?: string | null; outcome?: string; at_ms?: number } | null;
  rolled_back_to?: string | null;
}

/** The fields `updateChannel` reads from a device (structural copy of updateStory.ts's input). */
export interface UpdateChannelDeviceData {
  host?: {
    restarts?: Array<{ channel?: string | null } | null> | null;
    update?: { current?: { channel?: string | null } | null } | null;
  } | null;
}

/** The fields `processStartMs` reads from a device (structural copy of updateStory.ts's input). */
export interface ProcessStartDeviceData {
  host?: { restarts?: Array<{ at_ms?: number } | null> | null } | null;
}

/** The start/update line, or `null` when the device gave nothing to draw. */
export function startedStoryDecision(
  update: DeviceUpdateData | null | undefined,
  context: StartStoryContextData,
): StartStoryData | null {
  return json<StartStoryData | null>(
    started_story_json(JSON.stringify(update ?? null), JSON.stringify(context)),
  );
}

/** The channel the running process started from, or `null` when neither fact names one. */
export function updateChannelDecision(device: UpdateChannelDeviceData): string | null {
  return json<string | null>(update_channel_json(JSON.stringify(device)));
}

/** The moment the running process started, or `null` when the journal has no entry. */
export function processStartDecision(device: ProcessStartDeviceData): number | null {
  return json<number | null>(process_start_ms_json(JSON.stringify(device)));
}

// ── Recovery line decisions ────────────────────────────────────────────────────────────────
//
// The Rust side (`recovery_story_json`) decides which record proves a machine's absence and how
// long it was; this seam parses its JSON. The sentence's time spellings are the wasm-backed
// exports above (`spanText`, `clockTime`, `exactMoment`), so recovery.ts keeps only the assembly
// and `Date.now()`'s default.

/** The recovery fields of a fleet row (structural copy of recovery.ts's `RecoveryDevice`). */
export interface RecoveryDeviceData {
  last_outage?:
    | { away_ms: number; back_at_ms: number; source?: "console" | "device" | null }
    | null;
  last_frame_ms?: number | null;
  host?: {
    restarts?: Array<{ at_ms?: number } | null> | null;
    uptime_s?: number | null;
  } | null;
}

/** The recovery decision as the wasm reports it: no gap, a restart, an outage pair or a journal gap. */
export type RecoveryDecisionData =
  | null
  | { kind: "restart"; title_ms: number; source: "console" | "device" | "journal" }
  | { kind: "outage"; title_ms: number; source: "console" | "device"; away_ms: number }
  | { kind: "journal"; title_ms: number; source: "journal"; gap_ms: number };

/**
 * Which record proves a machine's absence, and how long it was: the pure half of `recoveryStory`.
 *
 * `consoleStartedAt` is the moment this console process began (from `/health`'s uptime); `nowMs`
 * is the shell's clock, used only when the row carries no frame moment.
 */
export function recoveryStoryDecision(
  device: RecoveryDeviceData | null | undefined,
  consoleStartedAt: number | null | undefined,
  nowMs: number,
): RecoveryDecisionData {
  return json<RecoveryDecisionData>(
    recovery_story_json(JSON.stringify(device ?? null), consoleStartedAt ?? undefined, nowMs),
  );
}

// ── Entry identity decisions ────────────────────────────────────────────────────────────────
//
// The Rust side (`entry_identity_*` in device/console-logic) answers with JSON text; this seam
// parses it once. The shapes below are structural copies of entryIdentity.ts's types on purpose:
// logic.ts must not import from the module that imports it. entryIdentity.ts adapts these into
// its verdicts, keeping the public API and every side effect (fetch, WebCrypto, storage, URL)
// on the TypeScript side.

/** A stored/presented entry-identity pin as the wasm reports it. */
export interface EntryIdentityPinData {
  device_id: string;
  spki_sha256: string | null;
}

/** A validated `entry.identity.v1` document as the wasm reports it. */
export interface EntryIdentityDocumentData {
  schema: string;
  device_id: string;
  tls: { mode: string; spki_sha256: string | null };
  host: string;
  nonce: string;
  issued_at_ms: number;
  signature: string;
}

/** A blocked verdict as the wasm reports it (`code` is narrowed by the caller). */
export interface EntryIdentityBlockedData {
  status: "blocked";
  code: string;
  message: string;
  deviceId: string | null;
}

/** The document-validation outcome: a validated document, or the blocked verdict naming the first defect. */
export type EntryIdentityValidateData =
  | { ok: true; document: EntryIdentityDocumentData; pin: EntryIdentityPinData; canonicalMessage: string }
  | { ok: false; blocked: EntryIdentityBlockedData };

/** The TOFU decision: store the presented pin, accept the stored one, or block. */
export interface EntryIdentityPinDecisionData {
  kind: "store" | "ok" | "blocked";
  blocked: EntryIdentityBlockedData | null;
}

function json<T>(text: string): T {
  return JSON.parse(text) as T;
}

/** The storage key a pin lives under, scoped to exactly one origin. */
export function entryIdentityPinKey(origin: string): string {
  return entry_identity_pin_key(origin);
}

/** Parse a stored pin, or `null` when absent or malformed. */
export function entryIdentityParsePin(raw: string | null): EntryIdentityPinData | null {
  const parsed = json<EntryIdentityPinData | null>(entry_identity_parse_pin(raw));
  return parsed === null ? null : { device_id: parsed.device_id, spki_sha256: parsed.spki_sha256 };
}

/** Normalize a presented host: port stripped, brackets off, lowercase. */
export function entryIdentityNormalizeHost(value: string): string {
  return entry_identity_normalize_host(value);
}

/** The canonical signed message; `issuedAtMsText` is the JS `String(number)` formatting. */
export function entryIdentityCanonicalMessage(
  deviceId: string,
  mode: string,
  spkiSha256: string | null,
  host: string,
  nonce: string,
  issuedAtMsText: string,
): string {
  return entry_identity_canonical_message(deviceId, mode, spkiSha256, host, nonce, issuedAtMsText);
}

/** Validate document JSON text against the expected nonce and normalized host. */
export function entryIdentityValidateDocument(
  rawJson: string,
  expectedNonce: string,
  expectedHost: string,
): EntryIdentityValidateData {
  return json<EntryIdentityValidateData>(
    entry_identity_validate_document_json(rawJson, expectedNonce, expectedHost),
  );
}

/** The request-nonce gate (32–128 lowercase hex). */
export function entryIdentityNonceDecision(
  nonce: string,
): { ok: boolean; blocked: EntryIdentityBlockedData | null } {
  return json(entry_identity_nonce_decision(nonce));
}

/** The signature-outcome gate: verified/unavailable proceed, rejected/failed block. */
export function entryIdentitySignatureDecision(
  outcome: "verified" | "rejected" | "unavailable" | "failed",
  deviceId: string,
): { blocked: EntryIdentityBlockedData | null; signatureVerified: boolean } {
  return json(entry_identity_signature_decision(outcome, deviceId));
}

/** The TOFU decision for one stored raw pin against the presented pin. */
export function entryIdentityPinDecision(
  storedRaw: string | null,
  deviceId: string,
  spkiSha256: string | null,
): EntryIdentityPinDecisionData {
  return json(entry_identity_pin_decision(storedRaw, deviceId, spkiSha256));
}

// ── Principal canonical bytes ─────────────────────────────────────────────────────────────────
//
// The Rust side (`principal_*` in device/console-logic) decides every byte of the two signed
// messages and of canonical JSON. This seam only stringifies its (typed, JSON-shaped) input —
// the same JSON-text crossing as entry identity above. `canonicalJson`'s domain is JSON values
// (its one caller hashes a request body `JSON.parse` produced); `JSON.stringify`'s spelling of
// a value JSON.stringify cannot spell at all (`undefined`, a function, a symbol) is `undefined`,
// which crosses as `"null"`, exactly the pre-migration `?? "null"` fallback. The shapes below
// are structural copies of principal.ts's types on purpose: logic.ts must not import from a
// module that imports it. principal.ts keeps its public API and every side effect (WebCrypto
// keys/signatures/digests, randomness, module state) on the TypeScript side.

/** An assertion's claims as the wasm reads them (structural copy of principal.ts's `AssertionClaims`). */
export interface PrincipalAssertionClaimsData {
  v: number;
  workspace: string;
  principal: string;
  role: string;
  services?: string[];
  grant_epoch: number;
  issued_at_ms: number;
  expires_at_ms: number;
  audience: string;
  policy: string;
  holder: string;
  allow_destructive: boolean;
  nonce: string;
}

/** A holder proof as the wasm reads it (structural copy of principal.ts's `HolderProof`). */
export interface PrincipalHolderProofData {
  v: number;
  assertion_hash: string;
  nonce: string;
  issued_at_ms: number;
  target: string;
  request_hash: string;
}

/** The exact bytes the workspace root signs for an assertion: one field per line. */
export function principalAssertionMessage(claims: PrincipalAssertionClaimsData): string {
  return principal_assertion_message_json(JSON.stringify(claims));
}

/** The exact bytes the holder key signs for a proof. */
export function holderProofMessage(proof: PrincipalHolderProofData): string {
  return principal_holder_proof_message_json(JSON.stringify(proof));
}

/** The canonical JSON both ends of a holder proof hash: keys sorted, arrays in order. */
export function canonicalJson(value: unknown): string {
  return principal_canonical_json(JSON.stringify(value) ?? "null");
}

// ── Terminal delivery classification ─────────────────────────────────────────────────────────
//
// The Rust side (`terminal_*` in device/console-logic) decides every sentence and every delivery
// certainty from (status, parsed body). This seam only crosses the parsed body as JSON text. The
// shell keeps what only it can do: `fetch`, reading the body text, `JSON.parse` (it still needs the
// parsed body to hand `structuredContent` over unrespelled, and to spell an object error's fallback
// message with `JSON.stringify`), and `ToolError` identity. The shapes below are structural copies
// of terminal.ts's types on purpose: logic.ts must not import from a module that imports it.

/** One classified `/mcp` answer: which kind, its sentence/code, and the delivery certainty. */
export interface TerminalDecision {
  kind: "result" | "device_error" | "string_error" | "object_error" | "http_error";
  /** The sentence, or null where the caller derives one (a result's text, an object error's fallback). */
  message: string | null;
  /** A JSON-RPC code, or null when the answer carried no number. */
  code: number | null;
  delivery: TerminalDelivery;
  /** A result's first content text, or null when the answer carried none. */
  text: string | null;
}

/** Classify one parsed answer body (its JSON text; "null" for an empty body) at one HTTP status. */
export function terminalClassifyBody(
  status: number,
  statusText: string,
  bodyJson: string,
): TerminalDecision {
  const decision = json<TerminalDecision>(
    terminal_classify_body_json(status, statusText, bodyJson),
  );
  // The delivery certainty is a contract enum: an unknown word falls back to the safe
  // "not sent" rather than reaching a caller that switches on it.
  return isTerminalDelivery(decision.delivery)
    ? decision
    : { ...decision, delivery: "not_sent" };
}

/** The bounded sentence for an answer that was not JSON at all. */
export function terminalNotJson(text: string, status: number): string {
  return terminal_not_json(text, status);
}

/** `ToolError`'s default delivery: a device refusal or a 4xx answer is definitive. */
export function terminalDefaultDelivery(fromDevice: boolean, status: number): TerminalDelivery {
  const delivery = terminal_default_delivery(fromDevice, status);
  return isTerminalDelivery(delivery) ? delivery : "not_sent";
}

/** The operator sentence for a failed call: pre-send and unknown-outcome get their prefixes. */
export function terminalToolFailure(
  fromDevice: boolean,
  delivery: TerminalDelivery,
  sentence: string,
): string {
  return terminal_tool_failure(fromDevice, delivery, sentence);
}

// ── API answer classification ─────────────────────────────────────────────────────────────────
//
// The Rust side (`api_*` in device/console-logic) decides what one `call` answer means: the
// NoAnswer sentence for a body that is not JSON, HttpError's status/code/additive message, and the
// two special reads' own facts (`/audit/day`'s counts guard, `/audit/export`'s error and filename).
// The shell keeps `fetch`, the text read, JSON.parse of the generic success body, and the error
// classes' identity. The shapes below are structural copies of api.ts's types on purpose:
// logic.ts must not import from a module that imports it.

/** `call`'s classification of one answer; `ok` still leaves the generic body parse to the shell. */
export type ApiCallDecision =
  | { kind: "ok" }
  | { kind: "no_answer"; message: string }
  | { kind: "http_error"; status: number; code: unknown; message: unknown };

/** `/audit/day`'s counts guard: `ok` only when the body carried a numeric `client_calls`. */
export interface ApiAuditDayGuard {
  ok: boolean;
  reason: string | null;
}

/** `/audit/export`'s refusal split: the console's code and additive sentence, as they arrived. */
export interface ApiAuditExportError {
  code: unknown;
  message: unknown;
}

export function apiCallDecision(
  status: number,
  ok: boolean,
  statusText: string,
  text: string,
): ApiCallDecision {
  return json(api_call_decision_json(status, ok, statusText, text));
}

export function apiAuditDayGuard(dayJson: string): ApiAuditDayGuard {
  return json(api_audit_day_guard_json(dayJson));
}

export function apiAuditExportError(statusText: string, body: string): ApiAuditExportError {
  return json(api_audit_export_error_json(statusText, body));
}

export function apiAuditExportFilename(disposition: string): string {
  return api_audit_export_filename(disposition);
}

// ── Session spine & live activity merges ───────────────────────────────────────────────────
//
// The Rust side (`session_spine_*` / `live_activity_*` in device/console-logic) decides the
// merges: the spine document (classify/group/adopt/count), the group header, receipt parts,
// drift and group-end sentences, and every live frame parser (`asLine`, `asStarted`, the
// device-event envelope, resets, finished ids, dropped counts, the device line). The shell
// stringifies the JSON-shaped value it already held and parses the JSON text back; absent vs
// `null` survives because JSON keeps the distinction the TypeScript read. The shapes below
// are structural copies of sessionSpine.ts's / liveActivity.ts's types on purpose: logic.ts
// must not import from the modules that import it. What stays TypeScript-side is only the
// platform the wasm cannot own — `EventSource` wiring, `JSON.parse` of the frame text, and
// `Date.parse`/`Date.now` for a device line's clock.

/** An actor as the wasm reports it (structural copy of sessionActivity's `Actor`). */
export interface ActorData {
  label: string;
  kind: "you" | "client" | "session" | "unknown";
  title: string;
}

/** A group as the wasm reports it: `callRows` are indexes into the rows it was given. */
export interface SpineGroupData {
  txn: string | null;
  purpose: string | null;
  author: ActorData;
  state: "working" | "committed" | "aborted" | "unrecorded";
  open: boolean;
  beginsHere: boolean;
  endsHere: boolean;
  startedAtMs: number;
  endedAtMs: number | null;
  goalAtStart: { text: string } | null;
  callRows: number[];
  receipt: unknown;
}

/** A divider as the wasm reports it. */
export interface SpineDividerData {
  id: string;
  atMs: number;
  goal: { text: string } | null;
  author: ActorData;
}

/** One entry of the document, with groups/rows/dividers referenced by index. */
export type SpineEntryData =
  | { kind: "txn"; group: number }
  | { kind: "goal"; divider: number }
  | { kind: "row"; row: number; neutral: boolean };

/** The spine document as the wasm reports it (rows referenced, never copied). */
export interface SessionSpineData {
  entries: SpineEntryData[];
  groups: SpineGroupData[];
  dividers: SpineDividerData[];
  goalNow: { text: string } | null;
  counts: { rows: number; calls: number; groups: number; unknown: number; open: number };
}

/** A group header as the wasm reports it. */
export interface GroupHeaderData {
  purpose: string;
  author: string | null;
  authorKind: "you" | "client" | "session" | "unknown" | null;
  owner: "you" | "client" | "session" | "unattributed";
  badge: "claim" | "unattributed";
  claim: string;
  state: "working" | "committed" | "aborted" | "unrecorded";
  open: boolean;
}

/** A receipt's two parts as the wasm reports them. */
export interface ReceiptPartsData {
  declared: string;
  observed: string;
}

/** Build the session document from the rows (indexes back into `rows`). */
export function sessionSpineBuildData(rows: readonly unknown[]): SessionSpineData {
  return json<SessionSpineData>(session_spine_build_json(JSON.stringify(rows)));
}

/** What a group's header says. */
export function sessionSpineGroupHeaderData(group: unknown): GroupHeaderData {
  return json<GroupHeaderData>(session_spine_group_header_json(JSON.stringify(group)));
}

/** The receipt's two parts, or `null` when the group retained no receipt. */
export function sessionSpineReceiptPartsData(group: unknown): ReceiptPartsData | null {
  return json<ReceiptPartsData | null>(session_spine_receipt_parts_json(JSON.stringify(group)));
}

/** The drift sentence, or `null` when the ending and the observation agree. */
export function sessionSpineDriftData(group: unknown): string | null {
  return json<string | null>(session_spine_drift_json(JSON.stringify(group)));
}

/** The sentence under a group. */
export function sessionSpineGroupEndData(group: unknown): { open: boolean; sentence: string } {
  return json(session_spine_group_end_json(JSON.stringify(group)));
}

/** Whether the spine cannot place this row. */
export function sessionSpineIsUnknownRow(row: unknown): boolean {
  return session_spine_is_unknown_row_json(JSON.stringify(row) ?? "null");
}

/** A holder a row names (structural copy of liveActivity's `HolderRef`). */
export interface HolderRefData {
  kind?: string;
  token_id?: string | null;
}

/** A goal claim (structural copy of liveActivity's `GoalClaim`). */
export interface GoalClaimData {
  text: string;
  by?: HolderRefData;
  at_ms?: number;
}

/** A transaction receipt (structural copy of liveActivity's `TxnReceipt`). */
export interface TxnReceiptData {
  txn?: string;
  session?: string | null;
  purpose?: string;
  by?: HolderRefData;
  state?: string;
  reason?: string | null;
  started_at_ms?: number;
  ended_at_ms?: number | null;
  observed?: { calls?: number; failures?: number; refusals?: number; duration_ms?: number };
  goal_at_start?: GoalClaimData | null;
  goal_at_end?: GoalClaimData | null;
}

/** One activity line (structural copy of liveActivity's `LiveLine`). */
export interface LiveLineData {
  ts_ms: number;
  kind: string;
  device_id?: string;
  session?: string;
  status: number;
  caller?: "console" | "client";
  token_id?: string;
  tool?: string;
  detail?: string;
  ok?: boolean;
  error_kind?: string;
  outcome?: string;
  live?: boolean;
  ms?: number;
  sentence: string;
  trace?: string;
  machine_seq?: number;
  evidence?: Record<string, unknown>;
  row_kind?: string;
  txn?: string;
  purpose?: string;
  goal?: GoalClaimData | null;
  receipt?: TxnReceiptData;
}

/** One announced running call (structural copy of liveActivity's `StartedCall`). */
export interface StartedCallData {
  id: string;
  tool: string;
  at_ms: number;
  device_id?: string;
  caller?: "console" | "client";
  evidence?: Record<string, unknown>;
  token_id?: string;
  txn?: string;
}

/** A device payload's read facts (structural copy of liveActivity's `DevicePayload`). */
export interface DevicePayloadData {
  id?: string;
  kind?: string;
  tool?: string;
  ok?: boolean;
  error_kind?: string;
  outcome?: string;
  reason?: string;
  row_kind?: string;
  txn?: string;
  purpose?: string;
  goal?: GoalClaimData | null;
  receipt?: TxnReceiptData;
  door?: string;
}

/** One relayed device event (structural copy of liveActivity's `DeviceEvent`). */
export interface DeviceEventData {
  v: number;
  plane: "control" | "data";
  seq: number;
  ts: string;
  type: string;
  subject?: unknown;
  trace?: { call?: string };
  payload: DevicePayloadData;
}

/** One journal reset (structural copy of liveActivity's `DeviceReset`). */
export interface DeviceResetData {
  device: string;
  snapshot_seq: number;
  lost: { from: number; to: number };
}

function frameJson(value: unknown): string {
  return value === undefined ? "null" : (JSON.stringify(value) ?? "null");
}

/** The sentence one call's outcome earns. */
export function liveActivityCallSentence(
  device: string,
  type: "call.finished" | "call.denied",
  tool: string,
  reason: string | undefined,
): string {
  return live_activity_call_sentence(device, type, tool, reason);
}

/** Whether a started call has not outlived the proxy's cut at `now`. */
export function liveActivityRunningNotOutlived(atMs: number, nowMs: number): boolean {
  return live_activity_running_not_outlived(atMs, nowMs);
}

/** One activity line, or `null` when the value is not one. */
export function liveActivityAsLine(value: unknown): LiveLineData | null {
  return json<LiveLineData | null>(live_activity_as_line_json(frameJson(value)));
}

/** One started call, or `null` when the payload lacks the band's facts. */
export function liveActivityAsStarted(value: unknown, caller: unknown): StartedCallData | null {
  return json<StartedCallData | null>(
    live_activity_as_started_json(frameJson(value), frameJson(caller)),
  );
}

/** One relayed device event with its machine, or `null` when unreadable. */
export function liveActivityAsDeviceEvent(
  frame: unknown,
): { device: string; event: DeviceEventData } | null {
  return json(live_activity_as_device_event_json(frameJson(frame)));
}

/** One journal reset, or `null` when the frame cannot size its gap. */
export function liveActivityAsReset(frame: unknown): DeviceResetData | null {
  return json<DeviceResetData | null>(live_activity_as_reset_json(frameJson(frame)));
}

/** The id a `finished` frame clears, or `null`. */
export function liveActivityFinishedId(frame: unknown): string | null {
  return json<string | null>(live_activity_finished_id_json(frameJson(frame)));
}

/** The number of lines a `lagged` frame says the server dropped (at least one). */
export function liveActivityDroppedCount(frame: unknown): number {
  return json<number>(live_activity_dropped_count_json(frameJson(frame)));
}

/** One device event as a row, at the shell-decided `tsMs`, or `null`. */
export function liveActivityDeviceLine(
  device: string,
  event: unknown,
  tsMs: number,
): LiveLineData | null {
  return json<LiveLineData | null>(live_activity_device_line_json(device, frameJson(event), tsMs));
}

/** An actor as the wasm reports it (structural copy of sessionActivity's `Actor`). */
export interface ActorData {
  label: string;
  kind: "you" | "client" | "session" | "unknown";
  title: string;
}

/** The closed outcome vocabulary (structural copy of sessionSpine's `SpineOutcome`). */
export type SessionOutcomeData =
  | "working"
  | "ok"
  | "failed"
  | "refused"
  | "committed"
  | "aborted"
  | "session"
  | "unknown"
  | "unknown_result";

/** The token-name map as the JSON object the wasm reads. */
function namesJson(names: ReadonlyMap<string, string>): string {
  return JSON.stringify(Object.fromEntries(names));
}

/** The session a row names: its own field first, then the call's evidence. */
export function sessionActivitySessionOf(value: unknown): string | null {
  return json<string | null>(session_activity_session_of_json(frameJson(value)));
}

/** The actor a call's record proves, named by the operator's token map. */
export function sessionActivityActor(
  line: unknown,
  names: ReadonlyMap<string, string>,
): ActorData {
  return json<ActorData>(session_activity_actor_json(frameJson(line), namesJson(names)));
}

/** The identity two writes must share to be one typed line. */
export function sessionActivityWriteActorKey(line: unknown): string | null {
  return json<string | null>(session_activity_write_actor_key_json(frameJson(line)));
}

/** A finished row's tone: session event, device verdict, then the transport answer. */
export function sessionActivityTone(
  line: unknown,
): "running" | "ok" | "failed" | "unknown" | "session" {
  return json(session_activity_tone_json(frameJson(line)));
}

/** What a row says happened, in the spine's closed vocabulary. */
export function sessionActivityOutcome(line: unknown): SessionOutcomeData {
  return json<SessionOutcomeData>(session_activity_outcome_json(frameJson(line)));
}

/** A door in words a person reads beside a goal, never proof of a person or a model. */
export function sessionActivityHolderLabel(
  holder: unknown,
  names: ReadonlyMap<string, string>,
): string {
  return json<string>(session_activity_holder_label_json(frameJson(holder), namesJson(names)));
}

// ── Principal gating ─────────────────────────────────────────────────────────────────────────
//
// The Rust side (`principal_*` in device/console-logic) decides which refusal a holder/assertion
// state deserves, whether the held assertion is stale, and whether a minted one may be kept. The
// shell keeps the module state and every side effect (WebCrypto generation/signing/hashing,
// randomness, the state writes). The shapes below are structural copies of principal.ts's types
// on purpose: logic.ts must not import from a module that imports it.

/** The acceptance chain's answer: keep the envelope, or the typed refusal to show instead. */
export type PrincipalAcceptDecision =
  | { kind: "ok" }
  | { kind: "refused"; code: string; reason: string };

/** The per-request credential gate's answer. `clear` says an expired assertion must be dropped. */
export type PrincipalCredentialGate =
  | { kind: "proceed" }
  | { kind: "none" }
  | { kind: "holder_refused" }
  | { kind: "refused"; code: string; reason: string; clear: boolean };

/** Whether the held assertion is close enough to expiry to be re-minted first. */
export function principalAssertionStale(
  expiresAtMs: number | null,
  now: number,
  skewMs: number,
): boolean {
  return principal_assertion_stale(expiresAtMs, now, skewMs);
}

/** The acceptance chain: a ready holder, an assertion naming it, and an unexpired window. */
export function principalAcceptAssertion(
  holderReady: boolean,
  holderPublicHex: string,
  envelopeHolder: string | null,
  expiresAtMs: number | null,
  now: number,
): PrincipalAcceptDecision {
  return json(
    principal_accept_assertion_json(holderReady, holderPublicHex, envelopeHolder, expiresAtMs, now),
  );
}

/** The credential gate over (holder kind, assertion present, expiry, now). */
export function principalCredentialGate(
  holderKind: string,
  assertionPresent: boolean,
  expiresAtMs: number | null,
  now: number,
): PrincipalCredentialGate {
  return json(principal_credential_gate_json(holderKind, assertionPresent, expiresAtMs, now));
}

/** One route path segment or query value, encoded as JS `encodeURIComponent`. */
export function apiEncodeComponent(value: string): string {
  return api_encode_component(value);
}

/** One query entry `[key, value]`: null omits it, a number is truncated, an array is comma-joined. */
export type ApiQueryValue = string | number | readonly string[] | null;
export type ApiQueryEntry = readonly [string, ApiQueryValue];

/** One route's query string: "" when nothing is left, else "?key=value&…". */
export function apiQuery(entries: readonly ApiQueryEntry[]): string {
  return api_query_json(JSON.stringify(entries));
}

// ── The runs vocabulary ──────────────────────────────────────────────────────────────────────
//
// The Rust side (`run_*` in device/console-logic) reads one device answer into the closed run
// vocabulary and spells every fixed sentence, chip and size. The shell keeps the fetch, the
// `runs.*` tool names and the React that draws them. The shapes below are structural copies of
// runFormat.ts's types on purpose: logic.ts must not import from a module that imports it.

/** The closed run vocabulary, ordered by honesty; `unknown` is never a success word. */
export type RunStateName =
  | "accepted"
  | "running"
  | "succeeded"
  | "failed"
  | "unknown"
  | "no_such_run";

/** Read one device answer into the vocabulary (the JSON round-trip is lossless for JSON answers). */
export function runStateOf(value: unknown): RunStateName {
  const text = JSON.stringify(value);
  return (text === undefined ? "unknown" : run_state_of_json(text)) as RunStateName;
}

/** Only an observed result, or the device saying the id does not exist, ends the search. */
export function runIsTerminal(state: RunStateName): boolean {
  return run_is_terminal(state);
}

/** Fixed copy: no command, argument, path, secret, output body or invented exit code. */
export function runStateSentence(state: RunStateName): string {
  return run_state_sentence(state);
}

/** The matching chip: only an observed exit may claim `chip-ok`. */
export function runStateChip(state: RunStateName): string {
  return run_state_chip(state);
}

/** A row's command, shortened for the table (whitespace collapsed, 110 UTF-16 units). */
export function runShortCommand(line: string): string {
  return run_short_command(line);
}

/** A history row's command line, from the row's JSON text. */
export function runCommandLine(rowJson: string): string {
  return run_command_line_json(rowJson);
}

/** The exit as one phrase, from a run's JSON text. */
export function runExitSentence(runJson: string): string {
  return run_exit_sentence_json(runJson);
}

/** The chip that colours the same phrase, from a run's JSON text. */
export function runExitChip(runJson: string): string {
  return run_exit_chip_json(runJson);
}

/** "42 ms", "1.5 s", "2m 03s" — a duration, read at a glance next to a byte count. */
export function runSpellDuration(ms: number): string {
  return run_spell_duration(ms);
}

/** "0 B", "812 B", "4.2 KiB", "1.0 MiB" — binary units, the console's one size vocabulary. */
export function runBytes(count: number): string {
  return run_bytes(count);
}

/** One activity row as the wasm reports it (structural copy of sessionActivity's `SessionRow`). */
export interface SessionRowData {
  id: string;
  atMs: number;
  actor: ActorData;
  tone: "running" | "ok" | "failed" | "unknown" | "session";
  title: string;
  facts: string[];
  jump?: string;
  rowKind?: string;
  txn?: string | null;
  purpose?: string | null;
  goal?: { text: string } | null;
  receipt?: unknown;
  outcome: SessionOutcomeData;
}

/**
 * The rail's rows for one device and session, newest first, and the sessionless calls withheld.
 * `writeBurstMs` is the page's own bound, so the 2 s policy has one source.
 */
export function sessionActivityDerive(
  lines: readonly unknown[],
  running: readonly unknown[],
  deviceId: string,
  session: string,
  names: ReadonlyMap<string, string>,
  writeBurstMs: number,
): { rows: SessionRowData[]; withheld: number } {
  return json(
    session_activity_derive_json(
      frameJson(lines),
      frameJson(running),
      deviceId,
      session,
      namesJson(names),
      writeBurstMs,
    ),
  );
}

/**
 * The Machine tab's update card rows, in reading order. `releaseRead` separates the release
 * "not read yet" (`undefined`) from a console that knows it has none (`null`).
 */
export function updateCardRows(
  device: unknown,
  nowMs: number,
  release: unknown,
  releaseRead: boolean,
): UpdateRow[] {
  return (
    decodeMany<UpdateRow>(
      UpdateRowShape,
      update_card_rows_json(frameJson(device), nowMs, frameJson(release), releaseRead),
      "UpdateRow",
    ) ?? []
  );
}

// ── Epoch facts ─────────────────────────────────────────────────────────────────────────────
//
// The Rust side (`epoch_*` in device/console-logic) decides what an optional epoch member means:
// nothing for an absent one, never a zero or an invented moment, and the bounded age sentence.
// The shell keeps the React that draws it. The shapes below are structural copies of
// epochFacts.ts's types on purpose: logic.ts must not import from a module that imports it.

/** A whole, non-negative epoch, or null. */
export function epochNumber(epoch: number | null | undefined): number | null {
  return epoch_number(epoch ?? null) ?? null;
}

/** A positive duration in the page's one age spelling, or null. */
export function epochDurationText(ms: number | null | undefined): string | null {
  return epoch_duration_text(ms ?? null) ?? null;
}

/** How long ago an epoch was confirmed, bounded by the credential's life when one is given. */
export function epochConfirmedText(
  atMs: number | null | undefined,
  nowMs: number,
  boundMs?: number | null,
): string | null {
  return epoch_confirmed_text(atMs ?? null, nowMs, boundMs ?? null) ?? null;
}

/** `#12 · confirmed 8s ago`, `#12`, or null when no epoch was reported. */
export function epochLine(view: unknown, nowMs: number, boundMs?: number | null): string | null {
  return epoch_line(JSON.stringify(view) ?? "null", nowMs, boundMs ?? null) ?? null;
}

/** Whether the console still owes this machine an epoch fact: only `true` is owed. */
export function epochControlPending(view: unknown): boolean {
  return epoch_control_pending_json(JSON.stringify(view) ?? "null");
}

/** The aggregate control counts as one sentence each; zero and absent draw nothing. */
export function epochAggregateControl(counts: unknown): string[] {
  const text = counts === null || counts === undefined ? null : JSON.stringify(counts);
  return json(epoch_aggregate_control_json(text));
}

/** Which side of a release a build is on (structural copy of versions.ts's `VersionRelation`). */
export type VersionRelationData = "current" | "behind" | "ahead";

/** `versionBelow`: whether the left dotted version is numerically older. */
export function versionsBelow(
  left: string | null | undefined,
  right: string | null | undefined,
): boolean {
  return versions_below_json(frameJson(left), frameJson(right));
}

/** `versionRelation`: which side of the release a running build is on, or null. */
export function versionsRelation(
  left: string | null | undefined,
  right: string | null | undefined,
): VersionRelationData | null {
  return json<VersionRelationData | null>(versions_relation_json(frameJson(left), frameJson(right)));
}

/** `versionEqual`: whether two dotted versions name the same release. */
export function versionsEqual(
  left: string | null | undefined,
  right: string | null | undefined,
): boolean {
  return versions_equal_json(frameJson(left), frameJson(right));
}

/** `fleetNewestVersion`: the newest build any machine reports, or null. */
export function versionsFleetNewest(
  devices: readonly { version?: string | null }[],
): string | null {
  return json<string | null>(versions_fleet_newest_json(frameJson(devices)));
}

/** The build machines are measured against (structural copy of versions.ts's `Release`). */
export interface ReleaseData {
  version: string;
  from: "fleet" | "installer";
}

/** `releaseTarget`: the newer of the fleet's newest build and the staged installer, or null. */
export function versionsReleaseTarget(
  devices: readonly { version?: string | null }[],
  installer: { available?: boolean; version?: string | null } | null,
): ReleaseData | null {
  return json<ReleaseData | null>(
    versions_release_target_json(frameJson(devices), frameJson(installer)),
  );
}

/** One machine summary prepared for the seam: the row, and its parsed moment or null. */
export interface MachineRowPairData {
  row: unknown;
  /** `Date.parse(row.ts)` when finite; the shell owns that platform conversion. */
  tsMs: number | null;
}

/** The machine's window as timeline rows, when the answer offers a journal. */
export function machineCallRowsDecision<T>(
  answer: unknown,
  pairs: readonly MachineRowPairData[],
  deviceId: string,
  deviceName: string,
  nowMs: number,
): T[] {
  return json<T[]>(
    machine_call_rows_json(frameJson(answer), frameJson(pairs), deviceId, deviceName, nowMs),
  );
}

/** The drawable rows of summary pairs, in the order given. */
export function machineRowLinesDecision<T>(
  pairs: readonly MachineRowPairData[],
  deviceId: string,
  deviceName: string,
  nowMs: number,
): T[] {
  return json<T[]>(machine_row_lines_json(frameJson(pairs), deviceId, deviceName, nowMs));
}

/** The machine rows this window does not already hold. */
export function machineContributionDecision<T>(
  consoleLines: readonly T[],
  machineRows: readonly T[],
): T[] {
  return json<T[]>(
    machine_contribution_json(JSON.stringify(consoleLines), JSON.stringify(machineRows)),
  );
}

/** The console's rows and the machine's, one newest-first list. */
export function machineMergeRowsDecision<T>(
  consoleLines: readonly T[],
  machineRows: readonly T[],
): T[] {
  return json<T[]>(machine_merge_rows_json(JSON.stringify(consoleLines), JSON.stringify(machineRows)));
}

/** The footer's counts from the read and the merged contribution. */
export function machineCountsDecision(read: unknown, contributed: number): MachineCounts {
  return (
    decodeMachineCounts(machine_counts_json(frameJson(read), contributed)) ?? {
      contributed,
      state: "failed",
      unknown: true,
      journal: false,
      error: null,
      more: false,
      paged: false,
      readingOlder: false,
      olderError: null,
    }
  );
}

/** The line under the timeline, or null when there is nothing to say. */
export function machineSentenceDecision(counts: unknown): string | null {
  return json<string | null>(machine_sentence_json(frameJson(counts)));
}

/** What the opened record says about a machine-only row, or null for any other row. */
export function machineRecordSentenceDecision(row: unknown): string | null {
  return json<string | null>(machine_record_sentence_json(frameJson(row)));
}

// ── Tool catalogue decisions ────────────────────────────────────────────────────────────────
//
// The Rust side (`capability_*` in device/console-logic) groups an already-sorted tool list and
// decides each group's metadata and destructive count, and filters the list by a query. The
// ORDER is `localeCompare`'s (ICU collation, a platform service), so sorting stays in the shell.
// The shapes below are structural copies of capabilities.ts's types on purpose: logic.ts must
// not import from a module that imports it.

export interface CapabilityGroupData {
  name: string;
  source: string;
  plugin: string | null;
  description: string;
  tools: unknown[];
  destructive: number;
}

/** The groups of an already-sorted tool list, in first-seen order. */
export function capabilityGroups(sortedToolsJson: string): CapabilityGroupData[] {
  return json(capability_groups_json(sortedToolsJson));
}

/** The tools whose name, description or capability contains the query, case-insensitively. */
export function capabilityFilterTools(toolsJson: string, query: string): unknown[] {
  return json(capability_filter_tools_json(toolsJson, query));
}

// ── Token scope decisions ───────────────────────────────────────────────────────────────────
//
// The Rust side (`token_*` in device/console-logic) decides which endpoint a token opens, the
// Scope cell's words, and the registry merge's dedupe and primary order. Two spellings stay at
// this seam, by the tool-catalogue precedent: `shortId` (the format family's cut) is spelled by
// the caller into the per-id map the label decision reads, and the merge's `localeCompare`
// tie-break is ICU collation — Rust stable-sorts by `created_at_ms` descending and the caller
// stable-re-sorts with the full old comparator, so the order is the old order. The shapes below
// are structural copies of tokenScopes.ts's types on purpose: logic.ts must not import from a
// module that imports it.

/** The scope facts of one token record (structural copy of tokenScopes.ts's entry pick). */
export interface TokenScopeEntryData {
  kind?: string | null;
  device_id?: string | null;
  device_ids?: readonly string[] | null;
}

/** One machine as the label decision reads it (structural copy of the `Device` pick). */
export interface TokenScopeMachineData {
  id: string;
  /** Nullable as `Device['name']` is: an absent or empty name falls back to the short id. */
  name: string | null;
}

/** The Scope cell's words as the wasm reports them (structural copy of `ScopeWords`). */
export interface ScopeWordsData {
  door: string;
  label: string;
  title: string;
}

/** Which endpoint a token belongs to: `device`, `fleet`, or neither fact proven (`unknown`). */
export function tokenScopeDecision(entry: TokenScopeEntryData): string {
  return token_scope_json(JSON.stringify(entry));
}

/** The Scope cell's words for one record, with the caller's `shortId` spellings per device id. */
export function tokenScopeLabelDecision(
  entry: TokenScopeEntryData,
  machines: readonly TokenScopeMachineData[],
  currentDeviceId: string | null,
  shortNames: Readonly<Record<string, string>>,
): ScopeWordsData {
  return json(
    token_scope_label_json(
      JSON.stringify(entry),
      JSON.stringify(machines),
      currentDeviceId,
      JSON.stringify(shortNames),
    ),
  );
}

/** The registry merged and primary-sorted (newest first); the caller applies the tie-break. */
export function tokenMergeRowsDecision(sources: readonly unknown[]): unknown[] {
  return json(token_merge_rows_json(JSON.stringify(sources)));
}

// ── The first page-helper batch ──────────────────────────────────────────────────────────────
//
// ForwardRules · PluginList · DevicePageShell · DevicePicker · MonitorChip · OpsStatusBar.
// Each decision used to sit in its tsx file; the component keeps its JSX, its hook and its
// public signature, and only the decision crosses the seam. The structural copies below are
// the boundary's shape, the same pattern the older families use.

/** One forward rule as the chip and the two sentences read it (structural copy of `ForwardRow`). */
export interface ForwardRuleData {
  listening: boolean;
  since_ms: number | null;
  attempts: number;
  connections: number;
  last_error: string | null;
}

/** A rule's chip: a word and the class that colours it (never a colour alone). */
export interface ForwardRuleStateData {
  label: string;
  className: string;
}

/** The word and class for a rule's state. */
export function forwardRuleState(rule: ForwardRuleData): ForwardRuleStateData {
  return json(forward_rule_state_json(JSON.stringify(rule)));
}

/** How long a rule has been bound, measured against the moment the list was read. */
export function forwardListenSentence(rule: ForwardRuleData, readAtMs: number): string {
  return forward_listen_sentence_json(JSON.stringify(rule), readAtMs);
}

/** How many connections a rule carried: both directions ended without an error. */
export function forwardCarriedSentence(count: number): string {
  return forward_carried_sentence(count);
}

/** The chip class for a plugin's state; `stopped` has no tone. */
export function pluginStateClass(state: string): string {
  return plugin_state_class(state);
}

/** `2 tools`, `1 tool`: a count and its noun. */
export function pluginToolsText(count: number): string {
  return plugin_tools_text(count);
}

/** A validation failure as a sentence: a bare code gets its explanation, a real message stays. */
export function pluginFailureText(failure: { code: string | null; message: string }): string {
  return plugin_failure_text(failure.code ?? undefined, failure.message);
}

/** The indexes of this machine's watched session rows, newest first, at most twenty. */
export function deviceJournalIndexes(
  lines: readonly LiveLineData[],
  deviceId: string | null | undefined,
): number[] {
  // Only the four fields the decision reads cross the boundary: a LiveLine carries whole
  // evidence/goal/receipt objects, and App calls this on every render.
  const rows = lines.map((line) => ({
    ts_ms: line.ts_ms,
    kind: line.kind,
    device_id: line.device_id,
    live: line.live,
  }));
  return json(device_journal_indexes_json(JSON.stringify(rows), deviceId ?? undefined));
}

/** Whether a sentence already names the row's kind (`session.idle on …`). */
export function sentenceNamesKind(sentence: string, kind: string): boolean {
  return sentence_names_kind(sentence, kind);
}

/** One machine as the label decision reads it (structural copy of the `Device` pick). */
export interface PickerMachineData {
  id: string;
  name: string | null;
}

/** A machine's display label: its name, else the fleet's short id. */
export function pickerMachineLabel(device: PickerMachineData): string {
  return machine_label_json(JSON.stringify(device));
}

/** A refusal list bounded the way the console bounds its own: ten names, then a count. */
export function pickerBoundedMachines(devices: readonly PickerMachineData[]): string {
  return bounded_machines_json(JSON.stringify(devices));
}

/** One monitor aggregate (structural copy of `MonitorAggregate`). */
export interface MonitorAggregateData {
  total: number;
  up: number;
  down: number;
  unknown: number;
}

/** Count monitor watches by the newest probe's verdict; never probed is its own bucket. */
export function monitorAggregate(
  targets: readonly { summary: { upNow: boolean | null } }[],
): MonitorAggregateData {
  return json(monitor_aggregate_json(JSON.stringify(targets)));
}

/** The Ops strip's health (structural copy of `OpsHealthState`). */
export interface OpsHealthStateData {
  state: "Online" | "Degraded" | "Offline" | "Unknown";
  reason?: string;
}

/** Health from what the Ops workspace knows; Unknown is never a green default. */
export function opsHealth(input: {
  wired: boolean;
  sourceStates?: {
    device?: "up" | "down";
    relay?: "up" | "down";
    host?: "up" | "unavailable" | "stale";
  };
}): OpsHealthStateData {
  return json(
    ops_health_json(
      input.wired,
      input.sourceStates == null ? undefined : JSON.stringify(input.sourceStates),
    ),
  );
}
