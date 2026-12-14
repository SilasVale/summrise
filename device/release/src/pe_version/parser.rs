//! The PE resource parser: the RT_VERSION tree, its sections and its strings.
//!
//! A hand-rolled port of the Python stdlib walk the mjs script mirrors: byte
//! readers with the exact truncation problems, the section table and resource
//! directory, and the version block itself. The public entry points and the
//! error type stay in the parent module.

use super::*;

fn truncated(buf: &[u8], off: usize, size: usize) -> PeVersionError {
    PeVersionError::Truncated {
        off,
        need: off.saturating_add(size),
        size,
        len: buf.len(),
    }
}

/// Checked little-endian reads; every site funnels through here so a
/// truncated unpack anywhere renders the identical `struct.error` string.
fn u16_at(buf: &[u8], off: usize) -> PeResult<u16> {
    buf.get(off..off + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| truncated(buf, off, 2))
}

fn u32_at(buf: &[u8], off: usize) -> PeResult<u32> {
    buf.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| truncated(buf, off, 4))
}

fn unpack_ii(buf: &[u8], off: usize) -> PeResult<(u32, u32)> {
    let s = buf
        .get(off..off + 8)
        .ok_or_else(|| truncated(buf, off, 8))?;
    Ok((
        u32::from_le_bytes([s[0], s[1], s[2], s[3]]),
        u32::from_le_bytes([s[4], s[5], s[6], s[7]]),
    ))
}

fn unpack_hhh(buf: &[u8], off: usize) -> PeResult<(u16, u16, u16)> {
    let s = buf
        .get(off..off + 6)
        .ok_or_else(|| truncated(buf, off, 6))?;
    Ok((
        u16::from_le_bytes([s[0], s[1]]),
        u16::from_le_bytes([s[2], s[3]]),
        u16::from_le_bytes([s[4], s[5]]),
    ))
}

fn unpack_iiii(buf: &[u8], off: usize) -> PeResult<[u32; 4]> {
    let s = buf
        .get(off..off + 16)
        .ok_or_else(|| truncated(buf, off, 16))?;
    let mut out = [0u32; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u32::from_le_bytes([s[i * 4], s[i * 4 + 1], s[i * 4 + 2], s[i * 4 + 3]]);
    }
    Ok(out)
}

fn unpack_6u32(buf: &[u8], off: usize) -> PeResult<[u32; 6]> {
    let s = buf
        .get(off..off + 24)
        .ok_or_else(|| truncated(buf, off, 24))?;
    let mut out = [0u32; 6];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u32::from_le_bytes([s[i * 4], s[i * 4 + 1], s[i * 4 + 2], s[i * 4 + 3]]);
    }
    Ok(out)
}

/// `(off + 3) & !3`. Overflow is unreachable on 64-bit (offsets derive from
/// u32 fields); on overflow the saturated result makes the following read
/// site fail with its own Truncated error, per detail §2.3.
fn align4(off: usize) -> usize {
    off.checked_add(3).map_or(usize::MAX, |v| v & !3)
}

/// Python `utf16z`: scan u16 units to `00 00`, decode utf-16le with
/// replacement. Returns `(text, end + 2)` where the end may pass `len`.
fn utf16z(buf: &[u8], off: usize) -> (String, usize) {
    let mut end = off;
    while end + 1 < buf.len() && !(buf[end] == 0 && buf[end + 1] == 0) {
        end += 2;
    }
    let mut units = Vec::new();
    let mut i = off;
    while i + 1 < end && i + 1 < buf.len() {
        units.push(u16::from_le_bytes([buf[i], buf[i + 1]]));
        i += 2;
    }
    // Per-unit decode_utf16: an unpaired surrogate yields one U+FFFD.
    let text: String = char::decode_utf16(units.iter().copied())
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    (text, end + 2)
}

pub(super) struct Section {
    va: usize,
    span: usize,
    raw_ptr: usize,
}

pub(super) fn sections_and_resources(data: &[u8]) -> PeResult<(Vec<Section>, u32)> {
    if data.len() < 0x40 || !data.starts_with(b"MZ") {
        return Err(PeVersionError::Message("not a PE: missing MZ".to_string()));
    }
    let pe = u32_at(data, 0x3C)? as usize;
    if data.get(pe..pe + 4) != Some(b"PE\0\0".as_slice()) {
        return Err(PeVersionError::Message(
            "not a PE: missing PE signature".to_string(),
        ));
    }
    let coff = pe + 4;
    let n_sections = u16_at(data, coff + 2)? as usize;
    let opt_size = u16_at(data, coff + 16)? as usize;
    let opt = coff + 20;
    let magic = u16_at(data, opt)?;
    let dirs = match magic {
        0x10B => opt + 96,
        0x20B => opt + 112,
        _ => {
            return Err(PeVersionError::Message(format!(
                "unknown optional header magic 0x{magic:X}"
            )))
        }
    };
    if dirs + 8 * 3 > opt + opt_size {
        return Err(PeVersionError::Message(
            "no resource data directory".to_string(),
        ));
    }
    let (rsrc_rva, rsrc_size) = unpack_ii(data, dirs + 16)?;
    if rsrc_rva == 0 || rsrc_size == 0 {
        return Err(PeVersionError::Message(
            "resource data directory is empty".to_string(),
        ));
    }
    let mut sections = Vec::new();
    let sec = opt + opt_size;
    for i in 0..n_sections {
        let base = sec + i * 40;
        // Python slices the 8-byte name (unused downstream); the slice is
        // truncation-safe there, so nothing to mirror observably.
        let _name = data.get(base..base + 8);
        let [vsize, va, raw_size, raw_ptr] = unpack_iiii(data, base + 8)?;
        sections.push(Section {
            va: va as usize,
            span: usize::max(vsize as usize, raw_size as usize),
            raw_ptr: raw_ptr as usize,
        });
    }
    Ok((sections, rsrc_rva))
}

