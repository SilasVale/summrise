#!/usr/bin/env python3
"""Golden-corpus generator for the `summrise-stage stage|verify|authority` parity suite.

Runs the Python oracle `scripts/stage-release-bundle.py` (the unit under port) on a fixed
synthetic setup and stores, per case, `<name>.args.json` (argv with `<PLACEHOLDER>` tokens the
Rust harness substitutes), `<name>.stdout.txt`, `<name>.stderr.txt` and `<name>.exit`.
Temporary absolute paths are normalized to `<TMP>` before writing, so the goldens are
path-stable. Also captures `complete.inventory.normalized.json`: a successful Python `stage`
inventory with the cascading members removed (`files[release-doc]`, `files[release-doc.sidecar]`
and `tooling.cli`; see the L23 pack §4.1), against which the Rust writer's inventory is
compared semantically as bytes.

Re-run (needs the real signer binary, same contract as scripts/test-stage-release-bundle.py):

    SUMMRISE_RELEASE_TEST_SIGNER=$PWD/target-cont/debug/summrise-release \
      python3 device/release/tests/fixtures/release-bundle/generate_corpus.py
"""
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[4]
HELPER = ROOT / 'scripts' / 'stage-release-bundle.py'
assert HELPER.exists(), HELPER

SIGNER_RAW = os.environ.get('SUMMRISE_RELEASE_TEST_SIGNER', '')
SIGNER = Path(SIGNER_RAW)
assert SIGNER_RAW and SIGNER.is_absolute() and SIGNER.is_file() and os.access(SIGNER, os.X_OK), \
    'SUMMRISE_RELEASE_TEST_SIGNER must name an absolute existing executable'
SIGNER = SIGNER.resolve()

VERSION, CHANNEL, SOURCE = '2.0.987', 'canary', 'a' * 40
MIRROR = 'https://example.invalid/releases'
ROLES = ('launch', 'device', 'helper', 'desktop', 'hub', 'broker', 'relay', 'setup')
LINUX_ROLES = ('hub', 'broker', 'relay')


def artifact_name(role):
    if role == 'desktop':
        return f'SummriseDesktop-{VERSION}-{CHANNEL}.zip'
    if role == 'setup':
        return f'SummriseSetup-{VERSION}-{CHANNEL}.exe'
    if role in LINUX_ROLES:
        return f'summrise-{role}-{VERSION}-{CHANNEL}-linux-x86_64'
    return f'summrise-{role}-{VERSION}-{CHANNEL}.exe'


NAMES = {role: artifact_name(role) for role in ROLES}
DOC = f'release-{VERSION}-{CHANNEL}.json'
SOURCE_FILES = ('src/verify.rs', 'src/lib.rs', 'src/document.rs',
                'src/bin/summrise-release/main.rs', 'src/bin/summrise-release/commands.rs',
                'tests/cli.rs')


def sidecar(name):
    for extension in ('.exe', '.zip', '.json'):
        if name.endswith(extension):
            return name[:-len(extension)] + '.sidecar.json'
    return name + '.sidecar.json'


def build_setup(tmp):
    """Mirror of the Rust harness setup in tests/release_bundle_cli.rs; keep the two in sync."""
    inputs = {}
    for role in ROLES:
        path = tmp / (role + ' fixture.exe')
        path.write_bytes(b'MZ\x00public test fixture bytes: ' + role.encode())
        inputs[role] = path
    seeds, public = {}, {}
    for role, data in [('launcher', bytes(range(32))), ('release', bytes(reversed(range(32))))]:
        seed = tmp / (role + '.seed')
        seed.write_text(data.hex())
        seed.chmod(0o600)
        seeds[role] = seed
        result = subprocess.run([str(SIGNER), 'pubkey', '--key-file', str(seed)],
                                capture_output=True, text=True, check=True)
        public[role] = result.stdout.strip()
    source_root = tmp / 'release-source'
    (source_root / 'src' / 'bin').mkdir(parents=True)
    (source_root / 'tests').mkdir()
    for name in SOURCE_FILES:
        path = source_root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('// ' + name + ' public test source bytes\n')
    (tmp / 'Cargo.lock').write_text('# public test lockfile bytes\n')
    (tmp / 'empty-src').mkdir()
    bundle_link_target = tmp / 'bundle-link-target'
    bundle_link_target.mkdir()
    (tmp / 'bundle-link').symlink_to(bundle_link_target)
    facts = {
        'main': {'sha': SOURCE},
        'tag-receipt': {'sha': SOURCE},
        'ci': {'head_sha': SOURCE, 'head_branch': 'main', 'event': 'push',
               'path': '.github/workflows/ci.yml', 'status': 'completed',
               'conclusion': 'success'},
        'installer': {'id': 271828, 'head_sha': SOURCE, 'head_branch': 'v' + VERSION,
                      'event': 'workflow_dispatch',
                      'path': '.github/workflows/installer.yml',
                      'status': 'in_progress', 'conclusion': None},
        'inventory': {'sourceSha': SOURCE, 'version': VERSION, 'channel': CHANNEL},
    }
    fact_paths = {}
    facts_dir = tmp / 'facts'
    facts_dir.mkdir()
    for name, fact in facts.items():
        path = facts_dir / (name + '.json')
        path.write_text(json.dumps(fact))
        fact_paths[name] = path
    return inputs, seeds, public, source_root, fact_paths


