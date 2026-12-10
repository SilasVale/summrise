#!/usr/bin/env python3
"""Task 0 corpus generator + py golden capture for the pe_version parity suite.

Builds synthetic minimal PE files (PE32 / PE32+), runs
scripts/check-windows-versioninfo.py on each (cwd = this dir, relative argv, so
goldens are path-stable), and stores <name>.bin / <name>.stdout.txt /
<name>.stderr.txt / <name>.exit / <name>.args.json here.

Re-run: python3 device/release/tests/fixtures/versioninfo/generate_corpus.py
"""
import json
import struct
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[4]
PY = ROOT / "scripts" / "check-windows-versioninfo.py"
assert PY.exists(), PY


def pad4(buf):
    while len(buf) % 4:
        buf += b"\0"
    return buf


def units_of(v):
    if isinstance(v, str):
        return [ord(c) for c in v]
    return list(v)


def u16z(v):
    return b"".join(struct.pack("<H", u) for u in units_of(v)) + b"\0\0"


def node(key, vlen, typ, value=b"", children=(), wlen_override=None):
    body = bytearray()
    body += struct.pack("<HHH", 0, vlen, typ)
    body += u16z(key)
    body = bytearray(pad4(bytes(body)))
    body += value
    if children:
        body = bytearray(pad4(bytes(body)))
        for i, c in enumerate(children):
            if i:
                body = bytearray(pad4(bytes(body)))
            body += c
    wlen = len(body) if wlen_override is None else wlen_override
    body[0:2] = struct.pack("<H", wlen)
    return bytes(body)


def string_entry(key, value, terminate=True, extra_inside=0):
    vu = units_of(value)
    body = bytearray()
    body += struct.pack("<HHH", 0, len(vu) + (1 if terminate else 0), 1)
    body += u16z(key)
    body = bytearray(pad4(bytes(body)))
    body += b"".join(struct.pack("<H", u) for u in vu)
    if terminate:
        body += b"\0\0"
    body += b"\0" * extra_inside
    body[0:2] = struct.pack("<H", len(body))
    return bytes(body)


def sfi(strings, table_wlen_override=None):
    entries = []
    for spec in strings:
        if isinstance(spec, tuple):
            entries.append(string_entry(spec[0], spec[1]))
        else:
            entries.append(string_entry(
                spec["k"], spec["v"],
                terminate=spec.get("terminate", True),
                extra_inside=spec.get("extra_inside", 0)))
    table = node("040904E4", 0, 1, children=entries,
                 wlen_override=table_wlen_override)
    return node("StringFileInfo", 0, 1, children=[table])


def msls(v):
    return (v[0] << 16) | v[1], (v[2] << 16) | v[3]


def version_blob(fixed_file=(2, 0, 48, 0), fixed_product=None, sig=0xFEEF04BD,
                 value_len=52, strings=(("FileVersion", "2.0.48.0"),
                                         ("ProductVersion", "2.0.48.0")),
                 top_children=None, wlen_override=None,
                 table_wlen_override=None):
    if fixed_product is None:
        fixed_product = fixed_file
    fms, fls = msls(fixed_file)
    pms, pls = msls(fixed_product)
    fixed = struct.pack("<IIIIII", sig, 0x00010000, fms, fls, pms, pls)
    fixed += b"\0" * (52 - len(fixed))
    body = bytearray()
    body += struct.pack("<HHH", 0, value_len, 0)
    body += u16z("VS_VERSIONINFO")
    body = bytearray(pad4(bytes(body)))
    body += fixed
    children = top_children if top_children is not None else [sfi(strings, table_wlen_override)]
    body = bytearray(pad4(bytes(body)))
    for i, c in enumerate(children):
        if i:
            body = bytearray(pad4(bytes(body)))
        body += c
    wlen = len(body) if wlen_override is None else wlen_override
    body[0:2] = struct.pack("<H", wlen)
    return bytes(body)


