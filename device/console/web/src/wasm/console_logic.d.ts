/* tslint:disable */
/* eslint-disable */

/**
 * How long ago a device was last seen, in the fleet's one vocabulary.
 *
 * `ms` is NaN for "never" (the page maps its null to NaN at the seam), because a wasm-bindgen
 * `Option<f64>` would answer `None` for a legitimate 0 as well.
 */
export function age(ms: number, now_ms: number): string;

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
 * The one sentence both surfaces use for a link that came back.
 */
export function retry_sentence(attempts: number, reason: string): string;

/**
 * The first twelve UTF-16 code units of an id, with an ellipsis only when something was cut.
 *
 * JS `id.slice(0, 12)` counts UTF-16 units, not Unicode scalars. A device id is 64 hex characters,
 * so the distinction never matters in practice; it is still implemented exactly, because a mirror
 * that only matches on the easy input is a guess.
 */
export function short_id(id: string): string;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly age: (a: number, b: number) => [number, number];
    readonly entry_identity_canonical_message: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number, i: number, j: number, k: number, l: number) => [number, number];
    readonly entry_identity_nonce_decision: (a: number, b: number) => [number, number];
    readonly entry_identity_normalize_host: (a: number, b: number) => [number, number];
    readonly entry_identity_parse_pin: (a: number, b: number) => [number, number];
    readonly entry_identity_pin_decision: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly entry_identity_pin_key: (a: number, b: number) => [number, number];
    readonly entry_identity_signature_decision: (a: number, b: number, c: number, d: number) => [number, number];
    readonly entry_identity_validate_document_json: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly retry_sentence: (a: number, b: number, c: number) => [number, number];
    readonly short_id: (a: number, b: number) => [number, number];
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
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
