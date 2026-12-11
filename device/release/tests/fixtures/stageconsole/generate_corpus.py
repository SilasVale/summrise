#!/usr/bin/env python3
"""Capture stage-console-linux.py goldens for the Rust parity corpus.

Each case runs the real Python script in a fresh sandbox with relative argv,
so messages are path-stable. Fixtures per case dir:
  args.json        argv (including the subcommand)
  input/...        sandbox input files (bytes)
  stdout.txt / stderr.txt / exit   captured Python outputs
                   (stderr.txt omitted for traceback-crash cases, whose
                   stderr text is implementation-shaped; exit still pinned)
  golden.manifest  expected --manifest bytes when the run writes one
  golden.bundle.tar / .gzheader / .gztrailer
                   decompressed tar + gzip framing of the --bundle output
  golden.out       expected --out bytes for render

Regenerate from the repo root:
  python3 device/release/tests/fixtures/stageconsole/generate_corpus.py
"""

import gzip
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[4]
SCRIPT = ROOT / 'scripts' / 'stage-console-linux.py'

INDEX = b'<html>hi</html>\n'
ICON = b'ICONBYTES'
ALT_ICON = b'ALTICONBYTES'


def exe_with(version: bytes, *blobs: bytes) -> bytes:
    return b'EXE\x00' + version + b'\x00' + b'\x00'.join(blobs) + b'\x00END'


def pages(with_icon=True, with_index=True):
    files = {}
    if with_index:
        files['pages/index.html'] = INDEX
    if with_icon:
        files['pages/icon.png'] = ICON
    return files


def lockstep_args(exe='exe.bin', page_dir='pages', version='1.2.3', icon=None,
                  manifest='out.manifest.json', bundle='out.bundle.tar.gz'):
    args = ['lockstep', '--exe', exe, '--page-dir', page_dir,
            '--version', version, '--manifest', manifest, '--bundle', bundle]
    if icon:
        args += ['--icon', icon]
    return args


# (name, input files, argv, capture_stderr, output kinds)
CASES = [
    ('lockstep_ok',
     {**pages(), 'exe.bin': exe_with(b'1.2.3', ICON, INDEX)},
     lockstep_args(), True, ('manifest', 'bundle')),
    ('lockstep_ok_icon_fallback',
     {**pages(with_icon=False), 'alt/icon.png': ALT_ICON,
      'exe.bin': exe_with(b'2.0.50', ALT_ICON, INDEX)},
     ['lockstep', '--exe=exe.bin', '--page-dir=pages', '--version=2.0.50',
      '--manifest=out.manifest.json', '--bundle=out.bundle.tar.gz',
      '--icon', 'alt/icon.png'], True, ('manifest', 'bundle')),
    ('lockstep_ok_page_icon_preferred',
     {**pages(), 'alt/icon.png': ALT_ICON,
      'exe.bin': exe_with(b'1.2.3', ICON, INDEX)},
     lockstep_args(icon='alt/icon.png'), True, ('manifest', 'bundle')),
    ('lockstep_exe_missing',
     pages(),
     lockstep_args(exe='nope.bin'), True, ()),
    ('lockstep_exe_is_dir',
     pages(),
     lockstep_args(exe='pages'), True, ()),
    ('lockstep_version_no_dot',
     {**pages(), 'exe.bin': exe_with(b'12', ICON, INDEX)},
     lockstep_args(version='12'), True, ()),
    ('lockstep_version_empty_component',
     {**pages(), 'exe.bin': exe_with(b'1..2', ICON, INDEX)},
     lockstep_args(version='1..2'), True, ()),
    ('lockstep_version_trailing_dot',
     {**pages(), 'exe.bin': exe_with(b'1.2.', ICON, INDEX)},
     lockstep_args(version='1.2.'), True, ()),
    ('lockstep_version_not_in_exe',
     {**pages(), 'exe.bin': exe_with(b'1.2.3', ICON, INDEX)},
     lockstep_args(version='9.9.9'), True, ()),
    ('lockstep_missing_index',
     {**pages(with_index=False), 'exe.bin': exe_with(b'1.2.3', ICON)},
     lockstep_args(), True, ()),
    ('lockstep_missing_index_dotslash',
     {**pages(with_index=False), 'exe.bin': exe_with(b'1.2.3', ICON)},
     lockstep_args(page_dir='./pages'), True, ()),
    ('lockstep_no_icon',
     {**pages(with_icon=False), 'exe.bin': exe_with(b'1.2.3', INDEX)},
     lockstep_args(), True, ()),
    ('lockstep_icon_arg_missing',
     {**pages(with_icon=False), 'exe.bin': exe_with(b'1.2.3', INDEX)},
     lockstep_args(icon='alt/nope.png'), True, ()),
    ('lockstep_icon_not_embedded',
     {**pages(), 'exe.bin': exe_with(b'1.2.3', INDEX)},
     lockstep_args(), True, ()),
    ('lockstep_index_not_embedded',
     {**pages(), 'exe.bin': exe_with(b'1.2.3', ICON)},
     lockstep_args(), True, ()),
    ('lockstep_unicode_exe_name',
     {**pages(), 'consolé exe.bin': exe_with(b'1.2.3', ICON, INDEX)},
     lockstep_args(exe='consolé exe.bin'), True, ('manifest', 'bundle')),
    ('lockstep_manifest_parent_missing',
     {**pages(), 'exe.bin': exe_with(b'1.2.3', ICON, INDEX)},
     lockstep_args(manifest='no/such/out.manifest.json'), False, ()),
    ('lockstep_bundle_parent_missing',
     {**pages(), 'exe.bin': exe_with(b'1.2.3', ICON, INDEX)},
     lockstep_args(bundle='no/such/out.bundle.tar.gz'), False, ('manifest',)),
    ('render_ok',
     {'tmpl.txt': b'v=__VERSION__ again=__VERSION__ eq=__EQ__ chain=__A__\n'},
     ['render', '--template', 'tmpl.txt', '--out', 'out.txt',
      '--set', 'VERSION=2.0.50', '--set', 'EQ=a=b=c',
      '--set', 'A=__B__', '--set', 'B=final'], True, ('out',)),
    ('render_ok_no_set',
     {'tmpl.txt': b'plain __lower__ text\n'},
     ['render', '--template', 'tmpl.txt', '--out', 'out.txt'], True, ('out',)),
    ('render_bad_set_no_equals',
     {'tmpl.txt': b'__FOO__\n'},
     ['render', '--template', 'tmpl.txt', '--out', 'out.txt',
      '--set', 'FOO'], True, ()),
    ('render_bad_set_empty_key',
     {'tmpl.txt': b'__FOO__\n'},
     ['render', '--template', 'tmpl.txt', '--out', 'out.txt',
      '--set', '=v'], True, ()),
    ('render_bad_set_quote_repr',
     {'tmpl.txt': b'__FOO__\n'},
     ['render', '--template', 'tmpl.txt', '--out', 'out.txt',
      '--set', "a'b"], True, ()),
    ('render_leftover_sorted',
     {'tmpl.txt': b'__ZULU__ __ALPHA__ __ZULU__ __A1_B__ __lower__\n'},
     ['render', '--template', 'tmpl.txt', '--out', 'out.txt',
      '--set', 'OTHER=x'], True, ()),
    ('render_crlf',
     {'tmpl.txt': b'line1\r\nline2\r__K__\r\nend\r'},
     ['render', '--template', 'tmpl.txt', '--out', 'out.txt',
      '--set', 'K=v'], True, ('out',)),
    ('render_set_empty_value',
     {'tmpl.txt': b'x__K__y'},
     ['render', '--template', 'tmpl.txt', '--out', 'out.txt',
      '--set', 'K='], True, ('out',)),
    ('render_missing_template',
     {},
     ['render', '--template', 'nope.txt', '--out', 'out.txt'], False, ()),
    ('render_template_is_dir',
     {'pages/index.html': INDEX},
     ['render', '--template', 'pages', '--out', 'out.txt'], False, ()),
    ('render_leftover_out_display_raw',
     {'tmpl.txt': b'__LEFT__\n'},
     ['render', '--template', 'tmpl.txt', '--out', './out.txt'], True, ()),
]