def stage_argv(placeholder, **overrides):
    argv = ['stage',
            '--signer', '<SIGNER>', '--out', '<OUT>',
            '--version', VERSION, '--channel', CHANNEL, '--source-sha', SOURCE,
            '--mirror', MIRROR,
            '--launcher-pubkey', placeholder['launcher_pubkey'],
            '--release-pubkey', placeholder['release_pubkey'],
            '--release-source-root', '<SRCROOT>']
    for role in ROLES:
        argv += ['--' + role, f'<INPUT_{role}>']
    argv += ['--launcher-seed', '<SEED_launcher>', '--release-seed', '<SEED_release>']
    for key, value in overrides.items():
        argv += ['--' + key, value]
    return argv


def verify_argv(placeholder, **overrides):
    argv = ['verify',
            '--signer', '<SIGNER>', '--out', '<OUT>',
            '--version', VERSION, '--channel', CHANNEL, '--source-sha', SOURCE,
            '--mirror', MIRROR,
            '--launcher-pubkey', placeholder['launcher_pubkey'],
            '--release-pubkey', placeholder['release_pubkey'],
            '--release-source-root', '<SRCROOT>']
    for key, value in overrides.items():
        argv += ['--' + key, value]
    return argv


def authority_argv(**overrides):
    facts = {'main': '<FACT_main>', 'tag-receipt': '<FACT_tag-receipt>', 'ci': '<FACT_ci>',
             'installer': '<FACT_installer>', 'inventory': '<FACT_inventory>'}
    argv = ['authority']
    for name, path in facts.items():
        argv += ['--' + name, path]
    argv += ['--source-sha', SOURCE, '--checkout-sha', SOURCE, '--version', VERSION,
             '--channel', CHANNEL, '--tag', 'v' + VERSION, '--installer-run-id', '271828']
    for key, value in overrides.items():
        argv += ['--' + key, value]
    return argv


