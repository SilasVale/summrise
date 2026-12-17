#!/usr/bin/env python3
"""Build the config JSON consumed by finalize-release.py, deterministically.

This is the checked-in replacement for the release lane's offline
``build-finalize-config.py`` from the removed 2.1.0 finalize procedure (git history).
The finalizer's pins are never changed here: trusted helper/signer paths and
pins are read from the finalizer module given by ``--finalizer`` (default: the
sibling ``finalize-release.py``), live-checked against the files on disk, and
the finished config is passed through the finalizer's own ``validate_config``
(and ``validate_mapping`` when a mapping block is built) before anything is
written. Every other value is either an explicit command-line input or derived
from an explicit input file (the signed inventory, the draft asset list, the
mapping receipt, a public-key file, the pointer file). A missing or
inconsistent input is an explicit error naming the input; nothing is invented.

Output is deterministic: ``json.dumps(..., sort_keys=True, indent=2)`` plus a
trailing newline, so identical inputs produce identical bytes and the
``--config-sha256-out`` sidecar (64 hex + newline) re-pins identically.

Default state is HOLD: ``go`` is ``false`` unless ``--go`` is passed, matching
the S2 workflow where GO is flipped (and the config re-pinned) only on an
explicit Lead decision.
"""
import argparse
import hashlib
import importlib.util
import json
import re
import subprocess
import sys
from pathlib import Path


class BuilderRefusal(Exception):
    pass


def need(value, message):
    if not value:
        raise BuilderRefusal(message)


SEMVER = r'(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)'
HEX40 = r'[0-9a-f]{40}'
HEX64 = r'[0-9a-f]{64}'


def pin_file(path):
    """finalizer.pin's contract: a non-symlink regular file -> {sha256, bytes}."""
    digest = hashlib.sha256()
    total = 0
    with Path(path).open('rb') as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b''):
            digest.update(chunk)
            total += len(chunk)
    return {'sha256': digest.hexdigest(), 'bytes': total}


def require_file(path, label):
    p = Path(path)
    need(p.is_file() and not p.is_symlink(),
         f'{label} is missing or not a regular file: {p}')
    return p


def require_dir(path, label):
    p = Path(path)
    need(p.is_dir() and not p.is_symlink(),
         f'{label} is missing or not a directory: {p}')
    return p


def read_json(path, label):
    p = require_file(path, label)
    try:
        return json.loads(p.read_bytes())
    except Exception:
        raise BuilderRefusal(f'{label} is not valid JSON: {p}') from None


def load_finalizer(path):
    p = Path(path)
    need(p.is_file(), f'finalizer is missing: {p}')
    spec = importlib.util.spec_from_file_location('finalize_release_for_builder', p)
    module = importlib.util.module_from_spec(spec)
    try:
        spec.loader.exec_module(module)
    except Exception as error:
        raise BuilderRefusal(f'finalizer cannot be loaded: {p} ({type(error).__name__})') from None
    for name in ('ORIGIN', 'TRUSTED_HELPER', 'TRUSTED_HELPER_SHA',
                 'TRUSTED_CLI', 'TRUSTED_CLI_SHA', 'TRUSTED_CLI_BYTES',
                 'MAX_BYTES', 'validate_config', 'validate_mapping', 'names'):
        need(hasattr(module, name), f'finalizer does not provide {name}: {p}')
    return module


def derive_repository(checkout):
    """Derive owner/repo from the checkout's own GitHub origin; never guess."""
    try:
        result = subprocess.run(
            ['git', '-C', str(checkout), 'remote', 'get-url', 'origin'],
            capture_output=True, timeout=15)
    except Exception:
        return None
    if result.returncode != 0:
        return None
    url = result.stdout.decode('utf-8', 'replace').strip()
    match = re.fullmatch(
        r'(?:https://github\.com/|git@github\.com:)([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+?)(?:\.git)?',
        url)
    return f'{match.group(1)}/{match.group(2)}' if match else None


