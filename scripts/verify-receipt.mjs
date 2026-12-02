#!/usr/bin/env node
// Independent offline verifier for v1 device-signed run receipts.
//
// This file deliberately shares NO code with the Rust issuer. The byte format
// below is reimplemented from the binding wire contract only:
//   review-receipts-t1.md (args/length/visible-ASCII/invariant rulings),
//   review-receipts-t3.md (len-prefix + device_id rulings),
//   receipts-t2-report.md / receipts-t2f1-report.md (sentence + exit wording).
// It never calls Rust, never reads a key file, and never trusts a fact before
// the device signature has verified.

import { createPublicKey, verify as cryptoVerify } from 'node:crypto';
import { closeSync, openSync, readSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const DOMAIN = 'summrise-receipt-v1';
const DOMAIN_LINE = `${DOMAIN}\n`;
// DER SubjectPublicKeyInfo wrapper: 30 2a 30 05 06 03 2b 65 70 03 21 00.
// Concatenating this with the 32 raw Ed25519 public-key bytes yields the SPKI
// that node:crypto accepts; the device id IS those 32 bytes in lowercase hex.
const SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

const ID_MAX_BYTES = 128;
const COMMAND_MAX_BYTES = 8192;
const ARG_MAX_BYTES = 4096;
const MAX_ARGS = 32;
const I32_MIN = -2147483648n;
const I32_MAX = 2147483647n;
const U64_MAX = 18446744073709551615n;
// The caller-chosen receipt is hostile input: read at most 1 MiB, plus one sentinel byte.
// The same cap is applied by the Rust verifier (RECEIPT_READ_BYTES).
const RECEIPT_READ_BYTES = 1024 * 1024;

const ENVELOPE_KEYS = new Set(['v', 'facts', 'signature']);
const FACT_KEYS = new Set([
  'device_id', 'run_id', 'command', 'args', 'exit_code', 'timed_out',
  'duration_ms', 'started_at_ms', 'stdout_bytes', 'stderr_bytes',
  'output_sha256', 'output_scope', 'truncated', 'requested_by', 'issued_at_ms',
]);
const REQUIRED_FACT_KEYS = [...FACT_KEYS].filter(key => key !== 'exit_code' && key !== 'output_sha256');
const SCOPES = new Set(['scrubbed-preview-v1', 'none']);
const UNKNOWN_SENTENCE = 'The result is not confirmed: no exit status was recorded and the run did not time out. Re-export the receipt from the device.';

// Exactly one sentence, naming a next action. No path, raw byte, command or
// digest is ever interpolated into a refusal.
const NEXT_ACTION = Object.freeze({
  'bad-signature': 'Re-export the receipt from the device; its signature did not verify.',
  'unsupported-output-scope': 'Re-export the receipt from the device with scrubbed-preview-v1 scope; full-output claims cannot be verified.',
  'full-output-claim': 'Re-export the receipt from the device with a digest for its scrubbed preview; full-output claims cannot be verified.',
  'wrong-device': 'Check the device public key; it does not match the receipt.',
  'bad-device-key': 'Check the device public key; it must be 64 lowercase hex characters.',
  'malformed-envelope': 'Re-export the receipt from the device; its envelope is malformed.',
  'malformed-facts': 'Re-export the receipt from the device; its recorded facts are malformed.',
  'unsupported-version': 'Re-export the receipt from the device; this receipt uses an unsupported version.',
  usage: 'Pass verify --receipt <path> --device <64 lowercase hex>.',
  io: 'Check the receipt file path and try again.',
  'receipt-too-large': 'The receipt file is too large; re-export a single v1 receipt.',
});

class Refusal extends Error {
  constructor(reason) {
    super(reason);
    this.name = 'Refusal';
    this.reason = reason;
  }
}

function refuse(reason) {
  throw new Refusal(reason);
}

function refusal(reason) {
  return { accepted: false, reason, nextAction: NEXT_ACTION[reason] };
}

const byteLen = value => Buffer.byteLength(value, 'utf8');

function canonicalDigits(text) {
  return text === '0' || /^[1-9][0-9]*$/.test(text);
}

function record(name, value) {
  return `${name}=${byteLen(value)}:${value}\n`;
}

function assertKeys(object, allowed, reason) {
  if (object === null || typeof object !== 'object' || Array.isArray(object)) refuse(reason);
  for (const key of Object.keys(object)) {
    if (!allowed.has(key)) refuse(reason);
  }
}

function visibleId(value) {
  if (typeof value !== 'string') refuse('malformed-facts');
  const bytes = Buffer.from(value, 'utf8');
  if (bytes.length < 1 || bytes.length > ID_MAX_BYTES) refuse('malformed-facts');
  for (const byte of bytes) {
    if (byte < 0x21 || byte > 0x7e) refuse('malformed-facts');
  }
  return value;
}

function textValue(value, maxBytes) {
  if (typeof value !== 'string' || !value.isWellFormed()) refuse('malformed-facts');
  const length = byteLen(value);
  if (length < 1 || length > maxBytes) refuse('malformed-facts');
  return value;
}

// JSON numbers only: strings, floats, '+', leading zeros and out-of-range
// integers are all refused. BigInt bounds keep i32/u64 explicit.
function integerText(value, min, max) {
  if (typeof value !== 'number' || !Number.isSafeInteger(value)) refuse('malformed-facts');
  const integer = BigInt(value);
  if (integer < min || integer > max) refuse('malformed-facts');
  return integer.toString();
}

function optionalExit(value) {
  if (value === undefined || value === null) return { text: 'none', code: null };
  return { text: integerText(value, I32_MIN, I32_MAX), code: value };
}

function optionalDigest(value) {
  if (value === undefined || value === null) return null;
  if (typeof value !== 'string' || !/^[0-9a-f]{64}$/.test(value)) refuse('malformed-facts');
  return value;
}

function boolText(value) {
  if (typeof value !== 'boolean') refuse('malformed-facts');
  return value ? 'true' : 'false';
}

// Validate once, in one place, before any byte is emitted or trusted.
function normalizeFacts(input) {
  assertKeys(input, FACT_KEYS, 'malformed-facts');
  for (const key of REQUIRED_FACT_KEYS) {
    if (!Object.hasOwn(input, key)) refuse('malformed-facts');
  }
  // Refuse an unknown/full-output claim BEFORE any signature or field trust.
  if (typeof input.output_scope !== 'string' || !SCOPES.has(input.output_scope)) {
    refuse('unsupported-output-scope');
  }
  const digest = optionalDigest(input.output_sha256);
  if (input.output_scope === 'none' && digest !== null) refuse('full-output-claim');

  if (!Array.isArray(input.args) || input.args.length > MAX_ARGS) refuse('malformed-facts');
  const args = input.args.map(arg => textValue(arg, ARG_MAX_BYTES));
  const exit = optionalExit(input.exit_code);

  return {
    device_id: visibleId(input.device_id),
    run_id: visibleId(input.run_id),
    command: textValue(input.command, COMMAND_MAX_BYTES),
    args,
    exit_text: exit.text,
    exit_code: exit.code,
    timed_out: boolText(input.timed_out),
    duration_ms: integerText(input.duration_ms, 0n, U64_MAX),
    started_at_ms: integerText(input.started_at_ms, 0n, U64_MAX),
    stdout_bytes: integerText(input.stdout_bytes, 0n, U64_MAX),
    stderr_bytes: integerText(input.stderr_bytes, 0n, U64_MAX),
    output_sha256: digest === null ? 'none' : digest,
    output_scope: input.output_scope,
    truncated: boolText(input.truncated),
    requested_by: visibleId(input.requested_by),
    issued_at_ms: integerText(input.issued_at_ms, 0n, U64_MAX),
  };
}

function buildMessage(f) {
  return DOMAIN_LINE
    + record('device', f.device_id)
    + record('run', f.run_id)
    + record('command', f.command)
    + record('args', String(f.args.length))
    + f.args.map(arg => `${byteLen(arg)}:${arg}\n`).join('')
    + record('exit', f.exit_text)
    + record('timed_out', f.timed_out)
    + record('duration_ms', f.duration_ms)
    + record('started_at_ms', f.started_at_ms)
    + record('stdout_bytes', f.stdout_bytes)
    + record('stderr_bytes', f.stderr_bytes)
    + record('output_sha256', f.output_sha256)
    + record('output_scope', f.output_scope)
    + record('truncated', f.truncated)
    + record('requested_by', f.requested_by)
    + record('issued_at_ms', f.issued_at_ms);
}

/** Rebuild the exact fixed-order canonical byte message from receipt facts. */
export function canonicalMessage(facts) {
  return buildMessage(normalizeFacts(facts));
}

const EXPECTED_RECORDS = [
  'device', 'run', 'command', 'args', 'exit', 'timed_out', 'duration_ms',
  'started_at_ms', 'stdout_bytes', 'stderr_bytes', 'output_sha256',
  'output_scope', 'truncated', 'requested_by', 'issued_at_ms',
];

/**
 * Length-driven decoder. It finds the FIRST ':' after a record start, parses
 * the declared decimal byte count, consumes EXACTLY that many bytes as an
 * opaque value, then consumes one '\n' terminator. It never splits on '\n':
 * an embedded newline/colon/equals inside a value cannot forge a boundary.
 */
export function decodeCanonicalMessage(message) {
  const buffer = Buffer.isBuffer(message) ? message : Buffer.from(message, 'utf8');
  const lineEnd = buffer.indexOf(0x0a);
  if (lineEnd < 0 || buffer.subarray(0, lineEnd + 1).toString('utf8') !== DOMAIN_LINE) {
    refuse('malformed-facts');
  }
  let pos = lineEnd + 1;
  const records = [];
  const fields = {};
  const args = [];
  let argsRemaining = null;
  let expectedIndex = 0;

  while (pos < buffer.length) {
    const start = pos;
    const colon = buffer.indexOf(0x3a, start);
    if (colon < 0) refuse('malformed-facts');
    const prefix = buffer.toString('utf8', start, colon);
    const named = /^([a-z_][a-z0-9_]*)=([0-9]+)$/.exec(prefix);
    const bare = /^([0-9]+)$/.exec(prefix);
    if (!named && !bare) refuse('malformed-facts');
    const name = named ? named[1] : 'arg';
    const digits = named ? named[2] : bare[1];
    if (!canonicalDigits(digits)) refuse('malformed-facts');
    const length = Number(digits);
    if (!Number.isSafeInteger(length)) refuse('malformed-facts');

    const valueStart = colon + 1;
    const valueEnd = valueStart + length;
    if (valueEnd >= buffer.length || buffer[valueEnd] !== 0x0a) refuse('malformed-facts');
    const value = buffer.toString('utf8', valueStart, valueEnd);
    pos = valueEnd + 1;

    if (name === 'arg') {
      if (argsRemaining === null || argsRemaining <= 0) refuse('malformed-facts');
      args.push(value);
      argsRemaining -= 1;
    } else {
      if (name !== EXPECTED_RECORDS[expectedIndex]) refuse('malformed-facts');
      expectedIndex += 1;
      fields[name] = value;
      if (name === 'args') {
        if (!canonicalDigits(value)) refuse('malformed-facts');
        const count = Number(value);
        if (!Number.isSafeInteger(count) || count > MAX_ARGS) refuse('malformed-facts');
        argsRemaining = count;
      }
    }
    records.push({ name, value });
  }
  if (expectedIndex !== EXPECTED_RECORDS.length || argsRemaining !== 0) refuse('malformed-facts');
  return { domain: DOMAIN, records, fields, args };
}

function parseEnvelope(input) {
  if (input !== null && typeof input === 'object' && !Buffer.isBuffer(input)) return input;
  if (typeof input !== 'string' || input.length === 0) refuse('malformed-envelope');
  let text = input;
  if (/^[0-9a-fA-F]+$/.test(input) && input.length % 2 === 0) {
    const raw = Buffer.from(input, 'hex');
    if (!Buffer.from(raw.toString('utf8'), 'utf8').equals(raw)) refuse('malformed-envelope');
    text = raw.toString('utf8');
  }
  try {
    const parsed = JSON.parse(text);
    if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) refuse('malformed-envelope');
    return parsed;
  } catch (error) {
    if (error instanceof Refusal) throw error;
    refuse('malformed-envelope');
  }
}