def build_resource(root_entries, base_rva=0x1000):
    """root_entries tree built from nested tuples:
    ('dir', [(name, subtree), ...]) or ('data', blob_bytes, rva_override_or_None)
    or ('raw', offset_value). Returns (bytes, info) with info rel offsets."""
    dirs = []          # list of entry-lists, in BFS order
    data_blobs = []    # list of (blob, rva_override)

    def collect(sub):
        idx = len(dirs)
        dirs.append([])
        for name, child in sub[1]:
            if child[0] == "dir":
                cidx = collect(child)
                dirs[idx].append((name, ("dir", cidx)))
            elif child[0] == "data":
                didx = len(data_blobs)
                data_blobs.append(child)
                dirs[idx].append((name, ("data", didx)))
            else:
                dirs[idx].append((name, child))
        return idx

    collect(root_entries)
    offsets = []
    off = 0
    for entries in dirs:
        offsets.append(off)
        off += 16 + 8 * len(entries)
    data_entry_off = {}
    for didx in range(len(data_blobs)):
        data_entry_off[didx] = off
        off += 8
    blob_off = {}
    for didx, (_k, blob, _ov) in enumerate(data_blobs):
        blob_off[didx] = off
        off += len(blob)
    out = bytearray(off)
    info = {"data_entry_rel": None, "blob_rel": None}
    for didx, entries in enumerate(dirs):
        base = offsets[didx]
        struct.pack_into("<IIHHHH", out, base, 0, 0, 0, 0, 0, len(entries))
        for i, (name, child) in enumerate(entries):
            eoff = base + 16 + i * 8
            if child[0] == "dir":
                struct.pack_into("<II", out, eoff, name,
                                 0x80000000 | offsets[child[1]])
            elif child[0] == "data":
                _k, blob, ov = data_blobs[child[1]]
                rva = ov if ov is not None else base_rva + blob_off[child[1]]
                struct.pack_into("<II", out, data_entry_off[child[1]], rva, len(blob))
                if info["data_entry_rel"] is None:
                    info["data_entry_rel"] = data_entry_off[child[1]]
                    info["blob_rel"] = blob_off[child[1]]
                struct.pack_into("<II", out, eoff, name,
                                 0x80000000 | data_entry_off[child[1]])
            else:
                struct.pack_into("<II", out, eoff, name, child[1])
    for didx, (_k, blob, _ov) in enumerate(data_blobs):
        out[blob_off[didx]:blob_off[didx] + len(blob)] = blob
    return bytes(out), info


def std_tree(blob, blob_rva_override=None):
    return ("dir", [(16, ("dir", [(1, ("dir", [(0x409,
            ("data", blob, blob_rva_override))]))]))])


def build_pe(resource, pe32plus=False, opt_size_override=None,
             rsrc_rva_override=None, rsrc_size_override=None,
             magic_override=None, pe_sig=b"PE\0\0"):
    pe_off = 0x80
    coff = pe_off + 4
    opt = coff + 20
    dirs = opt + (112 if pe32plus else 96)
    opt_size = 240 if pe32plus else 224
    if opt_size_override is not None:
        opt_size = opt_size_override
    raw_ptr = 0x200
    rsrc_va = 0x1000
    f = bytearray(raw_ptr + len(resource))
    f[0:2] = b"MZ"
    struct.pack_into("<I", f, 0x3C, pe_off)
    f[pe_off:pe_off + 4] = pe_sig
    struct.pack_into("<HHIIIHH", f, coff, 0x8664 if pe32plus else 0x14C,
                     1, 0, 0, 0, opt_size, 0)
    struct.pack_into("<H", f, opt, magic_override if magic_override is not None
                     else (0x20B if pe32plus else 0x10B))
    rva = rsrc_va if rsrc_rva_override is None else rsrc_rva_override
    size = len(resource) if rsrc_size_override is None else rsrc_size_override
    struct.pack_into("<II", f, dirs + 16, rva, size)
    sec = opt + opt_size
    f[sec:sec + 8] = b".rsrc\0\0\0"
    struct.pack_into("<IIII", f, sec + 8, len(resource), rsrc_va,
                     len(resource), raw_ptr)
    f[raw_ptr:raw_ptr + len(resource)] = resource
    info = {"sec_off": sec, "opt_off": opt, "raw_ptr": raw_ptr, "dirs_off": dirs}
    return f, info


def patch16(f, off, v):
    struct.pack_into("<H", f, off, v)


def patch32(f, off, v):
    struct.pack_into("<I", f, off, v)


# ---- fixture builders: name -> bytes ---------------------------------------

