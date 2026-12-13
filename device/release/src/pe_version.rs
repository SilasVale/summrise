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

mod parser;

use parser::{parse_version, resource_blob, sections_and_resources};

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
