//! Hand-rolled safe-Rust port of `scripts/check-windows-versioninfo.py`.
//!
//! The parser mirrors the Python stdlib implementation decision for decision
//! (see `.superpowers/sdd/round36-release/round18/r48-py-slice1-detail.md` §1–2):
//! first-entry selection in the resource tree, ignored `wValueLength`/`wType`
//! on string entries, slice truncation past EOF, and the exact problem and
//! `struct.error` strings. [`PeVersionError`]'s `Display` is the Python
//! exception string verbatim, without the bin's `FAIL ` prefix.
//!
//! Two pinned deviations from the Python CLI surface live in the
//! `summrise-stage` bin, not here: argparse help/usage text (P-40) and
//! long-option abbreviations (P-37). Exit codes are preserved.
//!
//! Non-UTF-8 argv paths are echoed lossily by [`check_pe_file`] via
//! `Path::display` (Python uses surrogateescape repr); normal release paths
//! are ASCII (detail R3).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// The parsed `RT_VERSION` resource: fixed-block versions (empty when the
/// fixed block is absent) and the `StringFileInfo` strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    pub fixed_file_version: String,
    pub fixed_product_version: String,
    pub strings: BTreeMap<String, String>,
}

/// Errors whose `Display` is byte-identical to the Python exception string
/// the old `check-windows-versioninfo.py` printed after `FAIL `.
#[derive(Debug)]
pub enum PeVersionError {
    /// A `ValueError` message from the Python parser/verdict logic.
    Message(String),
    /// A truncated `struct.unpack_from`: renders exactly the CPython
    /// `struct.error` wording (detail §1.4).
    Truncated {
        /// Offset the unpack started at.
        off: usize,
        /// Bytes the unpack needed (`off + n` at the render site).
        need: usize,
        /// Bytes the format packs (`n`).
        size: usize,
        /// Actual buffer length.
        len: usize,
    },
    /// Whole-file read failure, rendered `[Errno {n}] {strerror}: '{path}'`.
    Io(std::io::Error, PathBuf),
}

impl fmt::Display for PeVersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PeVersionError::Message(msg) => f.write_str(msg),
            PeVersionError::Truncated {
                off,
                need,
                size,
                len,
            } => write!(
                f,
                "unpack_from requires a buffer of at least {need} bytes for unpacking \
                 {size} bytes at offset {off} (actual buffer size is {len})"
            ),
            PeVersionError::Io(err, path) => {
                let text = err.to_string();
                match err.raw_os_error() {
                    // Strip std's trailing " (os error {n})" to recover the
                    // bare strerror the Python OSError string carries.
                    Some(n) => {
                        let suffix = format!(" (os error {n})");
                        let strerror = text.strip_suffix(&suffix).unwrap_or(text.as_str());
                        write!(f, "[Errno {n}] {strerror}: '{}'", path.display())
                    }
                    None => write!(f, "{text}: '{}'", path.display()),
                }
            }
        }
    }
}

impl std::error::Error for PeVersionError {}

type PeResult<T> = Result<T, PeVersionError>;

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

struct Section {
    va: usize,
    span: usize,
    raw_ptr: usize,
}