def fx_valid(pe32plus=False, **kw):
    pekw = {k: kw.pop(k) for k in list(kw)
            if k in ("opt_size_override", "rsrc_rva_override",
                     "rsrc_size_override", "magic_override")}
    blob = version_blob(**kw)
    rsrc, info = build_resource(std_tree(blob))
    f, pinfo = build_pe(rsrc, pe32plus=pe32plus, **pekw)
    return bytes(f), info, pinfo


FIX = {}


def add(name, data, args=None):
    FIX[name] = (data, args if args is not None else [name + ".bin"])


b, i, p = fx_valid()
add("valid_pe32", b)
b, i, p = fx_valid(pe32plus=True)
add("valid_pe32plus", b)
b, i, p = fx_valid(strings=(("FileVersion", "2.0.48"), ("ProductVersion", "2.0.48")))
add("expect_mismatch_strings", b, ["--expect", "2.0.48.0", "expect_mismatch_strings.bin"])
b, i, p = fx_valid(fixed_product=(9, 9, 9, 9))
add("expect_fixed_product_quirk", b,
    ["--expect", "2.0.48.0", "expect_fixed_product_quirk.bin"])
b, i, p = fx_valid()
add("expect_empty_value", b, ["--expect", "", "expect_empty_value.bin"])
b, i, p = fx_valid(sig=0xDEADBEEF,
                   strings=(("FileVersion", ""), ("ProductVersion", "")))
add("all_four_empty", b)
add("missing_mz", b"NOPE" + b"\0" * 0x100)
add("short_file", b"MZ\0\0")
b, i, p = fx_valid()
f = bytearray(b); f[p["opt_off"] - 24:p["opt_off"] - 20] = b"PX\0\0"
add("bad_pe_sig", bytes(f))
b, i, p = fx_valid()
f = bytearray(b); patch16(f, p["opt_off"], 0x107)
add("bad_magic_0x107", bytes(f))
b, i, p = fx_valid(opt_size_override=100)
add("dirs_beyond_opt", bytes(b))
b, i, p = fx_valid(rsrc_size_override=0)
add("rsrc_empty", bytes(b))
b, i, p = fx_valid(rsrc_rva_override=0x9000)
add("rsrc_rva_outside", bytes(b))
blob = version_blob()
rsrc, i2 = build_resource(std_tree(blob, blob_rva_override=0x9000))
f, p2 = build_pe(rsrc)
add("blob_rva_outside", bytes(f))
tree = ("dir", [(1, ("dir", [(1, ("dir", [(0x409, ("data", blob, None))]))]))])
rsrc, i2 = build_resource(tree)
f, p2 = build_pe(rsrc)
add("no_rt_version", bytes(f))
tree = ("dir", [(16, ("dir", [(1, ("dir", []))]))])
rsrc, i2 = build_resource(tree)
f, p2 = build_pe(rsrc)
add("empty_name_dir", bytes(f))
b, i, p = fx_valid()
add("truncated_sect_hdr", b[:p["sec_off"] + 16])
rsrc, i2 = build_resource(std_tree(version_blob()))
f, p2 = build_pe(rsrc)
cut = p2["raw_ptr"] + i2["data_entry_rel"] + 4
add("truncated_data_entry", bytes(f[:cut]))
rsrc, i2 = build_resource(std_tree(version_blob()))
f, p2 = build_pe(rsrc)
patch32(f, p2["raw_ptr"] + i2["data_entry_rel"] + 4, 3)
add("blob_lt_6", bytes(f))
rsrc, i2 = build_resource(std_tree(version_blob()))
f, p2 = build_pe(rsrc)
cut = p2["raw_ptr"] + i2["blob_rel"] + 100
add("blob_past_eof", bytes(f[:cut]))
b, i, p = fx_valid(sig=0xDEADBEEF)
add("fixed_sig_wrong", b)
b, i, p = fx_valid(value_len=51)
add("value_len_51", b)
b, i, p = fx_valid(strings=(("FileVersion", "1.1.1.1"),
                            ("ProductVersion", "2.0.48.0"),
                            ("FileVersion", "2.0.48.0")))
add("dup_string_key_last_wins", b)
blobA = version_blob()
blobB = version_blob(fixed_file=(9, 9, 9, 9),
                     strings=(("FileVersion", "9.9.9.9"), ("ProductVersion", "9.9.9.9")))