function deviceKey(hex) {
  if (typeof hex !== 'string' || !/^[0-9a-f]{64}$/.test(hex)) refuse('bad-device-key');
  return createPublicKey({
    key: Buffer.concat([SPKI_PREFIX, Buffer.from(hex, 'hex')]),
    format: 'der',
    type: 'spki',
  });
}

function signatureBytes(hex) {
  // Uppercase hex is accepted on input (Rust T2 parity); it is not signed data.
  if (typeof hex !== 'string' || !/^[0-9a-fA-F]{128}$/.test(hex)) refuse('bad-signature');
  return Buffer.from(hex, 'hex');
}

function deriveState(exitCode, timedOut) {
  if (exitCode !== null) return exitCode === 0 && !timedOut ? 'succeeded' : 'failed';
  if (timedOut) return 'timed_out';
  return 'unknown';
}

/** Build the honest verdict sentence; unknown states can never say "succeeded". */
export function verdictSentence(verdict) {
  const clauses = {
    succeeded: 'The device signature is valid and confirms exit status 0: this run succeeded.',
    failed: 'The device signature is valid and confirms a non-zero exit status: this run failed.',
    timed_out: 'The device signature is valid and confirms the run timed out without an exit status.',
    unknown: UNKNOWN_SENTENCE,
  };
  const clause = verdict && Object.hasOwn(clauses, verdict.state) ? clauses[verdict.state] : UNKNOWN_SENTENCE;
  const integrity = verdict && verdict.outputIntegrity === 'preview-only'
    ? ' Only a bounded scrubbed preview was digested; the full output is not claimed.'
    : ' No output digest was recorded; no output integrity is claimed.';
  return clause + integrity;
}

