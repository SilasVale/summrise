/* tslint:disable */
/* eslint-disable */

/**
 * Whether an exchange failed. `ok_false` is the shell's strict `line.ok === false`.
 */
export function activity_audit_failed(status: number, ok_false: boolean, detail?: string | null): boolean;

/**
 * A day's window counted into the four buckets, as JSON (the shape of `ActivityCounts`).
 *
 * `lines_json` is `JSON.stringify` of the audit lines and `[start_ms, end_ms)` is the day window
 * (`/audit/day`'s midnight to the read's moment). Text that is not an array counts as no lines:
 * the page has nothing to count, never a guessed bucket.
 */
export function activity_counts_json(lines_json: string, start_ms: number, end_ms: number): string;

/**
 * Whether a moment is inside the half-open day window `[from_ms, to_ms)`.
 *
 * The failure filters and the day's count both narrow to "today"; this is that one narrowing, so
 * the door's number and the rows it opens on cannot disagree at the boundary.
 */
export function activity_in_day_window(ts_ms: number, from_ms: number, to_ms: number): boolean;

/**
 * Whether a tool name is one of the console's channel boundaries (`device.left` / `device.joined`).
 */
export function activity_is_channel_boundary(tool?: string | null): boolean;

/**
 * Whether a line is a client's call. `token_present` is the shell's `line.token_id != null`.
 */
export function activity_is_client_call(caller: string | null | undefined, token_present: boolean, tool?: string | null, kind?: string | null, door?: string | null): boolean;

/**
 * Whether a line is the console's own read of a machine.
 */
export function activity_is_console_read(caller?: string | null, kind?: string | null, tool?: string | null): boolean;

/**
 * Whether a line's kind is the console's failed poll.
 */
export function activity_is_poll(kind?: string | null): boolean;

/**
 * Whether a line belongs to neither the AI nor the console, and is not a poll.
 */
export function activity_is_unattributed(caller: string | null | undefined, token_present: boolean, tool?: string | null, kind?: string | null, door?: string | null): boolean;

/**
 * How long ago a device was last seen, in the fleet's one vocabulary.
 *
 * `ms` is NaN for "never" (the page maps its null to NaN at the seam), because a wasm-bindgen
 * `Option<f64>` would answer `None` for a legitimate 0 as well.
 */
export function age(ms: number, now_ms: number): string;

/**
 * `/audit/day`'s guard: a 200 whose body carries no `client_calls` number is not an answer.
 */
export function api_audit_day_guard_json(day_json: string): string;

/**
 * `/audit/export`'s error split: the console's code and additive sentence when the refusal body is
 * JSON, the status text alone when it is not. A JSON `null` body is the catch branch too, because
 * the TS read `failure.error` on null and threw inside its own try.
 */
export function api_audit_export_error_json(status_text: string, body: string): string;

/**
 * `/audit/export`'s filename: the first `filename="…"` with a non-empty value, else the default.
 */
export function api_audit_export_filename(disposition: string): string;

/**
 * Classify one `call` answer: `ok` (the shell parses the body for `T`), `no_answer` (the body was
 * not JSON; the shell raises `NoAnswer` with this sentence), or `http_error` (the shell raises
 * `HttpError` with this status, code and additive message).
 */
export function api_call_decision_json(status: number, ok: boolean, status_text: string, text: string): string;

/**
 * JS `encodeURIComponent`: everything except `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is the UTF-8 byte
 * percent-encoded with uppercase hex.
 */
export function api_encode_component(value: string): string;

/**
 * One route's query string: `""` when nothing is left, else `?key=value&…`. Entries are
 * `[key, value]` pairs: a `null` value is an omitted optional argument, a string is
 * `encodeURIComponent`d, a number is `Math.trunc`ed and spelled as JS `String(number)` (the
 * range bounds), and an array of strings is each encoded and joined with a literal comma (the
 * traces). Keys are the literal route names. A caller that wants a number untruncated
 * (`limit`, `before`) spells it first and passes the string.
 */
export function api_query_json(entries_json: string): string;

/**
 * A moment as a `datetime-local` value, from its local fields: local, to the minute.
 */
export function audit_clock_input_json(fields_json: string): string;

/**
 * The audit table as CSV: the header row, one quoted row per line in the order given, CRLF
 * between rows and a trailing CRLF — so a field holding a comma, a quote or a newline cannot
 * shift the columns. The timestamp, device-name and token-name columns are the seam's
 * per-line spellings; the id columns sit beside the names so a spreadsheet can join.
 */
export function audit_csv_json(lines_json: string, timestamps_json: string, device_names_json: string, token_names_json: string): string;

/**
 * A stable, human-readable filename: the operator can tell two exports apart in a downloads
 * folder. The year is never padded; every other field is two digits.
 */
export function audit_csv_name_json(components_json: string): string;

/**
 * One audit line per line, oldest first, with no header row: the seam's per-line JSON texts
 * in stable `ts_ms` order (equal moments keep the given order), joined by newlines with a
 * trailing newline; an empty window is an empty file. A text the seam could not spell is an
 * empty line, as `Array.join` spelled `undefined`.
 */
export function audit_jsonl_json(lines_json: string, texts_json: string): string;

/**
 * The window's filename, named by the moments it actually spans: the earliest line's moment
 * to one millisecond past the latest (a line exactly at `to` is outside the range the file
 * proves). The seam supplies each line's UTC components for its own moment and for the
 * moment one millisecond later; this decides which lines those are. An empty window names
 * the empty file, and a line with no numeric moment contaminates both ends to NaN, as
 * `Math.min`/`Math.max` did.
 */
export function audit_jsonl_name_json(lines_json: string, from_components_json: string, to_components_json: string): string;

/**
 * Read `from`/`to` as a range, or `null` when they are not one: decimal milliseconds, safe
 * integers, with the start before the end. The shell extracts the two params; this decides.
 */
export function audit_parse_range_query_json(from_json: string, to_json: string): string;

/**
 * The range a preset names at `now`, or `null` for a preset the Time control does not offer.
 * The two local day starts are the shell's (`Date`'s local calendar is the platform's); which
 * window each preset draws from them and from `now` is decided here: `hour` and `week` are
 * rolling instants, `today` and `yesterday` are the calendar days the shell bounded.
 */
export function audit_preset_range_json(preset: string, now: number, today_start: number, yesterday_start: number): string;