fn sections_and_resources(data: &[u8]) -> PeResult<(Vec<Section>, u32)> {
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

fn resource_blob(data: &[u8], sections: &[Section], rsrc_rva: u32) -> PeResult<Vec<u8>> {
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

fn parse_version(blob: &[u8]) -> PeResult<VersionInfo> {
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

/// Parse the `RT_VERSION` resource of an in-memory PE image.
pub fn read_version_info(data: &[u8]) -> PeResult<VersionInfo> {
    let (sections, rsrc_rva) = sections_and_resources(data)?;
    let blob = resource_blob(data, &sections, rsrc_rva)?;
    parse_version(&blob)
}

/// Read `path` whole (no size cap, as Python) and apply the verdict logic of
/// detail §1.3. On problems, the error is `"{path}: {p1}; {p2}; …"`.
pub fn check_pe_file(path: &Path, expect: Option<&str>) -> PeResult<VersionInfo> {
    let data = std::fs::read(path).map_err(|e| PeVersionError::Io(e, path.to_path_buf()))?;
    let info = read_version_info(&data)?;
    let file_text = info.strings.get("FileVersion").map_or("", String::as_str);
    let product_text = info
        .strings
        .get("ProductVersion")
        .map_or("", String::as_str);

    let mut problems = Vec::new();
    for (label, value) in [
        (
            "VS_FIXEDFILEINFO FileVersion",
            info.fixed_file_version.as_str(),
        ),
        (
            "VS_FIXEDFILEINFO ProductVersion",
            info.fixed_product_version.as_str(),
        ),
        ("StringFileInfo FileVersion", file_text),
        ("StringFileInfo ProductVersion", product_text),
    ] {
        if value.is_empty() {
            problems.push(format!("{label} is empty"));
        }
    }
    // Python truthiness: `--expect ""` behaves as no expect. Quirk preserved:
    // the fixed ProductVersion is never expect-checked.
    if let Some(expect) = expect.filter(|e| !e.is_empty()) {
        for (label, value) in [
            (
                "VS_FIXEDFILEINFO FileVersion",
                info.fixed_file_version.as_str(),
            ),
            ("StringFileInfo FileVersion", file_text),
            ("StringFileInfo ProductVersion", product_text),
        ] {
            if !value.is_empty() && value != expect {
                problems.push(format!("{label}={value} expected {expect}"));
            }
        }
    }
    if problems.is_empty() {
        Ok(info)
    } else {
        Err(PeVersionError::Message(format!(
            "{}: {}",
            path.display(),
            problems.join("; ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/versioninfo")
            .join(format!("{name}.bin"))
    }

    fn bytes(name: &str) -> Vec<u8> {
        std::fs::read(fixture(name)).unwrap()
    }

    fn err_text(name: &str) -> String {
        read_version_info(&bytes(name)).unwrap_err().to_string()
    }

    #[test]
    fn valid_pe32_pass_exact() {
        let info = check_pe_file(&fixture("valid_pe32"), None).unwrap();
        assert_eq!(info.fixed_file_version, "2.0.48.0");
        assert_eq!(info.fixed_product_version, "2.0.48.0");
        assert_eq!(info.strings["FileVersion"], "2.0.48.0");
        assert_eq!(info.strings["ProductVersion"], "2.0.48.0");
    }

    #[test]
    fn valid_pe32plus_pass_exact() {
        let info = check_pe_file(&fixture("valid_pe32plus"), None).unwrap();
        assert_eq!(info.fixed_file_version, "2.0.48.0");
        assert_eq!(info.fixed_product_version, "2.0.48.0");
    }

    #[test]
    fn expect_match_pass() {
        assert!(check_pe_file(&fixture("valid_pe32"), Some("2.0.48.0")).is_ok());
    }

    #[test]
    fn expect_empty_string_treated_as_none() {
        assert!(check_pe_file(&fixture("valid_pe32"), Some("")).is_ok());
    }

    #[test]
    fn expect_mismatch_string_fields() {
        let path = fixture("expect_mismatch_strings");
        let err = check_pe_file(&path, Some("2.0.48.0")).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "{}: StringFileInfo FileVersion=2.0.48 expected 2.0.48.0; \
                 StringFileInfo ProductVersion=2.0.48 expected 2.0.48.0",
                path.display()
            )
        );
    }

    #[test]
    fn expect_ignores_fixed_product() {
        // Fixed product is 9.9.9.9, everything expect-checked matches: PASS.
        assert!(check_pe_file(&fixture("expect_fixed_product_quirk"), Some("2.0.48.0")).is_ok());
    }

    #[test]
    fn empty_fixed_and_strings_report_all_four() {
        let path = fixture("all_four_empty");
        let err = check_pe_file(&path, None).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "{}: VS_FIXEDFILEINFO FileVersion is empty; \
                 VS_FIXEDFILEINFO ProductVersion is empty; \
                 StringFileInfo FileVersion is empty; \
                 StringFileInfo ProductVersion is empty",
                path.display()
            )
        );
    }

    #[test]
    fn missing_mz() {
        assert_eq!(err_text("missing_mz"), "not a PE: missing MZ");
    }

    #[test]
    fn short_file_missing_mz() {
        assert_eq!(err_text("short_file"), "not a PE: missing MZ");
    }

    #[test]
    fn missing_pe_signature() {
        assert_eq!(err_text("bad_pe_sig"), "not a PE: missing PE signature");
    }

    #[test]
    fn unknown_magic_uppercase_hex() {
        assert_eq!(
            err_text("bad_magic_0x107"),
            "unknown optional header magic 0x107"
        );
    }

    #[test]
    fn no_resource_directory() {
        assert_eq!(err_text("dirs_beyond_opt"), "no resource data directory");
    }

    #[test]
    fn empty_resource_directory() {
        assert_eq!(err_text("rsrc_empty"), "resource data directory is empty");
    }

    #[test]
    fn rva_outside_section_resource() {
        assert_eq!(
            err_text("rsrc_rva_outside"),
            "RVA 0x9000 is outside every section"
        );
    }

    #[test]
    fn rva_outside_section_blob() {
        assert_eq!(
            err_text("blob_rva_outside"),
            "RVA 0x9000 is outside every section"
        );
    }

    #[test]
    fn rt_version_not_found() {
        assert_eq!(err_text("no_rt_version"), "resource entry 16 not found");
    }

    #[test]
    fn empty_name_directory_none_not_found() {
        assert_eq!(err_text("empty_name_dir"), "resource entry None not found");
    }

    #[test]
    fn truncated_section_header_struct_error() {
        let name = "truncated_sect_hdr";
        let text = err_text(name);
        let len = bytes(name).len();
        assert_eq!(
            text,
            format!(
                "unpack_from requires a buffer of at least {} bytes for unpacking \
                 16 bytes at offset {} (actual buffer size is {len})",
                len + 8,
                len - 8
            )
        );
    }

    #[test]
    fn truncated_data_entry_struct_error() {
        let text = err_text("truncated_data_entry");
        assert!(
            text.starts_with("unpack_from requires a buffer of at least ")
                && text.contains("for unpacking 8 bytes at offset "),
            "{text}"
        );
    }

    #[test]
    fn truncated_blob_struct_error() {
        assert_eq!(
            err_text("blob_lt_6"),
            "unpack_from requires a buffer of at least 6 bytes for unpacking \
             6 bytes at offset 0 (actual buffer size is 3)"
        );
    }

    #[test]
    fn blob_slice_beyond_eof() {
        let path = fixture("blob_past_eof");
        let err = check_pe_file(&path, None).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "{}: StringFileInfo FileVersion is empty; \
                 StringFileInfo ProductVersion is empty",
                path.display()
            )
        );
    }

    #[test]
    fn sig_wrong_fixed_absent_strings_ok() {
        let info = read_version_info(&bytes("fixed_sig_wrong")).unwrap();
        assert_eq!(info.fixed_file_version, "");
        assert_eq!(info.fixed_product_version, "");
        assert_eq!(info.strings["FileVersion"], "2.0.48.0");
    }

    #[test]
    fn value_len_lt_52_fixed_absent() {
        let info = read_version_info(&bytes("value_len_51")).unwrap();
        assert_eq!(info.fixed_file_version, "");
        assert_eq!(info.strings["FileVersion"], "2.0.48.0");
    }

    #[test]
    fn lang_table_duplicate_key_last_wins() {
        let info = check_pe_file(&fixture("dup_string_key_last_wins"), None).unwrap();
        assert_eq!(info.strings["FileVersion"], "2.0.48.0");
    }

    #[test]
    fn named_type_entry_skipped_for_rt_version() {
        assert!(check_pe_file(&fixture("named_type_entry_first"), None).is_ok());
    }

    #[test]
    fn first_name_entry_wins() {
        let info = check_pe_file(&fixture("two_names_first_wins"), None).unwrap();
        assert_eq!(info.fixed_file_version, "2.0.48.0");
    }

    #[test]
    fn unterminated_string_reads_to_eof() {
        let info = check_pe_file(&fixture("unterminated_string"), None).unwrap();
        assert_eq!(info.strings["ProductVersion"], "2.0.48.0");
    }

    #[test]
    fn unpaired_surrogate_replaced() {
        let info = check_pe_file(&fixture("unpaired_surrogate"), None).unwrap();
        assert_eq!(
            info.strings["FileVersion"],
            format!("{}2.0.48", char::REPLACEMENT_CHARACTER)
        );
    }

    #[test]
    fn wlen_zero_no_children() {
        let info = read_version_info(&bytes("wlen_zero")).unwrap();
        assert_eq!(info.fixed_file_version, "2.0.48.0");
        assert!(info.strings.is_empty());
    }

    #[test]
    fn wlen_lt_6_stops_iteration() {
        let info = read_version_info(&bytes("child_wlen_lt_6")).unwrap();
        assert!(info.strings.is_empty());
    }

    #[test]
    fn second_sfi_block_last_wins() {
        let info = check_pe_file(&fixture("second_sfi_block"), None).unwrap();
        assert_eq!(info.strings["FileVersion"], "2.2.2.2");
        assert_eq!(info.strings["ProductVersion"], "3.3.3.3");
    }

    #[test]
    fn odd_wlen_aligns_to_next_child() {
        let info = check_pe_file(&fixture("odd_wlen_align"), None).unwrap();
        assert_eq!(info.strings["FileVersion"], "2.0.48.0");
        assert_eq!(info.strings["ProductVersion"], "2.0.48.0");
    }

    #[test]
    fn no_stringfileinfo_yields_no_strings() {
        let info = read_version_info(&bytes("no_stringfileinfo")).unwrap();
        assert!(info.strings.is_empty());
        assert_eq!(info.fixed_file_version, "2.0.48.0");
    }
}