/**
 * Verify an envelope (object, JSON text, or hex-encoded JSON bytes) against a
 * caller-supplied device id. Returns accepted verdict fields or a typed refusal.
 */
export function verifyEnvelope(envelopeHexOrObject, deviceIdHex) {
  try {
    const envelope = parseEnvelope(envelopeHexOrObject);
    assertKeys(envelope, ENVELOPE_KEYS, 'malformed-envelope');
    if (envelope.v !== 1) refuse('unsupported-version');

    const facts = normalizeFacts(envelope.facts); // refuses unknown scope/full claim first
    const key = deviceKey(deviceIdHex);
    const signature = signatureBytes(envelope.signature);
    const message = buildMessage(facts);
    decodeCanonicalMessage(message); // framing proof: values cannot forge records

    // The signature is checked before any recorded fact is given meaning.
    if (!cryptoVerify(null, Buffer.from(message, 'utf8'), key, signature)) {
      return refusal('bad-signature');
    }
    if (facts.device_id !== deviceIdHex) return refusal('wrong-device');

    const state = deriveState(facts.exit_code, facts.timed_out === 'true');
    const outputIntegrity = facts.output_scope === 'scrubbed-preview-v1' && facts.output_sha256 !== 'none'
      ? 'preview-only'
      : 'none';
    return {
      accepted: true,
      state,
      signature: 'verified',
      device_id: facts.device_id,
      run_id: facts.run_id,
      output_integrity: outputIntegrity,
      authorization: 'not-recorded-v1; see the audit',
      sentence: verdictSentence({ state, outputIntegrity }),
    };
  } catch (error) {
    if (error instanceof Refusal) return refusal(error.reason);
    return refusal('malformed-envelope');
  }
}

