#!/usr/bin/env python3
"""Generate the finalize-check mutual-recognition corpus (py Slice-6, pack §4).

Each case is one stdin envelope for `summrise-stage finalize-check`. The
expected (exit, stdout) is computed by calling the original functions of
`scripts/finalize-release.py` (importlib-loaded) on the same envelope:
Refusal -> exit 1 with the message verbatim, any other exception -> the
Python main() catch-all message. Two registered deviations (pack §2/§3-11,
serde_json parses >u64 integers as f64) carry an explicit `deviation` note
and a Rust-side expectation instead of the Python one.

Paths that must exist on the running machine (the temp fixture root used as
`release_source_root`) are written as the `__ROOT__` placeholder; the Rust
test substitutes its own tempdir. Regeneration must be byte-stable:
`__ROOT__` replacement makes the output independent of the tempdir name.
"""
import copy
import importlib.util
import json
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[4]
GENERIC = 'invalid local configuration or operation'

spec = importlib.util.spec_from_file_location(
    'finalize_release', REPO_ROOT / 'scripts' / 'finalize-release.py'
)
finalizer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(finalizer)

A40 = 'a' * 40
OMIT = object()


def make_config(root, channel='canary', version='2.0.987'):
    cfg = {
        'schema': 1, 'go': True, 'repository': 'fixture/release',
        'source_sha': A40, 'version': version, 'channel': channel,
        'tag': 'v' + version, 'release_id': 1, 'ci_run_id': 2,
        'installer_run_id': 3,
        'authority': {'main_sha': A40, 'tag_sha': A40,
                      'draft_target_commitish': A40},
        'artifact_origin': finalizer.ORIGIN,
        'artifact_base': finalizer.ORIGIN + '/v' + version + '/' + channel,
        'proof_base': 'https://github.com/fixture/release/releases/download/v' + version,
        'min_version': '2.0.0', 'launcher_public_key': 'b' * 64,
        'release_public_key': 'c' * 64, 'release_source_root': root,
        'helper': {'path': str(finalizer.TRUSTED_HELPER),
                   'pin': {'sha256': finalizer.TRUSTED_HELPER_SHA}},
        'signer': {'path': str(finalizer.TRUSTED_CLI), 'pin': {
            'sha256': finalizer.TRUSTED_CLI_SHA,
            'bytes': finalizer.TRUSTED_CLI_BYTES}},
        'release_cli': {'sha256': 'd' * 64, 'bytes': 1},
        'inventory_sha256': 'e' * 64,
    }
    names = sorted(finalizer.names(cfg))
    cfg['expected_assets'] = [
        {'id': i, 'name': name, 'size': len(name) + 1, 'state': 'uploaded'}
        for i, name in enumerate(names, 1)
    ]
    return cfg


def make_snapshot(cfg, published=False):
    workflow = {'head_sha': cfg['source_sha'], 'event': 'push',
                'status': 'completed', 'conclusion': 'success'}
    return {
        'main': {'sha': cfg['source_sha']},
        'tag': {'sha': cfg['source_sha']},
        'ci': dict(workflow, id=cfg['ci_run_id'], head_branch='main',
                   path='.github/workflows/ci.yml'),
        'installer': dict(workflow, id=cfg['installer_run_id'],
                          head_branch=cfg['tag'],
                          path='.github/workflows/installer.yml'),
        'release': {'id': cfg['release_id'], 'tag_name': cfg['tag'],
                    'target_commitish': cfg['source_sha'],
                    'draft': not published, 'prerelease': published,
                    'assets': copy.deepcopy(cfg['expected_assets'])},
    }