/**
 * The query part of an Activity range fragment: exact milliseconds, truncated.
 */
export function audit_range_query_json(from: number, to: number): string;

/**
 * The range sentence, from the two ends' fields, the count, the facts and the filter's counts.
 */
export function audit_range_sentence_json(from_json: string, to_json: string, count: number, facts_json: string, match_json: string): string;

/**
 * The range in the sentence's words, from the two ends' local fields.
 */
export function audit_range_text_json(from_json: string, to_json: string): string;

/**
 * The one line that says which file the window is read from, how far back it goes, and which
 * span this page's window covers — or nothing when there is no file to read. A fact that
 * could not be read is left out rather than replaced by a zero or an invented moment. The
 * seam spells every finite moment the record carries into `moments_json` (see the seam
 * note above); a moment it could not spell states no clause, never a guessed time.
 */
export function audit_source_sentence_json(source_json: string, window_json: string, moments_json: string): string | undefined;

/**
 * The drawn window's own span: the oldest and newest finite line moments, or nothing when
 * no line carries one. A line without a finite moment is not evidence for either end.
 */
export function audit_window_span_json(lines_json: string): string | undefined;

/**
 * The newest `limit` lines as JSON: `{"lines":[…],"capped":bool}`.
 */
export function cap_activity_json(lines_json: string, limit: number): string;

/**
 * The cap sentence: the window, the rows withheld from it, and the filter's count.
 *
 * `machine` names the window's machine when it is one machine's; `fact` is `"capped"` or
 * `"at-limit"`; `counts_json` and `match_json` are the page's objects or `null`.
 */
export function cap_sentence(limit: number, machine: string | null | undefined, fact: string, counts_json: string, match_json: string): string;

/**
 * The tools whose name, description or capability contains the query, case-insensitively.
 *
 * `query.trim().toLowerCase()` and the per-tool `toLowerCase` are Unicode's default case
 * mapping; Rust and V8 each implement it for the Unicode version they ship, so a character
 * whose mapping changed between versions is the one boundary this mirror cannot close.
 */
export function capability_filter_tools_json(tools_json: string, query: string): string;

/**
 * The groups of an already-sorted tool list, in first-seen order, with each group's metadata,
 * its members in the given order and its destructive count.
 */
export function capability_groups_json(sorted_tools_json: string): string;

/**
 * The canonical signed message for explicit fields; `issued_at_ms` is the JS-formatted number.
 */
export function entry_identity_canonical_message(device_id: string, mode: string, spki_sha256: string | null | undefined, host: string, nonce: string, issued_at_ms: string): string;

/**
 * The request-nonce gate. Answers `{"ok":true,"blocked":null}` or a blocked verdict.
 */
export function entry_identity_nonce_decision(nonce: string): string;

/**
 * Normalize a presented host: port stripped, brackets off, lowercase (JS trim semantics).
 */
export function entry_identity_normalize_host(value: string): string;

/**
 * Parse a stored pin as JSON text; `"null"` when the raw value is absent or malformed.
 */
export function entry_identity_parse_pin(raw?: string | null): string;

/**
 * The TOFU pin decision for one stored raw value. Answers
 * `{"kind":"store"|"ok"|"blocked","blocked":null|{…}}`.
 */
export function entry_identity_pin_decision(stored_raw: string | null | undefined, device_id: string, spki_sha256?: string | null): string;

/**
 * The storage key a pin lives under, scoped to exactly one origin.
 */
export function entry_identity_pin_key(origin: string): string;

/**
 * The signature-outcome gate for one presented device id. Answers
 * `{"blocked":null,"signatureVerified":bool}` or `{"blocked":{…},"signatureVerified":false}`.
 */
export function entry_identity_signature_decision(outcome: string, device_id: string): string;

/**
 * Validate the identity document JSON text against the expected nonce and (already
 * normalized) host. Answers `{"ok":true,"document":…,"pin":…,"canonicalMessage":…}` or
 * `{"ok":false,"blocked":{…}}`.
 */
export function entry_identity_validate_document_json(raw_json: string, expected_nonce: string, expected_host: string): string;

/**
 * The aggregate control counts as one sentence each; zero and absent draw nothing, and a stuck
 * count wins over a pending one because stuck is a subset of it.
 */
export function epoch_aggregate_control_json(counts_json?: string | null): string;

/**
 * How long ago an epoch was confirmed, bounded by the credential's life when one is given.
 */
export function epoch_confirmed_text(at_ms: number | null | undefined, now_ms: number, bound_ms?: number | null): string | undefined;

/**
 * Whether the console still owes this machine an epoch fact: only `true` is owed.
 */
export function epoch_control_pending_json(view_json: string): boolean;

/**
 * A positive duration in the page's one age spelling, or null (zero and negative draw nothing).
 */
export function epoch_duration_text(ms?: number | null): string | undefined;

/**
 * `#12 · confirmed 8s ago`, `#12`, or null when the machine never reported an epoch.
 */
export function epoch_line(view_json: string, now_ms: number, bound_ms?: number | null): string | undefined;

/**
 * A whole, non-negative epoch, or null.
 */
export function epoch_number(epoch?: number | null): number | undefined;

/**
 * The fleet machine rows the console's window does not already hold, as a JSON array.
 */
export function fleet_contribution_json(console_json: string, rows_json: string): string;

/**
 * The fleet's day as JSON, or `null` when no machine answered.
 */
export function fleet_day_json(reads_json: string, plan_json: string): string;

/**
 * The day's missing-machines note as a JSON string, or `null` when there is nothing to say.
 */
export function fleet_day_note_json(reads_json: string, plan_json: string): string;

/**
 * The fleet's counts: total machines, online among them, offline as the remainder, and the
 * distinct problem device ids.
 */
export function fleet_facts_json(devices_json: string, problem_ids_json: string): string;

/**
 * The fleet plan as JSON (`asked`/`beyond`/`offline` device arrays), at most `cap` asked.
 */
export function fleet_plan_json(devices_json: string, cap: number): string;

/**
 * The footer's fleet sentence as a JSON string, or `null` when there is nothing to say.
 */
export function fleet_sentence_json(reads_json: string, plan_json: string, contributed: number, cap: number): string;

/**
 * The fleet's day sentence for a present day record, coverage clause already spelled.
 */
export function format_calls_line(client_calls: number, failed: number, coverage: string): string;