tree = ("dir", [(16, ("dir", [
    (1, ("dir", [(0x409, ("data", blobA, None))])),
    (2, ("dir", [(0x409, ("data", blobB, None))])),
]))])
tree = ("dir", [
    (0x80000005, ("raw", 0x80000000)),
    (16, ("dir", [(1, ("dir", [(0x409, ("data", blobA, None))]))])),
])
rsrc, i2 = build_resource(tree)
f, p2 = build_pe(rsrc)
add("named_type_entry_first", bytes(f))
tree = ("dir", [(16, ("dir", [
    (1, ("dir", [(0x409, ("data", blobA, None))])),
    (2, ("dir", [(0x409, ("data", blobB, None))])),
]))])
rsrc, i2 = build_resource(tree)
f, p2 = build_pe(rsrc)
add("two_names_first_wins", bytes(f))
b, i, p = fx_valid(strings=(
    ("FileVersion", "2.0.48.0"),
    {"k": "ProductVersion", "v": "2.0.48.0", "terminate": False}))
add("unterminated_string", b)
b, i, p = fx_valid(strings=(
    {"k": "FileVersion", "v": [0xD83D] + units_of("2.0.48")},
    ("ProductVersion", "2.0.48.0")))
add("unpaired_surrogate", b)
b, i, p = fx_valid(wlen_override=0)
add("wlen_zero", b)
b, i, p = fx_valid(table_wlen_override=4)
add("child_wlen_lt_6", b)
b, i, p = fx_valid(strings=(
    {"k": "FileVersion", "v": "2.0.48.0", "extra_inside": 1},
    ("ProductVersion", "2.0.48.0")))
add("odd_wlen_align", b)
var = node("VarFileInfo", 0, 1, children=[
    node("Translation", 4, 0, value=struct.pack("<HH", 0x409, 0x4E4))])
b, i, p = fx_valid(top_children=[var])
add("no_stringfileinfo", b)
b, i, p = fx_valid(top_children=[
    sfi((("FileVersion", "1.1.1.1"), ("ProductVersion", "1.1.1.1"))),
    sfi((("FileVersion", "2.2.2.2"), ("ProductVersion", "3.3.3.3")))])
add("second_sfi_block", b)

CLI_FIX = {
    "multi_file_pass_then_fail": ["valid_pe32.bin", "missing_mz.bin", "valid_pe32.bin"],
    "missing_file": ["no_such_file.bin"],
    "dir_as_pe": ["."],
    "expect_equals_last_wins": ["--expect=8.8.8.8", "valid_pe32.bin",
                                "--expect", "2.0.48.0"],
}

for name, (data, args) in FIX.items():
    (HERE / (name + ".bin")).write_bytes(data)
    (HERE / (name + ".args.json")).write_text(json.dumps(args) + "\n")
for name, args in CLI_FIX.items():
    (HERE / (name + ".args.json")).write_text(json.dumps(args) + "\n")

import os
env = dict(os.environ, PYTHONIOENCODING="utf-8")
results = {}
for name, (_data, args) in sorted(FIX.items()):
    r = subprocess.run([sys.executable, str(PY), *args], cwd=HERE,
                       capture_output=True, env=env)
    (HERE / (name + ".stdout.txt")).write_bytes(r.stdout)
    (HERE / (name + ".stderr.txt")).write_bytes(r.stderr)
    (HERE / (name + ".exit")).write_text("%d\n" % r.returncode)
    results[name] = r.returncode
for name, args in sorted(CLI_FIX.items()):
    r = subprocess.run([sys.executable, str(PY), *args], cwd=HERE,
                       capture_output=True, env=env)
    (HERE / (name + ".stdout.txt")).write_bytes(r.stdout)
    (HERE / (name + ".stderr.txt")).write_bytes(r.stderr)
    (HERE / (name + ".exit")).write_text("%d\n" % r.returncode)
    results[name] = r.returncode

for name in sorted(results):
    so = (HERE / (name + ".stdout.txt")).read_text(encoding="utf-8", errors="replace").strip()
    se = (HERE / (name + ".stderr.txt")).read_text(encoding="utf-8", errors="replace").strip()
    print("%-28s exit=%d out=%r err=%r" % (name, results[name], so[:70], se[:110]))
print("total fixtures:", len(results))