def oracle(mode, cfg, snapshot, draft, skip, trusted):
    """Run the Python originals; return (exit, stdout-dict)."""
    saved = (finalizer.TRUSTED_HELPER, finalizer.TRUSTED_HELPER_SHA,
             finalizer.TRUSTED_CLI, finalizer.TRUSTED_CLI_SHA,
             finalizer.TRUSTED_CLI_BYTES)
    if trusted:
        eff = {'helper_path': str(saved[0]), 'helper_sha256': saved[1],
               'signer_path': str(saved[2]), 'signer_sha256': saved[3],
               'signer_bytes': saved[4]}
        eff.update(trusted)
        finalizer.TRUSTED_HELPER = Path(eff['helper_path'])
        finalizer.TRUSTED_HELPER_SHA = eff['helper_sha256']
        finalizer.TRUSTED_CLI = Path(eff['signer_path'])
        finalizer.TRUSTED_CLI_SHA = eff['signer_sha256']
        finalizer.TRUSTED_CLI_BYTES = eff['signer_bytes']
    try:
        cfg = copy.deepcopy(cfg)
        snap = copy.deepcopy(snapshot) if snapshot is not None else None
        if mode == 'precheck':
            result = finalizer.precheck_authority(cfg, snap)
            shas = result if result is not None else {
                'main': None, 'tag': None, 'source': cfg.get('source_sha'),
                'draft_target': None}
            return 0, {'ok': True, 'mode': mode, 'shas': shas}
        if mode == 'authority':
            finalizer.validate_authority(cfg, snap, draft)
            return 0, {'ok': True, 'mode': mode,
                       'shas': finalizer.authority_shas(cfg, snap)}
        finalizer.validate_config(cfg, skip)
        return 0, {'ok': True, 'mode': mode}
    except finalizer.Refusal as error:
        return 1, {'ok': False, 'mode': mode, 'error': str(error)}
    except Exception:
        return 1, {'ok': False, 'mode': mode, 'error': GENERIC}
    finally:
        (finalizer.TRUSTED_HELPER, finalizer.TRUSTED_HELPER_SHA,
         finalizer.TRUSTED_CLI, finalizer.TRUSTED_CLI_SHA,
         finalizer.TRUSTED_CLI_BYTES) = saved