function emit(reason, stream, code) {
  stream.write(`${NEXT_ACTION[reason]}\n`);
  return code;
}

/**
 * Read a caller-chosen receipt with a hard 1 MiB cap. One extra byte is read as a sentinel so
 * "exactly at the cap" is accepted and "one byte over" is refused — never truncated, never parsed.
 * Strict UTF-8 decoding keeps replacement characters out of verifyEnvelope. On any refusal the
 * message is a fixed next-action sentence: no path, byte, command or digest is interpolated.
 * Returns the decoded text, or null after emitting the typed refusal.
 */
function readCapped(path) {
  let fd = null;
  try {
    fd = openSync(path, 'r');
    const buffer = Buffer.allocUnsafe(RECEIPT_READ_BYTES + 1);
    let read = 0;
    while (read < buffer.length) {
      const count = readSync(fd, buffer, read, buffer.length - read, null);
      if (count === 0) break;
      read += count;
    }
    if (read > RECEIPT_READ_BYTES) {
      emit('receipt-too-large', process.stderr, 2);
      return null;
    }
    return new TextDecoder('utf-8', { fatal: true }).decode(buffer.subarray(0, read));
  } catch {
    emit('io', process.stderr, 2);
    return null;
  } finally {
    if (fd !== null) {
      try {
        closeSync(fd);
      } catch {
        // A failed close must not replace the typed refusal already emitted.
      }
    }
  }
}

