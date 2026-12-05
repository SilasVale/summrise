#!/usr/bin/env python3
"""Assert a Windows PE carries a non-empty RT_VERSION FileVersion/ProductVersion.

Standard library only. Parses DOS/PE/COFF headers, the resource data directory and the
VS_VERSIONINFO blob directly; it never executes the binary and needs no Windows host.

    python3 scripts/check-windows-versioninfo.py path/to/summrise-launch.exe
    python3 scripts/check-windows-versioninfo.py --expect 2.0.43.0 dist/*.exe
"""

import argparse
import struct
import sys


def u16(buf, off):
    return struct.unpack_from("<H", buf, off)[0]


def u32(buf, off):
    return struct.unpack_from("<I", buf, off)[0]


def align4(off):
    return (off + 3) & ~3


def utf16z(buf, off):
    end = off
    while end + 1 < len(buf) and buf[end : end + 2] != b"\x00\x00":
        end += 2
    return buf[off:end].decode("utf-16le", errors="replace"), end + 2


def sections_and_resources(data):
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError("not a PE: missing MZ")
    pe = u32(data, 0x3C)
    if data[pe : pe + 4] != b"PE\0\0":
        raise ValueError("not a PE: missing PE signature")
    coff = pe + 4
    n_sections = u16(data, coff + 2)
    opt_size = u16(data, coff + 16)
    opt = coff + 20
    magic = u16(data, opt)
    if magic == 0x10B:
        dirs = opt + 96
    elif magic == 0x20B:
        dirs = opt + 112
    else:
        raise ValueError("unknown optional header magic 0x%X" % magic)
    if dirs + 8 * 3 > opt + opt_size:
        raise ValueError("no resource data directory")
    rsrc_rva, rsrc_size = struct.unpack_from("<II", data, dirs + 16)
    if not rsrc_rva or not rsrc_size:
        raise ValueError("resource data directory is empty")

    sections = []
    sec = opt + opt_size
    for i in range(n_sections):
        base = sec + i * 40
        name = data[base : base + 8].rstrip(b"\0").decode("ascii", errors="replace")
        vsize, va, raw_size, raw_ptr = struct.unpack_from("<IIII", data, base + 8)
        sections.append((name, va, max(vsize, raw_size), raw_ptr))
    return sections, rsrc_rva


def rva_to_offset(sections, rva):
    for _name, va, span, raw_ptr in sections:
        if va <= rva < va + span:
            return raw_ptr + (rva - va)
    raise ValueError("RVA 0x%X is outside every section" % rva)


def resource_blob(data, sections, rsrc_rva):
    base = rva_to_offset(sections, rsrc_rva)

    def select(level_base, wanted=None):
        count = u16(data, level_base + 12) + u16(data, level_base + 14)
        slots = level_base + 16
        for i in range(count):
            name, off = struct.unpack_from("<II", data, slots + i * 8)
            if wanted is None or (not name & 0x80000000 and name == wanted):
                # IMAGE_RESOURCE_DIRECTORY_ENTRY offsets are relative to the resource base.
                return name, off, base + (off & 0x7FFFFFFF)
        raise ValueError("resource entry %r not found" % wanted)

    _name, _off, type_dir = select(base, 16)  # RT_VERSION
    _name, _off, name_dir = select(type_dir)  # resource name (usually 1)
    _name, _off, data_entry = select(name_dir)  # language (usually 0x409)
    blob_rva, blob_size = struct.unpack_from("<II", data, data_entry)
    blob_off = rva_to_offset(sections, blob_rva)
    return data[blob_off : blob_off + blob_size]


def version_from_msls(ms, ls):
    return "%d.%d.%d.%d" % (ms >> 16, ms & 0xFFFF, ls >> 16, ls & 0xFFFF)


def iter_children(blob, start, end):
    pos = start
    while pos + 6 <= end:
        wlen, _vlen, typ = struct.unpack_from("<HHH", blob, pos)
        if wlen < 6 or pos + wlen > len(blob):
            return
        key, key_end = utf16z(blob, pos + 6)
        value_off = align4(key_end)
        # Container nodes (StringFileInfo / StringTable) have wValueLength == 0; their
        # children fill the rest of the structure, bounded by wLength, not wValueLength.
        yield key, blob, value_off, pos + wlen, typ
        pos = align4(pos + wlen)


def parse_version(blob):
    wlen, value_len, _typ = struct.unpack_from("<HHH", blob, 0)
    _key, key_end = utf16z(blob, 6)
    fixed_pos = align4(key_end)
    result = {"strings": {}}
    if value_len >= 52 and u32(blob, fixed_pos) == 0xFEEF04BD:
        _sig, _struc, fms, fls, pms, pls = struct.unpack_from("<IIIIII", blob, fixed_pos)
        result["fixed_file"] = version_from_msls(fms, fls)
        result["fixed_product"] = version_from_msls(pms, pls)
    top_end = min(wlen, len(blob))
    children_start = align4(fixed_pos + value_len)
    for key, b, value_off, struct_end, _t in iter_children(blob, children_start, top_end):
        if key != "StringFileInfo":
            continue
        for _table, b2, toff, tend, _t2 in iter_children(b, value_off, struct_end):
            for skey, sb, soff, _send, _st in iter_children(b2, toff, tend):
                result["strings"][skey] = utf16z(sb, soff)[0]
    return result


def check(path, expect):
    with open(path, "rb") as f:
        data = f.read()
    sections, rsrc_rva = sections_and_resources(data)
    version = parse_version(resource_blob(data, sections, rsrc_rva))
    fixed_file = version.get("fixed_file", "")
    fixed_product = version.get("fixed_product", "")
    strings = version["strings"]
    file_text = strings.get("FileVersion", "")
    product_text = strings.get("ProductVersion", "")

    problems = []
    for label, value in (
        ("VS_FIXEDFILEINFO FileVersion", fixed_file),
        ("VS_FIXEDFILEINFO ProductVersion", fixed_product),
        ("StringFileInfo FileVersion", file_text),
        ("StringFileInfo ProductVersion", product_text),
    ):
        if not value:
            problems.append("%s is empty" % label)
    if expect:
        for label, value in (
            ("VS_FIXEDFILEINFO FileVersion", fixed_file),
            ("StringFileInfo FileVersion", file_text),
            ("StringFileInfo ProductVersion", product_text),
        ):
            if value and value != expect:
                problems.append("%s=%s expected %s" % (label, value, expect))
    if problems:
        raise ValueError("%s: %s" % (path, "; ".join(problems)))
    print(
        "PASS %s FileVersion=%s ProductVersion=%s strings=(%s, %s)"
        % (path, fixed_file, fixed_product, file_text, product_text)
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--expect", metavar="X.Y.Z.W", help="required version for every field")
    parser.add_argument("pe", nargs="+", metavar="PE", help="Windows PE file to inspect")
    args = parser.parse_args()
    try:
        for path in args.pe:
            check(path, args.expect)
    except (OSError, ValueError, struct.error) as exc:
        print("FAIL %s" % exc, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