def read_public_key(value, file_path, label):
    """A public key is one lowercase 64-hex token, given directly or via a file."""
    candidates = []
    if value is not None:
        if re.fullmatch(HEX64, value):
            candidates.append(value)
        elif Path(value).is_file():
            text = require_file(value, label + ' file').read_text().strip()
            need(re.fullmatch(HEX64, text), f'{label} file does not hold one 64-hex key: {value}')
            candidates.append(text)
        else:
            raise BuilderRefusal(
                f'{label} is neither a 64-hex key nor an existing key file: {value}')
    if file_path is not None:
        text = require_file(file_path, label + ' file').read_text().strip()
        need(re.fullmatch(HEX64, text),
             f'{label} file does not hold one 64-hex key: {file_path}')
        candidates.append(text)
    need(candidates, f'missing {label}: pass its 64-hex value or key file')
    need(all(candidate == candidates[0] for candidate in candidates),
         f'{label} value and key file disagree')
    return candidates[0]


def parse_sha256_map(path, label='SHA256SUMS map'):
    p = require_file(path, label)
    out = {}
    for lineno, line in enumerate(p.read_text().splitlines(), 1):
        if not line.strip():
            continue
        fields = line.split()
        need(len(fields) == 2 and re.fullmatch(HEX64, fields[0]),
             f'{label} line {lineno} is not "<sha256> <name>": {line!r}')
        name = fields[1].lstrip('*')
        need(name not in out, f'{label} duplicates {name}')
        out[name] = fields[0]
    return out


def build_assets(rows, finalizer, version, channel):
    need(isinstance(rows, list), 'assets input is not a JSON list of asset rows')
    out = []
    ids = set()
    seen = set()
    for row in rows:
        need(isinstance(row, dict), 'assets input row is not an object')
        for key in ('id', 'name', 'size', 'state'):
            need(key in row, f'assets input row is missing {key}: {row!r}')
        ident, name, size, state = row['id'], row['name'], row['size'], row['state']
        need(type(ident) is int and ident > 0 and ident not in ids,
             f'assets input has a duplicate/invalid id: {ident!r}')
        need(isinstance(name, str) and re.fullmatch(r'[A-Za-z0-9_.-]+', name)
             and name not in seen and name not in ('.', '..'),
             f'assets input has a duplicate/invalid name: {name!r}')
        need(type(size) is int and 0 < size <= finalizer.MAX_BYTES and state == 'uploaded',
             f'assets input has invalid bytes/state for {name}: size={size!r} state={state!r}')
        ids.add(ident)
        seen.add(name)
        clean = {'id': ident, 'name': name, 'size': size, 'state': state}
        if 'sha256' in row:
            need(isinstance(row['sha256'], str) and re.fullmatch(HEX64, row['sha256']),
                 f'assets input sha256 for {name} is not 64-hex lower-case')
            clean['sha256'] = row['sha256']
        out.append(clean)
    expected = finalizer.names({'version': version, 'channel': channel})
    need(seen == expected,
         'assets input does not name the complete expected asset set; missing='
         + ','.join(sorted(expected - seen)) + ' extra=' + ','.join(sorted(seen - expected)))
    return sorted(out, key=lambda row: row['id'])