def main():
    tmp = Path(tempfile.mkdtemp(prefix='summrise-release-bundle-corpus-'))
    inputs, seeds, public, source_root, fact_paths = build_setup(tmp)
    placeholder = {'launcher_pubkey': '<PUBKEY_launcher>', 'release_pubkey': '<PUBKEY_release>'}
    substitutions = {
        '<SIGNER>': str(SIGNER),
        '<TMP>': str(tmp),
        '<OUT>': str(tmp / 'bundle'),
        '<OUTLINK>': str(tmp / 'bundle-link'),
        '<SRCROOT>': str(source_root),
        '<EMPTY_SRCROOT>': str(tmp / 'empty-src'),
        '<MISSING_SIGNER>': str(tmp / 'no-such-signer'),
        '<SEED_launcher>': str(seeds['launcher']),
        '<SEED_release>': str(seeds['release']),
        '<PUBKEY_launcher>': public['launcher'],
        '<PUBKEY_release>': public['release'],
    }
    for role in ROLES:
        substitutions[f'<INPUT_{role}>'] = str(inputs[role])
    for name, path in fact_paths.items():
        substitutions[f'<FACT_{name}>'] = str(path)

    zero_sha = '0' * 64
    cases = [
        ('stage_invalid_version_leading_zero', stage_argv(placeholder, version='02.0.987')),
        ('stage_invalid_min_version', stage_argv(placeholder, **{'min-version': '0.1'})),
        ('stage_invalid_channel', stage_argv(placeholder, channel='nightly')),
        ('stage_invalid_source_sha', stage_argv(placeholder, **{'source-sha': 'short'})),
        ('stage_invalid_pubkey', stage_argv(placeholder, **{'launcher-pubkey': 'A' * 64})),
        ('stage_invalid_mirror_http', stage_argv(placeholder, mirror='http://example.invalid')),
        ('stage_invalid_mirror_trailing_slash',
         stage_argv(placeholder, mirror='https://example.invalid/releases/')),
        ('stage_invalid_mirror_credentials',
         stage_argv(placeholder, mirror='https://user:password@example.invalid')),
        ('stage_missing_signer', stage_argv(placeholder, signer='<MISSING_SIGNER>')),
        ('stage_missing_source_pin', stage_argv(placeholder, **{'release-source-root': '<EMPTY_SRCROOT>'})),
        ('stage_half_pin_sha_only', stage_argv(placeholder, **{'expected-cli-sha256': zero_sha})),
        ('stage_writer_named_pin',
         stage_argv(placeholder, **{'expected-cli-sha256': zero_sha, 'expected-cli-bytes': '1'})),
        ('stage_output_symlink', stage_argv(placeholder, out='<OUTLINK>')),
        ('verify_half_pin_bytes_only', verify_argv(placeholder, **{'expected-cli-bytes': '1'})),
        ('verify_named_pin_bad_sha_format',
         verify_argv(placeholder, **{'expected-cli-sha256': 'AB' * 32, 'expected-cli-bytes': '1'})),
        ('verify_named_pin_bad_bytes_zero',
         verify_argv(placeholder, **{'expected-cli-sha256': zero_sha, 'expected-cli-bytes': '0'})),
        ('verify_missing_bundle', verify_argv(placeholder)),
        ('authority_success', authority_argv()),
        ('authority_checkout_mismatch', authority_argv(**{'checkout-sha': 'b' * 40})),
        ('authority_tag_mismatch', authority_argv(tag='v2.0.988')),
        ('authority_installer_run_id_mismatch', authority_argv(**{'installer-run-id': '271829'})),
        ('authority_half_draft_receipts', authority_argv(**{'release-before': '<FACT_main>'})),
    ]

    def substitute(text):
        for token in sorted(substitutions, key=len, reverse=True):
            text = text.replace(substitutions[token], token)
        return text

    for name, argv in cases:
        real_argv = []
        for item in argv:
            replaced = item
            for token, value in substitutions.items():
                replaced = replaced.replace(token, value)
            real_argv.append(replaced)
        result = subprocess.run([sys.executable, str(HELPER), *real_argv],
                                capture_output=True, text=True, cwd=tmp)
        (HERE / f'{name}.args.json').write_text(json.dumps(argv, indent=2) + '\n')
        (HERE / f'{name}.stdout.txt').write_text(substitute(result.stdout))
        (HERE / f'{name}.stderr.txt').write_text(substitute(result.stderr))
        (HERE / f'{name}.exit').write_text(str(result.returncode) + '\n')
        print(f'{name}: exit={result.returncode}')

    # Normalized successful-stage inventory (pack §4.1-4).
    out = tmp / 'bundle-complete'
    real_argv = []
    for item in stage_argv(placeholder, out=str(out)):
        replaced = item
        for token, value in substitutions.items():
            replaced = replaced.replace(token, value)
        replaced = replaced.replace(str(out), str(out))
        real_argv.append(replaced)
    result = subprocess.run([sys.executable, str(HELPER), *real_argv],
                            capture_output=True, text=True, cwd=tmp)
    assert result.returncode == 0, result.stdout + result.stderr
    # Stage was pointed at <OUT> by the template; redirect: rerun into bundle-complete if the
    # template out substitution landed on the default bundle. The template above already used
    # the explicit out override, so `out` holds the bundle either way.
    inventory = json.loads((out / 'inventory.json').read_text())
    inventory['files'].pop(DOC)
    inventory['files'].pop(sidecar(DOC))
    inventory['tooling'].pop('cli')
    (HERE / 'complete.inventory.normalized.json').write_text(
        json.dumps(inventory, sort_keys=True, indent=2) + '\n')
    sums_sha = hashlib.sha256((out / 'SHA256SUMS').read_bytes()).hexdigest()
    assert (out / 'READY').read_text() == sums_sha + '\n'
    print('complete: normalized inventory captured')


if __name__ == '__main__':
    main()
