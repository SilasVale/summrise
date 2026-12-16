#!/usr/bin/env python3
"""Offline fixture tests for the release finalizer's write order and receipts."""
import importlib.util
import inspect
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock


spec = importlib.util.spec_from_file_location(
    'finalize_release', Path(__file__).with_name('finalize-release.py')
)
finalizer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(finalizer)


class ReleaseFixture:
    def __init__(self, root):
        self.root = root
        self.events = []
        self.published = False
        self.native_mismatch = False
        self.public_mismatch = False
        self.revocations_present = False
        self.pointer_mismatch = False
        self.promote_error = False
        self.snapshot_main_sha = None
        self.stage_error = None
        self.download_error = None
        self.download_calls = 0
        self.stage_calls = 0
        self.last_evidence = None
        self.pointer = root / 'pointer.json'
        self.pointer.write_bytes(b'previous pointer')
        self.artifact_root = root / 'mirror'
        self.artifact_root.mkdir()
        self.config = {
            'schema': 1, 'go': True, 'repository': 'fixture/release',
            'source_sha': 'a' * 40, 'version': '2.0.987', 'channel': 'canary',
            'tag': 'v2.0.987', 'release_id': 1, 'ci_run_id': 2, 'installer_run_id': 3,
            'authority': {'main_sha': 'a' * 40, 'tag_sha': 'a' * 40,
                          'draft_target_commitish': 'a' * 40},
            'artifact_origin': finalizer.ORIGIN,
            'artifact_base': finalizer.ORIGIN + '/v2.0.987/canary',
            'proof_base': 'https://github.com/fixture/release/releases/download/v2.0.987',
            'min_version': '2.0.0', 'launcher_public_key': 'b' * 64,
            'release_public_key': 'c' * 64, 'release_source_root': str(root),
            'publication_lock': str(root / 'publish.lock'),
            'pointer_previous': finalizer.pin(self.pointer),
            'helper': {'path': str(finalizer.TRUSTED_HELPER),
                       'pin': {'sha256': finalizer.TRUSTED_HELPER_SHA}},
            'signer': {'path': str(finalizer.TRUSTED_CLI), 'pin': {
                'sha256': finalizer.TRUSTED_CLI_SHA, 'bytes': finalizer.TRUSTED_CLI_BYTES,
            }},
            'release_cli': {'sha256': 'd' * 64, 'bytes': 1},
        }
        mapping_receipt = root / 'mapping.json'
        mapping_receipt.write_text(json.dumps({
            'root_author': 'lead', 'confirmed': True,
            'artifact_root': str(self.artifact_root), 'artifact_origin': finalizer.ORIGIN,
        }))
        self.config['mapping'] = {
            'kind': 'nginx-static-v1', 'confirmed': True,
            'artifact_root': str(self.artifact_root), 'pointer_path': str(self.pointer),
            'pointer_url': 'https://console.saisi.online/installers/release-canary.json',
            'receipt_path': str(mapping_receipt), 'receipt_pin': finalizer.pin(mapping_receipt),
        }
        self.files = {
            name: (name + '\n').encode() for name in sorted(finalizer.names(self.config))
        }
        self.config['inventory_sha256'] = finalizer.sha(self.files['inventory.json'])
        self.config['expected_assets'] = [
            {'id': ident, 'name': name, 'size': len(raw), 'state': 'uploaded'}
            for ident, (name, raw) in enumerate(self.files.items(), 1)
        ]
        # Use the real MirrorClient proof gate and receipt check with a fixture backend.
        self.mirror = finalizer.MirrorClient.__new__(finalizer.MirrorClient)
        self.mirror.c = self.config
        self.mirror.backend = self

    def snapshot(self, config):
        self.events.append(('snapshot', 'public' if self.published else 'draft'))
        source = {'sha': config['source_sha']}
        main = {'sha': self.snapshot_main_sha or source['sha']}
        workflow = {'head_sha': source['sha'], 'event': 'push', 'status': 'completed',
                    'conclusion': 'success'}
        return {
            'main': main, 'tag': source,
            'ci': dict(workflow, id=config['ci_run_id'], head_branch='main',
                       path='.github/workflows/ci.yml'),
            'installer': dict(workflow, id=config['installer_run_id'], head_branch=config['tag'],
                              path='.github/workflows/installer.yml'),
            'release': {'id': config['release_id'], 'tag_name': config['tag'],
                        'target_commitish': source['sha'], 'draft': not self.published,
                        'prerelease': self.published, 'assets': config['expected_assets']},
        }

    def download_asset(self, ident, size, transport=None):
        self.download_calls += 1
        if self.download_error is not None:
            raise self.download_error
        return self.files[self.config['expected_assets'][ident - 1]['name']]

    def publish(self, config):
        self.events.append(('publish',))
        self.published = True
        return {'id': config['release_id'], 'draft': False}

    def public_asset(self, url, size, name=None, assets=None, expected_sha=None, sources=None):
        if not self.published:
            raise AssertionError('anonymous download attempted before publication')
        name = name or url.removeprefix(self.config['proof_base'] + '/')
        raw = self.files[name]
        if sources is not None:
            sources[name] = {'endpoint': 'web', 'asset_id': None,
                             'redirects': 0, 'redirect_hosts': []}
        return b'x' * len(raw) if self.public_mismatch else raw

    def verify(self, bundle, label):
        self.events.append(('verify', label))
        actual = {file.name: file.read_bytes() for file in bundle.iterdir()}
        if actual != self.files:
            raise finalizer.Refusal('bundle differs from fixture bytes')
        return {file.name: finalizer.pin(file) for file in bundle.iterdir()}

    def stage_verified(self, bundle, **kwargs):
        self.stage_calls += 1
        self.events.append(('stage', bundle.name))
        if self.stage_error is not None:
            raise self.stage_error
        files = {}
        for source in bundle.iterdir():
            target = self.artifact_root / source.name
            with target.open('xb') as out:
                out.write(source.read_bytes())
            files[target.name] = finalizer.pin(target)
        return {'artifact_base': kwargs['artifact_base'],
                'inventory_sha256': kwargs['inventory_sha256'], 'files': files}

    def promote_pointer(self, document, **kwargs):
        self.events.append(('promote',))
        if finalizer.pin(self.pointer) != kwargs['expected_previous']:
            raise finalizer.Refusal('fixture pointer CAS differs')
        self.pointer.write_bytes(document.read_bytes())
        if self.promote_error:
            raise OSError('fixture promotion receipt write failed')
        return {'publication_receipt': kwargs['publication_receipt']}

    def transport(self, method, url, headers, body, limit):
        if method != 'GET':
            raise AssertionError(f'unexpected fixture HTTP method: {method}')
        pointer_url = ((self.config.get('mapping') or {}).get('pointer_url')
                       or 'https://console.saisi.online/installers/release-'
                       + self.config['channel'] + '.json')
        if url == pointer_url:
            self.events.append(('pointer proof',))
            raw = self.pointer.read_bytes()
            return 200, {}, b'x' * len(raw) if self.pointer_mismatch else raw
        name = url.removeprefix(self.config['artifact_base'] + '/')
        if name == 'revocations.json':
            self.events.append(('revocations proof',))
            return (200 if self.revocations_present else 404), {}, b''
        if name not in self.files:
            raise AssertionError(f'unexpected fixture HTTP URL: {url}')
        raw = (self.artifact_root / name).read_bytes()
        return 200, {}, b'x' * len(raw) if self.native_mismatch else raw

    def run(self, phase='finalize', skip_authority_precheck=False,
            candidate_dir=None, rollback_manifest=None):
        result = finalizer.run(self.config, self.root, self, self.mirror, self,
                               candidate_dir=candidate_dir,
                               rollback_manifest=rollback_manifest,
                               execute=True, phase=phase, transport=self.transport,
                               skip_authority_precheck=skip_authority_precheck)
        if result.get('evidence'):
            self.last_evidence = Path(result['evidence'])
        return result

    def receipt(self, name):
        evidence = self.last_evidence or next(self.root.glob('release-final-*'))
        return json.loads((evidence / (name + '.json')).read_bytes())


class FinalizerTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.fixture = ReleaseFixture(Path(scratch.name).resolve())

    def test_native_proof_precedes_publication_and_pointer_is_last(self):
        f = self.fixture
        result = f.run()
        self.assertEqual(f.events, [
            ('snapshot', 'draft'), ('verify', 'draft'), ('snapshot', 'draft'),
            ('stage', 'draft'), ('verify', 'native'), ('revocations proof',),
            ('snapshot', 'draft'), ('publish',), ('verify', 'public'),
            ('snapshot', 'public'), ('promote',), ('pointer proof',),
        ])
        self.assertEqual(result['state'], 'PUBLISHED_DELIVERED_AND_POINTER_VERIFIED')
        self.assertTrue(result['pointer_last'])
        pins = f.receipt('result')['files']
        self.assertEqual(len(pins), 12)
        self.assertEqual(f.receipt('mirror-stage')['files'], pins)
        self.assertEqual(set(f.receipt('same-host-files')), set(pins))
        self.assertEqual(f.receipt('same-host-revocations')['status'], 404)
        self.assertFalse(f.receipt('publish')['draft'])
        self.assertEqual(f.receipt('pointer-promote')['publication_receipt'], {
            'state': 'PUBLIC_BUNDLE_VERIFIED', 'release_id': 1,
            'source_sha': 'a' * 40, 'inventory_sha256': f.config['inventory_sha256'],
        })
        self.assertEqual(f.receipt('pointer-public')['sha256'], finalizer.pin(f.pointer)['sha256'])

    def test_native_hash_mismatch_keeps_release_draft(self):
        f = self.fixture
        f.native_mismatch = True
        with self.assertRaisesRegex(finalizer.Refusal, 'same-host mirror HTTP bytes differ'):
            f.run()
        self.assertFalse(f.published)
        self.assertIs(f.receipt('failure')['pointer_unchanged'], True)
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')

    def test_revocations_must_be_absent_before_publication(self):
        f = self.fixture
        f.revocations_present = True
        with self.assertRaisesRegex(finalizer.Refusal, 'native optional revocations'):
            f.run()
        self.assertFalse(f.published)
        self.assertIs(f.receipt('failure')['pointer_unchanged'], True)

    def test_public_hash_mismatch_prevents_promotion(self):
        f = self.fixture
        f.public_mismatch = True
        with self.assertRaisesRegex(finalizer.Refusal, 'public GitHub bytes differ'):
            f.run()
        self.assertTrue(f.published)
        self.assertNotIn(('promote',), f.events)
        self.assertIs(f.receipt('failure')['pointer_unchanged'], True)
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')

    def test_pointer_https_mismatch_after_promotion_leaves_state_unknown(self):
        f = self.fixture
        f.pointer_mismatch = True
        with self.assertRaisesRegex(finalizer.Refusal, 'public channel pointer differs'):
            f.run()
        self.assertEqual(f.events[-2:], [('promote',), ('pointer proof',)])
        self.assertEqual(f.pointer.read_bytes(), f.files['release-2.0.987-canary.json'])
        self.assertIsNone(f.receipt('failure')['pointer_unchanged'])

    def test_error_within_promotion_leaves_pointer_state_unknown(self):
        f = self.fixture
        f.promote_error = True
        with self.assertRaisesRegex(finalizer.Refusal, 'fixture promotion receipt write failed'):
            f.run()
        self.assertEqual(f.events[-1], ('promote',))
        self.assertEqual(f.pointer.read_bytes(), f.files['release-2.0.987-canary.json'])
        self.assertIsNone(f.receipt('failure')['pointer_unchanged'])

    def test_draft_phase_leaves_release_mirror_and_pointer_untouched(self):
        f = self.fixture
        self.assertEqual(f.run(phase='draft')['state'], 'DRAFT_VERIFIED')
        self.assertEqual(f.events, [
            ('snapshot', 'draft'), ('verify', 'draft'), ('snapshot', 'draft'),
        ])
        self.assertEqual(list(f.artifact_root.iterdir()), [])
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')
        self.assertFalse(f.receipt('draft-verified')['published'])


