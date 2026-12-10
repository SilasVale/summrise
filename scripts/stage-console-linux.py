#!/usr/bin/env python3
"""The two steps of the Linux console staging that bash is the wrong tool for.

`lockstep` is the G1 half of the Linux staging: it proves that the page files a console will
serve are the very bytes embedded in the binary being staged, and writes the manifest that names
both. `render` fills a template and refuses to publish one with a token left in it.

Called by scripts/stage-console-linux.bash; also usable on its own:

    scripts/stage-console-linux.py lockstep --exe BIN --page-dir DIR --version V \
        --manifest OUT.json --bundle OUT.tar.gz
    scripts/stage-console-linux.py render --template FILE --out FILE --set KEY=VALUE
"""

import argparse
import gzip
import hashlib
import io
import json
import re
import sys
import tarfile
from pathlib import Path
from typing import Dict, List, Optional

PLATFORM = 'linux'
SCHEMA = 1
# The page files the console serves from a page directory, and the only ones this manifest names.
PAGE_FILES = ('icon.png', 'index.html')


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def fail(message: str) -> None:
    # Exit 2 is the scripts' refusal code (a build or digest failure is not a crash).
    print('stage-console-linux: ' + message, file=sys.stderr)
    raise SystemExit(2)


def page_bytes(page_dir: Path, icon: Optional[Path]) -> Dict[str, bytes]:
    """The page files to stage, read from the page directory (icon falls back to the repo asset)."""
    files = {}  # type: Dict[str, bytes]
    index = page_dir / 'index.html'
    if not index.is_file():
        fail('the page directory has no index.html: %s' % page_dir)
    files['index.html'] = index.read_bytes()
    page_icon = page_dir / 'icon.png'
    if page_icon.is_file():
        files['icon.png'] = page_icon.read_bytes()
    elif icon is not None and icon.is_file():
        files['icon.png'] = icon.read_bytes()
    else:
        fail('no icon.png in %s and no --icon file' % page_dir)
    return files


def lockstep(args: argparse.Namespace) -> int:
    exe_path = Path(args.exe)
    if not exe_path.is_file():
        fail('no console binary at %s' % exe_path)
    exe = exe_path.read_bytes()
    version = args.version
    if not re.fullmatch(r'[0-9]+(?:\.[0-9]+)+', version):
        fail('version must be digits and dots: %s' % version)
    # The version must be in the bytes, not only in the argument: a build that ignored
    # SUMMRISE_BUILD_VERSION would report yesterday's release from /health.
    if version.encode() not in exe:
        fail('%s does not contain the string %s - was it built with SUMMRISE_BUILD_VERSION?'
             % (exe_path, version))
    files = page_bytes(Path(args.page_dir), Path(args.icon) if args.icon else None)
    # G1: a page file the binary does not embed is a page the running console would never serve
    # from its own build; staging it beside this binary would be two artifacts pretending to be one.
    for name in sorted(files):
        if files[name] not in exe:
            fail('page %s is not embedded in %s; the page and the binary are different builds'
                 % (name, exe_path))
    manifest = {
        'schema': SCHEMA,
        'platform': PLATFORM,
        'version': version,
        'exe': {'name': exe_path.name, 'bytes': len(exe), 'sha256': sha256(exe)},
        'page': {name: {'bytes': len(data), 'sha256': sha256(data)}
                 for name, data in sorted(files.items())},
    }
    Path(args.manifest).write_text(json.dumps(manifest, indent=2, sort_keys=True) + '\n')
    write_bundle(Path(args.bundle), files)
    return 0


def write_bundle(path: Path, files: Dict[str, bytes]) -> None:
    """A deterministic gzipped tar: same inputs, same digest, on every run and host."""
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode='w') as tar:
        for name in sorted(files):
            info = tarfile.TarInfo(name)
            info.size = len(files[name])
            info.mtime = 0
            info.mode = 0o644
            info.uid = info.gid = 0
            info.uname = info.gname = ''
            tar.addfile(info, io.BytesIO(files[name]))
    with open(path, 'wb') as handle:
        with gzip.GzipFile(filename='', mode='wb', fileobj=handle, mtime=0) as gz:
            gz.write(raw.getvalue())


def render(args: argparse.Namespace) -> int:
    text = Path(args.template).read_text()
    for assignment in args.set:
        key, separator, value = assignment.partition('=')
        if not separator or not key:
            fail('--set wants KEY=VALUE, got %r' % assignment)
        text = text.replace('__%s__' % key, value)
    leftover = sorted(set(re.findall(r'__[A-Z0-9_]+__', text)))
    if leftover:
        fail('the rendered %s still has placeholder(s): %s' % (args.out, ', '.join(leftover)))
    Path(args.out).write_text(text)
    return 0


def main(argv: List[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='command', required=True)

    step = commands.add_parser(
        'lockstep', help='G1: verify the page files are embedded in the binary, write the manifest and bundle')
    step.add_argument('--exe', required=True)
    step.add_argument('--page-dir', required=True)
    step.add_argument('--icon')
    step.add_argument('--version', required=True)
    step.add_argument('--manifest', required=True)
    step.add_argument('--bundle', required=True)
    step.set_defaults(run=lockstep)

    step = commands.add_parser('render', help='fill __TOKEN__ placeholders and refuse a leftover')
    step.add_argument('--template', required=True)
    step.add_argument('--out', required=True)
    step.add_argument('--set', action='append', default=[], metavar='KEY=VALUE')
    step.set_defaults(run=render)

    args = parser.parse_args(argv)
    return args.run(args)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