/**
 * `HH:MM` from local components (`Date#getHours`/`getMinutes` at the seam).
 */
export function format_clock_time(hours: number, minutes: number): string;

/**
 * `HH:MM:SS` from local components.
 */
export function format_clock_time_seconds(hours: number, minutes: number, seconds: number): string;

/**
 * `compactAge`: one unit, no remainder.
 */
export function format_compact_age(ms: number): string;

/**
 * The coverage clause for one day; `since_clock` is the spelled `HH:MM` when the read
 * starts after the day's beginning, absent otherwise.
 */
export function format_coverage_clause(since_clock: string | null | undefined, bounded: boolean, scan_limit?: number | null): string;

/**
 * `age.ts`'s `age`: "42s", "3m 05s", "2h 10m", "3d 4h".
 */
export function format_duration_age(ms: number): string;

/**
 * The exact moment behind an ISO date, from local and UTC components (the seam supplies
 * both from one `Date` and throws its `RangeError` for an invalid time before calling).
 */
export function format_exact_moment(year: number, month: number, day: number, hours: number, minutes: number, seconds: number, utc_year: number, utc_month: number, utc_day: number, utc_hours: number, utc_minutes: number, utc_seconds: number, utc_milliseconds: number): string;

/**
 * `1,000`: the comma grouping, without the host's locale deciding it.
 */
export function format_grouped(count: number): string;

/**
 * `YYYY-MM-DD` from local components; `month` is JS's zero-based `getMonth()`.
 */
export function format_iso_date(year: number, month: number, day: number): string;

/**
 * The moment the console last heard a device, newest evidence first; `None` (the seam's
 * `undefined`) when there is none.
 */
export function format_last_heard_ms(last_frame_ms?: number | null, last_left_ms?: number | null, last_seen_ms?: number | null): number | undefined;

/**
 * The one reachability phrase a machine's row and Home's attention line both state.
 */
export function format_presence_text(online: boolean, last_frame_ms: number | null | undefined, last_left_ms: number | null | undefined, last_seen_ms: number | null | undefined, now_ms: number): string;

/**
 * How long ago a moment was, in the minutes-stating vocabulary of `seenAgo`.
 */
export function format_seen_ago(at_ms: number, now_ms: number): string;

/**
 * The part of a machine's name that tells it apart from the rest of the fleet.
 */
export function format_short_device_name(name: string, fleet_names: string[]): string;

/**
 * `spanText`: how long a slice of the record is.
 */
export function format_span_text(span_ms: number): string;

/**
 * `{"control":"target","applied":true,...}` -> a typed control ack, or nothing.
 */
export function frame_parse_control_json(raw_json: string): string | undefined;

/**
 * The envelope as the stream reads it, or nothing when the message is not an object at all.
 */
export function frame_parse_envelope_json(raw_json: string): string | undefined;

/**
 * `{"error":"capability_refused","required":"ops:takeover"}` -> a typed refusal, or nothing.
 */
export function frame_parse_error_json(raw_json: string): string | undefined;

/**
 * A target list: a redacted viewer's entries keep their id and gain no fabricated title or url.
 */
export function frame_parse_targets_json(raw_json: string): string | undefined;

/**
 * The hub's one window sentence from its bucket counts.
 */
export function hub_window_sentence(counts_json: string): string;

/**
 * The window's join counts as JSON; `kinds_json` is the trace-to-kind map as an object.
 */
export function join_counts_json(traces_json: string, kinds_json: string): string;

/**
 * What one answer says about one trace: `"one"`, `"console"` or `"unknown"`.
 */
export function join_kind(answer_json: string, trace: string): string;

/**
 * The sentence under the window as JSON text (`null` when there is nothing to say).
 *
 * Text that is not an object says nothing: the page has no counts to describe, never a guessed
 * sentence.
 */
export function join_sentence_json(counts_json: string, error?: string | null): string;

/**
 * The traces a window asks about, as a JSON array.
 */
export function join_traces_json(lines_json: string, cap: number): string;

/**
 * One relayed device event from a frame JSON value (`"null"` when unreadable).
 */
export function live_activity_as_device_event_json(frame_json: string): string;

/**
 * One activity line from a frame JSON value (`"null"` when it is not one).
 */
export function live_activity_as_line_json(value_json: string): string;

/**
 * One journal reset from a frame JSON value (`"null"` when unreadable).
 */
export function live_activity_as_reset_json(frame_json: string): string;

/**
 * One started call from a frame JSON value and its caller JSON value.
 */
export function live_activity_as_started_json(value_json: string, caller_json: string): string;

/**
 * The sentence one call's outcome earns, over the wasm scalar seam.
 */
export function live_activity_call_sentence(device: string, ty: string, tool: string, reason?: string | null): string;

/**
 * One device event as a row, from the device name, the event JSON and the shell's `ts_ms`.
 */
export function live_activity_device_line_json(device: string, event_json: string, ts_ms: number): string;

/**
 * The dropped-line count a `lagged` frame carries, from a frame JSON value.
 */
export function live_activity_dropped_count_json(frame_json: string): string;

/**
 * The id a `finished` frame clears, from a frame JSON value (a JSON string or `"null"`).
 */
export function live_activity_finished_id_json(frame_json: string): string;

/**
 * Whether a started call has not outlived the proxy's cut at `now` (`runningAt`).
 */
export function live_activity_running_not_outlived(at_ms: number, now_ms: number): boolean;

/**
 * The machine's window as timeline rows (`machineCallRows`), from the answer JSON (its rows as
 * `{row, tsMs}` pairs), the two ids and the shell's clock.
 */
export function machine_call_rows_json(answer_json: string, pairs_json: string, device_id: string, device_name: string, now_ms: number): string;

/**
 * The machine rows this window does not already hold (`machineContribution`).
 */
export function machine_contribution_json(console_lines_json: string, machine_rows_json: string): string;

/**
 * The footer's counts (`machineCounts`), from the read JSON and the merged contribution count.
 */
export function machine_counts_json(read_json: string, contributed: number): string;

/**
 * The console's rows and the machine's, one newest-first list (`mergeMachineRows`).
 */
export function machine_merge_rows_json(console_lines_json: string, machine_rows_json: string): string;

/**
 * What the opened record says about a machine-only row (`machineRecordSentence`).
 */
export function machine_record_sentence_json(row_json: string): string;

/**
 * The drawable rows of summary pairs (`machineRowLines`), from the pairs JSON and the two ids.
 */