class CandidatePhaseTests(unittest.TestCase):
    """Candidate-before-pointer: verify the draft, prove the pointer is untouched, never stage."""

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        self.fixture = ReleaseFixture(self.root)
        self.candidate = self.root / 'candidate-2.0.987'

    def test_candidate_copies_verified_draft_and_proves_pointer_untouched(self):
        f = self.fixture
        result = f.run(phase='candidate', candidate_dir=self.candidate)
        self.assertEqual(result['state'], 'CANDIDATE_VERIFIED')
        self.assertFalse(result['published'])
        self.assertEqual(result['assets'], 12)
        self.assertEqual(result['candidate_dir'], str(self.candidate))
        self.assertIs(result['pointer_unchanged'], True)
        self.assertEqual(f.events, [
            ('snapshot', 'draft'), ('verify', 'draft'), ('snapshot', 'draft'),
            ('pointer proof',),
        ])
        self.assertNotIn(('stage', 'draft'), f.events)
        self.assertNotIn(('publish',), f.events)
        self.assertNotIn(('promote',), f.events)
        self.assertEqual(f.stage_calls, 0)
        self.assertFalse(f.published)
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')
        self.assertEqual(list(f.artifact_root.iterdir()), [])
        self.assertEqual(
            {p.name: p.read_bytes() for p in self.candidate.iterdir()},
            f.files,
        )
        self.assertEqual({p.name: p.stat().st_mode & 0o777 for p in self.candidate.iterdir()},
                         {name: 0o600 for name in f.files})
        receipt = f.receipt('candidate-verified')
        self.assertEqual(receipt['state'], 'CANDIDATE_VERIFIED')
        self.assertFalse(receipt['published'])
        self.assertEqual(receipt['assets'], 12)
        self.assertEqual(receipt['candidate_dir'], str(self.candidate))
        self.assertIs(receipt['pointer_unchanged'], True)
        self.assertEqual(receipt['pointer_previous'], finalizer.pin(f.pointer))
        self.assertEqual(receipt['files'], {name: finalizer.pin(self.candidate / name)
                                            for name in f.files})
        self.assertEqual(receipt['pointer']['url'], f.config['mapping']['pointer_url'])
        self.assertEqual(receipt['pointer']['sha256'], finalizer.pin(f.pointer)['sha256'])
        self.assertEqual(f.receipt('pointer-unchanged'), receipt['pointer'])

    def test_candidate_is_idempotent_read_only(self):
        f = self.fixture
        second = self.root / 'candidate-second'
        one = f.run(phase='candidate', candidate_dir=self.candidate)
        events = list(f.events)
        two = f.run(phase='candidate', candidate_dir=second)
        self.assertEqual(one['state'], 'CANDIDATE_VERIFIED')
        self.assertEqual(two['state'], 'CANDIDATE_VERIFIED')
        self.assertEqual(f.events, events + events)
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')
        self.assertEqual(list(f.artifact_root.iterdir()), [])
        self.assertEqual(f.stage_calls, 0)
        self.assertFalse(f.published)
        self.assertEqual({p.name for p in second.iterdir()}, set(f.files))
        self.assertEqual({p.name: p.read_bytes() for p in second.iterdir()}, f.files)

    def test_candidate_refuses_a_non_empty_candidate_directory(self):
        f = self.fixture
        self.candidate.mkdir()
        (self.candidate / 'keep').write_bytes(b'preexisting')
        with self.assertRaisesRegex(finalizer.Refusal, 'candidate directory collision'):
            f.run(phase='candidate', candidate_dir=self.candidate)
        self.assertEqual((self.candidate / 'keep').read_bytes(), b'preexisting')
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')
        self.assertEqual(f.events, [])

    def test_candidate_refuses_when_pointer_moved(self):
        f = self.fixture
        f.pointer_mismatch = True
        with self.assertRaisesRegex(finalizer.Refusal, 'candidate-before-pointer violated'):
            f.run(phase='candidate', candidate_dir=self.candidate)
        self.assertFalse(self.candidate.exists())
        self.assertNotIn(('stage', 'draft'), f.events)
        self.assertNotIn(('publish',), f.events)
        self.assertNotIn(('promote',), f.events)
        self.assertEqual(f.stage_calls, 0)
        self.assertFalse(f.published)
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')
        failure = f.receipt('failure')
        self.assertEqual(failure['state'], 'STOPPED')
        self.assertIs(failure['pointer_unchanged'], True)
        self.assertIn('candidate-before-pointer violated', failure['reason'])

    def test_candidate_refuses_when_pointer_changes_length(self):
        f = self.fixture
        f.pointer.write_bytes(b'moved to a longer pointer\n')
        with self.assertRaisesRegex(finalizer.Refusal, 'candidate-before-pointer violated'):
            f.run(phase='candidate', candidate_dir=self.candidate)
        self.assertFalse(self.candidate.exists())
        self.assertEqual(f.events[-1], ('pointer proof',))
        self.assertNotIn(('stage', 'draft'), f.events)
        self.assertNotIn(('publish',), f.events)
        self.assertNotIn(('promote',), f.events)
        failure = f.receipt('failure')
        self.assertIn('candidate-before-pointer violated', failure['reason'])
        self.assertIs(failure['pointer_unchanged'], True)

    def test_candidate_requires_complete_pointer_previous_pin(self):
        for bad in (None, {}, {'sha256': 'a' * 64}, {'bytes': 16}):
            f = ReleaseFixture(Path(tempfile.mkdtemp(dir=self.root)).resolve())
            if bad is None:
                f.config.pop('pointer_previous')
            else:
                f.config['pointer_previous'] = bad
            with self.assertRaisesRegex(finalizer.Refusal, 'complete pointer_previous'):
                f.run(phase='candidate', candidate_dir=self.root / ('candidate-bad-' + str(len(f.events))))
            self.assertNotIn(('publish',), f.events)
            self.assertEqual(f.pointer.read_bytes(), b'previous pointer')

    def test_candidate_then_finalize_publishes_exactly_once(self):
        f = self.fixture
        candidate = f.run(phase='candidate', candidate_dir=self.candidate)
        self.assertEqual(candidate['state'], 'CANDIDATE_VERIFIED')
        self.assertEqual(f.stage_calls, 0)
        self.assertEqual(list(f.artifact_root.iterdir()), [])
        result = f.run(phase='finalize')
        self.assertEqual(result['state'], 'PUBLISHED_DELIVERED_AND_POINTER_VERIFIED')
        self.assertEqual(f.stage_calls, 1)
        self.assertEqual(f.events, [
            ('snapshot', 'draft'), ('verify', 'draft'), ('snapshot', 'draft'),
            ('pointer proof',),
            ('snapshot', 'draft'), ('verify', 'draft'), ('snapshot', 'draft'),
            ('stage', 'draft'), ('verify', 'native'), ('revocations proof',),
            ('snapshot', 'draft'), ('publish',), ('verify', 'public'),
            ('snapshot', 'public'), ('promote',), ('pointer proof',),
        ])
        self.assertEqual(f.pointer.read_bytes(), f.files['release-2.0.987-canary.json'])
        self.assertEqual(len(f.receipt('result')['files']), 12)
        self.assertTrue(result['pointer_last'])

    def test_candidate_works_without_mapping_by_deriving_pointer_url(self):
        f = self.fixture
        f.config.pop('mapping')
        result = f.run(phase='candidate', candidate_dir=self.candidate)
        self.assertEqual(result['state'], 'CANDIDATE_VERIFIED')
        receipt = f.receipt('candidate-verified')
        self.assertEqual(receipt['pointer']['url'],
                         'https://console.saisi.online/installers/release-canary.json')
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')

    def test_candidate_defaults_to_hold_without_execute_or_go(self):
        f = self.fixture
        f.config['go'] = False
        self.assertEqual(f.run(phase='candidate', candidate_dir=self.candidate),
                         {'state': 'HOLD', 'executed': False})
        self.assertEqual(f.events, [])
        self.assertFalse(self.candidate.exists())
        f.config['go'] = True
        result = finalizer.run(f.config, self.root, f, f.mirror, f, candidate_dir=self.candidate,
                               execute=False, phase='candidate', transport=f.transport)
        self.assertEqual(result, {'state': 'HOLD', 'executed': False})
        self.assertFalse(self.candidate.exists())

    def test_candidate_options_are_rejected_on_other_phases(self):
        f = self.fixture
        with self.assertRaisesRegex(finalizer.Refusal, 'only apply to --phase candidate'):
            f.run(phase='draft', candidate_dir=None, rollback_manifest=self.root / 'sums')
        with self.assertRaisesRegex(finalizer.Refusal, 'only apply to --phase candidate'):
            f.run(phase='draft', candidate_dir=self.candidate)
        with self.assertRaisesRegex(finalizer.Refusal, 'candidate phase requires --candidate-out'):
            f.run(phase='candidate', candidate_dir=None)

    def test_candidate_refuses_candidate_dir_inside_mirror_or_pointer(self):
        f = self.fixture
        with self.assertRaisesRegex(finalizer.Refusal, 'outside the mirror artifact root'):
            f.run(phase='candidate', candidate_dir=f.artifact_root / 'candidate')
        f.config['mapping']['pointer_path'] = str(self.candidate / 'pointer.json')
        with self.assertRaisesRegex(finalizer.Refusal, 'outside the pointer path'):
            f.run(phase='candidate', candidate_dir=self.candidate)

    def test_candidate_refuses_a_missing_parent_directory(self):
        f = self.fixture
        with self.assertRaisesRegex(finalizer.Refusal, 'candidate directory parent is missing'):
            f.run(phase='candidate', candidate_dir=self.root / 'missing' / 'candidate')
        self.assertEqual(f.events, [])
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')

    def test_candidate_rollback_manifest_is_pinned_without_fetching(self):
        f = self.fixture
        previous = '2.0.50'
        lines = [f'{finalizer.sha(f"{previous}-{i}".encode()):0>64}  previous-{i}.bin'
                 for i in range(3)]
        sums = self.root / 'previous-SHA256SUMS'
        sums.write_text('\n'.join(lines) + '\n')
        result = f.run(phase='candidate', candidate_dir=self.candidate,
                       rollback_manifest=sums)
        rollback = result['rollback']
        self.assertEqual(rollback['manifest'], finalizer.pin(sums))
        self.assertEqual(rollback['assets'], 3)
        self.assertEqual(rollback['files'], ['previous-0.bin', 'previous-1.bin', 'previous-2.bin'])
        self.assertEqual(f.receipt('candidate-verified')['rollback'], rollback)
        self.assertEqual(f.receipt('rollback-manifest'), rollback)
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')
        self.assertNotIn(('stage', 'draft'), f.events)

    def test_candidate_refuses_bad_rollback_manifest(self):
        f = self.fixture
        for content in (b'', b'not-a-sha  file.exe\n',
                        (b'a' * 64 + b'  ../escape.exe\n')):
            bad = self.root / 'bad-SHA256SUMS'
            bad.write_bytes(content)
            with self.assertRaises(finalizer.Refusal):
                f.run(phase='candidate', candidate_dir=self.candidate, rollback_manifest=bad)
            self.assertFalse(self.candidate.exists())
            self.assertEqual(f.pointer.read_bytes(), b'previous pointer')
        duplicate = self.root / 'dup-SHA256SUMS'
        duplicate.write_text(('a' * 64 + '  same.bin\n') * 2)
        with self.assertRaisesRegex(finalizer.Refusal, 'lists a file twice'):
            f.run(phase='candidate', candidate_dir=self.candidate, rollback_manifest=duplicate)