def build_config(args, finalizer):
    checks = []

    # --- trusted pins: read from the finalizer, live-checked unless skipped ---
    helper_path = Path(args.helper) if args.helper else Path(finalizer.TRUSTED_HELPER)
    signer_path = Path(args.signer) if args.signer else Path(finalizer.TRUSTED_CLI)
    need(helper_path.resolve() == Path(finalizer.TRUSTED_HELPER).resolve(),
         'helper path differs from the finalizer pin (only the reviewed revision-9 '
         f'helper may be used): {helper_path}')
    need(signer_path.resolve() == Path(finalizer.TRUSTED_CLI).resolve(),
         'signer path differs from the finalizer pin (only the read-only trusted '
         f'native CLI copy may be used): {signer_path}')
    if not args.skip_trusted_file_check:
        helper_pin = pin_file(require_file(helper_path, 'trusted helper'))
        need(helper_pin['sha256'] == finalizer.TRUSTED_HELPER_SHA,
             f'trusted helper pin differs from the finalizer: {helper_path}')
        signer_pin = pin_file(require_file(signer_path, 'trusted signer CLI'))
        need(signer_pin['sha256'] == finalizer.TRUSTED_CLI_SHA
             and signer_pin['bytes'] == finalizer.TRUSTED_CLI_BYTES,
             f'trusted signer CLI pin differs from the finalizer: {signer_path}')
        checks.append('trusted_pins')

    # --- identity: explicit inputs, derived fields cross-checked, never invented ---
    need(re.fullmatch(SEMVER, args.version or ''), f'invalid version: {args.version!r}')
    source_sha = args.source_sha
    need(re.fullmatch(HEX40, source_sha or ''), f'invalid source SHA (want 40 lower-case hex): {source_sha!r}')
    tag = 'v' + args.version
    need(args.tag is None or args.tag == tag,
         f'tag {args.tag!r} does not match version (want {tag!r})')
    for name, value in (('--release-id', args.release_id), ('--ci-run-id', args.ci_run_id),
                        ('--installer-run-id', args.installer_run_id)):
        need(type(value) is int and value > 0, f'invalid {name}: {value!r}')
    checkout = require_dir(args.checkout, 'checkout')
    if args.repository:
        repository = args.repository
    else:
        repository = derive_repository(checkout)
        need(repository, 'missing --repository and it cannot be derived from the '
                         f'--checkout git origin: {checkout}')
    need(re.fullmatch(r'[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+', repository),
         f'invalid repository: {repository!r}')
    artifact_origin = finalizer.ORIGIN
    need(args.artifact_origin is None or args.artifact_origin == artifact_origin,
         f'artifact origin {args.artifact_origin!r} differs from the permanent origin '
         f'{artifact_origin!r} pinned by the finalizer')
    artifact_base = artifact_origin + '/' + tag + '/' + args.channel
    need(args.artifact_base is None or args.artifact_base == artifact_base,
         f'artifact base {args.artifact_base!r} differs from the derived permanent '
         f'base {artifact_base!r}')
    proof_base = 'https://github.com/' + repository + '/releases/download/' + tag

    launcher_key = read_public_key(args.launcher_public_key, args.launcher_public_key_file,
                                   'launcher public key')
    release_key = read_public_key(args.release_public_key, args.release_public_key_file,
                                  'release public key')

    source_root = Path(args.release_source_root)
    need(source_root.is_absolute(), f'release source root must be absolute: {source_root}')
    require_dir(source_root, 'release source root')

    # --- inventory: min_version and the signing-CLI pin come from it, or explicitly ---
    inventory = read_json(args.inventory, 'inventory')
    need(isinstance(inventory, dict), 'inventory is not a JSON object')
    inventory_pin = pin_file(Path(args.inventory))
    if args.inventory_sha256 is not None:
        need(re.fullmatch(HEX64, args.inventory_sha256),
             f'invalid --inventory-sha256: {args.inventory_sha256!r}')
        need(args.inventory_sha256 == inventory_pin['sha256'],
             '--inventory-sha256 differs from the inventory file bytes')
    if 'version' in inventory:
        need(inventory['version'] == args.version, 'inventory version differs from --version')
    if 'channel' in inventory:
        need(inventory['channel'] == args.channel, 'inventory channel differs from --channel')
    if 'sourceSha' in inventory:
        need(inventory['sourceSha'] == source_sha, 'inventory sourceSha differs from --source-sha')
    if 'mirror' in inventory:
        need(inventory['mirror'] == artifact_base, 'inventory mirror differs from the artifact base')
    if 'schema' in inventory:
        need(inventory['schema'] == 1, 'inventory schema differs')

    min_candidates = []
    if args.min_version is not None:
        need(re.fullmatch(SEMVER, args.min_version), f'invalid --min-version: {args.min_version!r}')
        min_candidates.append(args.min_version)
    if inventory.get('minVersion') is not None:
        min_candidates.append(inventory['minVersion'])
    need(min_candidates, 'missing minimum version: pass --min-version or an inventory '
                         'carrying minVersion')
    need(all(candidate == min_candidates[0] for candidate in min_candidates),
         'explicit --min-version and inventory minVersion disagree')
    min_version = min_candidates[0]
    need(isinstance(min_version, str), f'invalid minimum version: {min_version!r}')
    need(re.fullmatch(SEMVER, min_version), f'invalid minimum version: {min_version!r}')

    cli_candidates = []
    if args.release_cli is not None:
        cli_candidates.append(pin_file(require_file(args.release_cli, 'signing CLI (--release-cli)')))
    if args.release_cli_sha256 is not None or args.release_cli_bytes is not None:
        need(args.release_cli_sha256 is not None and args.release_cli_bytes is not None,
             'the signing CLI pin must be given as a pair: --release-cli-sha256 and '
             '--release-cli-bytes are both required, or both omitted')
        need(re.fullmatch(HEX64, args.release_cli_sha256)
             and type(args.release_cli_bytes) is int and args.release_cli_bytes > 0,
             'the explicit signing CLI pin is malformed')
        cli_candidates.append({'sha256': args.release_cli_sha256, 'bytes': args.release_cli_bytes})
    tooling = inventory.get('tooling') if isinstance(inventory.get('tooling'), dict) else {}
    if isinstance(tooling.get('cli'), dict):
        cli_candidates.append(tooling['cli'])
    need(cli_candidates, 'missing signing CLI pin: pass --release-cli (or the '
                         '--release-cli-sha256/--release-cli-bytes pair), or an inventory '
                         'carrying tooling.cli')
    need(all(candidate == cli_candidates[0] for candidate in cli_candidates),
         'signing CLI pins disagree (--release-cli, explicit pair, inventory tooling.cli)')
    release_cli = cli_candidates[0]
    need(re.fullmatch(HEX64, str(release_cli.get('sha256') or ''))
         and type(release_cli.get('bytes')) is int and release_cli['bytes'] > 0,
         'the signing CLI pin is malformed')
    release_cli = {'sha256': release_cli['sha256'], 'bytes': release_cli['bytes']}

    # Generator cross-check: inventory tooling.source pins against the live
    # release source root, with the same root/root.parent lookup the finalizer uses.
    source_pins = tooling.get('source') if isinstance(tooling.get('source'), dict) else {}
    for name in sorted(source_pins):
        located = source_root / name
        if not located.is_file():
            located = source_root.parent / name
        need(located.is_file() and not located.is_symlink(),
             f'inventory source pin has no readable file: {name}')
        need(pin_file(located)['sha256'] == source_pins[name],
             f'inventory source pin differs from the live bytes: {name}')

    # --- draft assets (+ optional SHA256SUMS cross-check) ---
    assets_doc = read_json(args.assets, 'assets input')
    if isinstance(assets_doc, dict) and isinstance(assets_doc.get('assets'), list):
        assets_doc = assets_doc['assets']
    expected_assets = build_assets(assets_doc, finalizer, args.version, args.channel)
    if args.sha256_map is not None:
        sha_map = parse_sha256_map(args.sha256_map)
        for row in expected_assets:
            if 'sha256' in row:
                need(sha_map.get(row['name'], row['sha256']) == row['sha256'],
                     f'SHA256SUMS map disagrees with the asset row for {row["name"]}')
        if 'inventory.json' in sha_map:
            need(sha_map['inventory.json'] == inventory_pin['sha256'],
                 'SHA256SUMS map disagrees with the inventory file bytes')
        unknown = set(sha_map) - {row['name'] for row in expected_assets} - {'inventory.json'}
        need(not unknown, 'SHA256SUMS map names files outside the expected asset set: '
                          + ','.join(sorted(unknown)))

    # --- authority tuple: explicit triple, explicit from-source assertion, or omitted ---
    triple = (args.main_sha, args.tag_sha, args.draft_target_commitish)
    authority = None
    if args.authority_from_source_sha:
        need(all(value is None for value in triple),
             '--authority-from-source-sha conflicts with explicit authority SHAs')
        authority = {'main_sha': source_sha, 'tag_sha': source_sha,
                     'draft_target_commitish': source_sha}
    elif any(value is not None for value in triple):
        labels = ('--main-sha', '--tag-sha', '--draft-target-commitish')
        missing = [label for label, value in zip(labels, triple) if value is None]
        need(not missing, 'incomplete authority tuple; missing ' + ', '.join(missing)
             + ' (or pass --authority-from-source-sha to assert all three equal --source-sha)')
        for label, value in zip(labels, triple):
            need(re.fullmatch(HEX40, value), f'invalid {label}: {value!r}')
        authority = {'main_sha': triple[0], 'tag_sha': triple[1],
                     'draft_target_commitish': triple[2]}

    # --- mapping block (required by --check-mapping, built when its inputs are given) ---
    mapping_inputs = (args.receipt, args.artifact_root, args.pointer_path,
                      args.pending_parent, args.pointer_url)
    mapping = None
    if args.check_mapping or any(value is not None for value in mapping_inputs):
        missing = []
        if args.receipt is None:
            missing.append('--receipt')
        if args.pointer_path is None:
            missing.append('--pointer-path')
        need(not missing, 'mapping block is incomplete; missing ' + ', '.join(missing))
        receipt_path = require_file(args.receipt, 'mapping receipt')
        receipt = read_json(receipt_path, 'mapping receipt')
        need(isinstance(receipt, dict), 'mapping receipt is not a JSON object')
        need(receipt.get('root_author') == 'lead' and receipt.get('confirmed') is True,
             'mapping receipt is not a confirmed lead receipt')
        need(receipt.get('artifact_origin') == artifact_origin,
             'mapping receipt artifact_origin differs from the permanent origin')
        receipt_root = receipt.get('artifact_root')
        if args.artifact_root is not None:
            artifact_root = Path(args.artifact_root)
            need(receipt_root is None or str(artifact_root) == str(receipt_root),
                 'mapping receipt artifact_root differs from --artifact-root')
        else:
            need(receipt_root, 'mapping receipt carries no artifact_root and '
                               '--artifact-root was not given')
            artifact_root = Path(str(receipt_root))
        need(artifact_root.is_absolute(), f'artifact root must be absolute: {artifact_root}')
        require_dir(artifact_root, 'artifact root')
        need(artifact_root.resolve() == artifact_root,
             f'artifact root is not canonical (resolve it first): {artifact_root}')
        pointer_path = Path(args.pointer_path)
        need(pointer_path.is_absolute(), f'pointer path must be absolute: {pointer_path}')
        need(pointer_path.parent.is_dir(),
             f'pointer parent directory is missing: {pointer_path.parent}')
        pointer_url = 'https://console.saisi.online/installers/release-' + args.channel + '.json'
        need(args.pointer_url is None or args.pointer_url == pointer_url,
             f'pointer URL {args.pointer_url!r} differs from the derived {pointer_url!r}')
        mapping = {
            'kind': 'nginx-static-v1',
            'confirmed': True,
            'artifact_root': str(artifact_root),
            'pointer_path': str(pointer_path),
            'pointer_url': pointer_url,
            'receipt_path': str(receipt_path),
            'receipt_pin': pin_file(receipt_path),
        }
        if args.pending_parent is not None:
            pending = Path(args.pending_parent)
            need(pending.is_absolute(), f'pending parent must be absolute: {pending}')
            require_dir(pending, 'pending parent')
            mapping['pending_parent'] = str(pending)

    # --- pointer_previous: a complete {sha256, bytes} CAS pin, never half a pair ---
    pointer_previous = None
    if args.pointer_previous_file is not None:
        pointer_previous = pin_file(require_file(args.pointer_previous_file,
                                                 'pointer-previous file'))
    if args.pointer_previous is not None:
        need(re.fullmatch(HEX64, args.pointer_previous),
             f'invalid --pointer-previous (want 64 lower-case hex): {args.pointer_previous!r}')
        if pointer_previous is not None:
            need(pointer_previous['sha256'] == args.pointer_previous,
                 '--pointer-previous differs from --pointer-previous-file')
        else:
            size = args.pointer_previous_bytes
            if size is None and mapping is not None:
                live = Path(mapping['pointer_path'])
                if live.is_file() and not live.is_symlink():
                    live_pin = pin_file(live)
                    if live_pin['sha256'] == args.pointer_previous:
                        size = live_pin['bytes']
            need(size is not None and type(size) is int and size > 0,
                 'incomplete --pointer-previous pin: pass --pointer-previous-bytes, '
                 '--pointer-previous-file, or a live --pointer-path hashing to it')
            pointer_previous = {'sha256': args.pointer_previous, 'bytes': size}
    elif args.pointer_previous_bytes is not None and args.pointer_previous_file is None:
        raise BuilderRefusal('--pointer-previous-bytes without --pointer-previous')
    if (pointer_previous is not None and args.pointer_previous_bytes is not None
            and args.pointer_previous_file is not None):
        need(pointer_previous['bytes'] == args.pointer_previous_bytes,
             '--pointer-previous-bytes differs from --pointer-previous-file')
    if pointer_previous is not None and mapping is not None:
        live = Path(mapping['pointer_path'])
        if live.is_file() and not live.is_symlink():
            need(pin_file(live) == pointer_previous,
                 'pointer-previous pin differs from the live pointer file')

    publication_lock = None
    if args.publication_lock is not None:
        lock_path = Path(args.publication_lock)
        need(lock_path.is_absolute(), f'publication lock must be absolute: {lock_path}')
        need(lock_path.parent.is_dir(),
             f'publication lock parent directory is missing: {lock_path.parent}')
        need(not (mapping is not None
                  and lock_path.is_relative_to(Path(mapping['artifact_root']))),
             'publication lock must be outside the public artifact root')
        publication_lock = str(lock_path)

    config = {
        'schema': 1,
        'go': bool(args.go),
        'repository': repository,
        'source_sha': source_sha,
        'version': args.version,
        'channel': args.channel,
        'tag': tag,
        'release_id': args.release_id,
        'ci_run_id': args.ci_run_id,
        'installer_run_id': args.installer_run_id,
        'artifact_origin': artifact_origin,
        'artifact_base': artifact_base,
        'proof_base': proof_base,
        'launcher_public_key': launcher_key,
        'release_public_key': release_key,
        'inventory_sha256': inventory_pin['sha256'],
        'expected_assets': expected_assets,
        'min_version': min_version,
        'helper': {'path': str(finalizer.TRUSTED_HELPER),
                   'pin': {'sha256': finalizer.TRUSTED_HELPER_SHA}},
        'signer': {'path': str(finalizer.TRUSTED_CLI),
                   'pin': {'sha256': finalizer.TRUSTED_CLI_SHA,
                           'bytes': finalizer.TRUSTED_CLI_BYTES}},
        'release_cli': release_cli,
        'release_source_root': str(source_root),
        'checkout': str(checkout.resolve()),
    }
    if authority is not None:
        config['authority'] = authority
    if pointer_previous is not None:
        config['pointer_previous'] = pointer_previous
    if publication_lock is not None:
        config['publication_lock'] = publication_lock
    if mapping is not None:
        config['mapping'] = mapping

    checks.append('generator_crosschecks')
    try:
        finalizer.validate_config(config, args.skip_authority_precheck)
    except Exception as error:
        raise BuilderRefusal(f'built config does not pass finalizer.validate_config: {error}') from None
    checks.append('validate_config')
    if mapping is not None:
        try:
            finalizer.validate_mapping(config)
        except Exception as error:
            raise BuilderRefusal(f'built config does not pass finalizer.validate_mapping: {error}') from None
        checks.append('validate_mapping')
    return config, checks