export function machine_row_lines_json(pairs_json: string, device_id: string, device_name: string, now_ms: number): string;

/**
 * The line under the timeline (`machineSentence`), from the counts JSON.
 */
export function machine_sentence_json(counts_json: string): string;

/**
 * The filter's count beside the window's as JSON text (`null` when every line matches).
 */
export function match_clause_json(match_json: string): string;

/**
 * The merged window as JSON: `{"lines":[…],"repeats":N}`.
 */
export function merge_activity_report_json(audit_json: string, live_json: string): string;

/**
 * The merged, capped window as JSON (the shape of `activityMerge.ts`'s `ActivityWindow`).
 */
export function merge_activity_window_json(audit_json: string, live_json: string, limit: number): string;

/**
 * The merged fleet window as a JSON array (unchanged length means nothing was appended).
 */
export function merge_fleet_rows_json(console_json: string, rows_json: string): string;

/**
 * The local clock reading with its zone named, from the components and offset the seam read.
 */
export function ops_clock_json(hours: number, minutes: number, seconds: number, offset_minutes: number): string;

/**
 * The closed seven-key empty-state selection, or nothing when there is content to show.
 */
export function ops_empty_key_json(input_json: string): string | undefined;

/**
 * Lay already-merged events out as session → txn → call → step rows, in the order given:
 * events with no session fold into one collapsed `Unassigned` group, and each group names
 * itself by its short id or says what is missing.
 */
export function ops_group_events_json(merged_events_json: string): string;

/**
 * A lease is a duration, not a timestamp: whole seconds read as `30 s`, anything else as
 * milliseconds, with JS number spelling on both sides.
 */
export function ops_lease_text_json(ms: number): string;

/**
 * Dedup by `id` and order by `(rank, seq, at_ms)`, stable inside every tie (the seam applies
 * the `localeCompare` id tie-break on top). A late half replaces its earlier one in place
 * when its end-or-seq key reaches the cached copy's — equal keys replace, later arrival wins.
 */
export function ops_merge_events_json(events_json: string): string;

/**
 * A conservative first-paint row height until the real element height has been measured:
 * a step card is tall, a session header taller than the rest.
 */
export function ops_row_height_json(row_json: string): number;

/**
 * The ops sheet's short-id spelling, exported for the takeover surfaces that show a wire
 * target id: the same eight-unit cut the grouping labels use, never a second implementation.
 */
export function ops_short_id_json(id: string): string;

/**
 * Variable-height windowing: real heights (measured by the caller) replace the estimates,
 * offsets accumulate from those heights, and the mounted window is the rows the pixel
 * budget spans — `overscan_px` is a pixel budget, not a row count. A measured height that
 * is absent, zero, negative or NaN reads as no measurement and takes the estimate.
 */
export function ops_virtual_window_heights_json(rows_json: string, scroll_top: number, viewport_height: number, heights_json: string, overscan_px: number): string;

/**
 * Windowed rendering at a fixed row height: only the visible rows plus overscan are ever
 * mounted. A non-positive row height falls back to 28 px, as it did.
 */
export function ops_virtual_window_json(rows_json: string, scroll_top: number, viewport_height: number, row_height: number, overscan: number): string;

/**
 * Which zone an offset reading names.
 */
export function ops_zone_json(offset_minutes: number): string;

/**
 * The acceptance chain for a freshly minted assertion: the page must have a ready holder,
 * the assertion must name it, and it must not already be expired.
 */
export function principal_accept_assertion_json(holder_ready: boolean, holder_public_hex: string, envelope_holder: string | null | undefined, expires_at_ms: number | null | undefined, now: number): string;

/**
 * The exact bytes the workspace root signs for an assertion (`PrincipalAssertion` claims as
 * JSON text): one field per line, no trailing newline.
 */
export function principal_assertion_message_json(claims_json: string): string;

/**
 * Whether the held assertion is close enough to expiry to be re-minted first:
 * only an absent expiry is never stale (`expires !== undefined && now >= expires - skew`).
 */
export function principal_assertion_stale(expires_at_ms: number | null | undefined, now: number, skew_ms: number): boolean;

/**
 * The canonical JSON both ends of a holder proof hash, for a JSON value supplied as text
 * (the shell's `JSON.stringify` output, `"null"` for a value JSON.stringify cannot spell).
 * Object keys sort, arrays keep their order, no whitespace is written.
 */
export function principal_canonical_json(value_json: string): string;

/**
 * The per-request credential gate: what the holder/assertion state allows right now.
 * `holder_refused` and `none` are returned to the caller as its own typed states; a
 * `refused` answer carries the code and sentence, and `clear` says the expired assertion
 * must be dropped.
 */
export function principal_credential_gate_json(holder_kind: string, assertion_present: boolean, expires_at_ms: number | null | undefined, now: number): string;

/**
 * The exact bytes the holder key signs for a proof (`HolderProof` as JSON text).
 */
export function principal_holder_proof_message_json(proof_json: string): string;

/**
 * The moment the running process started as JSON (`null` when the journal has no entry).
 */
export function process_start_ms_json(device_json: string): string;

/**
 * The recovery line's decision as JSON text: `null` when no gap is proven, else
 * `{"kind":"restart"|"outage"|"journal","title_ms":N,"source":S,…}` with `away_ms` or `gap_ms`.
 *
 * `device_json` is `JSON.stringify` of the fleet row's recovery fields (`null` for no row):
 * `last_outage`, `last_frame_ms` and `host.{restarts,uptime_s}`. `console_started_at` is
 * `/health`'s uptime turned into the moment the console process began, absent when that read
 * failed; `now_ms` is the shell's clock, used only when the row carries no frame moment.
 */
export function recovery_story_json(device_json: string, console_started_at: number | null | undefined, now_ms: number): string;

/**
 * The one sentence both surfaces use for a link that came back.
 */
export function retry_sentence(attempts: number, reason: string): string;

/**
 * "0 B", "812 B", "4.2 KiB", "1.0 MiB" — binary units, the console's one size vocabulary.
 */
export function run_bytes(count: number): string;

/**
 * A history row's command line: the shell line as it was, or the argv array with each word
 * quoted only where it would otherwise split (`/[\s"']/`).
 */
export function run_command_line_json(row_json: string): string;

/**
 * The chip that colours the same phrase: 0 is success, any other exit is a failure, and a run
 * with no exit status is neither.
 */
