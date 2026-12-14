/* @ts-self-types="./console_logic.d.ts" */

/**
 * Whether an exchange failed. `ok_false` is the shell's strict `line.ok === false`.
 * @param {number} status
 * @param {boolean} ok_false
 * @param {string | null} [detail]
 * @returns {boolean}
 */
export function activity_audit_failed(status, ok_false, detail) {
    var ptr0 = isLikeNone(detail) ? 0 : passStringToWasm0(detail, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len0 = WASM_VECTOR_LEN;
    const ret = wasm.activity_audit_failed(status, ok_false, ptr0, len0);
    return ret !== 0;
}

/**
 * A day's window counted into the four buckets, as JSON (the shape of `ActivityCounts`).
 *
 * `lines_json` is `JSON.stringify` of the audit lines and `[start_ms, end_ms)` is the day window
 * (`/audit/day`'s midnight to the read's moment). Text that is not an array counts as no lines:
 * the page has nothing to count, never a guessed bucket.
 * @param {string} lines_json
 * @param {number} start_ms
 * @param {number} end_ms
 * @returns {string}
 */
export function activity_counts_json(lines_json, start_ms, end_ms) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.activity_counts_json(ptr0, len0, start_ms, end_ms);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Whether a moment is inside the half-open day window `[from_ms, to_ms)`.
 *
 * The failure filters and the day's count both narrow to "today"; this is that one narrowing, so
 * the door's number and the rows it opens on cannot disagree at the boundary.
 * @param {number} ts_ms
 * @param {number} from_ms
 * @param {number} to_ms
 * @returns {boolean}
 */
export function activity_in_day_window(ts_ms, from_ms, to_ms) {
    const ret = wasm.activity_in_day_window(ts_ms, from_ms, to_ms);
    return ret !== 0;
}

/**
 * Whether a tool name is one of the console's channel boundaries (`device.left` / `device.joined`).
 * @param {string | null} [tool]
 * @returns {boolean}
 */
export function activity_is_channel_boundary(tool) {
    var ptr0 = isLikeNone(tool) ? 0 : passStringToWasm0(tool, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len0 = WASM_VECTOR_LEN;
    const ret = wasm.activity_is_channel_boundary(ptr0, len0);
    return ret !== 0;
}

/**
 * Whether a line is a client's call. `token_present` is the shell's `line.token_id != null`.
 * @param {string | null | undefined} caller
 * @param {boolean} token_present
 * @param {string | null} [tool]
 * @param {string | null} [kind]
 * @param {string | null} [door]
 * @returns {boolean}
 */
export function activity_is_client_call(caller, token_present, tool, kind, door) {
    var ptr0 = isLikeNone(caller) ? 0 : passStringToWasm0(caller, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len0 = WASM_VECTOR_LEN;
    var ptr1 = isLikeNone(tool) ? 0 : passStringToWasm0(tool, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len1 = WASM_VECTOR_LEN;
    var ptr2 = isLikeNone(kind) ? 0 : passStringToWasm0(kind, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len2 = WASM_VECTOR_LEN;
    var ptr3 = isLikeNone(door) ? 0 : passStringToWasm0(door, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len3 = WASM_VECTOR_LEN;
    const ret = wasm.activity_is_client_call(ptr0, len0, token_present, ptr1, len1, ptr2, len2, ptr3, len3);
    return ret !== 0;
}

/**
 * Whether a line is the console's own read of a machine.
 * @param {string | null} [caller]
 * @param {string | null} [kind]
 * @param {string | null} [tool]
 * @returns {boolean}
 */
export function activity_is_console_read(caller, kind, tool) {
    var ptr0 = isLikeNone(caller) ? 0 : passStringToWasm0(caller, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len0 = WASM_VECTOR_LEN;
    var ptr1 = isLikeNone(kind) ? 0 : passStringToWasm0(kind, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len1 = WASM_VECTOR_LEN;
    var ptr2 = isLikeNone(tool) ? 0 : passStringToWasm0(tool, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len2 = WASM_VECTOR_LEN;
    const ret = wasm.activity_is_console_read(ptr0, len0, ptr1, len1, ptr2, len2);
    return ret !== 0;
}

/**
 * Whether a line's kind is the console's failed poll.
 * @param {string | null} [kind]
 * @returns {boolean}
 */
export function activity_is_poll(kind) {
    var ptr0 = isLikeNone(kind) ? 0 : passStringToWasm0(kind, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len0 = WASM_VECTOR_LEN;
    const ret = wasm.activity_is_poll(ptr0, len0);
    return ret !== 0;
}

/**
 * Whether a line belongs to neither the AI nor the console, and is not a poll.
 * @param {string | null | undefined} caller
 * @param {boolean} token_present
 * @param {string | null} [tool]
 * @param {string | null} [kind]
 * @param {string | null} [door]
 * @returns {boolean}
 */
export function activity_is_unattributed(caller, token_present, tool, kind, door) {
    var ptr0 = isLikeNone(caller) ? 0 : passStringToWasm0(caller, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len0 = WASM_VECTOR_LEN;
    var ptr1 = isLikeNone(tool) ? 0 : passStringToWasm0(tool, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len1 = WASM_VECTOR_LEN;
    var ptr2 = isLikeNone(kind) ? 0 : passStringToWasm0(kind, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len2 = WASM_VECTOR_LEN;
    var ptr3 = isLikeNone(door) ? 0 : passStringToWasm0(door, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    var len3 = WASM_VECTOR_LEN;
    const ret = wasm.activity_is_unattributed(ptr0, len0, token_present, ptr1, len1, ptr2, len2, ptr3, len3);
    return ret !== 0;
}

/**
 * How long ago a device was last seen, in the fleet's one vocabulary.
 *
 * `ms` is NaN for "never" (the page maps its null to NaN at the seam), because a wasm-bindgen
 * `Option<f64>` would answer `None` for a legitimate 0 as well.
 * @param {number} ms
 * @param {number} now_ms
 * @returns {string}
 */
export function age(ms, now_ms) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.age(ms, now_ms);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * `/audit/day`'s guard: a 200 whose body carries no `client_calls` number is not an answer.
 * @param {string} day_json
 * @returns {string}
 */
export function api_audit_day_guard_json(day_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(day_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.api_audit_day_guard_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * `/audit/export`'s error split: the console's code and additive sentence when the refusal body is
 * JSON, the status text alone when it is not. A JSON `null` body is the catch branch too, because
 * the TS read `failure.error` on null and threw inside its own try.
 * @param {string} status_text
 * @param {string} body
 * @returns {string}
 */
export function api_audit_export_error_json(status_text, body) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(status_text, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(body, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.api_audit_export_error_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * `/audit/export`'s filename: the first `filename="…"` with a non-empty value, else the default.
 * @param {string} disposition
 * @returns {string}
 */
export function api_audit_export_filename(disposition) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(disposition, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.api_audit_export_filename(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Classify one `call` answer: `ok` (the shell parses the body for `T`), `no_answer` (the body was
 * not JSON; the shell raises `NoAnswer` with this sentence), or `http_error` (the shell raises
 * `HttpError` with this status, code and additive message).
 * @param {number} status
 * @param {boolean} ok
 * @param {string} status_text
 * @param {string} text
 * @returns {string}
 */
export function api_call_decision_json(status, ok, status_text, text) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(status_text, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(text, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.api_call_decision_json(status, ok, ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * JS `encodeURIComponent`: everything except `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is the UTF-8 byte
 * percent-encoded with uppercase hex.
 * @param {string} value
 * @returns {string}
 */
export function api_encode_component(value) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(value, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.api_encode_component(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * One route's query string: `""` when nothing is left, else `?key=value&…`. Entries are
 * `[key, value]` pairs: a `null` value is an omitted optional argument, a string is
 * `encodeURIComponent`d, a number is `Math.trunc`ed and spelled as JS `String(number)` (the
 * range bounds), and an array of strings is each encoded and joined with a literal comma (the
 * traces). Keys are the literal route names. A caller that wants a number untruncated
 * (`limit`, `before`) spells it first and passes the string.
 * @param {string} entries_json
 * @returns {string}
 */
export function api_query_json(entries_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(entries_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.api_query_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * A moment as a `datetime-local` value, from its local fields: local, to the minute.
 * @param {string} fields_json
 * @returns {string}
 */
export function audit_clock_input_json(fields_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(fields_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.audit_clock_input_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The audit table as CSV: the header row, one quoted row per line in the order given, CRLF
 * between rows and a trailing CRLF — so a field holding a comma, a quote or a newline cannot
 * shift the columns. The timestamp, device-name and token-name columns are the seam's
 * per-line spellings; the id columns sit beside the names so a spreadsheet can join.
 * @param {string} lines_json
 * @param {string} timestamps_json
 * @param {string} device_names_json
 * @param {string} token_names_json
 * @returns {string}
 */
export function audit_csv_json(lines_json, timestamps_json, device_names_json, token_names_json) {
    let deferred5_0;
    let deferred5_1;
    try {
        const ptr0 = passStringToWasm0(lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(timestamps_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(device_names_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ptr3 = passStringToWasm0(token_names_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len3 = WASM_VECTOR_LEN;
        const ret = wasm.audit_csv_json(ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3);
        deferred5_0 = ret[0];
        deferred5_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred5_0, deferred5_1, 1);
    }
}

/**
 * A stable, human-readable filename: the operator can tell two exports apart in a downloads
 * folder. The year is never padded; every other field is two digits.
 * @param {string} components_json
 * @returns {string}
 */
export function audit_csv_name_json(components_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(components_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.audit_csv_name_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * One audit line per line, oldest first, with no header row: the seam's per-line JSON texts
 * in stable `ts_ms` order (equal moments keep the given order), joined by newlines with a
 * trailing newline; an empty window is an empty file. A text the seam could not spell is an
 * empty line, as `Array.join` spelled `undefined`.
 * @param {string} lines_json
 * @param {string} texts_json
 * @returns {string}
 */
export function audit_jsonl_json(lines_json, texts_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(texts_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.audit_jsonl_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The window's filename, named by the moments it actually spans: the earliest line's moment
 * to one millisecond past the latest (a line exactly at `to` is outside the range the file
 * proves). The seam supplies each line's UTC components for its own moment and for the
 * moment one millisecond later; this decides which lines those are. An empty window names
 * the empty file, and a line with no numeric moment contaminates both ends to NaN, as
 * `Math.min`/`Math.max` did.
 * @param {string} lines_json
 * @param {string} from_components_json
 * @param {string} to_components_json
 * @returns {string}
 */
export function audit_jsonl_name_json(lines_json, from_components_json, to_components_json) {
    let deferred4_0;
    let deferred4_1;
    try {
        const ptr0 = passStringToWasm0(lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(from_components_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(to_components_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ret = wasm.audit_jsonl_name_json(ptr0, len0, ptr1, len1, ptr2, len2);
        deferred4_0 = ret[0];
        deferred4_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred4_0, deferred4_1, 1);
    }
}

/**
 * Read `from`/`to` as a range, or `null` when they are not one: decimal milliseconds, safe
 * integers, with the start before the end. The shell extracts the two params; this decides.
 * @param {string} from_json
 * @param {string} to_json
 * @returns {string}
 */
export function audit_parse_range_query_json(from_json, to_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(from_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(to_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.audit_parse_range_query_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The range a preset names at `now`, or `null` for a preset the Time control does not offer.
 * The two local day starts are the shell's (`Date`'s local calendar is the platform's); which
 * window each preset draws from them and from `now` is decided here: `hour` and `week` are
 * rolling instants, `today` and `yesterday` are the calendar days the shell bounded.
 * @param {string} preset
 * @param {number} now
 * @param {number} today_start
 * @param {number} yesterday_start
 * @returns {string}
 */
export function audit_preset_range_json(preset, now, today_start, yesterday_start) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(preset, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.audit_preset_range_json(ptr0, len0, now, today_start, yesterday_start);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The query part of an Activity range fragment: exact milliseconds, truncated.
 * @param {number} from
 * @param {number} to
 * @returns {string}
 */
export function audit_range_query_json(from, to) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.audit_range_query_json(from, to);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The range sentence, from the two ends' fields, the count, the facts and the filter's counts.
 * @param {string} from_json
 * @param {string} to_json
 * @param {number} count
 * @param {string} facts_json
 * @param {string} match_json
 * @returns {string}
 */
export function audit_range_sentence_json(from_json, to_json, count, facts_json, match_json) {
    let deferred5_0;
    let deferred5_1;
    try {
        const ptr0 = passStringToWasm0(from_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(to_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(facts_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ptr3 = passStringToWasm0(match_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len3 = WASM_VECTOR_LEN;
        const ret = wasm.audit_range_sentence_json(ptr0, len0, ptr1, len1, count, ptr2, len2, ptr3, len3);
        deferred5_0 = ret[0];
        deferred5_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred5_0, deferred5_1, 1);
    }
}

/**
 * The range in the sentence's words, from the two ends' local fields.
 * @param {string} from_json
 * @param {string} to_json
 * @returns {string}
 */
export function audit_range_text_json(from_json, to_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(from_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(to_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.audit_range_text_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The one line that says which file the window is read from, how far back it goes, and which
 * span this page's window covers — or nothing when there is no file to read. A fact that
 * could not be read is left out rather than replaced by a zero or an invented moment. The
 * seam spells every finite moment the record carries into `moments_json` (see the seam
 * note above); a moment it could not spell states no clause, never a guessed time.
 * @param {string} source_json
 * @param {string} window_json
 * @param {string} moments_json
 * @returns {string | undefined}
 */
export function audit_source_sentence_json(source_json, window_json, moments_json) {
    const ptr0 = passStringToWasm0(source_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ptr1 = passStringToWasm0(window_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len1 = WASM_VECTOR_LEN;
    const ptr2 = passStringToWasm0(moments_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len2 = WASM_VECTOR_LEN;
    const ret = wasm.audit_source_sentence_json(ptr0, len0, ptr1, len1, ptr2, len2);
    let v4;
    if (ret[0] !== 0) {
        v4 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v4;
}

/**
 * The drawn window's own span: the oldest and newest finite line moments, or nothing when
 * no line carries one. A line without a finite moment is not evidence for either end.
 * @param {string} lines_json
 * @returns {string | undefined}
 */
export function audit_window_span_json(lines_json) {
    const ptr0 = passStringToWasm0(lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.audit_window_span_json(ptr0, len0);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * The newest `limit` lines as JSON: `{"lines":[…],"capped":bool}`.
 * @param {string} lines_json
 * @param {number} limit
 * @returns {string}
 */
export function cap_activity_json(lines_json, limit) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.cap_activity_json(ptr0, len0, limit);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The cap sentence: the window, the rows withheld from it, and the filter's count.
 *
 * `machine` names the window's machine when it is one machine's; `fact` is `"capped"` or
 * `"at-limit"`; `counts_json` and `match_json` are the page's objects or `null`.
 * @param {number} limit
 * @param {string | null | undefined} machine
 * @param {string} fact
 * @param {string} counts_json
 * @param {string} match_json
 * @returns {string}
 */
export function cap_sentence(limit, machine, fact, counts_json, match_json) {
    let deferred5_0;
    let deferred5_1;
    try {
        var ptr0 = isLikeNone(machine) ? 0 : passStringToWasm0(machine, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(fact, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(counts_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ptr3 = passStringToWasm0(match_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len3 = WASM_VECTOR_LEN;
        const ret = wasm.cap_sentence(limit, ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3);
        deferred5_0 = ret[0];
        deferred5_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred5_0, deferred5_1, 1);
    }
}

/**
 * The tools whose name, description or capability contains the query, case-insensitively.
 *
 * `query.trim().toLowerCase()` and the per-tool `toLowerCase` are Unicode's default case
 * mapping; Rust and V8 each implement it for the Unicode version they ship, so a character
 * whose mapping changed between versions is the one boundary this mirror cannot close.
 * @param {string} tools_json
 * @param {string} query
 * @returns {string}
 */
export function capability_filter_tools_json(tools_json, query) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(tools_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(query, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.capability_filter_tools_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The groups of an already-sorted tool list, in first-seen order, with each group's metadata,
 * its members in the given order and its destructive count.
 * @param {string} sorted_tools_json
 * @returns {string}
 */
export function capability_groups_json(sorted_tools_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(sorted_tools_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.capability_groups_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The canonical signed message for explicit fields; `issued_at_ms` is the JS-formatted number.
 * @param {string} device_id
 * @param {string} mode
 * @param {string | null | undefined} spki_sha256
 * @param {string} host
 * @param {string} nonce
 * @param {string} issued_at_ms
 * @returns {string}
 */
export function entry_identity_canonical_message(device_id, mode, spki_sha256, host, nonce, issued_at_ms) {
    let deferred7_0;
    let deferred7_1;
    try {
        const ptr0 = passStringToWasm0(device_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(mode, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        var ptr2 = isLikeNone(spki_sha256) ? 0 : passStringToWasm0(spki_sha256, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len2 = WASM_VECTOR_LEN;
        const ptr3 = passStringToWasm0(host, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len3 = WASM_VECTOR_LEN;
        const ptr4 = passStringToWasm0(nonce, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len4 = WASM_VECTOR_LEN;
        const ptr5 = passStringToWasm0(issued_at_ms, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len5 = WASM_VECTOR_LEN;
        const ret = wasm.entry_identity_canonical_message(ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3, ptr4, len4, ptr5, len5);
        deferred7_0 = ret[0];
        deferred7_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred7_0, deferred7_1, 1);
    }
}

/**
 * The request-nonce gate. Answers `{"ok":true,"blocked":null}` or a blocked verdict.
 * @param {string} nonce
 * @returns {string}
 */
export function entry_identity_nonce_decision(nonce) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(nonce, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.entry_identity_nonce_decision(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Normalize a presented host: port stripped, brackets off, lowercase (JS trim semantics).
 * @param {string} value
 * @returns {string}
 */
export function entry_identity_normalize_host(value) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(value, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.entry_identity_normalize_host(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Parse a stored pin as JSON text; `"null"` when the raw value is absent or malformed.
 * @param {string | null} [raw]
 * @returns {string}
 */
export function entry_identity_parse_pin(raw) {
    let deferred2_0;
    let deferred2_1;
    try {
        var ptr0 = isLikeNone(raw) ? 0 : passStringToWasm0(raw, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.entry_identity_parse_pin(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The TOFU pin decision for one stored raw value. Answers
 * `{"kind":"store"|"ok"|"blocked","blocked":null|{…}}`.
 * @param {string | null | undefined} stored_raw
 * @param {string} device_id
 * @param {string | null} [spki_sha256]
 * @returns {string}
 */
export function entry_identity_pin_decision(stored_raw, device_id, spki_sha256) {
    let deferred4_0;
    let deferred4_1;
    try {
        var ptr0 = isLikeNone(stored_raw) ? 0 : passStringToWasm0(stored_raw, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(device_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        var ptr2 = isLikeNone(spki_sha256) ? 0 : passStringToWasm0(spki_sha256, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len2 = WASM_VECTOR_LEN;
        const ret = wasm.entry_identity_pin_decision(ptr0, len0, ptr1, len1, ptr2, len2);
        deferred4_0 = ret[0];
        deferred4_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred4_0, deferred4_1, 1);
    }
}

/**
 * The storage key a pin lives under, scoped to exactly one origin.
 * @param {string} origin
 * @returns {string}
 */
export function entry_identity_pin_key(origin) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(origin, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.entry_identity_pin_key(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The signature-outcome gate for one presented device id. Answers
 * `{"blocked":null,"signatureVerified":bool}` or `{"blocked":{…},"signatureVerified":false}`.
 * @param {string} outcome
 * @param {string} device_id
 * @returns {string}
 */
export function entry_identity_signature_decision(outcome, device_id) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(outcome, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(device_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.entry_identity_signature_decision(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * Validate the identity document JSON text against the expected nonce and (already
 * normalized) host. Answers `{"ok":true,"document":…,"pin":…,"canonicalMessage":…}` or
 * `{"ok":false,"blocked":{…}}`.
 * @param {string} raw_json
 * @param {string} expected_nonce
 * @param {string} expected_host
 * @returns {string}
 */
export function entry_identity_validate_document_json(raw_json, expected_nonce, expected_host) {
    let deferred4_0;
    let deferred4_1;
    try {
        const ptr0 = passStringToWasm0(raw_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(expected_nonce, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(expected_host, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ret = wasm.entry_identity_validate_document_json(ptr0, len0, ptr1, len1, ptr2, len2);
        deferred4_0 = ret[0];
        deferred4_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred4_0, deferred4_1, 1);
    }
}

/**
 * The aggregate control counts as one sentence each; zero and absent draw nothing, and a stuck
 * count wins over a pending one because stuck is a subset of it.
 * @param {string | null} [counts_json]
 * @returns {string}
 */
export function epoch_aggregate_control_json(counts_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        var ptr0 = isLikeNone(counts_json) ? 0 : passStringToWasm0(counts_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.epoch_aggregate_control_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * How long ago an epoch was confirmed, bounded by the credential's life when one is given.
 * @param {number | null | undefined} at_ms
 * @param {number} now_ms
 * @param {number | null} [bound_ms]
 * @returns {string | undefined}
 */
export function epoch_confirmed_text(at_ms, now_ms, bound_ms) {
    const ret = wasm.epoch_confirmed_text(!isLikeNone(at_ms), isLikeNone(at_ms) ? 0 : at_ms, now_ms, !isLikeNone(bound_ms), isLikeNone(bound_ms) ? 0 : bound_ms);
    let v1;
    if (ret[0] !== 0) {
        v1 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v1;
}

/**
 * Whether the console still owes this machine an epoch fact: only `true` is owed.
 * @param {string} view_json
 * @returns {boolean}
 */
export function epoch_control_pending_json(view_json) {
    const ptr0 = passStringToWasm0(view_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.epoch_control_pending_json(ptr0, len0);
    return ret !== 0;
}

/**
 * A positive duration in the page's one age spelling, or null (zero and negative draw nothing).
 * @param {number | null} [ms]
 * @returns {string | undefined}
 */
export function epoch_duration_text(ms) {
    const ret = wasm.epoch_duration_text(!isLikeNone(ms), isLikeNone(ms) ? 0 : ms);
    let v1;
    if (ret[0] !== 0) {
        v1 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v1;
}

/**
 * `#12 · confirmed 8s ago`, `#12`, or null when the machine never reported an epoch.
 * @param {string} view_json
 * @param {number} now_ms
 * @param {number | null} [bound_ms]
 * @returns {string | undefined}
 */
export function epoch_line(view_json, now_ms, bound_ms) {
    const ptr0 = passStringToWasm0(view_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.epoch_line(ptr0, len0, now_ms, !isLikeNone(bound_ms), isLikeNone(bound_ms) ? 0 : bound_ms);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * A whole, non-negative epoch, or null.
 * @param {number | null} [epoch]
 * @returns {number | undefined}
 */
export function epoch_number(epoch) {
    const ret = wasm.epoch_number(!isLikeNone(epoch), isLikeNone(epoch) ? 0 : epoch);
    return ret[0] === 0 ? undefined : ret[1];
}

/**
 * The fleet machine rows the console's window does not already hold, as a JSON array.
 * @param {string} console_json
 * @param {string} rows_json
 * @returns {string}
 */
export function fleet_contribution_json(console_json, rows_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(console_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(rows_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.fleet_contribution_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The fleet's day as JSON, or `null` when no machine answered.
 * @param {string} reads_json
 * @param {string} plan_json
 * @returns {string}
 */
export function fleet_day_json(reads_json, plan_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(reads_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(plan_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.fleet_day_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The day's missing-machines note as a JSON string, or `null` when there is nothing to say.
 * @param {string} reads_json
 * @param {string} plan_json
 * @returns {string}
 */
export function fleet_day_note_json(reads_json, plan_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(reads_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(plan_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.fleet_day_note_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The fleet's counts: total machines, online among them, offline as the remainder, and the
 * distinct problem device ids.
 * @param {string} devices_json
 * @param {string} problem_ids_json
 * @returns {string}
 */
export function fleet_facts_json(devices_json, problem_ids_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(devices_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(problem_ids_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.fleet_facts_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The fleet plan as JSON (`asked`/`beyond`/`offline` device arrays), at most `cap` asked.
 * @param {string} devices_json
 * @param {number} cap
 * @returns {string}
 */
export function fleet_plan_json(devices_json, cap) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(devices_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.fleet_plan_json(ptr0, len0, cap);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The footer's fleet sentence as a JSON string, or `null` when there is nothing to say.
 * @param {string} reads_json
 * @param {string} plan_json
 * @param {number} contributed
 * @param {number} cap
 * @returns {string}
 */
export function fleet_sentence_json(reads_json, plan_json, contributed, cap) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(reads_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(plan_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.fleet_sentence_json(ptr0, len0, ptr1, len1, contributed, cap);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The fleet's day sentence for a present day record, coverage clause already spelled.
 * @param {number} client_calls
 * @param {number} failed
 * @param {string} coverage
 * @returns {string}
 */
export function format_calls_line(client_calls, failed, coverage) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(coverage, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.format_calls_line(client_calls, failed, ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * `HH:MM` from local components (`Date#getHours`/`getMinutes` at the seam).
 * @param {number} hours
 * @param {number} minutes
 * @returns {string}
 */
export function format_clock_time(hours, minutes) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_clock_time(hours, minutes);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * `HH:MM:SS` from local components.
 * @param {number} hours
 * @param {number} minutes
 * @param {number} seconds
 * @returns {string}
 */
export function format_clock_time_seconds(hours, minutes, seconds) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_clock_time_seconds(hours, minutes, seconds);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * `compactAge`: one unit, no remainder.
 * @param {number} ms
 * @returns {string}
 */
export function format_compact_age(ms) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_compact_age(ms);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The coverage clause for one day; `since_clock` is the spelled `HH:MM` when the read
 * starts after the day's beginning, absent otherwise.
 * @param {string | null | undefined} since_clock
 * @param {boolean} bounded
 * @param {number | null} [scan_limit]
 * @returns {string}
 */
export function format_coverage_clause(since_clock, bounded, scan_limit) {
    let deferred2_0;
    let deferred2_1;
    try {
        var ptr0 = isLikeNone(since_clock) ? 0 : passStringToWasm0(since_clock, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.format_coverage_clause(ptr0, len0, bounded, !isLikeNone(scan_limit), isLikeNone(scan_limit) ? 0 : scan_limit);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * `age.ts`'s `age`: "42s", "3m 05s", "2h 10m", "3d 4h".
 * @param {number} ms
 * @returns {string}
 */
export function format_duration_age(ms) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_duration_age(ms);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The exact moment behind an ISO date, from local and UTC components (the seam supplies
 * both from one `Date` and throws its `RangeError` for an invalid time before calling).
 * @param {number} year
 * @param {number} month
 * @param {number} day
 * @param {number} hours
 * @param {number} minutes
 * @param {number} seconds
 * @param {number} utc_year
 * @param {number} utc_month
 * @param {number} utc_day
 * @param {number} utc_hours
 * @param {number} utc_minutes
 * @param {number} utc_seconds
 * @param {number} utc_milliseconds
 * @returns {string}
 */
export function format_exact_moment(year, month, day, hours, minutes, seconds, utc_year, utc_month, utc_day, utc_hours, utc_minutes, utc_seconds, utc_milliseconds) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_exact_moment(year, month, day, hours, minutes, seconds, utc_year, utc_month, utc_day, utc_hours, utc_minutes, utc_seconds, utc_milliseconds);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * `1,000`: the comma grouping, without the host's locale deciding it.
 * @param {number} count
 * @returns {string}
 */
export function format_grouped(count) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_grouped(count);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * `YYYY-MM-DD` from local components; `month` is JS's zero-based `getMonth()`.
 * @param {number} year
 * @param {number} month
 * @param {number} day
 * @returns {string}
 */
export function format_iso_date(year, month, day) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_iso_date(year, month, day);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The moment the console last heard a device, newest evidence first; `None` (the seam's
 * `undefined`) when there is none.
 * @param {number | null} [last_frame_ms]
 * @param {number | null} [last_left_ms]
 * @param {number | null} [last_seen_ms]
 * @returns {number | undefined}
 */
export function format_last_heard_ms(last_frame_ms, last_left_ms, last_seen_ms) {
    const ret = wasm.format_last_heard_ms(!isLikeNone(last_frame_ms), isLikeNone(last_frame_ms) ? 0 : last_frame_ms, !isLikeNone(last_left_ms), isLikeNone(last_left_ms) ? 0 : last_left_ms, !isLikeNone(last_seen_ms), isLikeNone(last_seen_ms) ? 0 : last_seen_ms);
    return ret[0] === 0 ? undefined : ret[1];
}

/**
 * The one reachability phrase a machine's row and Home's attention line both state.
 * @param {boolean} online
 * @param {number | null | undefined} last_frame_ms
 * @param {number | null | undefined} last_left_ms
 * @param {number | null | undefined} last_seen_ms
 * @param {number} now_ms
 * @returns {string}
 */
export function format_presence_text(online, last_frame_ms, last_left_ms, last_seen_ms, now_ms) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_presence_text(online, !isLikeNone(last_frame_ms), isLikeNone(last_frame_ms) ? 0 : last_frame_ms, !isLikeNone(last_left_ms), isLikeNone(last_left_ms) ? 0 : last_left_ms, !isLikeNone(last_seen_ms), isLikeNone(last_seen_ms) ? 0 : last_seen_ms, now_ms);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * How long ago a moment was, in the minutes-stating vocabulary of `seenAgo`.
 * @param {number} at_ms
 * @param {number} now_ms
 * @returns {string}
 */
export function format_seen_ago(at_ms, now_ms) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_seen_ago(at_ms, now_ms);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The part of a machine's name that tells it apart from the rest of the fleet.
 * @param {string} name
 * @param {string[]} fleet_names
 * @returns {string}
 */
export function format_short_device_name(name, fleet_names) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(name, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passArrayJsValueToWasm0(fleet_names, wasm.__wbindgen_malloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.format_short_device_name(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * `spanText`: how long a slice of the record is.
 * @param {number} span_ms
 * @returns {string}
 */
export function format_span_text(span_ms) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.format_span_text(span_ms);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * `{"control":"target","applied":true,...}` -> a typed control ack, or nothing.
 * @param {string} raw_json
 * @returns {string | undefined}
 */
export function frame_parse_control_json(raw_json) {
    const ptr0 = passStringToWasm0(raw_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.frame_parse_control_json(ptr0, len0);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * The envelope as the stream reads it, or nothing when the message is not an object at all.
 * @param {string} raw_json
 * @returns {string | undefined}
 */
export function frame_parse_envelope_json(raw_json) {
    const ptr0 = passStringToWasm0(raw_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.frame_parse_envelope_json(ptr0, len0);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * `{"error":"capability_refused","required":"ops:takeover"}` -> a typed refusal, or nothing.
 * @param {string} raw_json
 * @returns {string | undefined}
 */
export function frame_parse_error_json(raw_json) {
    const ptr0 = passStringToWasm0(raw_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.frame_parse_error_json(ptr0, len0);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * A target list: a redacted viewer's entries keep their id and gain no fabricated title or url.
 * @param {string} raw_json
 * @returns {string | undefined}
 */
export function frame_parse_targets_json(raw_json) {
    const ptr0 = passStringToWasm0(raw_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.frame_parse_targets_json(ptr0, len0);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * The hub's one window sentence from its bucket counts.
 * @param {string} counts_json
 * @returns {string}
 */
export function hub_window_sentence(counts_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(counts_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.hub_window_sentence(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The window's join counts as JSON; `kinds_json` is the trace-to-kind map as an object.
 * @param {string} traces_json
 * @param {string} kinds_json
 * @returns {string}
 */
export function join_counts_json(traces_json, kinds_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(traces_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(kinds_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.join_counts_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * What one answer says about one trace: `"one"`, `"console"` or `"unknown"`.
 * @param {string} answer_json
 * @param {string} trace
 * @returns {string}
 */
export function join_kind(answer_json, trace) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(answer_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(trace, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.join_kind(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The sentence under the window as JSON text (`null` when there is nothing to say).
 *
 * Text that is not an object says nothing: the page has no counts to describe, never a guessed
 * sentence.
 * @param {string} counts_json
 * @param {string | null} [error]
 * @returns {string}
 */
export function join_sentence_json(counts_json, error) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(counts_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        var ptr1 = isLikeNone(error) ? 0 : passStringToWasm0(error, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len1 = WASM_VECTOR_LEN;
        const ret = wasm.join_sentence_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The traces a window asks about, as a JSON array.
 * @param {string} lines_json
 * @param {number} cap
 * @returns {string}
 */
export function join_traces_json(lines_json, cap) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.join_traces_json(ptr0, len0, cap);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * One relayed device event from a frame JSON value (`"null"` when unreadable).
 * @param {string} frame_json
 * @returns {string}
 */
export function live_activity_as_device_event_json(frame_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(frame_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.live_activity_as_device_event_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * One activity line from a frame JSON value (`"null"` when it is not one).
 * @param {string} value_json
 * @returns {string}
 */
export function live_activity_as_line_json(value_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(value_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.live_activity_as_line_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * One journal reset from a frame JSON value (`"null"` when unreadable).
 * @param {string} frame_json
 * @returns {string}
 */
export function live_activity_as_reset_json(frame_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(frame_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.live_activity_as_reset_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * One started call from a frame JSON value and its caller JSON value.
 * @param {string} value_json
 * @param {string} caller_json
 * @returns {string}
 */
export function live_activity_as_started_json(value_json, caller_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(value_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(caller_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.live_activity_as_started_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The sentence one call's outcome earns, over the wasm scalar seam.
 * @param {string} device
 * @param {string} ty
 * @param {string} tool
 * @param {string | null} [reason]
 * @returns {string}
 */
export function live_activity_call_sentence(device, ty, tool, reason) {
    let deferred5_0;
    let deferred5_1;
    try {
        const ptr0 = passStringToWasm0(device, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(ty, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(tool, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        var ptr3 = isLikeNone(reason) ? 0 : passStringToWasm0(reason, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len3 = WASM_VECTOR_LEN;
        const ret = wasm.live_activity_call_sentence(ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3);
        deferred5_0 = ret[0];
        deferred5_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred5_0, deferred5_1, 1);
    }
}

/**
 * One device event as a row, from the device name, the event JSON and the shell's `ts_ms`.
 * @param {string} device
 * @param {string} event_json
 * @param {number} ts_ms
 * @returns {string}
 */
export function live_activity_device_line_json(device, event_json, ts_ms) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(device, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(event_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.live_activity_device_line_json(ptr0, len0, ptr1, len1, ts_ms);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The dropped-line count a `lagged` frame carries, from a frame JSON value.
 * @param {string} frame_json
 * @returns {string}
 */
export function live_activity_dropped_count_json(frame_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(frame_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.live_activity_dropped_count_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The id a `finished` frame clears, from a frame JSON value (a JSON string or `"null"`).
 * @param {string} frame_json
 * @returns {string}
 */
export function live_activity_finished_id_json(frame_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(frame_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.live_activity_finished_id_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Whether a started call has not outlived the proxy's cut at `now` (`runningAt`).
 * @param {number} at_ms
 * @param {number} now_ms
 * @returns {boolean}
 */
export function live_activity_running_not_outlived(at_ms, now_ms) {
    const ret = wasm.live_activity_running_not_outlived(at_ms, now_ms);
    return ret !== 0;
}

/**
 * The machine's window as timeline rows (`machineCallRows`), from the answer JSON (its rows as
 * `{row, tsMs}` pairs), the two ids and the shell's clock.
 * @param {string} answer_json
 * @param {string} pairs_json
 * @param {string} device_id
 * @param {string} device_name
 * @param {number} now_ms
 * @returns {string}
 */
export function machine_call_rows_json(answer_json, pairs_json, device_id, device_name, now_ms) {
    let deferred5_0;
    let deferred5_1;
    try {
        const ptr0 = passStringToWasm0(answer_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(pairs_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(device_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ptr3 = passStringToWasm0(device_name, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len3 = WASM_VECTOR_LEN;
        const ret = wasm.machine_call_rows_json(ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3, now_ms);
        deferred5_0 = ret[0];
        deferred5_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred5_0, deferred5_1, 1);
    }
}

/**
 * The machine rows this window does not already hold (`machineContribution`).
 * @param {string} console_lines_json
 * @param {string} machine_rows_json
 * @returns {string}
 */
export function machine_contribution_json(console_lines_json, machine_rows_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(console_lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(machine_rows_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.machine_contribution_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The footer's counts (`machineCounts`), from the read JSON and the merged contribution count.
 * @param {string} read_json
 * @param {number} contributed
 * @returns {string}
 */
export function machine_counts_json(read_json, contributed) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(read_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.machine_counts_json(ptr0, len0, contributed);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The console's rows and the machine's, one newest-first list (`mergeMachineRows`).
 * @param {string} console_lines_json
 * @param {string} machine_rows_json
 * @returns {string}
 */
export function machine_merge_rows_json(console_lines_json, machine_rows_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(console_lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(machine_rows_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.machine_merge_rows_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * What the opened record says about a machine-only row (`machineRecordSentence`).
 * @param {string} row_json
 * @returns {string}
 */
export function machine_record_sentence_json(row_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(row_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.machine_record_sentence_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The drawable rows of summary pairs (`machineRowLines`), from the pairs JSON and the two ids.
 * @param {string} pairs_json
 * @param {string} device_id
 * @param {string} device_name
 * @param {number} now_ms
 * @returns {string}
 */
export function machine_row_lines_json(pairs_json, device_id, device_name, now_ms) {
    let deferred4_0;
    let deferred4_1;
    try {
        const ptr0 = passStringToWasm0(pairs_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(device_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(device_name, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ret = wasm.machine_row_lines_json(ptr0, len0, ptr1, len1, ptr2, len2, now_ms);
        deferred4_0 = ret[0];
        deferred4_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred4_0, deferred4_1, 1);
    }
}

/**
 * The line under the timeline (`machineSentence`), from the counts JSON.
 * @param {string} counts_json
 * @returns {string}
 */
export function machine_sentence_json(counts_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(counts_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.machine_sentence_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The filter's count beside the window's as JSON text (`null` when every line matches).
 * @param {string} match_json
 * @returns {string}
 */
export function match_clause_json(match_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(match_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.match_clause_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The merged window as JSON: `{"lines":[…],"repeats":N}`.
 * @param {string} audit_json
 * @param {string} live_json
 * @returns {string}
 */
export function merge_activity_report_json(audit_json, live_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(audit_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(live_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.merge_activity_report_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The merged, capped window as JSON (the shape of `activityMerge.ts`'s `ActivityWindow`).
 * @param {string} audit_json
 * @param {string} live_json
 * @param {number} limit
 * @returns {string}
 */
export function merge_activity_window_json(audit_json, live_json, limit) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(audit_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(live_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.merge_activity_window_json(ptr0, len0, ptr1, len1, limit);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The merged fleet window as a JSON array (unchanged length means nothing was appended).
 * @param {string} console_json
 * @param {string} rows_json
 * @returns {string}
 */
export function merge_fleet_rows_json(console_json, rows_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(console_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(rows_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.merge_fleet_rows_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The local clock reading with its zone named, from the components and offset the seam read.
 * @param {number} hours
 * @param {number} minutes
 * @param {number} seconds
 * @param {number} offset_minutes
 * @returns {string}
 */
export function ops_clock_json(hours, minutes, seconds, offset_minutes) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.ops_clock_json(hours, minutes, seconds, offset_minutes);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The closed seven-key empty-state selection, or nothing when there is content to show.
 * @param {string} input_json
 * @returns {string | undefined}
 */
export function ops_empty_key_json(input_json) {
    const ptr0 = passStringToWasm0(input_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.ops_empty_key_json(ptr0, len0);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * Lay already-merged events out as session → txn → call → step rows, in the order given:
 * events with no session fold into one collapsed `Unassigned` group, and each group names
 * itself by its short id or says what is missing.
 * @param {string} merged_events_json
 * @returns {string}
 */
export function ops_group_events_json(merged_events_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(merged_events_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.ops_group_events_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * A lease is a duration, not a timestamp: whole seconds read as `30 s`, anything else as
 * milliseconds, with JS number spelling on both sides.
 * @param {number} ms
 * @returns {string}
 */
export function ops_lease_text_json(ms) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.ops_lease_text_json(ms);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * Dedup by `id` and order by `(rank, seq, at_ms)`, stable inside every tie (the seam applies
 * the `localeCompare` id tie-break on top). A late half replaces its earlier one in place
 * when its end-or-seq key reaches the cached copy's — equal keys replace, later arrival wins.
 * @param {string} events_json
 * @returns {string}
 */
export function ops_merge_events_json(events_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(events_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.ops_merge_events_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * A conservative first-paint row height until the real element height has been measured:
 * a step card is tall, a session header taller than the rest.
 * @param {string} row_json
 * @returns {number}
 */
export function ops_row_height_json(row_json) {
    const ptr0 = passStringToWasm0(row_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.ops_row_height_json(ptr0, len0);
    return ret;
}

/**
 * The ops sheet's short-id spelling, exported for the takeover surfaces that show a wire
 * target id: the same eight-unit cut the grouping labels use, never a second implementation.
 * @param {string} id
 * @returns {string}
 */
export function ops_short_id_json(id) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.ops_short_id_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Variable-height windowing: real heights (measured by the caller) replace the estimates,
 * offsets accumulate from those heights, and the mounted window is the rows the pixel
 * budget spans — `overscan_px` is a pixel budget, not a row count. A measured height that
 * is absent, zero, negative or NaN reads as no measurement and takes the estimate.
 * @param {string} rows_json
 * @param {number} scroll_top
 * @param {number} viewport_height
 * @param {string} heights_json
 * @param {number} overscan_px
 * @returns {string}
 */
export function ops_virtual_window_heights_json(rows_json, scroll_top, viewport_height, heights_json, overscan_px) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(rows_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(heights_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.ops_virtual_window_heights_json(ptr0, len0, scroll_top, viewport_height, ptr1, len1, overscan_px);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * Windowed rendering at a fixed row height: only the visible rows plus overscan are ever
 * mounted. A non-positive row height falls back to 28 px, as it did.
 * @param {string} rows_json
 * @param {number} scroll_top
 * @param {number} viewport_height
 * @param {number} row_height
 * @param {number} overscan
 * @returns {string}
 */
export function ops_virtual_window_json(rows_json, scroll_top, viewport_height, row_height, overscan) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(rows_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.ops_virtual_window_json(ptr0, len0, scroll_top, viewport_height, row_height, overscan);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Which zone an offset reading names.
 * @param {number} offset_minutes
 * @returns {string}
 */
export function ops_zone_json(offset_minutes) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.ops_zone_json(offset_minutes);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The acceptance chain for a freshly minted assertion: the page must have a ready holder,
 * the assertion must name it, and it must not already be expired.
 * @param {boolean} holder_ready
 * @param {string} holder_public_hex
 * @param {string | null | undefined} envelope_holder
 * @param {number | null | undefined} expires_at_ms
 * @param {number} now
 * @returns {string}
 */
export function principal_accept_assertion_json(holder_ready, holder_public_hex, envelope_holder, expires_at_ms, now) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(holder_public_hex, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        var ptr1 = isLikeNone(envelope_holder) ? 0 : passStringToWasm0(envelope_holder, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len1 = WASM_VECTOR_LEN;
        const ret = wasm.principal_accept_assertion_json(holder_ready, ptr0, len0, ptr1, len1, !isLikeNone(expires_at_ms), isLikeNone(expires_at_ms) ? 0 : expires_at_ms, now);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The exact bytes the workspace root signs for an assertion (`PrincipalAssertion` claims as
 * JSON text): one field per line, no trailing newline.
 * @param {string} claims_json
 * @returns {string}
 */
export function principal_assertion_message_json(claims_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(claims_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.principal_assertion_message_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Whether the held assertion is close enough to expiry to be re-minted first:
 * only an absent expiry is never stale (`expires !== undefined && now >= expires - skew`).
 * @param {number | null | undefined} expires_at_ms
 * @param {number} now
 * @param {number} skew_ms
 * @returns {boolean}
 */
export function principal_assertion_stale(expires_at_ms, now, skew_ms) {
    const ret = wasm.principal_assertion_stale(!isLikeNone(expires_at_ms), isLikeNone(expires_at_ms) ? 0 : expires_at_ms, now, skew_ms);
    return ret !== 0;
}

/**
 * The canonical JSON both ends of a holder proof hash, for a JSON value supplied as text
 * (the shell's `JSON.stringify` output, `"null"` for a value JSON.stringify cannot spell).
 * Object keys sort, arrays keep their order, no whitespace is written.
 * @param {string} value_json
 * @returns {string}
 */
export function principal_canonical_json(value_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(value_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.principal_canonical_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The per-request credential gate: what the holder/assertion state allows right now.
 * `holder_refused` and `none` are returned to the caller as its own typed states; a
 * `refused` answer carries the code and sentence, and `clear` says the expired assertion
 * must be dropped.
 * @param {string} holder_kind
 * @param {boolean} assertion_present
 * @param {number | null | undefined} expires_at_ms
 * @param {number} now
 * @returns {string}
 */
export function principal_credential_gate_json(holder_kind, assertion_present, expires_at_ms, now) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(holder_kind, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.principal_credential_gate_json(ptr0, len0, assertion_present, !isLikeNone(expires_at_ms), isLikeNone(expires_at_ms) ? 0 : expires_at_ms, now);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The exact bytes the holder key signs for a proof (`HolderProof` as JSON text).
 * @param {string} proof_json
 * @returns {string}
 */
export function principal_holder_proof_message_json(proof_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(proof_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.principal_holder_proof_message_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The moment the running process started as JSON (`null` when the journal has no entry).
 * @param {string} device_json
 * @returns {string}
 */
export function process_start_ms_json(device_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(device_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.process_start_ms_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The recovery line's decision as JSON text: `null` when no gap is proven, else
 * `{"kind":"restart"|"outage"|"journal","title_ms":N,"source":S,…}` with `away_ms` or `gap_ms`.
 *
 * `device_json` is `JSON.stringify` of the fleet row's recovery fields (`null` for no row):
 * `last_outage`, `last_frame_ms` and `host.{restarts,uptime_s}`. `console_started_at` is
 * `/health`'s uptime turned into the moment the console process began, absent when that read
 * failed; `now_ms` is the shell's clock, used only when the row carries no frame moment.
 * @param {string} device_json
 * @param {number | null | undefined} console_started_at
 * @param {number} now_ms
 * @returns {string}
 */
export function recovery_story_json(device_json, console_started_at, now_ms) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(device_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.recovery_story_json(ptr0, len0, !isLikeNone(console_started_at), isLikeNone(console_started_at) ? 0 : console_started_at, now_ms);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The one sentence both surfaces use for a link that came back.
 * @param {number} attempts
 * @param {string} reason
 * @returns {string}
 */
export function retry_sentence(attempts, reason) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(reason, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.retry_sentence(attempts, ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * "0 B", "812 B", "4.2 KiB", "1.0 MiB" — binary units, the console's one size vocabulary.
 * @param {number} count
 * @returns {string}
 */
export function run_bytes(count) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.run_bytes(count);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * A history row's command line: the shell line as it was, or the argv array with each word
 * quoted only where it would otherwise split (`/[\s"']/`).
 * @param {string} row_json
 * @returns {string}
 */
export function run_command_line_json(row_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(row_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.run_command_line_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The chip that colours the same phrase: 0 is success, any other exit is a failure, and a run
 * with no exit status is neither.
 * @param {string} run_json
 * @returns {string}
 */
export function run_exit_chip_json(run_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(run_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.run_exit_chip_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The exit as one phrase: a timeout is named, a signal leaves no exit status.
 * @param {string} run_json
 * @returns {string}
 */
export function run_exit_sentence_json(run_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(run_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.run_exit_sentence_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Only an observed result, or the device saying the id does not exist, ends the search.
 * @param {string} state
 * @returns {boolean}
 */
export function run_is_terminal(state) {
    const ptr0 = passStringToWasm0(state, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.run_is_terminal(ptr0, len0);
    return ret !== 0;
}

/**
 * The same limitations at full length, in one stable order: the state's own sentence first
 * (`unknown` alone adds the replay sentence), then dedupe, exit and worker. Observed
 * results carry no caveat.
 * @param {string} state
 * @returns {string}
 */
export function run_limit_detail_json(state) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(state, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.run_limit_detail_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The limitation a state still carries, or "" once an observed result needs no caveat.
 * @param {string} state
 * @returns {string}
 */
export function run_limitation_json(state) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(state, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.run_limitation_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The fragment Activity writes when it opens a run, from the seam's encoded spellings.
 * @param {string} device_id
 * @param {string} run_id
 * @param {string | null} [encoded_device]
 * @param {string | null} [encoded_run]
 * @returns {string}
 */
export function run_link_hash_json(device_id, run_id, encoded_device, encoded_run) {
    let deferred5_0;
    let deferred5_1;
    try {
        const ptr0 = passStringToWasm0(device_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(run_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        var ptr2 = isLikeNone(encoded_device) ? 0 : passStringToWasm0(encoded_device, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len2 = WASM_VECTOR_LEN;
        var ptr3 = isLikeNone(encoded_run) ? 0 : passStringToWasm0(encoded_run, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len3 = WASM_VECTOR_LEN;
        const ret = wasm.run_link_hash_json(ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3);
        deferred5_0 = ret[0];
        deferred5_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred5_0, deferred5_1, 1);
    }
}

/**
 * Read a run link; anything that is not exactly one device and one run is not a link, and
 * a malformed escape is a malformed link, not a crash on boot.
 * @param {string} hash
 * @returns {string | undefined}
 */
export function run_parse_link_json(hash) {
    const ptr0 = passStringToWasm0(hash, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.run_parse_link_json(ptr0, len0);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * A row's command, shortened for the table: whitespace runs collapse to one space, the line is
 * trimmed, and past 110 UTF-16 units it is cut at 109 with an ellipsis.
 * @param {string} line
 * @returns {string}
 */
export function run_short_command(line) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(line, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.run_short_command(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * "42 ms", "1.5 s", "2m 03s" — a duration, read at a glance next to a byte count.
 * @param {number} ms
 * @returns {string}
 */
export function run_spell_duration(ms) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.run_spell_duration(ms);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The matching chip: only an observed exit may claim `chip-ok`.
 * @param {string} state
 * @returns {string}
 */
export function run_state_chip(state) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(state, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.run_state_chip(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Read one device answer into the closed vocabulary. Strict: a shape that cannot be fully
 * confirmed becomes `unknown`, never `succeeded`. `None` is JS `undefined` (not an object).
 * @param {string | null} [value_json]
 * @returns {string}
 */
export function run_state_of_json(value_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        var ptr0 = isLikeNone(value_json) ? 0 : passStringToWasm0(value_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.run_state_of_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Fixed copy: no command, argument, path, secret, output body or invented exit code.
 * @param {string} state
 * @returns {string}
 */
export function run_state_sentence(state) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(state, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.run_state_sentence(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The wrong-door refusal for a parsed scheme at a door, as JSON (`null` when it is the right one).
 * @param {string} scheme
 * @param {string} door
 * @returns {string}
 */
export function service_door_refusal_json(scheme, door) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(scheme, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(door, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.service_door_refusal_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The canonical spelling: lowercase scheme, `://`, the authority as given.
 * @param {string} scheme
 * @param {string} name
 * @returns {string}
 */
export function service_format_uri(scheme, name) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(scheme, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(name, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.service_format_uri(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The name a value resolves as as JSON: the bare name, the parsed authority, or `null`.
 * @param {string} value
 * @returns {string}
 */
export function service_name_of_json(value) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(value, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.service_name_of_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Parse one device argument as JSON: `null`, `{"scheme","name"}` or a refusal object.
 * @param {string} value
 * @returns {string}
 */
export function service_parse_uri_json(value) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(value, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.service_parse_uri_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * One refusal as a sentence; `error_json` is the refusal object and `door` the door it was at.
 * @param {string} error_json
 * @param {string} door
 * @returns {string}
 */
export function service_uri_sentence(error_json, door) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(error_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(door, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.service_uri_sentence(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The actor a call's record proves (`actorOf`), from the line JSON and the token-name map JSON.
 * @param {string} line_json
 * @param {string} names_json
 * @returns {string}
 */
export function session_activity_actor_json(line_json, names_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(line_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(names_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.session_activity_actor_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The rail's rows for one device and session (`sessionActivity`), from lines JSON, running JSON,
 * the two ids, the token-name map JSON and the page's write-burst bound.
 * @param {string} lines_json
 * @param {string} running_json
 * @param {string} device_id
 * @param {string} session
 * @param {string} names_json
 * @param {number} write_burst_ms
 * @returns {string}
 */
export function session_activity_derive_json(lines_json, running_json, device_id, session, names_json, write_burst_ms) {
    let deferred6_0;
    let deferred6_1;
    try {
        const ptr0 = passStringToWasm0(lines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(running_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(device_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ptr3 = passStringToWasm0(session, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len3 = WASM_VECTOR_LEN;
        const ptr4 = passStringToWasm0(names_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len4 = WASM_VECTOR_LEN;
        const ret = wasm.session_activity_derive_json(ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3, ptr4, len4, write_burst_ms);
        deferred6_0 = ret[0];
        deferred6_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred6_0, deferred6_1, 1);
    }
}

/**
 * A holder in words a person reads (`holderLabel`), from the holder JSON and the name map JSON.
 * @param {string} holder_json
 * @param {string} names_json
 * @returns {string}
 */
export function session_activity_holder_label_json(holder_json, names_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(holder_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(names_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.session_activity_holder_label_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * What a row says happened (`outcomeOf`), from the line JSON.
 * @param {string} line_json
 * @returns {string}
 */
export function session_activity_outcome_json(line_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(line_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_activity_outcome_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The session a row names (`sessionOf`), from the row JSON.
 * @param {string} value_json
 * @returns {string}
 */
export function session_activity_session_of_json(value_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(value_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_activity_session_of_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * A finished row's tone (`toneOf`), from the line JSON.
 * @param {string} line_json
 * @returns {string}
 */
export function session_activity_tone_json(line_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(line_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_activity_tone_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The identity two writes must share to be one typed line (`writeActorKey`).
 * @param {string} line_json
 * @returns {string}
 */
export function session_activity_write_actor_key_json(line_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(line_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_activity_write_actor_key_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The additive request field: `{sinceRev}` once this client has a safe revision to name.
 * @param {string} cache_json
 * @returns {string}
 */
export function session_list_args_json(cache_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(cache_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_list_args_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * One list answer interpreted against a cache (or none), as `{cache, refetch}` JSON text.
 * @param {string} cache_json
 * @param {string} answer_json
 * @returns {string}
 */
export function session_list_interpret_json(cache_json, answer_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(cache_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(answer_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.session_list_interpret_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * Merge one delta answer into a cache, as JSON text, or nothing when it cannot be paired.
 * @param {string} base_json
 * @param {string} delta_json
 * @returns {string | undefined}
 */
export function session_merge_delta_json(base_json, delta_json) {
    const ptr0 = passStringToWasm0(base_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ptr1 = passStringToWasm0(delta_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len1 = WASM_VECTOR_LEN;
    const ret = wasm.session_merge_delta_json(ptr0, len0, ptr1, len1);
    let v3;
    if (ret[0] !== 0) {
        v3 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v3;
}

/**
 * Build the session document from the rows JSON text. Answers the `buildSessionSpine`
 * result with rows and groups referenced by index (see `spine_build`).
 * @param {string} rows_json
 * @returns {string}
 */
export function session_spine_build_json(rows_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(rows_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_spine_build_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The drift sentence, from the group JSON text (a JSON string, or `"null"`).
 * @param {string} group_json
 * @returns {string}
 */
export function session_spine_drift_json(group_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(group_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_spine_drift_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The sentence under a group, from the group JSON text.
 * @param {string} group_json
 * @returns {string}
 */
export function session_spine_group_end_json(group_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(group_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_spine_group_end_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * What one group's header says, from the group JSON text.
 * @param {string} group_json
 * @returns {string}
 */
export function session_spine_group_header_json(group_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(group_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_spine_group_header_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Whether the spine cannot place this row (`isUnknownRow`).
 * @param {string} row_json
 * @returns {boolean}
 */
export function session_spine_is_unknown_row_json(row_json) {
    const ptr0 = passStringToWasm0(row_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.session_spine_is_unknown_row_json(ptr0, len0);
    return ret !== 0;
}

/**
 * The receipt's two parts, from the group JSON text (`"null"` when no receipt retained).
 * @param {string} group_json
 * @returns {string}
 */
export function session_spine_receipt_parts_json(group_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(group_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.session_spine_receipt_parts_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The first twelve UTF-16 code units of an id, with an ellipsis only when something was cut.
 *
 * JS `id.slice(0, 12)` counts UTF-16 units, not Unicode scalars. A device id is 64 hex characters,
 * so the distinction never matters in practice; it is still implemented exactly, because a mirror
 * that only matches on the easy input is a guess.
 * @param {string} id
 * @returns {string}
 */
export function short_id(id) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.short_id(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The start/update line as JSON: `null`, or `{"text":S,"title_ms":N|null}`.
 *
 * `update_json` is `JSON.stringify` of the device's update section (`null` for none);
 * `context_json` carries `startedAtMs`, `shownVersion`, `versionElsewhere`, `nowMs` (the shell's
 * clock) and `updateShown`.
 * @param {string} update_json
 * @param {string} context_json
 * @returns {string}
 */
export function started_story_json(update_json, context_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(update_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(context_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.started_story_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The fragment for a surface: `#home`, `#activity[?from=&to=]`, `#device/<tab>[/<tool>]`.
 *
 * A one-shot request (`newSession`/`openBrowser`) is never written back: the destination is
 * the whole fragment, exactly as the old writer's branch order spelled it. `encoded_tool`
 * is the seam's `encodeURIComponent` spelling, present only when the surface names a tool
 * on the Tools tab; `range_query_text` is the auditTime range spelling, present only for an
 * Activity surface carrying a range.
 * @param {string} surface_json
 * @param {string | null} [encoded_tool]
 * @param {string | null} [range_query_text]
 * @returns {string}
 */
export function surface_hash_json(surface_json, encoded_tool, range_query_text) {
    let deferred4_0;
    let deferred4_1;
    try {
        const ptr0 = passStringToWasm0(surface_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        var ptr1 = isLikeNone(encoded_tool) ? 0 : passStringToWasm0(encoded_tool, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len1 = WASM_VECTOR_LEN;
        var ptr2 = isLikeNone(range_query_text) ? 0 : passStringToWasm0(range_query_text, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len2 = WASM_VECTOR_LEN;
        const ret = wasm.surface_hash_json(ptr0, len0, ptr1, len1, ptr2, len2);
        deferred4_0 = ret[0];
        deferred4_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred4_0, deferred4_1, 1);
    }
}

/**
 * Read a surface fragment; anything that is not a destination, tab or tool is not a link.
 *
 * The grammar is the old regex's, spelled by hand: `#` then `[a-z]+`, then either the end or
 * `/` and a non-empty rest with no line terminator (JS `.` stops at one). The `#activity?…`
 * range form never reaches here — the seam reads it with the auditTime parser first.
 * @param {string} hash
 * @param {boolean} machine_selected
 * @param {string} tabs_json
 * @returns {string | undefined}
 */
export function surface_parse_hash_json(hash, machine_selected, tabs_json) {
    const ptr0 = passStringToWasm0(hash, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ptr1 = passStringToWasm0(tabs_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len1 = WASM_VECTOR_LEN;
    const ret = wasm.surface_parse_hash_json(ptr0, len0, machine_selected, ptr1, len1);
    let v3;
    if (ret[0] !== 0) {
        v3 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v3;
}

/**
 * After a drain completes, kick again exactly when a flush was asked for during the flight
 * or more text arrived behind it.
 * @param {boolean} pending
 * @param {boolean} has_buffered
 * @returns {boolean}
 */
export function terminal_batcher_after_drain_json(pending, has_buffered) {
    const ret = wasm.terminal_batcher_after_drain_json(pending, has_buffered);
    return ret !== 0;
}

/**
 * The kick ruling from the flags the pump already holds: a write on the wire means this one
 * is owed (`pending`); nothing buffered means nothing to do (`idle`); otherwise the buffered
 * text starts now and no further write is owed (`start`).
 * @param {boolean} has_buffered
 * @param {boolean} in_flight
 * @returns {string}
 */
export function terminal_batcher_kick_json(has_buffered, in_flight) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.terminal_batcher_kick_json(has_buffered, in_flight);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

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
 * @param {number} status
 * @param {string} status_text
 * @param {string} body_json
 * @returns {string}
 */
export function terminal_classify_body_json(status, status_text, body_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(status_text, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(body_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.terminal_classify_body_json(status, ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * `ToolError`'s default delivery: the device's own refusal, or any 4xx answer, is
 * definitive; anything else may still be in flight.
 * @param {boolean} from_device
 * @param {number} status
 * @returns {string}
 */
export function terminal_default_delivery(from_device, status) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.terminal_default_delivery(from_device, status);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The start of the retained output when the sentence is the device's too-old refusal, else
 * null: the first leftmost match of the fixed refusal wording, its number read as JS read it.
 * @param {string} sentence
 * @returns {number | undefined}
 */
export function terminal_earliest_cursor_json(sentence) {
    const ptr0 = passStringToWasm0(sentence, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.terminal_earliest_cursor_json(ptr0, len0);
    return ret[0] === 0 ? undefined : ret[1];
}

/**
 * The session's end when the sentence is the device's past-the-end refusal, else null.
 * @param {string} sentence
 * @returns {number | undefined}
 */
export function terminal_end_cursor_json(sentence) {
    const ptr0 = passStringToWasm0(sentence, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.terminal_end_cursor_json(ptr0, len0);
    return ret[0] === 0 ? undefined : ret[1];
}

/**
 * The sentence for a non-JSON answer: a web page names who answered and the status (the
 * page is never quoted); one short line of text is the proxy's own sentence, kept;
 * anything else is bounded to the status.
 * @param {string} text
 * @param {number} status
 * @returns {string}
 */
export function terminal_not_json(text, status) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(text, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.terminal_not_json(ptr0, len0, status);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Which tabs a rename lands on: per-tab match flags for the key, applied by the seam to its
 * own tab objects so untouched tabs keep their identity.
 * @param {string} tabs_json
 * @param {string} key
 * @returns {string}
 */
export function terminal_rename_decision_json(tabs_json, key) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(tabs_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(key, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.terminal_rename_decision_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * Cut `text` into slices of at most `size` UTF-16 units, moving a boundary back one unit
 * when it would halve a surrogate pair. A non-positive size hands the text back whole, as
 * before. Sizes are the write-slice budget (or tests' small integers): the old loop could
 * not progress on a fractional size below 1 with a pair straddling the cut, so here an empty
 * would-be slice advances one unit instead of hanging — unreachable under that contract.
 * @param {string} text
 * @param {number} size
 * @returns {string}
 */
export function terminal_split_slices_json(text, size) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(text, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.terminal_split_slices_json(ptr0, len0, size);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The route the console serves, with the session encoded into its two path segments and the
 * replay offset floored and clamped at zero the way `Math.max`/`Math.floor` spelled it.
 * @param {string} device_id
 * @param {string} session_id
 * @param {string | null | undefined} encoded_device
 * @param {string | null | undefined} encoded_session
 * @param {number} from
 * @returns {string}
 */
export function terminal_stream_path_json(device_id, session_id, encoded_device, encoded_session, from) {
    let deferred5_0;
    let deferred5_1;
    try {
        const ptr0 = passStringToWasm0(device_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(session_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        var ptr2 = isLikeNone(encoded_device) ? 0 : passStringToWasm0(encoded_device, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len2 = WASM_VECTOR_LEN;
        var ptr3 = isLikeNone(encoded_session) ? 0 : passStringToWasm0(encoded_session, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len3 = WASM_VECTOR_LEN;
        const ret = wasm.terminal_stream_path_json(ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3, from);
        deferred5_0 = ret[0];
        deferred5_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred5_0, deferred5_1, 1);
    }
}

/**
 * What a tab says: the operator's name when there is one, otherwise the kind and the
 * session's age as the seam spelled it, otherwise only the kind — a missing start is not a
 * licence to invent an age.
 * @param {string} tab_json
 * @param {string | null} [age_spelling]
 * @returns {string}
 */
export function terminal_tab_label_json(tab_json, age_spelling) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(tab_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        var ptr1 = isLikeNone(age_spelling) ? 0 : passStringToWasm0(age_spelling, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len1 = WASM_VECTOR_LEN;
        const ret = wasm.terminal_tab_label_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * What the rename field means: trimmed, runs collapsed to one space, empty means no custom
 * title, at most 60 code points (never a sliced surrogate pair).
 * @param {string} value
 * @returns {string | undefined}
 */
export function terminal_title_from_input_json(value) {
    const ptr0 = passStringToWasm0(value, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.terminal_title_from_input_json(ptr0, len0);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * The sentence `toolFailure` draws for one classified failure: a proved not-sent call and
 * an unknown-outcome call each get their prefix; a device refusal (or anything already
 * answered) keeps its own sentence. The `instanceof` gate stays in the shell.
 * @param {boolean} from_device
 * @param {string} delivery
 * @param {string} sentence
 * @returns {string}
 */
export function terminal_tool_failure(from_device, delivery, sentence) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(delivery, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(sentence, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.terminal_tool_failure(from_device, ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The transcript as one file: what was read, from where, and what the ring no longer has.
 * The export timestamp arrives already spelled by the seam's `Date`; the retained size is
 * handed over as the MiB figure the shell computed from its own constant.
 * @param {string} text
 * @param {string} session
 * @param {string} exported_iso
 * @param {number} from
 * @param {number} to
 * @param {number} dropped
 * @param {number} retained_mib
 * @returns {string}
 */
export function terminal_transcript_file_json(text, session, exported_iso, from, to, dropped, retained_mib) {
    let deferred4_0;
    let deferred4_1;
    try {
        const ptr0 = passStringToWasm0(text, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(session, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(exported_iso, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ret = wasm.terminal_transcript_file_json(ptr0, len0, ptr1, len1, ptr2, len2, from, to, dropped, retained_mib);
        deferred4_0 = ret[0];
        deferred4_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred4_0, deferred4_1, 1);
    }
}

/**
 * What a person typed in one `terminal.write`, or null when the write carried no keystroke:
 * the text left after removing every escape sequence, kept whole (a trailing Enter stays)
 * when anything in it is outside the C0/C1 control ranges. A space is a keystroke.
 * @param {string} input
 * @returns {string | undefined}
 */
export function terminal_typed_text_json(input) {
    const ptr0 = passStringToWasm0(input, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ret = wasm.terminal_typed_text_json(ptr0, len0);
    let v2;
    if (ret[0] !== 0) {
        v2 = getStringFromWasm0(ret[0], ret[1]);
        wasm.__wbindgen_free(ret[0], ret[1] * 1, 1);
    }
    return v2;
}

/**
 * The record's Token fact: its named token, else the audience `caller` names, else a dash.
 * @param {string} line_json
 * @param {string} names_json
 * @param {string} short_id
 * @returns {string}
 */
export function token_fact_json(line_json, names_json, short_id) {
    let deferred4_0;
    let deferred4_1;
    try {
        const ptr0 = passStringToWasm0(line_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(names_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(short_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ret = wasm.token_fact_json(ptr0, len0, ptr1, len1, ptr2, len2);
        deferred4_0 = ret[0];
        deferred4_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred4_0, deferred4_1, 1);
    }
}

/**
 * What to call one token in a cell, a filter or a record.
 * @param {string} id
 * @param {string} names_json
 * @param {string} short_id
 * @returns {string}
 */
export function token_label_json(id, names_json, short_id) {
    let deferred4_0;
    let deferred4_1;
    try {
        const ptr0 = passStringToWasm0(id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(names_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ptr2 = passStringToWasm0(short_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len2 = WASM_VECTOR_LEN;
        const ret = wasm.token_label_json(ptr0, len0, ptr1, len1, ptr2, len2);
        deferred4_0 = ret[0];
        deferred4_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred4_0, deferred4_1, 1);
    }
}

/**
 * The whole registry merge's primary order: each record once (the first copy a source carries
 * wins), newest first by `created_at_ms`, ties kept in first-seen order. The seam applies the
 * `localeCompare` tie-break on top with a stable re-sort (see the seam note above).
 * @param {string} sources_json
 * @returns {string}
 */
export function token_merge_rows_json(sources_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(sources_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.token_merge_rows_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * Which endpoint a token belongs to, as `device`, `fleet` or `unknown`.
 * @param {string} entry_json
 * @returns {string}
 */
export function token_scope_json(entry_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(entry_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.token_scope_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * The Scope cell's words: the door, the reach, and the title that keeps each label honest.
 *
 * `short_names_json` is the caller's `shortId` spelling per device id (see the seam note
 * above); `current_device_id` is the sheet's own machine, when there is one.
 * @param {string} entry_json
 * @param {string} machines_json
 * @param {string | null | undefined} current_device_id
 * @param {string} short_names_json
 * @returns {string}
 */
export function token_scope_label_json(entry_json, machines_json, current_device_id, short_names_json) {
    let deferred5_0;
    let deferred5_1;
    try {
        const ptr0 = passStringToWasm0(entry_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(machines_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        var ptr2 = isLikeNone(current_device_id) ? 0 : passStringToWasm0(current_device_id, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len2 = WASM_VECTOR_LEN;
        const ptr3 = passStringToWasm0(short_names_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len3 = WASM_VECTOR_LEN;
        const ret = wasm.token_scope_label_json(ptr0, len0, ptr1, len1, ptr2, len2, ptr3, len3);
        deferred5_0 = ret[0];
        deferred5_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred5_0, deferred5_1, 1);
    }
}

/**
 * The tools read's three states from its count and flags.
 * @param {number} tool_count
 * @param {boolean} loading
 * @param {boolean} error_is_null
 * @returns {string}
 */
export function tools_read_state_json(tool_count, loading, error_is_null) {
    let deferred1_0;
    let deferred1_1;
    try {
        const ret = wasm.tools_read_state_json(tool_count, loading, error_is_null);
        deferred1_0 = ret[0];
        deferred1_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred1_0, deferred1_1, 1);
    }
}

/**
 * The Machine tab's update card rows (`updateRows`), from the device JSON, the shell's clock,
 * the release JSON and whether the release was read at all (`undefined` vs `null`).
 * @param {string} device_json
 * @param {number} now_ms
 * @param {string} release_json
 * @param {boolean} release_read
 * @returns {string}
 */
export function update_card_rows_json(device_json, now_ms, release_json, release_read) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(device_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(release_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.update_card_rows_json(ptr0, len0, now_ms, ptr1, len1, release_read);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The channel the running process started from as JSON (`null` when neither fact names one).
 * @param {string} device_json
 * @returns {string}
 */
export function update_channel_json(device_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(device_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.update_channel_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * `versionBelow` from two version JSON values (`null` for absent).
 * @param {string} left_json
 * @param {string} right_json
 * @returns {boolean}
 */
export function versions_below_json(left_json, right_json) {
    const ptr0 = passStringToWasm0(left_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ptr1 = passStringToWasm0(right_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len1 = WASM_VECTOR_LEN;
    const ret = wasm.versions_below_json(ptr0, len0, ptr1, len1);
    return ret !== 0;
}

/**
 * `versionEqual` from two version JSON values.
 * @param {string} left_json
 * @param {string} right_json
 * @returns {boolean}
 */
export function versions_equal_json(left_json, right_json) {
    const ptr0 = passStringToWasm0(left_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len0 = WASM_VECTOR_LEN;
    const ptr1 = passStringToWasm0(right_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
    const len1 = WASM_VECTOR_LEN;
    const ret = wasm.versions_equal_json(ptr0, len0, ptr1, len1);
    return ret !== 0;
}

/**
 * `fleetNewestVersion` from the devices JSON (`null` when none reports a version).
 * @param {string} devices_json
 * @returns {string}
 */
export function versions_fleet_newest_json(devices_json) {
    let deferred2_0;
    let deferred2_1;
    try {
        const ptr0 = passStringToWasm0(devices_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ret = wasm.versions_fleet_newest_json(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}

/**
 * `versionRelation` from two version JSON values (`null` or the relation word).
 * @param {string} left_json
 * @param {string} right_json
 * @returns {string}
 */
export function versions_relation_json(left_json, right_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(left_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(right_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.versions_relation_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * `releaseTarget` from the devices JSON and the installer JSON.
 * @param {string} devices_json
 * @param {string} installer_json
 * @returns {string}
 */
export function versions_release_target_json(devices_json, installer_json) {
    let deferred3_0;
    let deferred3_1;
    try {
        const ptr0 = passStringToWasm0(devices_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len0 = WASM_VECTOR_LEN;
        const ptr1 = passStringToWasm0(installer_json, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        const len1 = WASM_VECTOR_LEN;
        const ret = wasm.versions_release_target_json(ptr0, len0, ptr1, len1);
        deferred3_0 = ret[0];
        deferred3_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred3_0, deferred3_1, 1);
    }
}

/**
 * The line shown while a scope change's window is being read; `machine` is null for the fleet.
 * @param {string | null} [machine]
 * @returns {string}
 */
export function window_loading_sentence(machine) {
    let deferred2_0;
    let deferred2_1;
    try {
        var ptr0 = isLikeNone(machine) ? 0 : passStringToWasm0(machine, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
        var len0 = WASM_VECTOR_LEN;
        const ret = wasm.window_loading_sentence(ptr0, len0);
        deferred2_0 = ret[0];
        deferred2_1 = ret[1];
        return getStringFromWasm0(ret[0], ret[1]);
    } finally {
        wasm.__wbindgen_free(deferred2_0, deferred2_1, 1);
    }
}
function __wbg_get_imports() {
    const import0 = {
        __proto__: null,
        __wbg___wbindgen_string_get_0380ccaa2f57f0d9: function(arg0, arg1) {
            const obj = arg1;
            const ret = typeof(obj) === 'string' ? obj : undefined;
            var ptr1 = isLikeNone(ret) ? 0 : passStringToWasm0(ret, wasm.__wbindgen_malloc, wasm.__wbindgen_realloc);
            var len1 = WASM_VECTOR_LEN;
            getDataViewMemory0().setInt32(arg0 + 4 * 1, len1, true);
            getDataViewMemory0().setInt32(arg0 + 4 * 0, ptr1, true);
        },
        __wbg___wbindgen_throw_41e9ee4f547fc59a: function(arg0, arg1) {
            throw new Error(getStringFromWasm0(arg0, arg1));
        },
        __wbindgen_init_externref_table: function() {
            const table = wasm.__wbindgen_externrefs;
            const offset = table.grow(4);
            table.set(0, undefined);
            table.set(offset + 0, undefined);
            table.set(offset + 1, null);
            table.set(offset + 2, true);
            table.set(offset + 3, false);
        },
    };
    return {
        __proto__: null,
        "./console_logic_bg.js": import0,
    };
}

function addToExternrefTable0(obj) {
    const idx = wasm.__externref_table_alloc();
    wasm.__wbindgen_externrefs.set(idx, obj);
    return idx;
}

let cachedDataViewMemory0 = null;
function getDataViewMemory0() {
    if (cachedDataViewMemory0 === null || cachedDataViewMemory0.buffer.detached === true || (cachedDataViewMemory0.buffer.detached === undefined && cachedDataViewMemory0.buffer !== wasm.memory.buffer)) {
        cachedDataViewMemory0 = new DataView(wasm.memory.buffer);
    }
    return cachedDataViewMemory0;
}

function getStringFromWasm0(ptr, len) {
    return decodeText(ptr >>> 0, len);
}

let cachedUint8ArrayMemory0 = null;
function getUint8ArrayMemory0() {
    if (cachedUint8ArrayMemory0 === null || cachedUint8ArrayMemory0.byteLength === 0) {
        cachedUint8ArrayMemory0 = new Uint8Array(wasm.memory.buffer);
    }
    return cachedUint8ArrayMemory0;
}

function isLikeNone(x) {
    return x === undefined || x === null;
}

function passArrayJsValueToWasm0(array, malloc) {
    const ptr = malloc(array.length * 4, 4) >>> 0;
    for (let i = 0; i < array.length; i++) {
        const add = addToExternrefTable0(array[i]);
        getDataViewMemory0().setUint32(ptr + 4 * i, add, true);
    }
    WASM_VECTOR_LEN = array.length;
    return ptr;
}

function passStringToWasm0(arg, malloc, realloc) {
    if (realloc === undefined) {
        const buf = cachedTextEncoder.encode(arg);
        const ptr = malloc(buf.length, 1) >>> 0;
        getUint8ArrayMemory0().subarray(ptr, ptr + buf.length).set(buf);
        WASM_VECTOR_LEN = buf.length;
        return ptr;
    }

    let len = arg.length;
    let ptr = malloc(len, 1) >>> 0;

    const mem = getUint8ArrayMemory0();

    let offset = 0;

    for (; offset < len; offset++) {
        const code = arg.charCodeAt(offset);
        if (code > 0x7F) break;
        mem[ptr + offset] = code;
    }
    if (offset !== len) {
        if (offset !== 0) {
            arg = arg.slice(offset);
        }
        ptr = realloc(ptr, len, len = offset + arg.length * 3, 1) >>> 0;
        const view = getUint8ArrayMemory0().subarray(ptr + offset, ptr + len);
        const ret = cachedTextEncoder.encodeInto(arg, view);

        offset += ret.written;
        ptr = realloc(ptr, len, offset, 1) >>> 0;
    }

    WASM_VECTOR_LEN = offset;
    return ptr;
}

let cachedTextDecoder = new TextDecoder('utf-8', { ignoreBOM: true, fatal: true });
cachedTextDecoder.decode();
const MAX_SAFARI_DECODE_BYTES = 2146435072;
let numBytesDecoded = 0;
function decodeText(ptr, len) {
    numBytesDecoded += len;
    if (numBytesDecoded >= MAX_SAFARI_DECODE_BYTES) {
        cachedTextDecoder = new TextDecoder('utf-8', { ignoreBOM: true, fatal: true });
        cachedTextDecoder.decode();
        numBytesDecoded = len;
    }
    return cachedTextDecoder.decode(getUint8ArrayMemory0().subarray(ptr, ptr + len));
}

const cachedTextEncoder = new TextEncoder();

if (!('encodeInto' in cachedTextEncoder)) {
    cachedTextEncoder.encodeInto = function (arg, view) {
        const buf = cachedTextEncoder.encode(arg);
        view.set(buf);
        return {
            read: arg.length,
            written: buf.length
        };
    };
}

let WASM_VECTOR_LEN = 0;

let wasmModule, wasmInstance, wasm;
function __wbg_finalize_init(instance, module) {
    wasmInstance = instance;
    wasm = instance.exports;
    wasmModule = module;
    cachedDataViewMemory0 = null;
    cachedUint8ArrayMemory0 = null;
    wasm.__wbindgen_start();
    return wasm;
}

async function __wbg_load(module, imports) {
    if (typeof Response === 'function' && module instanceof Response) {
        if (!module.ok) {
            throw new Error(`failed to fetch Wasm: ${module.status} ${module.statusText} fetching '${module.url}'`);
        }

        if (typeof WebAssembly.instantiateStreaming === 'function') {
            try {
                return await WebAssembly.instantiateStreaming(module, imports);
            } catch (e) {
                const validResponse = expectedResponseType(module.type);

                if (validResponse && module.headers.get('Content-Type') !== 'application/wasm') {
                    console.warn("`WebAssembly.instantiateStreaming` failed because your server does not serve Wasm with `application/wasm` MIME type. Falling back to `WebAssembly.instantiate` which is slower. Original error:\n", e);

                } else { throw e; }
            }
        }

        const bytes = await module.arrayBuffer();
        return await WebAssembly.instantiate(bytes, imports);
    } else {
        const instance = await WebAssembly.instantiate(module, imports);

        if (instance instanceof WebAssembly.Instance) {
            return { instance, module };
        } else {
            return instance;
        }
    }

    function expectedResponseType(type) {
        switch (type) {
            case 'basic': case 'cors': case 'default': return true;
        }
        return false;
    }
}

function initSync(module) {
    if (wasm !== undefined) return wasm;


    if (module !== undefined) {
        if (Object.getPrototypeOf(module) === Object.prototype) {
            ({module} = module)
        } else {
            console.warn('using deprecated parameters for `initSync()`; pass a single object instead')
        }
    }

    const imports = __wbg_get_imports();
    if (!(module instanceof WebAssembly.Module)) {
        module = new WebAssembly.Module(module);
    }
    const instance = new WebAssembly.Instance(module, imports);
    return __wbg_finalize_init(instance, module);
}

async function __wbg_init(module_or_path) {
    if (wasm !== undefined) return wasm;


    if (module_or_path !== undefined) {
        if (Object.getPrototypeOf(module_or_path) === Object.prototype) {
            ({module_or_path} = module_or_path)
        } else {
            console.warn('using deprecated parameters for the initialization function; pass a single object instead')
        }
    }

    if (module_or_path === undefined) {
        throw new Error('console-logic: pass the wasm bytes to init()');
    }
    const imports = __wbg_get_imports();

    if (typeof module_or_path === 'string' || (typeof Request === 'function' && module_or_path instanceof Request) || (typeof URL === 'function' && module_or_path instanceof URL)) {
        module_or_path = fetch(module_or_path);
    }

    const { instance, module } = await __wbg_load(await module_or_path, imports);

    return __wbg_finalize_init(instance, module);
}

export { initSync, __wbg_init as default };
