#!/usr/bin/env python3
"""Offline fixture tests for build-finalize-config.py.

Follows scripts/test-finalize-release.py conventions: modules are loaded by
path with importlib, fixtures live in a resolved TemporaryDirectory, and the
builder's output is accepted or refused by the real finalizer's own
validate_config / validate_mapping.
"""
import contextlib
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import re
import subprocess
import tempfile
import unittest


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(filename))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


finalizer = load('finalize_release', 'finalize-release.py')
builder = load('build_finalize_config', 'build-finalize-config.py')

VERSION = '2.0.987'
CHANNEL = 'canary'
SOURCE_SHA = 'a' * 40


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def pin(path):
    return finalizer.pin(Path(path))


class BuilderFixture:
    """One complete, valid input set for builder.main, mirroring RELEASE-FINALIZE S2."""

    def __init__(self, root):
        self.root = root
        self.checkout = root / 'checkout'
        self.checkout.mkdir()
        # Release source root is the fixture root itself; the inventory's one
        # source pin lives there (Cargo.lock, as stage-release-bundle records it).
        (root / 'Cargo.lock').write_bytes(b'fixture lock\n')
        self.signing_cli = root / 'signing-cli'
        self.signing_cli.write_bytes(b'fixture signing cli bytes\n')
        self.artifact_root = root / 'mirror'
        self.artifact_root.mkdir()
        self.pointer_path = root / 'pointer.json'
        self.pointer_path.write_bytes(b'previous pointer')
        self.pending_parent = root / 'pending'
        self.pending_parent.mkdir()
        self.receipt = root / 'mapping-receipt.json'
        self.receipt.write_text(json.dumps({
            'root_author': 'lead', 'confirmed': True,
            'artifact_root': str(self.artifact_root),
            'artifact_origin': finalizer.ORIGIN,
        }))
        self.launcher_key_file = root / 'launcher.pub'
        self.launcher_key_file.write_text('b' * 64 + '\n')
        self.draft = root / 'draft'
        self.draft.mkdir()
        self.inventory = self.draft / 'inventory.json'
        self.inventory.write_text(json.dumps({
            'schema': 1, 'sourceSha': SOURCE_SHA, 'version': VERSION,
            'channel': CHANNEL,
            'mirror': finalizer.ORIGIN + '/v' + VERSION + '/' + CHANNEL,
            'minVersion': '2.0.0',
            'tooling': {
                'cli': pin(self.signing_cli),
                'source': {'Cargo.lock': pin(root / 'Cargo.lock')['sha256']},
            },
        }, sort_keys=True) + '\n')
        names = sorted(finalizer.names({'version': VERSION, 'channel': CHANNEL}))
        self.assets = [
            {'id': ident, 'name': name, 'size': 100 + ident, 'state': 'uploaded',
             'sha256': pin(self.inventory)['sha256'] if name == 'inventory.json'
             else sha(name.encode())}
            for ident, name in enumerate(names, 1)
        ]
        self.assets_file = self.draft / 'draft-assets.json'
        self.assets_file.write_text(json.dumps(self.assets, sort_keys=True) + '\n')
        lines = [f"{row['sha256']}  {row['name']}" for row in self.assets]
        self.sha256_map = self.draft / 'SHA256SUMS'
        self.sha256_map.write_text('\n'.join(lines) + '\n')
        self.config_out = root / 'finalize-config.json'
        self.sidecar = root / 'finalize-config.json.sha256'

    def argv(self, *extra, config=None):
        argv = [
            '--version', VERSION, '--channel', CHANNEL, '--source-sha', SOURCE_SHA,
            '--repository', 'fixture/release',
            '--release-id', '1', '--ci-run-id', '2', '--installer-run-id', '3',
            '--inventory', str(self.inventory),
            '--inventory-sha256', pin(self.inventory)['sha256'],
            '--assets', str(self.assets_file), '--sha256-map', str(self.sha256_map),
            '--launcher-public-key-file', str(self.launcher_key_file),
            '--release-public-key', 'c' * 64,
            '--release-cli', str(self.signing_cli),
            '--checkout', str(self.checkout),
            '--release-source-root', str(self.root),
            '--main-sha', SOURCE_SHA, '--tag-sha', SOURCE_SHA,
            '--draft-target-commitish', SOURCE_SHA,
            '--pointer-previous-file', str(self.pointer_path),
            '--publication-lock', str(self.root / 'finalize-publish.lock'),
            '--receipt', str(self.receipt),
            '--artifact-root', str(self.artifact_root),
            '--pointer-path', str(self.pointer_path),
            '--pending-parent', str(self.pending_parent),
            '--check-mapping',
            '--config', str(config or self.config_out),
            '--config-sha256-out', str(self.sidecar),
        ]
        return argv + list(extra)

    def doc_argv(self):
        """The argv exactly as docs/RELEASE-FINALIZE.md S2 spells it, no fixture extras."""
        return [
            '--finalizer', str(Path(builder.__file__).with_name('finalize-release.py')),
            '--version', VERSION, '--tag', 'v' + VERSION,
            '--source-sha', SOURCE_SHA, '--channel', CHANNEL,
            '--authority-from-source-sha',
            '--release-id', '1', '--ci-run-id', '2', '--installer-run-id', '3',
            '--inventory', str(self.inventory),
            '--inventory-sha256', pin(self.inventory)['sha256'],
            '--assets', str(self.assets_file), '--sha256-map', str(self.sha256_map),
            '--launcher-public-key', 'b' * 64, '--release-public-key', 'c' * 64,
            '--pointer-previous', pin(self.pointer_path)['sha256'],
            '--pointer-path', str(self.pointer_path),
            '--publication-lock', str(self.root / 'finalize-publish.lock'),
            '--receipt', str(self.receipt),
            '--checkout', str(self.checkout), '--release-source-root', str(self.root),
            '--check-mapping',
            '--config', str(self.config_out),
            '--config-sha256-out', str(self.sidecar),
        ]

    def drop(self, argv, flag):
        """Remove a '--flag value' pair from an argv list."""
        out = []
        skip = False
        for item in argv:
            if skip:
                skip = False
                continue
            if item == flag:
                skip = True
                continue
            out.append(item)
        return out

    def run(self, argv):
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = builder.main(argv)
        return code, stdout.getvalue(), stderr.getvalue()

    def build(self, *extra, config=None):
        code, stdout, stderr = self.run(self.argv(*extra, config=config))
        assert code == 0, stderr
        return json.loads(stdout), json.loads(Path(config or self.config_out).read_bytes())


class BuilderConfigTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.fixture = BuilderFixture(Path(scratch.name).resolve())

    def test_valid_inputs_pass_finalizer_validate_config_and_mapping(self):
        f = self.fixture
        receipt, config = f.build()
        self.assertEqual(receipt['state'], 'CONFIG_BUILT')
        self.assertEqual(receipt['checks'], ['trusted_pins', 'generator_crosschecks',
                                              'validate_config', 'validate_mapping'])
        self.assertEqual(receipt['config_sha256'], sha(f.config_out.read_bytes()))
        self.assertEqual(receipt['bytes'], len(f.config_out.read_bytes()))
        self.assertEqual(f.sidecar.read_text(), receipt['config_sha256'] + '\n')
        # The real finalizer accepts the whole config, authority precheck included.
        finalizer.validate_config(config)
        finalizer.validate_mapping(config)
        self.assertIs(config['go'], False)  # HOLD by default; GO is a separate Lead act
        self.assertEqual(config['artifact_base'],
                         finalizer.ORIGIN + '/v' + VERSION + '/' + CHANNEL)
        self.assertEqual(config['proof_base'],
                         'https://github.com/fixture/release/releases/download/v' + VERSION)
        self.assertEqual(config['launcher_public_key'], 'b' * 64)
        self.assertEqual(config['release_public_key'], 'c' * 64)
        self.assertEqual(config['release_cli'], pin(f.signing_cli))
        self.assertEqual(config['pointer_previous'], pin(f.pointer_path))
        self.assertEqual(config['helper']['pin']['sha256'], finalizer.TRUSTED_HELPER_SHA)
        self.assertIn('revision-9', str(config['helper']['path']))
        self.assertEqual(config['signer']['pin']['bytes'], finalizer.TRUSTED_CLI_BYTES)
        self.assertEqual(len(config['expected_assets']), 22)
        self.assertEqual({a['name'] for a in config['expected_assets']}, finalizer.names(
            {'version': VERSION, 'channel': CHANNEL}))
        self.assertEqual(config['mapping']['receipt_pin'], pin(f.receipt))
        self.assertFalse(any(k.lower() in ('token', 'password', 'secret', 'authorization')
                             for k in config))

    def test_output_is_deterministic(self):
        f = self.fixture
        second = f.root / 'second-config.json'
        _, _ = f.build()
        _, _ = f.build(config=second)
        self.assertEqual(f.config_out.read_bytes(), second.read_bytes())

    def test_missing_required_field_is_an_explicit_error(self):
        f = self.fixture
        # argparse-level: a required input omitted entirely.
        argv = f.drop(f.argv(), '--assets')
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            with self.assertRaises(SystemExit) as caught:
                builder.main(argv)
        self.assertEqual(caught.exception.code, 2)
        self.assertIn('--assets', stderr.getvalue())
        self.assertFalse(f.config_out.exists())
        # builder-level: neither key form given for the launcher public key.
        argv = f.drop(f.argv(), '--launcher-public-key-file')
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('launcher public key', stderr)
        self.assertFalse(f.config_out.exists())

    def test_nonexistent_path_is_an_explicit_error(self):
        f = self.fixture
        missing_root = f.root / 'no-such-source-root'
        argv = f.drop(f.argv(), '--release-source-root') + [
            '--release-source-root', str(missing_root)]
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('release source root', stderr)
        self.assertIn(str(missing_root), stderr)
        self.assertFalse(f.config_out.exists())

        missing_inventory = f.root / 'no-such-inventory.json'
        argv = f.drop(f.argv(), '--inventory') + ['--inventory', str(missing_inventory)]
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('inventory', stderr)
        self.assertIn(str(missing_inventory), stderr)

    def test_crosscheck_mismatch_is_refused_before_writing(self):
        f = self.fixture
        argv = f.drop(f.argv(), '--inventory-sha256') + [
            '--inventory-sha256', 'e' * 64]
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('--inventory-sha256 differs', stderr)
        self.assertFalse(f.config_out.exists())

        incomplete = f.draft / 'incomplete-assets.json'
        incomplete.write_text(json.dumps(self.fixture.assets[:-1]) + '\n')
        argv = f.drop(f.argv(), '--assets') + ['--assets', str(incomplete)]
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('complete expected asset set', stderr)
        self.assertFalse(f.config_out.exists())

    def test_help_documents_the_inputs(self):
        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout):
            with self.assertRaises(SystemExit) as caught:
                builder.main(['--help'])
        self.assertEqual(caught.exception.code, 0)
        for flag in ('--version', '--channel', '--source-sha', '--assets', '--inventory',
                     '--release-source-root', '--release-cli', '--helper', '--signer',
                     '--launcher-public-key', '--config', '--pointer-path',
                     '--publication-lock', '--pointer-previous', '--receipt',
                     '--check-mapping', '--authority-from-source-sha'):
            self.assertIn(flag, stdout.getvalue())

    def test_documented_s2_argv_runs_verbatim(self):
        f = self.fixture
        # S2 passes the release worktree as --checkout and no --repository: the
        # builder derives owner/repo from that checkout's GitHub origin.
        subprocess.run(['git', 'init', '-q', str(f.checkout)], check=True)
        subprocess.run(['git', '-C', str(f.checkout), 'remote', 'add', 'origin',
                        'https://github.com/fixture/release.git'], check=True)
        code, stdout, stderr = f.run(f.doc_argv())
        self.assertEqual(code, 0, stderr)
        receipt = json.loads(stdout)
        self.assertEqual(receipt['state'], 'CONFIG_BUILT')
        self.assertEqual(receipt['checks'], ['trusted_pins', 'generator_crosschecks',
                                            'validate_config', 'validate_mapping'])
        config = json.loads(f.config_out.read_bytes())
        self.assertEqual(config['repository'], 'fixture/release')
        self.assertEqual(config['authority'],
                         {'main_sha': SOURCE_SHA, 'tag_sha': SOURCE_SHA,
                          'draft_target_commitish': SOURCE_SHA})
        self.assertEqual(config['pointer_previous'], pin(f.pointer_path))
        self.assertEqual(config['publication_lock'],
                         str(f.root / 'finalize-publish.lock'))
        self.assertEqual(config['mapping']['pointer_path'], str(f.pointer_path))
        self.assertEqual(config['mapping']['artifact_root'], str(f.artifact_root))
        # The documented inputs alone produce a config the real finalizer accepts.
        finalizer.validate_config(config)
        finalizer.validate_mapping(config)

    def test_documented_s2_argv_matches_the_doc_text(self):
        # The verbatim test above runs a hand-copied argv; this pins that copy
        # to the S2 invocation actually printed in RELEASE-FINALIZE.md, and
        # pins the checked-in-builder sentence (not "$E/... (in $E, ...)").
        doc = (Path(__file__).resolve().parent.parent
               / 'docs' / 'RELEASE-FINALIZE.md').read_text()
        self.assertNotIn('$E/build-finalize-config.py', doc)
        s2 = doc.split('## S2', 1)[1].split('## S3', 1)[0]
        self.assertIn('$WT/scripts/build-finalize-config.py', s2)
        self.assertNotIn('(in `$E`', s2)
        invocation = s2.split('python3 -B "$WT/scripts/build-finalize-config.py"', 1)[1]
        invocation = invocation.split('```', 1)[0]
        doc_flags = re.findall(r'--[a-z][a-z0-9-]*', invocation)
        fixture_flags = [a for a in self.fixture.doc_argv() if a.startswith('--')]
        self.assertEqual(doc_flags, fixture_flags)

    def test_trusted_pin_mismatch_is_refused(self):
        f = self.fixture
        argv = f.argv('--signer', str(f.signing_cli))
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('signer path differs from the finalizer pin', stderr)
        self.assertFalse(f.config_out.exists())

    def test_receipt_mismatch_is_refused(self):
        f = self.fixture
        unconfirmed = f.root / 'unconfirmed-receipt.json'
        unconfirmed.write_text(json.dumps({
            'root_author': 'lead', 'confirmed': False,
            'artifact_root': str(f.artifact_root),
            'artifact_origin': finalizer.ORIGIN,
        }))
        argv = f.drop(f.argv(), '--receipt') + ['--receipt', str(unconfirmed)]
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('not a confirmed lead receipt', stderr)
        self.assertFalse(f.config_out.exists())

        foreign_origin = f.root / 'foreign-origin-receipt.json'
        foreign_origin.write_text(json.dumps({
            'root_author': 'lead', 'confirmed': True,
            'artifact_root': str(f.artifact_root),
            'artifact_origin': 'https://example.invalid',
        }))
        argv = f.drop(f.argv(), '--receipt') + ['--receipt', str(foreign_origin)]
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('artifact_origin differs from the permanent origin', stderr)
        self.assertFalse(f.config_out.exists())

    def test_pointer_previous_and_lock_paths_are_refused(self):
        f = self.fixture
        # A pointer-previous pin that does not hash to the live pointer file.
        other_pointer = f.root / 'other-pointer.json'
        other_pointer.write_bytes(b'a different previous pointer')
        argv = f.argv('--pointer-previous-file', str(other_pointer))
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('pointer-previous pin differs from the live pointer file', stderr)
        self.assertFalse(f.config_out.exists())

        # The publication lock must live outside the public artifact root.
        argv = f.argv('--publication-lock', str(f.artifact_root / 'finalize-publish.lock'))
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('publication lock must be outside the public artifact root', stderr)
        self.assertFalse(f.config_out.exists())

    def test_pointer_path_and_publication_lock_rejections(self):
        f = self.fixture

        def expect_refusal(argv, needle):
            code, stdout, stderr = f.run(argv)
            self.assertEqual(code, 1, stderr)
            self.assertIn(needle, stderr)
            self.assertNotIn('Traceback', stderr)
            self.assertFalse(f.config_out.exists())

        # --pointer-path: relative, missing parent, inside the artifact root,
        # and omitted while --check-mapping requires a mapping block.
        expect_refusal(
            f.drop(f.argv(), '--pointer-path')
            + ['--pointer-path', 'relative/pointer.json'],
            'pointer path must be absolute')
        expect_refusal(
            f.drop(f.argv(), '--pointer-path')
            + ['--pointer-path', str(f.root / 'no-such-dir' / 'pointer.json')],
            'pointer parent directory is missing')
        expect_refusal(
            f.drop(f.argv(), '--pointer-path')
            + ['--pointer-path', str(f.artifact_root / 'pointer.json')],
            'pointer path missing or inside the public root')
        expect_refusal(
            f.drop(f.argv(), '--pointer-path'),
            'mapping block is incomplete; missing --pointer-path')
        # --publication-lock: relative and missing parent (inside-the-root is
        # covered by test_pointer_previous_and_lock_paths_are_refused).
        expect_refusal(
            f.drop(f.argv(), '--publication-lock')
            + ['--publication-lock', 'relative.lock'],
            'publication lock must be absolute')
        expect_refusal(
            f.drop(f.argv(), '--publication-lock')
            + ['--publication-lock', str(f.root / 'no-such-dir' / 'publish.lock')],
            'publication lock parent directory is missing')
        # --pointer-previous as a bare sha whose size cannot be derived, and
        # --pointer-previous-bytes without --pointer-previous.
        expect_refusal(
            f.drop(f.argv(), '--pointer-previous-file')
            + ['--pointer-previous', 'e' * 64],
            'incomplete --pointer-previous pin')
        expect_refusal(
            f.drop(f.argv(), '--pointer-previous-file')
            + ['--pointer-previous-bytes', '123'],
            '--pointer-previous-bytes without --pointer-previous')

    def test_non_string_inventory_min_version_is_a_clean_refusal(self):
        f = self.fixture
        inventory = json.loads(f.inventory.read_bytes())
        inventory['minVersion'] = 200
        bad_inventory = f.root / 'nonstring-min-inventory.json'
        bad_inventory.write_text(json.dumps(inventory, sort_keys=True) + '\n')
        argv = f.drop(f.argv(), '--inventory')
        argv = f.drop(argv, '--inventory-sha256')
        argv = f.drop(argv, '--sha256-map')
        argv += ['--inventory', str(bad_inventory),
                 '--inventory-sha256', pin(bad_inventory)['sha256']]
        code, stdout, stderr = f.run(argv)
        self.assertEqual(code, 1)
        self.assertIn('invalid minimum version', stderr)
        self.assertNotIn('Traceback', stderr)
        self.assertFalse(f.config_out.exists())


if __name__ == '__main__':
    unittest.main(verbosity=2)