export function run_exit_chip_json(run_json: string): string;

/**
 * The exit as one phrase: a timeout is named, a signal leaves no exit status.
 */
export function run_exit_sentence_json(run_json: string): string;

/**
 * Only an observed result, or the device saying the id does not exist, ends the search.
 */
export function run_is_terminal(state: string): boolean;

/**
 * The same limitations at full length, in one stable order: the state's own sentence first
 * (`unknown` alone adds the replay sentence), then dedupe, exit and worker. Observed
 * results carry no caveat.
 */
export function run_limit_detail_json(state: string): string;

/**
 * The limitation a state still carries, or "" once an observed result needs no caveat.
 */
export function run_limitation_json(state: string): string;

/**
 * The fragment Activity writes when it opens a run, from the seam's encoded spellings.
 */
export function run_link_hash_json(device_id: string, run_id: string, encoded_device?: string | null, encoded_run?: string | null): string;

/**
 * Read a run link; anything that is not exactly one device and one run is not a link, and
 * a malformed escape is a malformed link, not a crash on boot.
 */
export function run_parse_link_json(hash: string): string | undefined;

/**
 * A row's command, shortened for the table: whitespace runs collapse to one space, the line is
 * trimmed, and past 110 UTF-16 units it is cut at 109 with an ellipsis.
 */
export function run_short_command(line: string): string;

/**
 * "42 ms", "1.5 s", "2m 03s" — a duration, read at a glance next to a byte count.
 */
export function run_spell_duration(ms: number): string;

/**
 * The matching chip: only an observed exit may claim `chip-ok`.
 */
export function run_state_chip(state: string): string;

/**
 * Read one device answer into the closed vocabulary. Strict: a shape that cannot be fully
 * confirmed becomes `unknown`, never `succeeded`. `None` is JS `undefined` (not an object).
 */
export function run_state_of_json(value_json?: string | null): string;

/**
 * Fixed copy: no command, argument, path, secret, output body or invented exit code.
 */
export function run_state_sentence(state: string): string;

/**
 * The wrong-door refusal for a parsed scheme at a door, as JSON (`null` when it is the right one).
 */
export function service_door_refusal_json(scheme: string, door: string): string;

/**
 * The canonical spelling: lowercase scheme, `://`, the authority as given.
 */
export function service_format_uri(scheme: string, name: string): string;

/**
 * The name a value resolves as as JSON: the bare name, the parsed authority, or `null`.
 */
export function service_name_of_json(value: string): string;

/**
 * Parse one device argument as JSON: `null`, `{"scheme","name"}` or a refusal object.
 */
export function service_parse_uri_json(value: string): string;

/**
 * One refusal as a sentence; `error_json` is the refusal object and `door` the door it was at.
 */
export function service_uri_sentence(error_json: string, door: string): string;

/**
 * The actor a call's record proves (`actorOf`), from the line JSON and the token-name map JSON.
 */
export function session_activity_actor_json(line_json: string, names_json: string): string;

/**
 * The rail's rows for one device and session (`sessionActivity`), from lines JSON, running JSON,
 * the two ids, the token-name map JSON and the page's write-burst bound.
 */
export function session_activity_derive_json(lines_json: string, running_json: string, device_id: string, session: string, names_json: string, write_burst_ms: number): string;

/**
 * A holder in words a person reads (`holderLabel`), from the holder JSON and the name map JSON.
 */
export function session_activity_holder_label_json(holder_json: string, names_json: string): string;

/**
 * What a row says happened (`outcomeOf`), from the line JSON.
 */
export function session_activity_outcome_json(line_json: string): string;

/**
 * The session a row names (`sessionOf`), from the row JSON.
 */
export function session_activity_session_of_json(value_json: string): string;

/**
 * A finished row's tone (`toneOf`), from the line JSON.
 */
export function session_activity_tone_json(line_json: string): string;

/**
 * The identity two writes must share to be one typed line (`writeActorKey`).
 */
export function session_activity_write_actor_key_json(line_json: string): string;

/**
 * The additive request field: `{sinceRev}` once this client has a safe revision to name.
 */
export function session_list_args_json(cache_json: string): string;

/**
 * One list answer interpreted against a cache (or none), as `{cache, refetch}` JSON text.
 */
export function session_list_interpret_json(cache_json: string, answer_json: string): string;

/**
 * Merge one delta answer into a cache, as JSON text, or nothing when it cannot be paired.
 */
export function session_merge_delta_json(base_json: string, delta_json: string): string | undefined;

/**
 * Build the session document from the rows JSON text. Answers the `buildSessionSpine`
 * result with rows and groups referenced by index (see `spine_build`).
 */
export function session_spine_build_json(rows_json: string): string;

/**
 * The drift sentence, from the group JSON text (a JSON string, or `"null"`).
 */
export function session_spine_drift_json(group_json: string): string;

/**
 * The sentence under a group, from the group JSON text.
 */
export function session_spine_group_end_json(group_json: string): string;

/**
 * What one group's header says, from the group JSON text.
 */
export function session_spine_group_header_json(group_json: string): string;

/**
 * Whether the spine cannot place this row (`isUnknownRow`).
 */
export function session_spine_is_unknown_row_json(row_json: string): boolean;

/**
 * The receipt's two parts, from the group JSON text (`"null"` when no receipt retained).
 */
export function session_spine_receipt_parts_json(group_json: string): string;

/**
 * The first twelve UTF-16 code units of an id, with an ellipsis only when something was cut.
 *
 * JS `id.slice(0, 12)` counts UTF-16 units, not Unicode scalars. A device id is 64 hex characters,
 * so the distinction never matters in practice; it is still implemented exactly, because a mirror
 * that only matches on the easy input is a guess.
 */
export function short_id(id: string): string;

/**
 * The start/update line as JSON: `null`, or `{"text":S,"title_ms":N|null}`.
 *
 * `update_json` is `JSON.stringify` of the device's update section (`null` for none);
 * `context_json` carries `startedAtMs`, `shownVersion`, `versionElsewhere`, `nowMs` (the shell's
 * clock) and `updateShown`.
 */
export function started_story_json(update_json: string, context_json: string): string;

