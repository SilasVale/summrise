//! The file-level verdict: read a PE file and apply the C6 detail's rules.
//!
//! The public entry `check_pe_file` stays re-exported from the parent, so the
//! crate's `summrise_release::check_pe_file` path is unchanged.

use super::*;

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