class AuthorityPrecheckTests(unittest.TestCase):
    """The v2.0.39 lesson: a stale authority tuple must refuse before one asset byte is read."""

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.fixture = ReleaseFixture(Path(scratch.name).resolve())

    def forbid_downloads(self):
        sentinel = mock.Mock(side_effect=AssertionError('asset download attempted'))
        self.fixture.download_asset = sentinel
        return sentinel

    def test_stale_configured_main_refuses_before_any_asset_download(self):
        f = self.fixture
        f.config['authority']['main_sha'] = 'b' * 40
        download = self.forbid_downloads()
        with self.assertRaisesRegex(finalizer.Refusal, 'stale authority tuple') as caught:
            f.run(phase='draft')
        message = str(caught.exception)
        for label in ('main', 'tag', 'source', 'draft_target'):
            self.assertIn(label + '=', message)
        self.assertIn('b' * 40, message)
        self.assertIn('a' * 40, message)
        download.assert_not_called()
        self.assertEqual(f.events, [])

    def test_matching_authority_tuple_proceeds_to_draft(self):
        f = self.fixture
        original = f.download_asset
        download = mock.Mock(side_effect=original)
        f.download_asset = download
        self.assertEqual(f.run(phase='draft')['state'], 'DRAFT_VERIFIED')
        self.assertEqual(download.call_count, 12)
        self.assertEqual(f.events, [('snapshot', 'draft'), ('verify', 'draft'),
                                    ('snapshot', 'draft')])

    def test_live_main_advance_refuses_before_any_asset_download(self):
        f = self.fixture
        f.snapshot_main_sha = 'c' * 40
        download = self.forbid_downloads()
        with self.assertRaisesRegex(finalizer.Refusal, 'main/tag/source SHA differs') as caught:
            f.run(phase='draft')
        self.assertIn('main=' + 'c' * 40, str(caught.exception))
        self.assertIn('source=' + 'a' * 40, str(caught.exception))
        download.assert_not_called()
        self.assertEqual(f.events, [('snapshot', 'draft')])

    def test_skip_precheck_bypasses_stale_config_tuple_only(self):
        f = self.fixture
        f.config['authority']['main_sha'] = 'b' * 40  # stale config; live snapshot is consistent
        original = f.download_asset
        download = mock.Mock(side_effect=original)
        f.download_asset = download
        self.assertEqual(f.run(phase='draft', skip_authority_precheck=True)['state'],
                         'DRAFT_VERIFIED')
        self.assertEqual(download.call_count, 12)

    def test_skip_precheck_still_enforces_live_authority_gate(self):
        f = self.fixture
        f.snapshot_main_sha = 'c' * 40
        download = self.forbid_downloads()
        with self.assertRaisesRegex(finalizer.Refusal, 'main/tag/source SHA differs'):
            f.run(phase='draft', skip_authority_precheck=True)
        download.assert_not_called()