/**
 * The fragment for a surface: `#home`, `#activity[?from=&to=]`, `#device/<tab>[/<tool>]`.
 *
 * A one-shot request (`newSession`/`openBrowser`) is never written back: the destination is
 * the whole fragment, exactly as the old writer's branch order spelled it. `encoded_tool`
 * is the seam's `encodeURIComponent` spelling, present only when the surface names a tool
 * on the Tools tab; `range_query_text` is the auditTime range spelling, present only for an
 * Activity surface carrying a range.
 */
export function surface_hash_json(surface_json: string, encoded_tool?: string | null, range_query_text?: string | null): string;

/**
 * Read a surface fragment; anything that is not a destination, tab or tool is not a link.
 *
 * The grammar is the old regex's, spelled by hand: `#` then `[a-z]+`, then either the end or
 * `/` and a non-empty rest with no line terminator (JS `.` stops at one). The `#activity?…`
 * range form never reaches here — the seam reads it with the auditTime parser first.
 */
export function surface_parse_hash_json(hash: string, machine_selected: boolean, tabs_json: string): string | undefined;

/**
 * After a drain completes, kick again exactly when a flush was asked for during the flight
 * or more text arrived behind it.
 */
export function terminal_batcher_after_drain_json(pending: boolean, has_buffered: boolean): boolean;

/**
 * The kick ruling from the flags the pump already holds: a write on the wire means this one
 * is owed (`pending`); nothing buffered means nothing to do (`idle`); otherwise the buffered
 * text starts now and no further write is owed (`start`).
 */
export function terminal_batcher_kick_json(has_buffered: boolean, in_flight: boolean): string;

/**
 * Classify one parsed `/mcp` answer body (supplied as its JSON text; the shell passes
 * `"null"` for an empty body) at one HTTP status. Answers one of:
 * `result` (the text to return, or null), `device_error` (the machine's own refusal
 * sentence), `string_error` (a console stable code: recovery sentence + delivery),
 * `object_error` (JSON-RPC code + string message or null for the shell's
 * `JSON.stringify(error)` fallback + delivery), or `http_error` (`"{status} {statusText}"`).
 *
 * The shell has already `JSON.parse`d the same text successfully (a parse failure is the
 * non-JSON branch, decided by `terminal_not_json`); a text serde rejects here — a
 * lone-surrogate escape JS accepted — classifies as a null body rather than proceeding.
 */
export function terminal_classify_body_json(status: number, status_text: string, body_json: string): string;

/**
 * `ToolError`'s default delivery: the device's own refusal, or any 4xx answer, is
 * definitive; anything else may still be in flight.
 */
export function terminal_default_delivery(from_device: boolean, status: number): string;

/**
 * The start of the retained output when the sentence is the device's too-old refusal, else
 * null: the first leftmost match of the fixed refusal wording, its number read as JS read it.
 */
export function terminal_earliest_cursor_json(sentence: string): number | undefined;

/**
 * The session's end when the sentence is the device's past-the-end refusal, else null.
 */
export function terminal_end_cursor_json(sentence: string): number | undefined;

/**
 * The sentence for a non-JSON answer: a web page names who answered and the status (the
 * page is never quoted); one short line of text is the proxy's own sentence, kept;
 * anything else is bounded to the status.
 */
export function terminal_not_json(text: string, status: number): string;

/**
 * Which tabs a rename lands on: per-tab match flags for the key, applied by the seam to its
 * own tab objects so untouched tabs keep their identity.
 */
export function terminal_rename_decision_json(tabs_json: string, key: string): string;

/**
 * Cut `text` into slices of at most `size` UTF-16 units, moving a boundary back one unit
 * when it would halve a surrogate pair. A non-positive size hands the text back whole, as
 * before. Sizes are the write-slice budget (or tests' small integers): the old loop could
 * not progress on a fractional size below 1 with a pair straddling the cut, so here an empty
 * would-be slice advances one unit instead of hanging — unreachable under that contract.
 */
export function terminal_split_slices_json(text: string, size: number): string;

/**
 * The route the console serves, with the session encoded into its two path segments and the
 * replay offset floored and clamped at zero the way `Math.max`/`Math.floor` spelled it.
 */
export function terminal_stream_path_json(device_id: string, session_id: string, encoded_device: string | null | undefined, encoded_session: string | null | undefined, from: number): string;

/**
 * What a tab says: the operator's name when there is one, otherwise the kind and the
 * session's age as the seam spelled it, otherwise only the kind — a missing start is not a
 * licence to invent an age.
 */
export function terminal_tab_label_json(tab_json: string, age_spelling?: string | null): string;

/**
 * What the rename field means: trimmed, runs collapsed to one space, empty means no custom
 * title, at most 60 code points (never a sliced surrogate pair).
 */
export function terminal_title_from_input_json(value: string): string | undefined;

/**
 * The sentence `toolFailure` draws for one classified failure: a proved not-sent call and
 * an unknown-outcome call each get their prefix; a device refusal (or anything already
 * answered) keeps its own sentence. The `instanceof` gate stays in the shell.
 */
export function terminal_tool_failure(from_device: boolean, delivery: string, sentence: string): string;

/**
 * The transcript as one file: what was read, from where, and what the ring no longer has.
 * The export timestamp arrives already spelled by the seam's `Date`; the retained size is
 * handed over as the MiB figure the shell computed from its own constant.
 */
export function terminal_transcript_file_json(text: string, session: string, exported_iso: string, from: number, to: number, dropped: number, retained_mib: number): string;

/**
 * What a person typed in one `terminal.write`, or null when the write carried no keystroke:
 * the text left after removing every escape sequence, kept whole (a trailing Enter stays)
 * when anything in it is outside the C0/C1 control ranges. A space is a keystroke.
 */
export function terminal_typed_text_json(input: string): string | undefined;

/**
 * The record's Token fact: its named token, else the audience `caller` names, else a dash.
 */
export function token_fact_json(line_json: string, names_json: string, short_id: string): string;

/**
 * What to call one token in a cell, a filter or a record.
 */
export function token_label_json(id: string, names_json: string, short_id: string): string;

/**
 * The whole registry merge's primary order: each record once (the first copy a source carries
 * wins), newest first by `created_at_ms`, ties kept in first-seen order. The seam applies the
 * `localeCompare` tie-break on top with a stable re-sort (see the seam note above).
 */
export function token_merge_rows_json(sources_json: string): string;

/**
 * Which endpoint a token belongs to, as `device`, `fleet` or `unknown`.
 */
export function token_scope_json(entry_json: string): string;