def arg_value(argv, name):
    for i, arg in enumerate(argv):
        if arg == name:
            return argv[i + 1]
        if arg.startswith(name + '='):
            return arg[len(name) + 1:]
    return None


def main():
    for name, files, argv, capture_stderr, outputs in CASES:
        case_dir = HERE / name
        if case_dir.exists():
            shutil.rmtree(case_dir)
        (case_dir / 'input').mkdir(parents=True)
        for rel, data in files.items():
            target = case_dir / 'input' / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
        with tempfile.TemporaryDirectory() as sandbox:
            for rel, data in files.items():
                target = Path(sandbox) / rel
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
            proc = subprocess.run(
                [sys.executable, str(SCRIPT), *argv],
                cwd=sandbox, capture_output=True)
            (case_dir / 'args.json').write_text(
                json.dumps(argv, ensure_ascii=False) + '\n')
            (case_dir / 'stdout.txt').write_bytes(proc.stdout)
            if capture_stderr:
                (case_dir / 'stderr.txt').write_bytes(proc.stderr)
            (case_dir / 'exit').write_text(f'{proc.returncode}\n')
            if 'manifest' in outputs:
                rel = arg_value(argv, '--manifest')
                (case_dir / 'golden.manifest').write_bytes(
                    (Path(sandbox) / rel).read_bytes())
            if 'bundle' in outputs:
                rel = arg_value(argv, '--bundle')
                raw = (Path(sandbox) / rel).read_bytes()
                (case_dir / 'golden.bundle.tar').write_bytes(gzip.decompress(raw))
                (case_dir / 'golden.bundle.gzheader').write_bytes(raw[:10])
                (case_dir / 'golden.bundle.gztrailer').write_bytes(raw[-8:])
            if 'out' in outputs:
                rel = arg_value(argv, '--out')
                (case_dir / 'golden.out').write_bytes(
                    (Path(sandbox) / rel).read_bytes())
        print(f'{name}: rc={proc.returncode}')
    print(f'{len(CASES)} cases -> {HERE}')


if __name__ == '__main__':
    main()