fn rva_to_offset(sections: &[Section], rva: u32) -> PeResult<usize> {
    let rva = rva as usize;
    for s in sections {
        if s.va <= rva && rva < s.va + s.span {
            return Ok(s.raw_ptr + (rva - s.va));
        }
    }
    Err(PeVersionError::Message(format!(
        "RVA 0x{rva:X} is outside every section"
    )))
}

pub(super) fn resource_blob(data: &[u8], sections: &[Section], rsrc_rva: u32) -> PeResult<Vec<u8>> {
    let base = rva_to_offset(sections, rsrc_rva)?;

    // Directory-entry offsets are relative to the resource base captured
    // here, not to the enclosing directory level (Python scope quirk).
    fn select(data: &[u8], base: usize, level_base: usize, wanted: Option<u32>) -> PeResult<usize> {
        let count =
            u16_at(data, level_base + 12)? as usize + u16_at(data, level_base + 14)? as usize;
        let slots = level_base + 16;
        for i in 0..count {
            let (name, off) = unpack_ii(data, slots + i * 8)?;
            if wanted.is_none_or(|w| name & 0x8000_0000 == 0 && name == w) {
                return Ok(base + (off & 0x7FFF_FFFF) as usize);
            }
        }
        let wanted_text = wanted
            .map(|w| w.to_string())
            .unwrap_or_else(|| "None".to_string());
        Err(PeVersionError::Message(format!(
            "resource entry {wanted_text} not found"
        )))
    }

    let type_dir = select(data, base, base, Some(16))?; // RT_VERSION
    let name_dir = select(data, base, type_dir, None)?;
    let data_entry = select(data, base, name_dir, None)?;
    let (blob_rva, blob_size) = unpack_ii(data, data_entry)?;
    let blob_off = rva_to_offset(sections, blob_rva)?;
    // Python slice: silently short past EOF (and empty if blob_off > len).
    let end = usize::min(data.len(), blob_off.saturating_add(blob_size as usize));
    Ok(data
        .get(blob_off..end)
        .map(<[u8]>::to_vec)
        .unwrap_or_default())
}

fn version_from_msls(ms: u32, ls: u32) -> String {
    format!("{}.{}.{}.{}", ms >> 16, ms & 0xFFFF, ls >> 16, ls & 0xFFFF)
}

/// One yielded child: key, offset of its value, and its struct end.
struct Child {
    key: String,
    value_off: usize,
    struct_end: usize,
}

fn iter_children(blob: &[u8], start: usize, end: usize) -> PeResult<Vec<Child>> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos + 6 <= end {
        let (wlen, _vlen, _typ) = unpack_hhh(blob, pos)?;
        let wlen = wlen as usize;
        if wlen < 6 || pos + wlen > blob.len() {
            break;
        }
        let (key, key_end) = utf16z(blob, pos + 6);
        out.push(Child {
            key,
            value_off: align4(key_end),
            struct_end: pos + wlen,
        });
        pos = align4(pos + wlen);
    }
    Ok(out)
}

pub(super) fn parse_version(blob: &[u8]) -> PeResult<VersionInfo> {
    let (wlen, value_len, _typ) = unpack_hhh(blob, 0)?;
    let (_key, key_end) = utf16z(blob, 6);
    let fixed_pos = align4(key_end);
    let mut info = VersionInfo {
        fixed_file_version: String::new(),
        fixed_product_version: String::new(),
        strings: BTreeMap::new(),
    };
    // Python: `value_len >= 52 and u32(...) == sig` — the u32 read (and its
    // possible struct.error) only happens when value_len suffices.
    if value_len >= 52 && u32_at(blob, fixed_pos)? == 0xFEEF_04BD {
        let v = unpack_6u32(blob, fixed_pos)?;
        info.fixed_file_version = version_from_msls(v[2], v[3]);
        info.fixed_product_version = version_from_msls(v[4], v[5]);
    }
    let top_end = usize::min(wlen as usize, blob.len());
    let children_start = align4(fixed_pos + value_len as usize);
    for child in iter_children(blob, children_start, top_end)? {
        if child.key != "StringFileInfo" {
            continue;
        }
        for table in iter_children(blob, child.value_off, child.struct_end)? {
            for entry in iter_children(blob, table.value_off, table.struct_end)? {
                info.strings
                    .insert(entry.key, utf16z(blob, entry.value_off).0);
            }
        }
    }
    Ok(info)
}