class RecordingTransport:
    """Fake transport with http_transport's signature; records every call."""

    def __init__(self, responder):
        self.responder = responder
        self.calls = []

    def __call__(self, method, url, headers, body, limit):
        self.calls.append({'method': method, 'url': url,
                           'headers': dict(headers), 'body': body, 'limit': limit})
        return self.responder(method, url, headers, body, limit)


class PublicAssetFallbackTests(unittest.TestCase):
    TOKEN = 'SENTINEL_TOKEN_DO_NOT_LOG'
    REPO = 'fixture/release'
    NAME = 'READY'
    ASSET_ID = 42
    WEB_URL = 'https://github.com/fixture/release/releases/download/v2.0.999/READY'
    API_URL = 'https://api.github.com/repos/fixture/release/releases/assets/42'
    SIGNED = 'https://release-assets.githubusercontent.com/signed/READY'

    def setUp(self):
        self.raw = b'exact READY bytes\n'
        self.assets = [{'id': self.ASSET_ID, 'name': self.NAME,
                        'size': len(self.raw), 'state': 'uploaded'}]
        self.sources = {}
        self.transport = None

    def make_api(self, responder):
        self.transport = RecordingTransport(responder)
        return finalizer.GitHubAPI(self.REPO, self.TOKEN, transport=self.transport)

    def fetch(self, api):
        return api.public_asset(self.WEB_URL, len(self.raw), self.NAME,
                                self.assets, finalizer.sha(self.raw), self.sources)

    def web_refusal(self, url):
        raise finalizer.TransportRefusal('HTTP transport failed')

    def test_web_transport_refusal_falls_back_to_api_with_exact_bytes_and_evidence(self):
        def responder(method, url, headers, body, limit):
            if url == self.WEB_URL:
                self.web_refusal(url)
            if url == self.API_URL:
                return 302, {'Location': self.SIGNED}, b''
            if url == self.SIGNED:
                return 200, {}, self.raw
            raise AssertionError('unexpected URL: ' + url)

        api = self.make_api(responder)
        self.assertEqual(self.fetch(api), self.raw)
        marker = self.sources[self.NAME]
        self.assertEqual(marker['endpoint'], 'api')
        self.assertEqual(marker['asset_id'], self.ASSET_ID)
        self.assertGreaterEqual(marker['redirects'], 1)
        self.assertIn('release-assets.githubusercontent.com', marker['redirect_hosts'])
        api_calls = [c for c in self.transport.calls if c['url'] == self.API_URL]
        self.assertEqual(len(api_calls), 1)
        self.assertEqual(api_calls[0]['headers']['Accept'], 'application/octet-stream')
        self.assertEqual(api_calls[0]['headers']['Authorization'], 'Bearer ' + self.TOKEN)
        web_calls = [c for c in self.transport.calls if c['url'] == self.WEB_URL]
        self.assertEqual(len(web_calls), 1)
        self.assertNotIn('Authorization', web_calls[0]['headers'])

    def test_web_success_stays_web_and_never_calls_api(self):
        def responder(method, url, headers, body, limit):
            if url == self.WEB_URL:
                return 200, {}, self.raw
            raise AssertionError('unexpected URL: ' + url)

        api = self.make_api(responder)
        self.assertEqual(self.fetch(api), self.raw)
        marker = self.sources[self.NAME]
        self.assertEqual(marker['endpoint'], 'web')
        self.assertIsNone(marker['asset_id'])
        self.assertEqual(marker['redirects'], 0)
        self.assertEqual(marker['redirect_hosts'], [])
        self.assertFalse(any(c['url'].startswith('https://api.github.com/')
                             for c in self.transport.calls))

    def test_api_host_and_path_allowlist(self):
        def evil_api(method, url, headers, body, limit):
            if url == self.WEB_URL:
                self.web_refusal(url)
            if url == self.API_URL:
                return 302, {'Location': 'https://evil.example/x'}, b''
            raise AssertionError('unexpected URL: ' + url)

        with self.assertRaisesRegex(finalizer.Refusal, 'asset redirect host'):
            self.fetch(self.make_api(evil_api))

        def evil_web(method, url, headers, body, limit):
            if url == self.WEB_URL:
                return 302, {'Location': 'https://evil.example/x'}, b''
            raise AssertionError('unexpected URL: ' + url)

        with self.assertRaisesRegex(finalizer.Refusal, 'GitHub download redirect host'):
            self.fetch(self.make_api(evil_web))

        transport = RecordingTransport(lambda *a: self.web_refusal(a[1]))
        bad = finalizer.GitHubAPI('bad repo', self.TOKEN, transport=transport)
        with self.assertRaisesRegex(finalizer.Refusal, 'repository'):
            bad.public_asset(self.WEB_URL, len(self.raw), self.NAME,
                             self.assets, finalizer.sha(self.raw), {})
        self.assertEqual(len(transport.calls), 1)

    def test_size_and_sha_mismatch_are_fatal(self):
        def bad_size(method, url, headers, body, limit):
            if url == self.WEB_URL:
                self.web_refusal(url)
            if url == self.API_URL:
                return 200, {}, self.raw[:-1]
            raise AssertionError('unexpected URL: ' + url)

        with self.assertRaisesRegex(finalizer.Refusal, 'asset byte length differs'):
            self.fetch(self.make_api(bad_size))

        def bad_sha(method, url, headers, body, limit):
            if url == self.WEB_URL:
                self.web_refusal(url)
            if url == self.API_URL:
                return 200, {}, b'x' * len(self.raw)
            raise AssertionError('unexpected URL: ' + url)

        with self.assertRaisesRegex(finalizer.Refusal, 'public asset sha256 differs'):
            self.fetch(self.make_api(bad_sha))

        def web_bad_sha(method, url, headers, body, limit):
            if url == self.WEB_URL:
                return 200, {}, b'x' * len(self.raw)
            raise AssertionError('unexpected URL: ' + url)

        api = self.make_api(web_bad_sha)
        with self.assertRaisesRegex(finalizer.Refusal, 'public asset sha256 differs'):
            self.fetch(api)
        self.assertFalse(any(c['url'] == self.API_URL for c in self.transport.calls))

    def test_non_transport_web_refusal_does_not_fall_back(self):
        def web_404(method, url, headers, body, limit):
            if url == self.WEB_URL:
                return 404, {}, b''
            raise AssertionError('unexpected URL: ' + url)

        api = self.make_api(web_404)
        with self.assertRaisesRegex(finalizer.Refusal, 'public download status'):
            self.fetch(api)
        self.assertFalse(any(c['url'] == self.API_URL for c in self.transport.calls))

    def test_token_never_leaks(self):
        def responder(method, url, headers, body, limit):
            if url == self.WEB_URL:
                self.web_refusal(url)
            if url == self.API_URL:
                return 302, {'Location': self.SIGNED}, b''
            if url == self.SIGNED:
                return 200, {}, self.raw
            raise AssertionError('unexpected URL: ' + url)

        api = self.make_api(responder)
        self.fetch(api)
        self.assertNotIn(self.TOKEN, json.dumps(self.sources))
        self.assertNotIn(self.TOKEN, ' '.join(c['url'] for c in self.transport.calls))
        self.assertEqual(set(self.sources[self.NAME]),
                         {'endpoint', 'asset_id', 'redirects', 'redirect_hosts'})
        authed = [c for c in self.transport.calls if 'Authorization' in c['headers']]
        self.assertEqual(len(authed), 1)
        self.assertEqual(authed[0]['url'], self.API_URL)