/**
 * The Scope cell's words: the door, the reach, and the title that keeps each label honest.
 *
 * `short_names_json` is the caller's `shortId` spelling per device id (see the seam note
 * above); `current_device_id` is the sheet's own machine, when there is one.
 */
export function token_scope_label_json(entry_json: string, machines_json: string, current_device_id: string | null | undefined, short_names_json: string): string;

/**
 * The tools read's three states from its count and flags.
 */
export function tools_read_state_json(tool_count: number, loading: boolean, error_is_null: boolean): string;

/**
 * The Machine tab's update card rows (`updateRows`), from the device JSON, the shell's clock,
 * the release JSON and whether the release was read at all (`undefined` vs `null`).
 */
export function update_card_rows_json(device_json: string, now_ms: number, release_json: string, release_read: boolean): string;

/**
 * The channel the running process started from as JSON (`null` when neither fact names one).
 */
export function update_channel_json(device_json: string): string;

/**
 * `versionBelow` from two version JSON values (`null` for absent).
 */
export function versions_below_json(left_json: string, right_json: string): boolean;

/**
 * `versionEqual` from two version JSON values.
 */
export function versions_equal_json(left_json: string, right_json: string): boolean;

/**
 * `fleetNewestVersion` from the devices JSON (`null` when none reports a version).
 */
export function versions_fleet_newest_json(devices_json: string): string;

/**
 * `versionRelation` from two version JSON values (`null` or the relation word).
 */
export function versions_relation_json(left_json: string, right_json: string): string;

/**
 * `releaseTarget` from the devices JSON and the installer JSON.
 */
export function versions_release_target_json(devices_json: string, installer_json: string): string;

/**
 * The line shown while a scope change's window is being read; `machine` is null for the fleet.
 */