def write_bytes(path, raw, label):
    p = Path(path)
    need(p.parent.is_dir(), f'{label} parent directory is missing: {p.parent}')
    try:
        p.write_bytes(raw)
    except OSError as error:
        raise BuilderRefusal(f'cannot write {label}: {p} ({error.strerror or error})') from None
    return p


def main(argv=None):
    parser = argparse.ArgumentParser(
        description='Build a finalize-release.py config JSON from explicit inputs '
                    '(the removed 2.1.0 finalize procedure, git history). Deterministic output; missing or '
                    'inconsistent inputs are explicit errors, never invented. '
                    'Default HOLD (go=false) unless --go is passed.')
    parser.add_argument('--finalizer', type=Path,
                        default=Path(__file__).resolve().with_name('finalize-release.py'),
                        help='finalize-release.py to read the trusted pins and validators '
                             'from (default: sibling finalize-release.py)')
    parser.add_argument('--version', required=True, help='release version, e.g. 2.0.50')
    parser.add_argument('--channel', required=True, choices=('stable', 'canary'))
    parser.add_argument('--tag', help='tag (derived as v<version>; must match if given)')
    parser.add_argument('--source-sha', required=True,
                        help='frozen source SHA, 40 lower-case hex')
    parser.add_argument('--repository', '--repo', dest='repository',
                        help='owner/repo (default: derived from the --checkout git origin)')
    parser.add_argument('--release-id', required=True, type=int, help='draft release id')
    parser.add_argument('--ci-run-id', required=True, type=int)
    parser.add_argument('--installer-run-id', required=True, type=int)
    parser.add_argument('--min-version',
                        help='minimum version (default: inventory minVersion; both must agree)')
    parser.add_argument('--artifact-origin',
                        help='must equal the permanent origin pinned by the finalizer if given')
    parser.add_argument('--artifact-base', '--mirror', dest='artifact_base',
                        help='must equal <origin>/v<version>/<channel> if given')
    parser.add_argument('--launcher-public-key', '--launcher-pubkey', dest='launcher_public_key',
                        help='64-hex launcher public key, or a file holding one')
    parser.add_argument('--launcher-public-key-file', dest='launcher_public_key_file', type=Path,
                        help='file holding the launcher public key (one 64-hex token)')
    parser.add_argument('--release-public-key', '--release-pubkey', dest='release_public_key',
                        help='64-hex release public key, or a file holding one')
    parser.add_argument('--release-public-key-file', dest='release_public_key_file', type=Path,
                        help='file holding the release public key (one 64-hex token)')
    parser.add_argument('--inventory', required=True, type=Path,
                        help='signed inventory.json of the draft bundle')
    parser.add_argument('--inventory-sha256',
                        help='expected inventory sha256 (must match the file bytes if given)')
    parser.add_argument('--assets', required=True, type=Path,
                        help='JSON list of draft asset rows {id,name,size,state[,sha256]}')
    parser.add_argument('--sha256-map', type=Path,
                        help='optional SHA256SUMS file cross-checked against the asset rows')
    parser.add_argument('--release-cli', type=Path,
                        help='signing CLI file to pin as release_cli (must agree with '
                             'inventory tooling.cli if both are given)')
    parser.add_argument('--release-cli-sha256', '--expected-cli-sha256',
                        dest='release_cli_sha256',
                        help='signing CLI sha256; pair with --release-cli-bytes')
    parser.add_argument('--release-cli-bytes', '--expected-cli-bytes',
                        dest='release_cli_bytes', type=int,
                        help='signing CLI byte length; pair with --release-cli-sha256')
    parser.add_argument('--helper', '--trusted-helper', dest='helper', type=Path,
                        help='trusted helper path (must resolve to the finalizer pin)')
    parser.add_argument('--signer', '--trusted-cli', dest='signer', type=Path,
                        help='trusted signer CLI path (must resolve to the finalizer pin)')
    parser.add_argument('--skip-trusted-file-check', action='store_true',
                        help='offline rehearsal only: keep the finalizer pin values without '
                             'live-checking the trusted files on disk')
    parser.add_argument('--checkout', required=True, type=Path,
                        help='release worktree (stored in the config; repository may be '
                             'derived from its git origin)')
    parser.add_argument('--release-source-root', required=True, type=Path,
                        help='absolute release source root directory')
    parser.add_argument('--main-sha', '--authority-main-sha', dest='main_sha',
                        help='authority tuple: main tip (all three or none)')
    parser.add_argument('--tag-sha', '--authority-tag-sha', dest='tag_sha',
                        help='authority tuple: peeled tag SHA (all three or none)')
    parser.add_argument('--draft-target-commitish', '--authority-draft-target-commitish',
                        dest='draft_target_commitish',
                        help='authority tuple: draft target_commitish (all three or none)')
    parser.add_argument('--authority-from-source-sha', action='store_true',
                        help='explicitly assert main/tag/draft-target all equal --source-sha')
    parser.add_argument('--pointer-previous',
                        help='previous pointer sha256, 64 lower-case hex (pair with '
                             '--pointer-previous-bytes, --pointer-previous-file, or a live '
                             '--pointer-path hashing to it)')
    parser.add_argument('--pointer-previous-bytes', type=int,
                        help='previous pointer byte length (pairs with --pointer-previous)')
    parser.add_argument('--pointer-previous-file', type=Path,
                        help='live previous pointer file to pin as pointer_previous')
    parser.add_argument('--publication-lock', type=Path,
                        help='absolute publication lock path (file need not exist)')
    parser.add_argument('--receipt', '--mapping-receipt', dest='receipt', type=Path,
                        help='confirmed lead mapping receipt JSON')
    parser.add_argument('--artifact-root', type=Path,
                        help='production artifact root (default: receipt artifact_root)')
    parser.add_argument('--pointer-path', type=Path,
                        help='production channel pointer file path, outside the artifact root')
    parser.add_argument('--pointer-url',
                        help='must equal the derived channel pointer URL if given')
    parser.add_argument('--pending-parent', type=Path,
                        help='existing pending-staging parent directory (optional)')
    parser.add_argument('--check-mapping', action='store_true',
                        help='require a mapping block and run finalizer.validate_mapping')
    parser.add_argument('--skip-authority-precheck', action='store_true',
                        help='offline rehearsal only: validate_config without the authority precheck')
    parser.add_argument('--go', action='store_true',
                        help='set go=true in the config (default false/HOLD; Lead GO only)')
    parser.add_argument('--config', required=True, type=Path, help='output config JSON path')
    parser.add_argument('--config-sha256-out', type=Path,
                        help='write the config sha256 sidecar (64 hex + newline) here')
    args = parser.parse_args(argv)
    try:
        finalizer = load_finalizer(args.finalizer)
        config, checks = build_config(args, finalizer)
        raw = (json.dumps(config, indent=2, sort_keys=True) + '\n').encode()
        write_bytes(args.config, raw, 'config output')
        config_sha256 = hashlib.sha256(raw).hexdigest()
        if args.config_sha256_out is not None:
            write_bytes(args.config_sha256_out, (config_sha256 + '\n').encode(),
                        'config sha256 sidecar')
        print(json.dumps({'state': 'CONFIG_BUILT', 'config': str(args.config),
                          'bytes': len(raw), 'config_sha256': config_sha256,
                          'checks': checks}, sort_keys=True))
        return 0
    except BuilderRefusal as error:
        print(f'build-finalize-config: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
