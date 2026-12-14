//! The G1 lockstep: prove the staged page bytes are embedded in the binary.

use super::bundle::page_bytes;
use super::types::{read_file, refusal, write_file};
use super::{
    gzip_bytes, manifest_json, py_path_display, py_path_name, tar_bytes, LockstepRequest,
    StageConsoleError,
};

/// The Python `re.fullmatch(r'[0-9]+(?:\.[0-9]+)+', version)` predicate.
pub fn version_is_digits_and_dots(version: &str) -> bool {
    let mut components = version.split('.');
    let Some(first) = components.next() else {
        return false;
    };
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut saw_dot = false;
    for part in components {
        saw_dot = true;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    saw_dot
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true; // Python: `b'' in exe` is True.
    }
    if needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// The G1 lockstep: refuse unless version and page bytes are in the binary,
/// then write the manifest and the bundle (in that order, as Python does).
pub fn lockstep(request: &LockstepRequest) -> Result<(), StageConsoleError> {
    if !request.exe.is_file() {
        return Err(refusal(format!(
            "no console binary at {}",
            py_path_display(&request.exe)
        )));
    }
    let exe = read_file(&request.exe)?;
    let version = &request.version;
    if !version_is_digits_and_dots(version) {
        return Err(refusal(format!(
            "version must be digits and dots: {version}"
        )));
    }
    if !contains_bytes(&exe, version.as_bytes()) {
        return Err(refusal(format!(
            "{} does not contain the string {} - was it built with SUMMRISE_BUILD_VERSION?",
            py_path_display(&request.exe),
            version
        )));
    }
    let files = page_bytes(&request.page_dir, request.icon.as_deref())?;
    // G1: a page file the binary does not embed is a page the running console
    // would never serve from its own build.
    for (name, data) in &files {
        if !contains_bytes(&exe, data) {
            return Err(refusal(format!(
                "page {name} is not embedded in {}; the page and the binary are different builds",
                py_path_display(&request.exe)
            )));
        }
    }
    let exe_name = py_path_name(&request.exe.to_string_lossy());
    let manifest = manifest_json(&exe_name, &exe, version, &files);
    write_file(&request.manifest, manifest.as_bytes())?;
    let bundle = gzip_bytes(&tar_bytes(&files))?;
    write_file(&request.bundle, &bundle)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_predicate_matches_fullmatch() {
        for good in ["1.2", "2.0.50", "0.0.0.1", "01.002"] {
            assert!(version_is_digits_and_dots(good), "{good}");
        }
        for bad in [
            "", "1", "1.", ".1", "1..2", "1.2.x", "1.2 ", " 1.2", "1,2", "１.２",
        ] {
            assert!(!version_is_digits_and_dots(bad), "{bad}");
        }
    }
}
