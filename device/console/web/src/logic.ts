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
  age as wasmAge,
  entry_identity_canonical_message,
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
  principal_assertion_message_json,
  principal_canonical_json,
  principal_holder_proof_message_json,
  api_audit_day_guard_json,
  api_audit_export_error_json,
  api_audit_export_filename,
  api_call_decision_json,
  retry_sentence,
  short_id,
  terminal_classify_body_json,
  terminal_default_delivery,
  terminal_not_json,
  terminal_tool_failure,
} from "./wasm/console_logic";
import { CONSOLE_LOGIC_WASM_BASE64 } from "./wasm/console_logic_bg";

/** Decode the build-time base64 into the bytes wasm-bindgen instantiates from. */
function bytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const out = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) out[index] = binary.charCodeAt(index);
  return out;
}

await init({ module_or_path: bytes(CONSOLE_LOGIC_WASM_BASE64) });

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

/** Same three certainties terminal.ts's `ToolDelivery` names. */
export type TerminalDelivery = "not_sent" | "outcome_unknown" | "answered";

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
  return json(terminal_classify_body_json(status, statusText, bodyJson));
}

/** The bounded sentence for an answer that was not JSON at all. */
export function terminalNotJson(text: string, status: number): string {
  return terminal_not_json(text, status);
}

/** `ToolError`'s default delivery: a device refusal or a 4xx answer is definitive. */
export function terminalDefaultDelivery(fromDevice: boolean, status: number): TerminalDelivery {
  return terminal_default_delivery(fromDevice, status) as TerminalDelivery;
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
