// Independent offline verifier tests — no Chromium, no Rust, no device key file.
// The fixtures below are generated in-process from a fixed TEST seed ([0x5a; 32])
// with node:crypto; they contain no real device identity or secret.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash, createPrivateKey, createPublicKey, sign as cryptoSign } from 'node:crypto';
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';

import {
  canonicalMessage,
  decodeCanonicalMessage,
  verifyEnvelope,
  verdictSentence,
} from './verify-receipt.mjs';
import * as verifierModule from './verify-receipt.mjs';

const CLI = new URL('./verify-receipt.mjs', import.meta.url).pathname;
const PKCS8_PREFIX = Buffer.from('302e020100300506032b657004220420', 'hex');
const TEST_SEED = Buffer.alloc(32, 0x5a);
const TEST_PRIVATE_KEY = createPrivateKey({
  key: Buffer.concat([PKCS8_PREFIX, TEST_SEED]),
  format: 'der',
  type: 'pkcs8',
});
const TEST_SPKI = createPublicKey(TEST_PRIVATE_KEY).export({ format: 'der', type: 'spki' });
const DEVICE_ID = TEST_SPKI.subarray(-32).toString('hex'); // 32 raw Ed25519 public-key bytes
const DIGEST = createHash('sha256').update('2:ab1:c', 'utf8').digest('hex');

function facts(overrides = {}) {
  return {
    device_id: DEVICE_ID,
    run_id: 'run-t5-001',
    command: 'echo one\necho two Bearer srm_secret',
    args: ['--flag', 'value'],
    exit_code: 0,
    timed_out: false,
    duration_ms: 1200,
    started_at_ms: 1700000000000,
    stdout_bytes: 42,
    stderr_bytes: 7,
    output_sha256: DIGEST,
    output_scope: 'scrubbed-preview-v1',
    truncated: true,
    requested_by: '-',
    issued_at_ms: 1700000000123,
    ...overrides,
  };
}

// A structurally valid v1 envelope whose signature is over the facts as built.
function signedEnvelope(factOverrides = {}) {
  const f = facts(factOverrides);
  return {
    v: 1,
    facts: f,
    signature: cryptoSign(null, Buffer.from(canonicalMessage(f), 'utf8'), TEST_PRIVATE_KEY).toString('hex'),
  };
}