def build_cases(root):
    cases = []

    def add(name, mode, cfg=None, snapshot=OMIT, draft=OMIT, skip=OMIT,
            trusted=None, args=None, deviation=None, rust_expect=None):
        cfg = make_config(root) if cfg is None else cfg
        snap = None
        if snapshot is OMIT:
            snap = make_snapshot(cfg) if mode == 'authority' else None
        elif snapshot is not None:
            snap = snapshot
        exit_code, stdout = oracle(
            mode, cfg, snap,
            False if draft is OMIT else draft,
            False if skip is OMIT else skip,
            trusted)
        envelope = {'mode': mode, 'config': cfg}
        if snapshot is not OMIT or mode == 'authority':
            envelope['snapshot'] = snap
        if draft is not OMIT:
            envelope['draft'] = draft
        if skip is not OMIT:
            envelope['skip_authority_precheck'] = skip
        if trusted is not None:
            envelope['trusted'] = trusted
        case = {'name': name, 'args': args or [], 'envelope': envelope,
                'expect': {'exit': exit_code, 'stdout': stdout}}
        if deviation is not None:
            case['deviation'] = deviation
        if rust_expect is not None:
            case['expect'] = rust_expect
        cases.append(case)

    def mutated_cfg(mutator, **kw):
        cfg = make_config(root, **kw)
        mutator(cfg)
        return cfg

    def snap_mutator(cfg, mutator, published=False):
        snap = make_snapshot(cfg, published=published)
        mutator(snap)
        return snap

    # --- A: authority/precheck surface (AuthorityPrecheckTests parity) ---
    add('precheck_ok_matching', 'precheck')
    add('precheck_stale_main', 'precheck',
        mutated_cfg(lambda c: c['authority'].update(main_sha='b' * 40)))
    add('authority_ok', 'authority', draft=True)
    add('authority_live_main_advance', 'authority', draft=True,
        snapshot=snap_mutator(make_config(root),
                              lambda s: s['main'].update(sha='c' * 40)))
    add('config_ok_skip_false', 'config')
    add('config_stale_skip_false', 'config',
        mutated_cfg(lambda c: c['authority'].update(main_sha='b' * 40)),
        skip=False)
    add('config_stale_skip_true', 'config',
        mutated_cfg(lambda c: c['authority'].update(main_sha='b' * 40)),
        skip=True)
    add('authority_stale_config_live_match_passes', 'authority',
        mutated_cfg(lambda c: c['authority'].update(main_sha='b' * 40)),
        draft=True)
    for skip in (True, False):
        cfg = make_config(root)
        add(f'authority_live_advance_skip_{str(skip).lower()}', 'authority',
            cfg, snapshot=snap_mutator(
                cfg, lambda s: s['main'].update(sha='c' * 40)),
            draft=True, skip=skip)
    add('precheck_incomplete_tag', 'precheck',
        mutated_cfg(lambda c: c['authority'].pop('tag_sha')))
    add('precheck_incomplete_main_first', 'precheck',
        mutated_cfg(lambda c: (c['authority'].pop('main_sha'),
                               c['authority'].pop('tag_sha'))))
    add('precheck_none_ok', 'precheck',
        mutated_cfg(lambda c: c.pop('authority')))
    add('precheck_authority_none_counts_configured', 'precheck',
        mutated_cfg(lambda c: c.update(authority=None)))
    add('precheck_authority_nondict_counts_configured', 'precheck',
        mutated_cfg(lambda c: c.update(authority=5)))
    add('precheck_live_partial_falls_back', 'precheck',
        snapshot={'main': {'sha': A40}})
    add('precheck_live_empty_string_falls_back', 'precheck',
        snapshot={'main': {'sha': ''}, 'tag': {'sha': A40},
                  'release': {'target_commitish': A40}})
    add('authority_all_none_chain_to_row_check', 'authority',
        mutated_cfg(lambda c: (c.pop('authority'), c.update(source_sha=None))),
        snapshot={'main': {}, 'tag': {}, 'ci': {}, 'installer': {},
                  'release': {}},
        draft=True)

    # --- B: validate_authority row matrix ---
    ci_bad = [('id', 999), ('head_sha', 'b' * 40), ('head_branch', 'x'),
              ('path', 'x.yml'), ('event', 'workflow_dispatch'),
              ('status', 'in_progress'), ('conclusion', 'failure')]
    for field, bad in ci_bad:
        add(f'authority_ci_{field}_differs', 'authority', draft=True,
            snapshot=snap_mutator(make_config(root),
                                  lambda s, f=field, b=bad: s['ci'].update({f: b})))
    inst_bad = [('id', 999), ('head_sha', 'b' * 40), ('head_branch', 'main'),
                ('path', 'x.yml'), ('event', 'pull_request'),
                ('status', 'queued'), ('conclusion', 'cancelled')]
    for field, bad in inst_bad:
        add(f'authority_installer_{field}_differs', 'authority', draft=True,
            snapshot=snap_mutator(
                make_config(root),
                lambda s, f=field, b=bad: s['installer'].update({f: b})))
    add('authority_installer_workflow_dispatch_ok', 'authority', draft=True,
        snapshot=snap_mutator(
            make_config(root),
            lambda s: s['installer'].update(event='workflow_dispatch')))
    for field, bad in [('id', 999), ('tag_name', 'vx'),
                       ('target_commitish', 'b' * 40), ('draft', False),
                       ('draft', 1)]:
        suffix = f'{field}_{"int1" if bad == 1 and field == "draft" else bad}'
        add(f'authority_release_{suffix}_differs', 'authority', draft=True,
            snapshot=snap_mutator(
                make_config(root),
                lambda s, f=field, b=bad: s['release'].update({f: b})))
    add('authority_published_canary_ok', 'authority', draft=False,
        snapshot=make_snapshot(make_config(root), published=True))
    add('authority_published_canary_prerelease_false_refuses', 'authority',
        draft=False,
        snapshot=snap_mutator(make_config(root),
                              lambda s: s['release'].update(prerelease=False),
                              published=True))
    stable = make_config(root, channel='stable')
    add('authority_published_stable_prerelease_true_refuses', 'authority',
        stable, draft=False,
        snapshot=make_snapshot(stable, published=True))
    stable2 = make_config(root, channel='stable')
    add('authority_published_stable_ok', 'authority', stable2, draft=False,
        snapshot=snap_mutator(stable2,
                              lambda s: s['release'].update(prerelease=False),
                              published=True))
    add('authority_draft_prerelease_unchecked_ok', 'authority', draft=True,
        snapshot=snap_mutator(make_config(root),
                              lambda s: s['release'].update(prerelease=True)))
    add('authority_release_asset_id_changed', 'authority', draft=True,
        snapshot=snap_mutator(
            make_config(root),
            lambda s: s['release']['assets'][0].update(id=999)))
    add('authority_release_asset_size_changed', 'authority', draft=True,
        snapshot=snap_mutator(
            make_config(root),
            lambda s: s['release']['assets'][0].update(
                size=s['release']['assets'][0]['size'] + 1)))
    add('authority_release_asset_state_pending', 'authority', draft=True,
        snapshot=snap_mutator(
            make_config(root),
            lambda s: s['release']['assets'][0].update(state='pending')))

    # --- C: validate_config matrix (skip isolates the config surface) ---
    def cfg_case(name, mutator, **kw):
        add(name, 'config', mutated_cfg(mutator, **kw), skip=True)

    cfg_case('config_schema_two', lambda c: c.update(schema=2))
    cfg_case('config_schema_string', lambda c: c.update(schema='1'))
    cfg_case('config_schema_true_passes_to_repository',
             lambda c: c.update(schema=True, repository='noslash'))
    cfg_case('config_schema_float_passes_to_repository',
             lambda c: c.update(schema=1.0, repository='noslash'))
    cfg_case('config_repository_bad', lambda c: c.update(repository='noslash'))
    cfg_case('config_repository_int_generic', lambda c: c.update(repository=123))
    cfg_case('config_source_sha_short', lambda c: c.update(source_sha='a' * 39))
    cfg_case('config_source_sha_upper', lambda c: c.update(source_sha='A' * 40))
    cfg_case('config_version_leading_zero',
             lambda c: c.update(version='02.0.0', tag='v02.0.0'))
    cfg_case('config_version_two_part', lambda c: c.update(version='2.0'))
    cfg_case('config_channel_bad', lambda c: c.update(channel='beta'))
    cfg_case('config_tag_mismatch', lambda c: c.update(tag='v2.0.988'))
    cfg_case('config_release_id_zero', lambda c: c.update(release_id=0))
    cfg_case('config_release_id_bool', lambda c: c.update(release_id=True))
    cfg_case('config_ci_run_id_float', lambda c: c.update(ci_run_id=2.0))
    cfg_case('config_artifact_origin_bad',
             lambda c: c.update(artifact_origin='https://example.invalid/x'))
    cfg_case('config_artifact_base_bad',
             lambda c: c.update(artifact_base=finalizer.ORIGIN + '/v2.0.987/stable'))
    cfg_case('config_proof_base_bad',
             lambda c: c.update(proof_base='https://github.com/fixture/release/releases'))
    cfg_case('config_launcher_pubkey_short',
             lambda c: c.update(launcher_public_key='b' * 63))
    cfg_case('config_inventory_sha_nonhex',
             lambda c: c.update(inventory_sha256='g' * 64))
    cfg_case('config_expected_missing_one',
             lambda c: c.update(expected_assets=c['expected_assets'][:-1]))
    cfg_case('config_expected_extra_one',
             lambda c: c['expected_assets'].append(
                 {'id': 999, 'name': 'extra.bin', 'size': 1,
                  'state': 'uploaded'}))
    cfg_case('config_expected_not_list', lambda c: c.update(expected_assets='x'))
    cfg_case('config_expected_missing', lambda c: c.pop('expected_assets'))
    cfg_case('config_credential_key_case_variant', lambda c: c.update(Token='x'))
    cfg_case('config_min_version_leading_zero',
             lambda c: c.update(min_version='02.0.0'))
    cfg_case('config_min_version_two_part', lambda c: c.update(min_version='2.0'))
    cfg_case('config_min_version_missing', lambda c: c.pop('min_version'))
    cfg_case('config_helper_path_wrong',
             lambda c: c['helper'].update(path=str(finalizer.TRUSTED_HELPER) + 'x'))
    cfg_case('config_helper_sha_wrong',
             lambda c: c['helper']['pin'].update(sha256='f' * 64))
    cfg_case('config_helper_missing', lambda c: c.pop('helper'))
    cfg_case('config_signer_path_wrong',
             lambda c: c['signer'].update(path=str(finalizer.TRUSTED_CLI) + 'x'))
    cfg_case('config_signer_bytes_wrong',
             lambda c: c['signer']['pin'].update(
                 bytes=finalizer.TRUSTED_CLI_BYTES + 1))
    cfg_case('config_signer_bytes_float_equal_ok',
             lambda c: c['signer']['pin'].update(
                 bytes=float(finalizer.TRUSTED_CLI_BYTES)))
    cfg_case('config_signer_bytes_bool_refuses',
             lambda c: c['signer']['pin'].update(bytes=True))
    cfg_case('config_source_root_relative',
             lambda c: c.update(release_source_root='relative/path'))
    cfg_case('config_source_root_missing_abs',
             lambda c: c.update(release_source_root='/nonexistent-xyz/root'))
    cfg_case('config_release_cli_sha_bad',
             lambda c: c['release_cli'].update(sha256='xyz'))
    cfg_case('config_release_cli_sha_int',
             lambda c: c['release_cli'].update(sha256=123))
    cfg_case('config_release_cli_bytes_zero',
             lambda c: c['release_cli'].update(bytes=0))
    cfg_case('config_release_cli_bytes_negative',
             lambda c: c['release_cli'].update(bytes=-1))
    cfg_case('config_release_cli_bytes_float',
             lambda c: c['release_cli'].update(bytes=1.0))
    cfg_case('config_release_cli_missing', lambda c: c.pop('release_cli'))

    def asset_case(name, mutator):
        def apply(c):
            mutator(c['expected_assets'][0])
        cfg_case(name, apply)

    # duplicate id needs the second row to collide with the first:
    cfg = make_config(root)
    cfg['expected_assets'][1]['id'] = cfg['expected_assets'][0]['id']
    add('asset_duplicate_id_real', 'config', cfg, skip=True)
    asset_case('asset_name_slash', lambda a: a.update(name='a/b.exe'))
    asset_case('asset_name_dotdot', lambda a: a.update(name='..'))
    asset_case('asset_size_zero', lambda a: a.update(size=0))
    asset_case('asset_size_over_max',
               lambda a: a.update(size=512 * 1024 * 1024 + 1))
    asset_case('asset_size_bool', lambda a: a.update(size=True))
    asset_case('asset_id_bool', lambda a: a.update(id=True))
    asset_case('asset_id_float', lambda a: a.update(id=1.0))
    asset_case('asset_state_pending', lambda a: a.update(state='pending'))
    add('asset_size_exactly_max_ok', 'config',
        mutated_cfg(lambda c: c['expected_assets'][0].update(
            size=512 * 1024 * 1024)), skip=True)
    cfg = make_config(root)
    cfg['expected_assets'].append(dict(cfg['expected_assets'][0]))
    add('asset_duplicate_name_and_id', 'config', cfg, skip=True)

    add('config_version_bump_expected_rebuilt_ok', 'config',
        make_config(root, version='2.0.988'), skip=True)
    cfg = make_config(root)
    cfg.update(version='2.0.988', tag='v2.0.988',
               artifact_base=finalizer.ORIGIN + '/v2.0.988/canary',
               proof_base='https://github.com/fixture/release/releases/download/v2.0.988')
    add('config_version_bump_expected_stale', 'config', cfg, skip=True)

    # --- Trusted injection (DECISION-2a + M-5 switch) ---
    fake_helper = '/tmp/fake-finalize/helper.py'
    fake_signer = '/tmp/fake-finalize/summrise-release'
    cfg = make_config(root)
    cfg['helper'] = {'path': fake_helper, 'pin': {'sha256': 'f' * 64}}
    cfg['signer'] = {'path': fake_signer,
                     'pin': {'sha256': 'e' * 64, 'bytes': 77}}
    add('config_trusted_injected_ok', 'config', cfg, skip=True,
        trusted={'helper_path': fake_helper, 'helper_sha256': 'f' * 64,
                 'signer_path': fake_signer, 'signer_sha256': 'e' * 64,
                 'signer_bytes': 77},
        args=['--allow-trusted-injection'])
    cfg = make_config(root)
    cfg['helper'] = {'path': fake_helper,
                     'pin': {'sha256': finalizer.TRUSTED_HELPER_SHA}}
    add('config_trusted_partial_field_default_ok', 'config', cfg, skip=True,
        trusted={'helper_path': fake_helper},
        args=['--allow-trusted-injection'])
    cfg = make_config(root)
    cfg['helper'] = {'path': fake_helper, 'pin': {'sha256': 'f' * 64}}
    add('config_trusted_injected_wrong_sha_refuses', 'config', cfg, skip=True,
        trusted={'helper_path': fake_helper, 'helper_sha256': 'e' * 64},
        args=['--allow-trusted-injection'])

    # --- Registered deviations: serde_json f64 rounding beyond u64 ---
    cfg = make_config(root)
    cfg['ci_run_id'] = 2 ** 64
    snap = make_snapshot(cfg)
    snap['ci']['id'] = 2 ** 64  # literal-equal: both implementations accept
    add('authority_bigint_literal_equal_ok', 'authority', cfg,
        snapshot=snap, draft=True)
    cfg = make_config(root)
    cfg['ci_run_id'] = 2 ** 64
    snap = make_snapshot(cfg)
    snap['ci']['id'] = 2 ** 64 + 1  # Python: differs; Rust f64: equal
    add('authority_bigint_id_deviation', 'authority', cfg, snapshot=snap,
        draft=True,
        deviation=('serde_json without arbitrary precision parses >u64 '
                   'integers as f64, so 2^64+1 rounds onto 2^64 and the Rust '
                   'side accepts where Python refuses (pack §2/§3-11 '
                   'registered deviation).'),
        rust_expect={'exit': 0, 'stdout': {
            'ok': True, 'mode': 'authority',
            'shas': {'main': A40, 'tag': A40, 'source': A40,
                     'draft_target': A40}}})
    add('config_bigint_id_deviation', 'config',
        mutated_cfg(lambda c: c.update(release_id=2 ** 64 + 1)), skip=True,
        deviation=('serde_json parses 2^64+1 as f64, so the strict-int '
                   'check refuses where Python (unbounded int) accepts '
                   '(pack §2 registered deviation).'),
        rust_expect={'exit': 1, 'stdout': {
            'ok': False, 'mode': 'config',
            'error': 'invalid identity release_id'}})
    return cases


def main():
    with tempfile.TemporaryDirectory(prefix='finalize-check-root-') as tmp:
        root = str(Path(tmp).resolve())
        cases = build_cases(root)
        text = json.dumps({'cases': cases}, indent=1, ensure_ascii=False)
        text = text.replace(root, '__ROOT__')
        (HERE / 'corpus.json').write_text(text + '\n')
    print(f'wrote {len(cases)} cases')


if __name__ == '__main__':
    main()