export function window_loading_sentence(machine?: string | null): string;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly activity_audit_failed: (a: number, b: number, c: number, d: number) => number;
    readonly activity_counts_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly activity_in_day_window: (a: number, b: number, c: number) => number;
    readonly activity_is_channel_boundary: (a: number, b: number) => number;
    readonly activity_is_client_call: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => number;
    readonly activity_is_console_read: (a: number, b: number, c: number, d: number, e: number, f: number) => number;
    readonly activity_is_poll: (a: number, b: number) => number;
    readonly activity_is_unattributed: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => number;
    readonly age: (a: number, b: number) => [number, number];
    readonly api_audit_day_guard_json: (a: number, b: number) => [number, number];
    readonly api_audit_export_error_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly api_audit_export_filename: (a: number, b: number) => [number, number];
    readonly api_call_decision_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly api_encode_component: (a: number, b: number) => [number, number];
    readonly api_query_json: (a: number, b: number) => [number, number];
    readonly audit_clock_input_json: (a: number, b: number) => [number, number];
    readonly audit_csv_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number];
    readonly audit_csv_name_json: (a: number, b: number) => [number, number];
    readonly audit_jsonl_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly audit_jsonl_name_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly audit_parse_range_query_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly audit_preset_range_json: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly audit_range_query_json: (a: number, b: number) => [number, number];
    readonly audit_range_sentence_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => [number, number];
    readonly audit_range_text_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly audit_source_sentence_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly audit_window_span_json: (a: number, b: number) => [number, number];
    readonly cap_activity_json: (a: number, b: number, c: number) => [number, number];
    readonly cap_sentence: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => [number, number];
    readonly capability_filter_tools_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly capability_groups_json: (a: number, b: number) => [number, number];
    readonly entry_identity_canonical_message: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number, k: number, l: number) => [number, number];
    readonly entry_identity_nonce_decision: (a: number, b: number) => [number, number];
    readonly entry_identity_normalize_host: (a: number, b: number) => [number, number];
    readonly entry_identity_parse_pin: (a: number, b: number) => [number, number];
    readonly entry_identity_pin_decision: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly entry_identity_pin_key: (a: number, b: number) => [number, number];
    readonly entry_identity_signature_decision: (a: number, b: number, c: number, d: number) => [number, number];
    readonly entry_identity_validate_document_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly epoch_aggregate_control_json: (a: number, b: number) => [number, number];
    readonly epoch_confirmed_text: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly epoch_control_pending_json: (a: number, b: number) => number;
    readonly epoch_duration_text: (a: number, b: number) => [number, number];
    readonly epoch_line: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly epoch_number: (a: number, b: number) => [number, number];
    readonly fleet_contribution_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly fleet_day_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly fleet_day_note_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly fleet_facts_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly fleet_plan_json: (a: number, b: number, c: number) => [number, number];
    readonly fleet_sentence_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly format_calls_line: (a: number, b: number, c: number, d: number) => [number, number];
    readonly format_clock_time: (a: number, b: number) => [number, number];
    readonly format_clock_time_seconds: (a: number, b: number, c: number) => [number, number];
    readonly format_compact_age: (a: number) => [number, number];
    readonly format_coverage_clause: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly format_duration_age: (a: number) => [number, number];
    readonly format_exact_moment: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number, k: number, l: number, m: number) => [number, number];
    readonly format_grouped: (a: number) => [number, number];
    readonly format_iso_date: (a: number, b: number, c: number) => [number, number];
    readonly format_last_heard_ms: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly format_presence_text: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number];
    readonly format_seen_ago: (a: number, b: number) => [number, number];
    readonly format_short_device_name: (a: number, b: number, c: number, d: number) => [number, number];
    readonly format_span_text: (a: number) => [number, number];
    readonly frame_parse_control_json: (a: number, b: number) => [number, number];
    readonly frame_parse_envelope_json: (a: number, b: number) => [number, number];
    readonly frame_parse_error_json: (a: number, b: number) => [number, number];
    readonly frame_parse_targets_json: (a: number, b: number) => [number, number];
    readonly hub_window_sentence: (a: number, b: number) => [number, number];
    readonly join_counts_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly join_kind: (a: number, b: number, c: number, d: number) => [number, number];
    readonly join_sentence_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly join_traces_json: (a: number, b: number, c: number) => [number, number];
    readonly live_activity_as_device_event_json: (a: number, b: number) => [number, number];
    readonly live_activity_as_line_json: (a: number, b: number) => [number, number];
    readonly live_activity_as_reset_json: (a: number, b: number) => [number, number];
    readonly live_activity_as_started_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly live_activity_call_sentence: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number];
    readonly live_activity_device_line_json: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly live_activity_dropped_count_json: (a: number, b: number) => [number, number];
    readonly live_activity_finished_id_json: (a: number, b: number) => [number, number];
    readonly live_activity_running_not_outlived: (a: number, b: number) => number;
    readonly machine_call_rows_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => [number, number];
    readonly machine_contribution_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly machine_counts_json: (a: number, b: number, c: number) => [number, number];
    readonly machine_merge_rows_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly machine_record_sentence_json: (a: number, b: number) => [number, number];
    readonly machine_row_lines_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number];
    readonly machine_sentence_json: (a: number, b: number) => [number, number];
    readonly match_clause_json: (a: number, b: number) => [number, number];
    readonly merge_activity_report_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly merge_activity_window_json: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly merge_fleet_rows_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly ops_clock_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly ops_empty_key_json: (a: number, b: number) => [number, number];
    readonly ops_group_events_json: (a: number, b: number) => [number, number];
    readonly ops_lease_text_json: (a: number) => [number, number];
    readonly ops_merge_events_json: (a: number, b: number) => [number, number];
    readonly ops_row_height_json: (a: number, b: number) => number;
    readonly ops_short_id_json: (a: number, b: number) => [number, number];
    readonly ops_virtual_window_heights_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number];
    readonly ops_virtual_window_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly ops_zone_json: (a: number) => [number, number];
    readonly principal_accept_assertion_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number];
    readonly principal_assertion_message_json: (a: number, b: number) => [number, number];
    readonly principal_assertion_stale: (a: number, b: number, c: number, d: number) => number;
    readonly principal_canonical_json: (a: number, b: number) => [number, number];
    readonly principal_credential_gate_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly principal_holder_proof_message_json: (a: number, b: number) => [number, number];
    readonly process_start_ms_json: (a: number, b: number) => [number, number];
    readonly recovery_story_json: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly retry_sentence: (a: number, b: number, c: number) => [number, number];
    readonly run_bytes: (a: number) => [number, number];
    readonly run_command_line_json: (a: number, b: number) => [number, number];
    readonly run_exit_chip_json: (a: number, b: number) => [number, number];
    readonly run_exit_sentence_json: (a: number, b: number) => [number, number];
    readonly run_is_terminal: (a: number, b: number) => number;
    readonly run_limit_detail_json: (a: number, b: number) => [number, number];
    readonly run_limitation_json: (a: number, b: number) => [number, number];
    readonly run_link_hash_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number];
    readonly run_parse_link_json: (a: number, b: number) => [number, number];
    readonly run_short_command: (a: number, b: number) => [number, number];
    readonly run_spell_duration: (a: number) => [number, number];
    readonly run_state_chip: (a: number, b: number) => [number, number];
    readonly run_state_of_json: (a: number, b: number) => [number, number];
    readonly run_state_sentence: (a: number, b: number) => [number, number];
    readonly service_door_refusal_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly service_format_uri: (a: number, b: number, c: number, d: number) => [number, number];
    readonly service_name_of_json: (a: number, b: number) => [number, number];
    readonly service_parse_uri_json: (a: number, b: number) => [number, number];
    readonly service_uri_sentence: (a: number, b: number, c: number, d: number) => [number, number];
    readonly session_activity_actor_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly session_activity_derive_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number, k: number) => [number, number];
    readonly session_activity_holder_label_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly session_activity_outcome_json: (a: number, b: number) => [number, number];
    readonly session_activity_session_of_json: (a: number, b: number) => [number, number];
    readonly session_activity_tone_json: (a: number, b: number) => [number, number];
    readonly session_activity_write_actor_key_json: (a: number, b: number) => [number, number];
    readonly session_list_args_json: (a: number, b: number) => [number, number];
    readonly session_list_interpret_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly session_merge_delta_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly session_spine_build_json: (a: number, b: number) => [number, number];
    readonly session_spine_drift_json: (a: number, b: number) => [number, number];
    readonly session_spine_group_end_json: (a: number, b: number) => [number, number];
    readonly session_spine_group_header_json: (a: number, b: number) => [number, number];
    readonly session_spine_is_unknown_row_json: (a: number, b: number) => number;
    readonly session_spine_receipt_parts_json: (a: number, b: number) => [number, number];
    readonly short_id: (a: number, b: number) => [number, number];
    readonly started_story_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly surface_hash_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly surface_parse_hash_json: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly terminal_batcher_after_drain_json: (a: number, b: number) => number;
    readonly terminal_batcher_kick_json: (a: number, b: number) => [number, number];
    readonly terminal_classify_body_json: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly terminal_default_delivery: (a: number, b: number) => [number, number];
    readonly terminal_earliest_cursor_json: (a: number, b: number) => [number, number];
    readonly terminal_end_cursor_json: (a: number, b: number) => [number, number];
    readonly terminal_not_json: (a: number, b: number, c: number) => [number, number];
    readonly terminal_rename_decision_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly terminal_split_slices_json: (a: number, b: number, c: number) => [number, number];
    readonly terminal_stream_path_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number) => [number, number];
    readonly terminal_tab_label_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly terminal_title_from_input_json: (a: number, b: number) => [number, number];
    readonly terminal_tool_failure: (a: number, b: number, c: number, d: number, e: number) => [number, number];
    readonly terminal_transcript_file_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number) => [number, number];
    readonly terminal_typed_text_json: (a: number, b: number) => [number, number];
    readonly token_fact_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly token_label_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly token_merge_rows_json: (a: number, b: number) => [number, number];
    readonly token_scope_json: (a: number, b: number) => [number, number];
    readonly token_scope_label_json: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number];
    readonly tools_read_state_json: (a: number, b: number, c: number) => [number, number];
    readonly update_card_rows_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly update_channel_json: (a: number, b: number) => [number, number];
    readonly versions_below_json: (a: number, b: number, c: number, d: number) => number;
    readonly versions_equal_json: (a: number, b: number, c: number, d: number) => number;
    readonly versions_fleet_newest_json: (a: number, b: number) => [number, number];
    readonly versions_relation_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly versions_release_target_json: (a: number, b: number, c: number, d: number) => [number, number];
    readonly window_loading_sentence: (a: number, b: number) => [number, number];
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