function runCli(envelope, { device = DEVICE_ID, omitDevice = false, writeEnvelope = true } = {}) {
  const dir = mkdtempSync(path.join(tmpdir(), 'verify-receipt-t5-'));
  try {
    const receiptPath = path.join(dir, 'receipt.json');
    if (writeEnvelope) {
      writeFileSync(receiptPath, typeof envelope === 'string' ? envelope : JSON.stringify(envelope), 'utf8');
    }
    const args = [CLI, 'verify', '--receipt', receiptPath];
    if (!omitDevice) args.push('--device', device);
    return spawnSync(process.execPath, args, { encoding: 'utf8', timeout: 15000 });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

// This harness preloads an undici notice on every node child; it is not CLI
// output, so strip it before asserting on the verifier's own lines.
function stripPreload(text) {
  return text.split('\n').filter(line => !line.startsWith('[preload]')).join('\n');
}

function cliOutput(result) {
  return stripPreload(result.stdout + result.stderr);
}

test('a_verified_envelope_prints_state_and_no_command', () => {
  const envelope = signedEnvelope();
  const direct = verifyEnvelope(envelope, DEVICE_ID);
  assert.equal(direct.accepted, true);
  assert.equal(direct.signature, 'verified');
  assert.equal(direct.state, 'succeeded');
  assert.equal(direct.output_integrity, 'preview-only');

  const { status, stdout, stderr } = runCli(envelope);
  assert.equal(status, 0, stderr);
  assert.match(stdout, /^state: succeeded$/m);
  // The CLI label is aligned with Rust; the API value below stays 'verified'.
  assert.match(stdout, /^signature: valid$/m);
  assert.match(stdout, /^device_id: [0-9a-f]{64}$/m);
  assert.match(stdout, /^output_integrity: preview-only$/m);
  assert.match(stdout, /^authorization: not-recorded-v1; see the audit$/m);
  // No command, args, digest or output body may reach stdout/stderr.
  assert.doesNotMatch(stdout + stderr, /Bearer|srm_secret|echo one|echo two|--flag|value/);
  assert.doesNotMatch(stdout + stderr, new RegExp(DIGEST));
});

test('a_tampered_field_is_refused_by_the_node_verifier', () => {
  const envelope = signedEnvelope();
  const tampered = structuredClone(envelope);
  tampered.facts.command = tampered.facts.command.replace('echo', 'Echo'); // one byte

  const direct = verifyEnvelope(tampered, DEVICE_ID);
  assert.equal(direct.accepted, false);
  assert.equal(direct.reason, 'bad-signature');

  const { status, stdout, stderr } = runCli(tampered);
  assert.equal(status, 1);
  const out = cliOutput({ stdout, stderr });
  assert.match(out, /re-export the receipt from the device/i);
  assert.doesNotMatch(out, /Bearer|srm_secret|Echo one|echo one|--flag/);
  assert.doesNotMatch(out, new RegExp(DIGEST));
  assert.equal(out.trim().split('\n').length, 1, 'exactly one refusal line');
  assert.match(out.trim(), /^[^.!?]+\.$/, 'exactly one next-action sentence');
});

test('a_full_output_claim_from_the_node_cli_is_refused', () => {
  // scope=full is refused before any signature check, so the reason is specific.
  const fullScope = signedEnvelope();
  fullScope.facts.output_scope = 'full';
  const scopeResult = verifyEnvelope(fullScope, DEVICE_ID);
  assert.equal(scopeResult.accepted, false);
  assert.equal(scopeResult.reason, 'unsupported-output-scope');

  const cliScope = runCli(fullScope);
  assert.equal(cliScope.status, 1);
  const scopeOut = cliOutput(cliScope);
  assert.match(scopeOut, /scrubbed-preview-v1/);
  assert.doesNotMatch(scopeOut, /succeeded/i);

  // The other full-output shape: scope=none with a digest present. It cannot
  // be signed by canonicalMessage, so change the scope after signing.
  const noneWithDigest = signedEnvelope();
  noneWithDigest.facts.output_scope = 'none';
  const claimResult = verifyEnvelope(noneWithDigest, DEVICE_ID);
  assert.equal(claimResult.accepted, false);
  assert.equal(claimResult.reason, 'full-output-claim');
  assert.equal(runCli(noneWithDigest).status, 1);

  // A valid scope=none receipt with no digest is accepted but claims no integrity.
  const honestNone = signedEnvelope({ output_scope: 'none', output_sha256: null });
  const honest = verifyEnvelope(honestNone, DEVICE_ID);
  assert.equal(honest.accepted, true);
  assert.equal(honest.output_integrity, 'none');
  assert.doesNotMatch(honest.sentence, /was digested/);
});

test('an_unknown_state_is_never_printed_as_success', () => {
  const envelope = signedEnvelope({ exit_code: null, timed_out: false });
  const direct = verifyEnvelope(envelope, DEVICE_ID);
  assert.equal(direct.accepted, true);
  assert.equal(direct.state, 'unknown');
  assert.match(direct.sentence, /not confirmed/);
  assert.doesNotMatch(direct.sentence.toLowerCase(), /succeeded/);
  assert.equal(verdictSentence({ state: 'unknown', outputIntegrity: 'preview-only' }), direct.sentence);

  const { status, stdout, stderr } = runCli(envelope);
  assert.equal(status, 0, stderr);
  assert.match(stdout, /^state: unknown$/m);
  assert.match(stdout + stderr, /not confirmed/);
  assert.doesNotMatch((stdout + stderr).toLowerCase(), /succeeded/);
});

test('exit_codes_are_0_1_2', () => {
  const verified = runCli(signedEnvelope());
  assert.equal(verified.status, 0, verified.stderr);

  const tampered = signedEnvelope();
  tampered.facts.run_id = 'run-t5-002'; // one-field tamper
  assert.equal(runCli(tampered).status, 1);

  const missingDevice = runCli(signedEnvelope(), { omitDevice: true });
  assert.equal(missingDevice.status, 2);

  const badSubcommand = spawnSync(
    process.execPath,
    [CLI, 'scan', '--receipt', 'unused.json', '--device', DEVICE_ID],
    { encoding: 'utf8', timeout: 15000 },
  );
  assert.equal(badSubcommand.status, 2);

  const bareInvocation = spawnSync(process.execPath, [CLI], { encoding: 'utf8', timeout: 15000 });
  assert.equal(bareInvocation.status, 2);

  const missingFile = runCli(signedEnvelope(), { writeEnvelope: false });
  assert.equal(missingFile.status, 2);
  assert.doesNotMatch(missingFile.stdout + missingFile.stderr, /verify-receipt-t5-/, 'no path echoed');

  // F1: an unsupported version must refuse with a real next-action sentence,
  // never the literal string "undefined", and never echo a fact or a byte.
  const wrongVersion = signedEnvelope();
  wrongVersion.v = 2;
  const v2Direct = verifyEnvelope(wrongVersion, DEVICE_ID);
  assert.equal(v2Direct.accepted, false);
  assert.equal(v2Direct.reason, 'unsupported-version');
  assert.equal(typeof v2Direct.nextAction, 'string');
  assert.match(v2Direct.nextAction, /re-export the receipt from the device/i);

  const v2Cli = runCli(wrongVersion);
  assert.equal(v2Cli.status, 1);
  const v2Out = cliOutput(v2Cli);
  assert.match(v2Out, /re-export the receipt from the device/i);
  assert.doesNotMatch(v2Out, /undefined/);
  assert.doesNotMatch(v2Out, /Bearer|srm_secret|echo one|echo two|--flag/);
  assert.doesNotMatch(v2Out, new RegExp(DIGEST));
  assert.equal(v2Out.trim().split('\n').length, 1, 'exactly one refusal line');
  assert.match(v2Out.trim(), /^[^.!?]+\.$/, 'exactly one next-action sentence');
});

test('a_length_driven_decoder_never_splits_on_an_embedded_delimiter', () => {
  const adversarial = facts({
    command: 'line1\nline2:x=1\ttab',
    args: ['a\nb:c', 'plain'],
  });
  const message = canonicalMessage(adversarial);
  assert.equal(message, canonicalMessage(adversarial), 'deterministic bytes');

  const decoded = decodeCanonicalMessage(message);
  assert.equal(decoded.domain, 'summrise-receipt-v1');
  assert.equal(decoded.fields.command, adversarial.command);
  assert.deepEqual(decoded.args, adversarial.args);
  assert.equal(decoded.records.filter(record => record.name === 'command').length, 1);
  assert.equal(decoded.records.filter(record => record.name === 'arg').length, 2);
  assert.equal(decoded.fields.exit, '0');
  assert.equal(decoded.fields.output_scope, 'scrubbed-preview-v1');

  // The same adversarial bytes are verifiable end to end.
  const direct = verifyEnvelope(signedEnvelope({
    command: 'line1\nline2:x=1\ttab',
    args: ['a\nb:c', 'plain'],
  }), DEVICE_ID);
  assert.equal(direct.accepted, true);
  assert.equal(direct.signature, 'verified');
});

// Cross-language parity fixture (Task 6). The envelope is signed ONCE by Rust and committed;
// no test signs at runtime. Node rebuilds the canonical bytes independently, so any drift in
// record order, byte-length prefixes or value spelling fails against this pinned hex.
const COMMITTED_FIXTURE = new URL('./fixtures/receipt-v1.json', import.meta.url);
const PINNED_CANONICAL_MESSAGE_HEX = '73756d6d726973652d726563656970742d76310a6465766963653d36343a306437353530373534653038303061356432333765656635383236303335373636623962336535613135383638613934306162323839393538373838653362300a72756e3d32313a72756e2d74362d63726f73732d6c616e67756167650a636f6d6d616e643d31373a6563686f206f6e650a6563686f2074776f0a617267733d313a320a353a610a623a630a353a706c61696e0a657869743d313a300a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d343a313230300a737461727465645f61745f6d733d31333a313730303030303030303030300a7374646f75745f62797465733d343a393939390a7374646572725f62797465733d313a330a6f75747075745f7368613235363d36343a306663336666343836326535396631306665663863626463623532343139376436616166346635393131656233343666636666363135666437323034306434370a6f75747075745f73636f70653d31393a73637275626265642d707265766965772d76310a7472756e63617465643d343a747275650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d31333a313730303030303030303132330a';
const PINNED_SIGNATURE = '95753c79d3bf3e09ec988ad5f795721a7b6a5fb890097915b51295d4db8c6bcd7a992af2d98b6fba7fb83864ccf0a609a7edc68ad13d05e1f2f394beb58f7909';

test('the_committed_fixture_verifies_in_both_languages', () => {
  const raw = readFileSync(COMMITTED_FIXTURE, 'utf8');
  const fixture = JSON.parse(raw);

  assert.equal(fixture.v, 1);
  assert.equal(fixture.facts.device_id, DEVICE_ID);
  assert.equal(fixture.signature, PINNED_SIGNATURE);
  assert.equal(fixture.signature.length, 128);
  assert.match(fixture.signature, /^[0-9a-f]{128}$/);

  // Node's independent canonicalizer must produce the exact bytes Rust signed.
  const message = canonicalMessage(fixture.facts);
  assert.equal(Buffer.from(message, 'utf8').toString('hex'), PINNED_CANONICAL_MESSAGE_HEX);

  // The signed assertion is verified with the caller-supplied public key alone.
  const verdict = verifyEnvelope(fixture, fixture.facts.device_id);
  assert.equal(verdict.accepted, true, JSON.stringify(verdict));
  assert.equal(verdict.signature, 'verified');
  assert.equal(verdict.state, 'succeeded');
  assert.equal(verdict.output_integrity, 'preview-only');
  assert.equal(verdict.device_id, DEVICE_ID);

  // Decoder round-trip: values containing '=', ':', '\n' stay one command record and exactly two
  // arg records; the length-driven decoder never splits on an embedded delimiter.
  const decoded = decodeCanonicalMessage(message);
  assert.equal(decoded.domain, 'summrise-receipt-v1');
  assert.equal(decoded.fields.command, fixture.facts.command);
  assert.deepEqual(decoded.args, fixture.facts.args);
  assert.equal(decoded.records.filter(record => record.name === 'command').length, 1);
  assert.equal(decoded.records.filter(record => record.name === 'arg').length, fixture.facts.args.length);

  // The fixture is a pure v1 envelope: it carries no seed, path or scrubbed preview bytes.
  assert.doesNotMatch(raw, /Bearer|srm_|\/home\//);
});

// Canonical-only byte edges that cannot all fit in one signed fixture. These are the SAME hex
// strings pinned by Rust's receipt_wire.rs: no signing, no key, pure byte parity.
const VECTOR_ZERO_ARGS_HEX = '73756d6d726973652d726563656970742d76310a6465766963653d31363a74362d766563746f722d6465766963650a72756e3d31333a74362d766563746f722d72756e0a636f6d6d616e643d363a766563746f720a617267733d313a300a657869743d313a300a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d313a310a737461727465645f61745f6d733d313a320a7374646f75745f62797465733d313a330a7374646572725f62797465733d313a340a6f75747075745f7368613235363d343a6e6f6e650a6f75747075745f73636f70653d343a6e6f6e650a7472756e63617465643d353a66616c73650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d313a350a';
const VECTOR_TEN_ARGS_HEX = '73756d6d726973652d726563656970742d76310a6465766963653d31363a74362d766563746f722d6465766963650a72756e3d31333a74362d766563746f722d72756e0a636f6d6d616e643d363a766563746f720a617267733d323a31300a323a61300a323a61310a323a61320a323a61330a323a61340a323a61350a323a61360a323a61370a323a61380a323a61390a657869743d313a300a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d313a310a737461727465645f61745f6d733d313a320a7374646f75745f62797465733d313a330a7374646572725f62797465733d313a340a6f75747075745f7368613235363d343a6e6f6e650a6f75747075745f73636f70653d343a6e6f6e650a7472756e63617465643d353a66616c73650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d313a350a';
const VECTOR_I32_MIN_HEX = '73756d6d726973652d726563656970742d76310a6465766963653d31363a74362d766563746f722d6465766963650a72756e3d31333a74362d766563746f722d72756e0a636f6d6d616e643d363a766563746f720a617267733d313a310a313a780a657869743d31313a2d323134373438333634380a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d313a310a737461727465645f61745f6d733d313a320a7374646f75745f62797465733d313a330a7374646572725f62797465733d313a340a6f75747075745f7368613235363d343a6e6f6e650a6f75747075745f73636f70653d343a6e6f6e650a7472756e63617465643d353a66616c73650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d313a350a';
const VECTOR_ABSENT_OPTIONALS_HEX = '73756d6d726973652d726563656970742d76310a6465766963653d31363a74362d766563746f722d6465766963650a72756e3d31333a74362d766563746f722d72756e0a636f6d6d616e643d363a766563746f720a617267733d313a310a313a780a657869743d343a6e6f6e650a74696d65645f6f75743d353a66616c73650a6475726174696f6e5f6d733d313a310a737461727465645f61745f6d733d313a320a7374646f75745f62797465733d313a330a7374646572725f62797465733d313a340a6f75747075745f7368613235363d343a6e6f6e650a6f75747075745f73636f70653d343a6e6f6e650a7472756e63617465643d353a66616c73650a7265717565737465645f62793d313a2d0a6973737565645f61745f6d733d313a350a';

const vectorFacts = (overrides = {}) => ({
  device_id: 't6-vector-device',
  run_id: 't6-vector-run',
  command: 'vector',
  args: ['x'],
  exit_code: 0,
  timed_out: false,
  duration_ms: 1,
  started_at_ms: 2,
  stdout_bytes: 3,
  stderr_bytes: 4,
  output_sha256: null,
  output_scope: 'none',
  truncated: false,
  requested_by: '-',
  issued_at_ms: 5,
  ...overrides,
});

test('canonical_only_vectors_pin_the_cross_language_byte_edges', () => {
  const vectors = [
    ['zero args', vectorFacts({ args: [] }), VECTOR_ZERO_ARGS_HEX],
    ['ten args', vectorFacts({ args: Array.from({ length: 10 }, (_, i) => `a${i}`) }), VECTOR_TEN_ARGS_HEX],
    ['i32::MIN exit', vectorFacts({ exit_code: -2147483648 }), VECTOR_I32_MIN_HEX],
    ['absent optionals', vectorFacts({ exit_code: null, output_sha256: null }), VECTOR_ABSENT_OPTIONALS_HEX],
  ];
  for (const [name, facts, hex] of vectors) {
    assert.equal(Buffer.from(canonicalMessage(facts), 'utf8').toString('hex'), hex, name);
  }
});

// Task 7: honesty and privacy gate. These assertions are black-box on both streams and cover the
// success, refusal and usage paths; no fixture here carries a real identity, seed or host path.

test('the node verifier never prints a command or output body', () => {
  const raw = readFileSync(COMMITTED_FIXTURE, 'utf8');
  const fixture = JSON.parse(raw);

  // The committed fixture deliberately has a multiline command and an arg holding both a newline
  // and a colon, so an echoed fact could not hide quietly on one output line.
  assert.equal(fixture.facts.command, 'echo one\necho two');
  assert.ok(fixture.facts.args.some(arg => arg.includes('\n') && arg.includes(':')));

  const result = spawnSync(
    process.execPath,
    [CLI, 'verify', '--receipt', COMMITTED_FIXTURE.pathname, '--device', DEVICE_ID],
    { encoding: 'utf8', timeout: 15000 },
  );
  assert.equal(result.status, 0, cliOutput(result));
  const out = cliOutput(result);

  // Exactly the documented lines, in the Rust order: sentence first, then six named fields.
  const lines = out.trimEnd().split('\n');
  assert.equal(lines.length, 7, out);
  assert.match(lines[0], /^The device signature is valid/);
  assert.match(lines[1], /^state: succeeded$/);
  assert.match(lines[2], /^signature: valid$/);
  assert.match(lines[3], /^device_id: [0-9a-f]{64}$/);
  assert.match(lines[4], /^run_id: /);
  assert.match(lines[5], /^output_integrity: preview-only$/);
  assert.match(lines[6], /^authorization: not-recorded-v1; see the audit$/);
  assert.ok(!out.includes('[preload]'), 'no harness notice in the verifier output');

  for (const needle of [
    fixture.facts.command,
    'echo one',
    'echo two',
    'a\nb:c',
    'plain',
    fixture.facts.output_sha256,
    fixture.signature,
    'Bearer',
    'srm_',
    '/home/',
    '/tmp/',
    TEST_SEED.toString('hex'),
  ]) {
    assert.ok(!out.includes(needle), `leaked ${JSON.stringify(needle)}: ${out}`);
  }

  // A refusal on a secret-bearing tampered copy is equally silent: no command, path or digest.
  const dir = mkdtempSync(path.join(tmpdir(), 'verify-receipt-t7-'));
  try {
    const tampered = structuredClone(fixture);
    tampered.facts.command = `${fixture.facts.command} Bearer srm_secret /tmp/leak.log`;
    const tamperedPath = path.join(dir, 'tampered.json');
    writeFileSync(tamperedPath, JSON.stringify(tampered), 'utf8');
    const refusal = spawnSync(
      process.execPath,
      [CLI, 'verify', '--receipt', tamperedPath, '--device', DEVICE_ID],
      { encoding: 'utf8', timeout: 15000 },
    );
    assert.equal(refusal.status, 1);
    const refusalOut = cliOutput(refusal);
    for (const needle of [
      'echo one', 'echo two', 'Bearer', 'srm_secret', '/tmp/leak.log',
      tampered.facts.output_sha256, tamperedPath, dir,
    ]) {
      assert.ok(
        !refusalOut.includes(needle),
        `refusal leaked ${JSON.stringify(needle)}: ${refusalOut}`,
      );
    }
    assert.match(refusalOut, /re-export the receipt from the device/i);
    assert.equal(refusalOut.trim().split('\n').length, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('a console-only claim cannot be signed', () => {
  // The module exports verification only: there is no signing function to call.
  assert.deepEqual(Object.keys(verifierModule).sort(), [
    'canonicalMessage',
    'decodeCanonicalMessage',
    'main',
    'verdictSentence',
    'verifyEnvelope',
  ]);

  const help = spawnSync(process.execPath, [CLI, '--help'], { encoding: 'utf8', timeout: 15000 });
  // Usage is a refusal in both CLIs: exit 2, next-action sentence on stderr, no stdout verdict.
  assert.equal(help.status, 2);
  assert.equal(stripPreload(help.stdout), '');
  assert.match(help.stderr, /verify --receipt/);

  const source = readFileSync(CLI, 'utf8');
  const dir = mkdtempSync(path.join(tmpdir(), 'verify-receipt-t7-'));
  try {
    const receiptPath = path.join(dir, 'receipt.json');
    writeFileSync(receiptPath, readFileSync(COMMITTED_FIXTURE, 'utf8'), 'utf8');
    for (const flag of ['--sign', '--key', '--secret']) {
      assert.ok(!source.includes(flag), `${flag} is present in the CLI source`);
      assert.ok(!help.stderr.includes(flag), `${flag} is advertised by --help`);
      const before = readdirSync(dir).sort();
      const result = spawnSync(
        process.execPath,
        [CLI, 'verify', '--receipt', receiptPath, '--device', DEVICE_ID, flag, 'claim.json'],
        { encoding: 'utf8', timeout: 15000 },
      );
      assert.equal(result.status, 2, `${flag} must be a usage error: ${cliOutput(result)}`);
      assert.deepEqual(readdirSync(dir).sort(), before, `${flag} produced a receipt file`);
      const out = cliOutput(result);
      assert.match(out, /Pass verify --receipt/);
      for (const needle of ['echo one', 'echo two', 'Bearer', 'srm_', '/home/', '/tmp/', dir]) {
        assert.ok(!out.includes(needle), `${flag} leaked ${JSON.stringify(needle)}: ${out}`);
      }
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

// T8-F1: bounded receipt reads. The cap is 1 MiB in both verifiers; an over-cap, invalid-UTF-8
// or missing file is a typed refusal on stderr with exit 2 and never a verdict on stdout.
const RECEIPT_READ_BYTES = 1024 * 1024;

function runRawCli(args) {
  return spawnSync(process.execPath, [CLI, ...args], { encoding: 'utf8', timeout: 15000 });
}

test('an_oversized_receipt_exits_2_without_a_verdict_in_node', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'verify-receipt-cap-'));
  try {
    const receipt = path.join(dir, 'receipt.json');
    const body = JSON.stringify(signedEnvelope());
    writeFileSync(receipt, body + ' '.repeat(RECEIPT_READ_BYTES + 1), 'utf8');
    const result = runRawCli(['verify', '--receipt', receipt, '--device', DEVICE_ID]);
    assert.equal(result.status, 2);
    assert.equal(stripPreload(result.stdout), '');
    assert.match(result.stderr, /too large/);
    assert.ok(!result.stderr.includes(receipt), 'no path in the refusal');
    assert.ok(!result.stderr.includes(DIGEST), 'no digest in the refusal');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('a_capped_receipt_still_verifies_in_node', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'verify-receipt-cap-exact-'));
  try {
    const receipt = path.join(dir, 'receipt.json');
    const body = JSON.stringify(signedEnvelope());
    const padding = RECEIPT_READ_BYTES - Buffer.byteLength(body, 'utf8');
    assert.ok(padding >= 0);
    writeFileSync(receipt, body + ' '.repeat(padding), 'utf8');
    const result = runRawCli(['verify', '--receipt', receipt, '--device', DEVICE_ID]);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /^state: succeeded$/m);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('an_invalid_utf8_receipt_is_refused_without_bytes_in_node', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'verify-receipt-utf8-'));
  try {
    const receipt = path.join(dir, 'receipt.json');
    writeFileSync(receipt, Buffer.from([0xff, 0xfe]));
    const result = runRawCli(['verify', '--receipt', receipt, '--device', DEVICE_ID]);
    assert.equal(result.status, 2);
    assert.equal(stripPreload(result.stdout), '');
    assert.match(result.stderr, /Check the receipt file path/);
    assert.ok(!result.stderr.includes(receipt), 'no path in the refusal');
    assert.ok(!result.stderr.includes('\ufffd'), 'no replacement character in the refusal');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('a_missing_receipt_is_refused_with_a_typed_sentence_in_node', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'verify-receipt-missing-'));
  try {
    const receipt = path.join(dir, 'absent.json');
    const result = runRawCli(['verify', '--receipt', receipt, '--device', DEVICE_ID]);
    assert.equal(result.status, 2);
    assert.equal(stripPreload(result.stdout), '');
    assert.match(result.stderr, /Check the receipt file path/);
    assert.ok(!result.stderr.includes(receipt), 'no path in the refusal');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('usage_exits_2_on_stderr_in_node', () => {
  for (const argv of [[], ['--help'], ['-h'], ['help'], ['scan']]) {
    const result = runRawCli(argv);
    assert.equal(result.status, 2, JSON.stringify(argv));
    assert.equal(stripPreload(result.stdout), '', JSON.stringify(argv));
    assert.ok(result.stderr.trim().length > 0, JSON.stringify(argv));
  }
});

test('the_node_json_shape_uses_the_rust_field_names', () => {
  const result = runRawCli([
    'verify', '--receipt', COMMITTED_FIXTURE.pathname, '--device', DEVICE_ID, '--json',
  ]);
  assert.equal(result.status, 0, result.stderr);
  const parsed = JSON.parse(stripPreload(result.stdout));
  assert.deepEqual(Object.keys(parsed).sort(), [
    'authorization', 'device_id', 'output_integrity', 'run_id', 'signature', 'state', 'verdict',
  ]);
  assert.equal(parsed.state, 'succeeded');
  assert.equal(parsed.signature, 'valid', 'the CLI label matches Rust');
  assert.equal(parsed.device_id, DEVICE_ID);
  assert.equal(parsed.output_integrity, 'preview-only');
  assert.equal(parsed.authorization, 'not-recorded-v1; see the audit');
  assert.match(parsed.verdict, /^The device signature is valid/);
  // The export API value is deliberately NOT changed by the CLI label alignment.
  const direct = verifyEnvelope(JSON.parse(readFileSync(COMMITTED_FIXTURE, 'utf8')), DEVICE_ID);
  assert.equal(direct.signature, 'verified');
});

test('honest_verdicts_survive_the_input_hardening_in_node', () => {
  const unknown = runCli(signedEnvelope({ exit_code: null, timed_out: false }));
  assert.equal(unknown.status, 0, unknown.stderr);
  assert.match(unknown.stdout + unknown.stderr, /not confirmed/);
  assert.doesNotMatch((unknown.stdout + unknown.stderr).toLowerCase(), /succeeded/);

  const tampered = signedEnvelope();
  tampered.facts.command = tampered.facts.command.replace('echo', 'Echo');
  const refused = runCli(tampered);
  assert.equal(refused.status, 1);
  assert.equal(stripPreload(refused.stdout), '');
  assert.match(cliOutput(refused), /re-export the receipt from the device/i);
});