# Rebase resolution: the source line's finalizer self-tests were an older, shorter suite. Keep the
# richer precheck/fallback tests already on this line and add the proven-revision cases the source
# commit uniquely contributes: signature defaults, refusal paths, destination-exists and adapter pin.
class ProvenRevisionTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.fixture = ReleaseFixture(Path(scratch.name).resolve())

    def test_run_exposes_four_proven_defaults(self):
        parameters = list(inspect.signature(finalizer.run).parameters.values())
        self.assertEqual([p.name for p in parameters[-4:]],
                         ['execute', 'phase', 'transport', 'skip_authority_precheck'])
        self.assertEqual([p.default for p in parameters[-4:]],
                         [False, 'finalize', finalizer.http_transport, False])

    def test_stale_live_authority_refuses_before_any_download(self):
        f = self.fixture
        f.config['authority'] = {
            'main_sha': 'a' * 40, 'tag_sha': 'a' * 40,
            'draft_target_commitish': 'a' * 40,
        }
        f.snapshot_main_sha = 'c' * 40
        with self.assertRaisesRegex(finalizer.Refusal, 'refusing before any asset download'):
            f.run()
        self.assertEqual(f.download_calls, 0)
        self.assertNotIn(('publish',), f.events)
        self.assertIs(f.receipt('failure')['no_old_files_deleted'], True)

    def test_public_asset_falls_back_to_api_only_on_transport_refusal(self):
        raw = b'inventory bytes'
        expected_sha = finalizer.sha(raw)
        assets = [{'id': 7, 'name': 'inventory.json', 'size': len(raw), 'state': 'uploaded'}]

        class Transport:
            def __init__(self, fail_web):
                self.fail_web = fail_web
                self.urls = []

            def __call__(self, method, url, headers, body, limit):
                self.urls.append(url)
                if self.fail_web and 'api.github.com' not in url:
                    raise finalizer.TransportRefusal('web endpoint unreachable')
                return 200, {}, raw

        fallback = Transport(fail_web=True)
        api = finalizer.GitHubAPI('fixture/release', 'token', transport=fallback)
        sources = {}
        out = api.public_asset('https://proof.example/inventory.json', len(raw),
                               'inventory.json', assets, expected_sha, sources)
        self.assertEqual(out, raw)
        self.assertEqual(sources['inventory.json']['endpoint'], 'api')
        self.assertEqual(sources['inventory.json']['asset_id'], 7)
        self.assertTrue(any('api.github.com' in url for url in fallback.urls))

        direct = Transport(fail_web=False)
        api = finalizer.GitHubAPI('fixture/release', 'token', transport=direct)
        sources = {}
        self.assertEqual(api.public_asset('https://proof.example/inventory.json', len(raw),
                                          'inventory.json', assets, expected_sha, sources), raw)
        self.assertEqual(sources['inventory.json']['endpoint'], 'web')
        self.assertFalse(any('api.github.com' in url for url in direct.urls))

    def test_public_asset_does_not_fall_back_on_plain_refusal(self):
        class PlainRefusalTransport:
            def __call__(self, method, url, headers, body, limit):
                raise finalizer.Refusal('plain refusal, not a transport failure')

        api = finalizer.GitHubAPI('fixture/release', 'token', transport=PlainRefusalTransport())
        with self.assertRaisesRegex(finalizer.Refusal, 'plain refusal, not a transport failure'):
            api.public_asset('https://proof.example/inventory.json', 4, 'inventory.json',
                             [{'id': 7, 'name': 'inventory.json', 'size': 4, 'state': 'uploaded'}],
                             '0' * 64, {})

    def test_refusal_stops_phase_without_retry_or_resume(self):
        f = self.fixture
        f.download_error = finalizer.Refusal('download refused by fixture')
        with self.assertRaisesRegex(finalizer.Refusal, 'download refused by fixture'):
            f.run()
        self.assertEqual(f.download_calls, 1)
        self.assertEqual(f.stage_calls, 0)
        self.assertNotIn(('publish',), f.events)
        failure = f.receipt('failure')
        self.assertEqual(failure['state'], 'STOPPED')
        self.assertIs(failure['no_old_files_deleted'], True)
        self.assertEqual(f.pointer.read_bytes(), b'previous pointer')

    def test_destination_exists_stops_without_deleting_or_retrying(self):
        f = self.fixture
        existing = f.artifact_root / 'v2.0.987' / 'canary'
        existing.mkdir(parents=True)
        marker = existing / 'keep-me'
        marker.write_bytes(b'preexisting')
        f.stage_error = finalizer.Refusal('DESTINATION_EXISTS: ' + str(existing))
        with self.assertRaisesRegex(finalizer.Refusal, 'DESTINATION_EXISTS'):
            f.run()
        self.assertEqual(f.stage_calls, 1)
        self.assertEqual(marker.read_bytes(), b'preexisting')
        self.assertTrue(existing.is_dir())
        self.assertIs(f.receipt('failure')['no_old_files_deleted'], True)
        self.assertNotIn(('publish',), f.events)

    def test_frozen_adapter_hashes_then_moves_without_delete(self):
        adapter = finalizer.E / 'native-artifact-static-delivery' / 'mirror_adapter.py'
        self.assertEqual(finalizer.sha(adapter.read_bytes()), finalizer.ADAPTER_MODULE_SHA)
        source = adapter.read_text()
        self.assertIn('RENAME_NOREPLACE', source)
        self.assertLess(source.index('require(not target.exists()'),
                        source.index('atomic_new(staged, target, identity)'))
        self.assertLess(source.index('COPY_HASH'),
                        source.index('atomic_new(staged, target, identity)'))
        self.assertNotIn('shutil.rmtree', source)
        self.assertNotIn('target.unlink', source)


if __name__ == '__main__':
    unittest.main(verbosity=2)