export function main(argv = process.argv.slice(2)) {
  // Bare invocation and every help spelling are usage refusals in BOTH CLIs: exit 2, one
  // next-action sentence on stderr, no verdict on stdout. Only a language-specific usage
  // text differs; the exit code, stream and silence on stdout do not.
  if (argv.length === 0 || argv[0] === '--help' || argv[0] === '-h' || argv[0] === 'help'
      || argv[0] !== 'verify') {
    return emit('usage', process.stderr, 2);
  }

  const options = {};
  let json = false;
  for (let i = 1; i < argv.length; i += 1) {
    const flag = argv[i];
    if (flag === '--json') {
      if (json) return emit('usage', process.stderr, 2);
      json = true;
      continue;
    }
    if (flag !== '--receipt' && flag !== '--device') return emit('usage', process.stderr, 2);
    if (i + 1 >= argv.length || argv[i + 1].startsWith('--')) return emit('usage', process.stderr, 2);
    options[flag.slice(2)] = argv[i + 1];
    i += 1;
  }
  if (!options.receipt || !options.device) return emit('usage', process.stderr, 2);

  const raw = readCapped(options.receipt);
  if (raw === null) return 2;
  const result = verifyEnvelope(raw, options.device);
  if (!result.accepted) return emit(result.reason, process.stderr, 1);

  // Verdict fields only — never facts.command, facts.args, a digest or a body. The CLI label is
  // `valid` to match the Rust CLI; the export API's `signature: 'verified'` is untouched.
  if (json) {
    // Keys are emitted in the same order as Rust's render_json (serde_json's sorted map), so the
    // two independent implementations produce byte-identical JSON for the same verdict.
    process.stdout.write(JSON.stringify({
      authorization: result.authorization,
      device_id: result.device_id,
      output_integrity: result.output_integrity,
      run_id: result.run_id,
      signature: 'valid',
      state: result.state,
      verdict: result.sentence,
    }) + '\n');
    return 0;
  }
  process.stdout.write([
    result.sentence,
    `state: ${result.state}`,
    'signature: valid',
    `device_id: ${result.device_id}`,
    `run_id: ${result.run_id}`,
    `output_integrity: ${result.output_integrity}`,
    `authorization: ${result.authorization}`,
  ].join('\n') + '\n');
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main();
}
