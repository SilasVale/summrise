//! Port of `scripts/check-console-logic.mjs` (Slice 1 spec §2): the committed wasm
//! artifact must be the artifact its Rust sources describe — the source stamp
//! (Cargo.toml plus every `src/**/*.rs`, sorted) re-derives, the glue is the
//! patched branch, and the inlined base64 gunzips back to the committed bytes.
//!
//! The page inlines base64(gzip(wasm)): HTML can only carry text, and the
//! browser's DecompressionStream("gzip") restores the module at startup. This
//! check therefore decodes and decompresses, and compares the result to the
//! committed `.wasm`; a base64 that is not gzip is a distinct verdict.
//!
//! Parity is byte-exact (streams split: verdicts to stderr, success to stdout)
//! except the OUTPUT-DEVIATION register D1–D4 (spec §2.5): unreadable inputs get a
//! one-line `cannot read {path}: {error}` instead of Node's stack trace, an
//! undecodable capture (Node's lenient decoder never throws; the `base64` crate
//! does) gets its own line, text inputs are read lossy-UTF-8 like Node's, and the
//! success-line slice is by chars (unreachable divergence on a matched stamp).
//!
//! The handler ignores `args` completely (spec §2.6): the mjs reads no argv, so
//! `console-logic --help` runs the check — that silent acceptance *is* parity.

use std::io::{Read as _, Write};
use std::path::Path;

use base64::Engine;
use sha2::{Digest, Sha256};

/// Root-relative literals for the inputs (spec §2.1, extended to every
/// `src/**/*.rs` under the crate). Error messages use these fixed strings,
/// never the absolute root, so output is identical on the real tree and on a
/// `--root` copy.
const REL_CARGO_TOML: &str = "device/console-logic/Cargo.toml";
const REL_LOGIC_DIR: &str = "device/console-logic";
const REL_SRC_DIR: &str = "device/console-logic/src";
const REL_STAMP: &str = "device/console-logic/LOGIC_SOURCE.sha256";
const REL_GLUE: &str = "device/console-page/web/src/wasm/console_logic.js";
const REL_WASM: &str = "device/console-page/web/src/wasm/console_logic_bg.wasm";
const REL_TS: &str = "device/console-page/web/src/wasm/console_logic_bg.ts";

const MSG_STALE: &str =
    "the crate sources changed after the last build (LOGIC_SOURCE.sha256 is stale)";
const MSG_GLUE_URL: &str =
    "the glue still resolves a .wasm URL; the single-file page would fetch a file it does not serve";
const MSG_GLUE_BRANCH: &str =
    "the glue's default branch is not the built one (build.sh patches it)";
const MSG_NO_BASE64: &str = "console_logic_bg.ts has no base64 constant";
const MSG_UNDECODABLE: &str = "the inlined base64 in console_logic_bg.ts is not decodable";
const MSG_NOT_GZIP: &str = "the inlined base64 in console_logic_bg.ts is not gzip";

const FIX_LINE: &str =
    "  fix: ./device/console-logic/build.sh && git add device/console-logic device/console-page/web/src/wasm";

pub fn run(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    // argv-ignored quirk (spec §2.6): any trailing tokens run the check unchanged.
    let _ = args;
    let code = run_inner(root, stdout, stderr);
    // Flush before returning: `main` ends with `process::exit` (spec §1.2, T13).
    let _ = stdout.flush();
    let _ = stderr.flush();
    code
}

fn run_inner(root: &Path, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    // Stamp first (mjs:26-35, extended): Cargo.toml, then every `src/**/*.rs`
    // in sorted order, then the expected stamp. Read order is normative
    // (spec §2.1): with two files missing, the earlier read's error surfaces,
    // and the stale verdict fires before any glue read.
    let Some(cargo_toml) = read_input(root, REL_CARGO_TOML, stderr) else {
        return 1;
    };
    let Some(src_files) = read_src_files(root, stderr) else {
        return 1;
    };
    let src_refs: Vec<(&str, &[u8])> = src_files
        .iter()
        .map(|(rel, bytes)| (rel.as_str(), bytes.as_slice()))
        .collect();
    let computed = source_stamp(&cargo_toml, &src_refs);
    let Some(stamp_bytes) = read_input(root, REL_STAMP, stderr) else {
        return 1;
    };
    let expected = String::from_utf8_lossy(&stamp_bytes).trim().to_owned();
    if computed != expected {
        return fail(MSG_STALE, stderr);
    }

    // Glue (mjs:37-43), substring checks in order.
    let Some(glue_bytes) = read_input(root, REL_GLUE, stderr) else {
        return 1;
    };
    let glue = String::from_utf8_lossy(&glue_bytes);
    if let Some(message) = glue_violation(&glue) {
        return fail(message, stderr);
    }

    // Bytes (mjs:45-52): committed wasm, then the inlined base64(gzip) it must decompress to.
    let Some(wasm) = read_input(root, REL_WASM, stderr) else {
        return 1;
    };
    let Some(ts_bytes) = read_input(root, REL_TS, stderr) else {
        return 1;
    };
    let ts = String::from_utf8_lossy(&ts_bytes);
    let Some(capture) = extract_base64(&ts) else {
        return fail(MSG_NO_BASE64, stderr);
    };
    let inlined_gzip = match base64::engine::general_purpose::STANDARD.decode(capture) {
        Ok(bytes) => bytes,
        // D2 (spec §2.5): Node's decoder never throws; the crate's does. Pinned.
        Err(_) => return fail(MSG_UNDECODABLE, stderr),
    };
    let inlined = match gunzip(&inlined_gzip) {
        Ok(bytes) => bytes,
        Err(_) => return fail(MSG_NOT_GZIP, stderr),
    };
    if inlined != wasm {
        let message = format!(
            "the inlined gzip ({} B) gunzips to {} B, not the committed wasm ({} B)",
            inlined_gzip.len(),
            inlined.len(),
            wasm.len()
        );
        return fail(&message, stderr);
    }

    let _ = stdout.write_all(format_ok(&expected, wasm.len(), inlined_gzip.len()).as_bytes());
    0
}

/// Decompress one gzip stream, the inverse of what `build.sh` inlined.
fn gunzip(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes).read_to_end(&mut out)?;
    Ok(out)
}

/// Read one input under `root`. On error, the D1 line (spec §2.5): exactly one
/// stderr line naming the root-relative literal, no fix line, exit 1 at the caller.
fn read_input(root: &Path, rel: &str, stderr: &mut dyn Write) -> Option<Vec<u8>> {
    match std::fs::read(root.join(rel)) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            let _ = writeln!(stderr, "console-logic: cannot read {rel}: {error}");
            None
        }
    }
}

fn fail(message: &str, stderr: &mut dyn Write) -> i32 {
    let _ = stderr.write_all(format_fail(message).as_bytes());
    1
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// The double hash (mjs:26-33, extended): sha256 of the `sha256sum`-format
/// lines (`<hex>  <name>\n` each — two spaces, trailing newline from the `""`
/// join element). The first line is Cargo.toml; the rest are the crate's
/// `src/**/*.rs` files in the sorted order `read_src_files` produced, named
/// by their `src/...` relative path exactly as `build.sh` passes them to
/// `sha256sum`. A tree with only `src/lib.rs` therefore hashes exactly as
/// the original two-file stamp did.
fn source_stamp(cargo_toml: &[u8], src_files: &[(&str, &[u8])]) -> String {
    let mut lines = format!("{}  Cargo.toml\n", sha256_hex(cargo_toml));
    for (rel, bytes) in src_files {
        lines.push_str(&format!("{}  {rel}\n", sha256_hex(bytes)));
    }
    sha256_hex(lines.as_bytes())
}

/// Every `src/**/*.rs` under the crate as (`src/...` relative path, bytes)
/// pairs, sorted by that relative path in byte order — the same order
/// `build.sh` feeds `find src -type f -name '*.rs'` through `LC_ALL=C sort`,
/// so the two sides cannot disagree on order. Symlinks are not followed
/// (`DirEntry::file_type` does not follow links, like `find` without `-L`).
/// A directory that cannot be read surfaces as the D1 one-liner naming the
/// root-relative directory, like a missing file does.
fn read_src_files(root: &Path, stderr: &mut dyn Write) -> Option<Vec<(String, Vec<u8>)>> {
    let mut rel_paths = Vec::new();
    collect_rs_files(&root.join(REL_SRC_DIR), "src", stderr, &mut rel_paths)?;
    rel_paths.sort();
    let mut files = Vec::with_capacity(rel_paths.len());
    for rel in rel_paths {
        let bytes = read_input(root, &format!("{REL_LOGIC_DIR}/{rel}"), stderr)?;
        files.push((rel, bytes));
    }
    Some(files)
}

fn collect_rs_files(
    dir: &Path,
    stamp_rel_dir: &str,
    stderr: &mut dyn Write,
    out: &mut Vec<String>,
) -> Option<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            let _ = writeln!(
                stderr,
                "console-logic: cannot read {REL_LOGIC_DIR}/{stamp_rel_dir}: {error}"
            );
            return None;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                let _ = writeln!(
                    stderr,
                    "console-logic: cannot read {REL_LOGIC_DIR}/{stamp_rel_dir}: {error}"
                );
                return None;
            }
        };
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                let _ = writeln!(
                    stderr,
                    "console-logic: cannot read {REL_LOGIC_DIR}/{stamp_rel_dir}: {error}"
                );
                return None;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let stamp_rel = format!("{stamp_rel_dir}/{name}");
        if file_type.is_dir() {
            collect_rs_files(&entry.path(), &stamp_rel, stderr, out)?;
        } else if file_type.is_file() && name.ends_with(".rs") {
            out.push(stamp_rel);
        }
    }
    Some(())
}

/// Glue checks (mjs:37-43), in order: a `.wasm` URL anywhere wins over a missing
/// patched-branch phrase. Substring presence only — never parsed JS; the live glue
/// carries the phrase inside a throw string and the mjs passes on that alone.
fn glue_violation(glue: &str) -> Option<&'static str> {
    if glue.contains("new URL('console_logic_bg.wasm'") {
        Some(MSG_GLUE_URL)
    } else if !glue.contains("pass the wasm bytes to init()") {
        Some(MSG_GLUE_BRANCH)
    } else {
        None
    }
}

/// Hand-rolled equivalent of `/CONSOLE_LOGIC_WASM_BASE64 =\s*'([A-Za-z0-9+/=]+)'/`
/// (mjs:47, spec §2.2 step 4): at the first needle, skip whitespace after the
/// literal `=`, require `'`, take the maximal `[A-Za-z0-9+/=]` run, require a
/// closing `'`. The charset admits `=` anywhere, exactly like the regex.
fn extract_base64(ts: &str) -> Option<&str> {
    let needle = "CONSOLE_LOGIC_WASM_BASE64 =";
    let start = ts.find(needle)? + needle.len();
    let rest = &ts[start..];
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace());
    let rest = rest.strip_prefix('\'')?;
    let end = rest
        .find(|c: char| !matches!(c, 'A'..='Z' | 'a'..='z' | '0'..='9' | '+' | '/' | '='))
        .unwrap_or(rest.len());
    let (capture, tail) = rest.split_at(end);
    if capture.is_empty() || !tail.starts_with('\'') {
        return None;
    }
    Some(capture)
}

fn format_fail(message: &str) -> String {
    format!("console-logic: {message}\n{FIX_LINE}\n")
}

fn format_ok(expected: &str, wasm_len: usize, inlined_len: usize) -> String {
    let first12: String = expected.chars().take(12).collect();
    format!(
        "console-logic: ok \u{2014} source {first12}\u{2026}, wasm {wasm_len} B, \
         inlined {inlined_len} B gzip, glue patched\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const REL_LIB_RS: &str = "device/console-logic/src/lib.rs";

    /// base64(gzip(bytes)), the exact shape build.sh inlines (level is irrelevant to the reader).
    fn gzip_base64(bytes: &[u8]) -> String {
        use base64::Engine as _;
        use flate2::{write::GzEncoder, Compression};
        use std::io::Write as _;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(bytes).unwrap();
        base64::engine::general_purpose::STANDARD.encode(encoder.finish().unwrap())
    }

    fn gzip_len(bytes: &[u8]) -> usize {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(gzip_base64(bytes))
            .unwrap()
            .len()
    }

    // ---- pure-function unit tests (spec §3.1) ----

    #[test]
    fn sha256_hex_known_vector_empty() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn source_stamp_known_answer() {
        // Independent vector: sha256sum pipeline semantics on Cargo.toml=b"x",
        // src/lib.rs=b"y" — the original two-file stamp, unchanged when the
        // tree has no other `src/**/*.rs`.
        assert_eq!(
            source_stamp(b"x", &[("src/lib.rs", b"y".as_slice())]),
            "dd7df0c1c68df756200648431ccda7ccb529a2e1d1791cd6c68fb250383339e2"
        );
    }

    #[test]
    fn source_stamp_covers_submodules_and_order_matters() {
        // Independent vector: Cargo.toml=b"x", src/lib.rs=b"y", src/ops_time.rs=b"z".
        let stamp = source_stamp(
            b"x",
            &[
                ("src/lib.rs", b"y".as_slice()),
                ("src/ops_time.rs", b"z".as_slice()),
            ],
        );
        assert_eq!(
            stamp,
            "8c0c9cc11f7ee1bc9dbb6caeb13cc738f18ee0609f82b7a2c99809bc378d590c"
        );
        // The same bytes in walk order that is not sorted order hash differently:
        // determinism is the sorted `src/...` order both sides share.
        let swapped = source_stamp(
            b"x",
            &[
                ("src/ops_time.rs", b"z".as_slice()),
                ("src/lib.rs", b"y".as_slice()),
            ],
        );
        assert_ne!(swapped, stamp);
    }

    #[test]
    fn glue_violation_order_and_clean_case() {
        // URL present beats a missing patched phrase (order, §2.2 step 3).
        assert_eq!(
            glue_violation("new URL('console_logic_bg.wasm')"),
            Some(MSG_GLUE_URL)
        );
        assert_eq!(
            glue_violation("nothing relevant here"),
            Some(MSG_GLUE_BRANCH)
        );
        // The phrase inside a string (as in the live glue) is clean.
        assert_eq!(
            glue_violation("throw new Error('pass the wasm bytes to init()')"),
            None
        );
        // Both bad at once: the URL message wins.
        assert_eq!(
            glue_violation("new URL('console_logic_bg.wasm'"),
            Some(MSG_GLUE_URL)
        );
    }

    #[test]
    fn extract_base64_generated_shape_and_rejections() {
        // Canonical generated shape: `=`, newline, indent, quoted capture.
        assert_eq!(
            extract_base64("export const CONSOLE_LOGIC_WASM_BASE64 =\n  'AAECAw==';"),
            Some("AAECAw==")
        );
        // Missing constant.
        assert_eq!(extract_base64("export const OTHER = 'AAAA';"), None);
        // Unterminated quote.
        assert_eq!(extract_base64("CONSOLE_LOGIC_WASM_BASE64 = 'AAAA"), None);
        // Empty capture: the regex `+` refuses it.
        assert_eq!(extract_base64("CONSOLE_LOGIC_WASM_BASE64 = ''"), None);
        // `=` mid-run preserved verbatim (charset, not validation).
        assert_eq!(
            extract_base64("CONSOLE_LOGIC_WASM_BASE64 = 'AA==AA'"),
            Some("AA==AA")
        );
    }

    #[test]
    fn format_ok_and_format_fail_exact_bytes() {
        assert_eq!(
            format_ok("dd7df0c1c68df756200648431ccda7ccb529a2e1d1791cd6c68fb250383339e2", 4, 4),
            "console-logic: ok \u{2014} source dd7df0c1c68d\u{2026}, wasm 4 B, inlined 4 B gzip, glue patched\n"
        );
        assert_eq!(
            format_fail(MSG_STALE),
            "console-logic: the crate sources changed after the last build \
             (LOGIC_SOURCE.sha256 is stale)\n  fix: ./device/console-logic/build.sh \
             && git add device/console-logic device/console-page/web/src/wasm\n"
        );
    }

    #[test]
    fn base64_decode_path() {
        use base64::Engine as _;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode("AAECAw==")
            .unwrap();
        assert_eq!(decoded, vec![0, 1, 2, 3]);
        let flipped = base64::engine::general_purpose::STANDARD
            .decode("BAECAw==")
            .unwrap();
        assert_eq!(flipped.len(), 4);
        assert_ne!(flipped, decoded);
    }

    // ---- fixture-replay tests against a temp root (spec §3.2) ----

    struct TempRoot(PathBuf);

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const FIX_SUFFIX: &str =
        "\n  fix: ./device/console-logic/build.sh && git add device/console-logic device/console-page/web/src/wasm\n";

    fn pass_line() -> String {
        format!(
            "console-logic: ok \u{2014} source dd7df0c1c68d\u{2026}, wasm 4 B, inlined {} B gzip, glue patched\n",
            gzip_len(&[0, 1, 2, 3])
        )
    }

    fn write(root: &Path, rel: &str, bytes: &[u8]) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// A passing tree built from fixture bytes: Cargo.toml=b"x", lib.rs=b"y" (so the
    /// stamp is the §3.1 known answer), wasm=[0,1,2,3], ts=base64(gzip([0,1,2,3])), clean glue.
    fn passing_tree() -> TempRoot {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "summrise-xtask-cl-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        write(&root, REL_CARGO_TOML, b"x");
        write(&root, REL_LIB_RS, b"y");
        write(
            &root,
            REL_STAMP,
            format!(
                "{}\n",
                source_stamp(b"x", &[("src/lib.rs", b"y".as_slice())])
            )
            .as_bytes(),
        );
        write(
            &root,
            REL_GLUE,
            b"throw new Error('pass the wasm bytes to init()');\n",
        );
        write(&root, REL_WASM, &[0, 1, 2, 3]);
        write(
            &root,
            REL_TS,
            format!(
                "export const CONSOLE_LOGIC_WASM_BASE64 =\n  '{}';\n",
                gzip_base64(&[0, 1, 2, 3])
            )
            .as_bytes(),
        );
        TempRoot(root)
    }

    fn capture(root: &Path) -> (i32, String, String) {
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        let code = run(root, &[], &mut stdout, &mut stderr);
        (
            code,
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }

    fn fail_stderr(message: &str) -> String {
        format!("console-logic: {message}{FIX_SUFFIX}")
    }

    #[test]
    fn pass_tree_is_exactly_the_success_line() {
        let tree = passing_tree();
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 0);
        assert_eq!(stdout, pass_line());
        assert_eq!(stderr, "");
    }

    #[test]
    fn cl_m1_stale_stamp() {
        let tree = passing_tree();
        let lib = tree.0.join(REL_LIB_RS);
        let mut bytes = std::fs::read(&lib).unwrap();
        bytes.extend_from_slice(b"\n// mutation\n");
        std::fs::write(lib, bytes).unwrap();
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(stderr, fail_stderr(MSG_STALE));
    }

    #[test]
    fn submodule_edit_is_stale() {
        // The coverage this fix exists for: an edit confined to a submodule
        // (no lib.rs change) must fail the stamp, not pass silently.
        let tree = passing_tree();
        write(&tree.0, "device/console-logic/src/ops_time.rs", b"z");
        write(
            &tree.0,
            REL_STAMP,
            format!(
                "{}\n",
                source_stamp(
                    b"x",
                    &[
                        ("src/lib.rs", b"y".as_slice()),
                        ("src/ops_time.rs", b"z".as_slice()),
                    ],
                )
            )
            .as_bytes(),
        );
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 0);
        assert_eq!(
            stdout,
            format_ok(
                "8c0c9cc11f7ee1bc9dbb6caeb13cc738f18ee0609f82b7a2c99809bc378d590c",
                4,
                gzip_len(&[0, 1, 2, 3])
            )
        );
        assert_eq!(stderr, "");
        let bytes = b"z\n// mutation\n".to_vec();
        write(&tree.0, "device/console-logic/src/ops_time.rs", &bytes);
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(stderr, fail_stderr(MSG_STALE));
    }

    #[test]
    fn nested_and_unsorted_creation_still_pass_in_sorted_order() {
        // Files created/walked in any directory order hash in sorted
        // `src/...` order: `src/aaa.rs` < `src/lib.rs` < `src/nested/deep.rs`.
        let tree = passing_tree();
        write(&tree.0, "device/console-logic/src/nested/deep.rs", b"d");
        write(&tree.0, "device/console-logic/src/aaa.rs", b"a");
        let stamp = source_stamp(
            b"x",
            &[
                ("src/aaa.rs", b"a".as_slice()),
                ("src/lib.rs", b"y".as_slice()),
                ("src/nested/deep.rs", b"d".as_slice()),
            ],
        );
        write(&tree.0, REL_STAMP, format!("{stamp}\n").as_bytes());
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 0);
        assert_eq!(stdout, format_ok(&stamp, 4, gzip_len(&[0, 1, 2, 3])));
        assert_eq!(stderr, "");
    }

    #[test]
    fn cl_m2_glue_url() {
        let tree = passing_tree();
        let glue = tree.0.join(REL_GLUE);
        let mut bytes = b"new URL('console_logic_bg.wasm'".to_vec();
        bytes.extend_from_slice(&std::fs::read(&glue).unwrap());
        std::fs::write(glue, bytes).unwrap();
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(stderr, fail_stderr(MSG_GLUE_URL));
    }

    #[test]
    fn cl_m3_glue_branch_absent() {
        let tree = passing_tree();
        write(
            &tree.0,
            REL_GLUE,
            b"throw new Error('pass wasm bytes to init');\n",
        );
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(stderr, fail_stderr(MSG_GLUE_BRANCH));
    }

    #[test]
    fn cl_m4_base64_flip_same_length() {
        let tree = passing_tree();
        let flipped = gzip_base64(&[1, 0, 2, 3]);
        write(
            &tree.0,
            REL_TS,
            format!("export const CONSOLE_LOGIC_WASM_BASE64 =\n  '{flipped}';\n").as_bytes(),
        );
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(
            stderr,
            fail_stderr(&format!(
                "the inlined gzip ({} B) gunzips to 4 B, not the committed wasm (4 B)",
                gzip_len(&[1, 0, 2, 3])
            ))
        );
    }

    #[test]
    fn base64_that_is_not_gzip_is_its_own_verdict() {
        let tree = passing_tree();
        write(
            &tree.0,
            REL_TS,
            b"export const CONSOLE_LOGIC_WASM_BASE64 =\n  'AAECAw==';\n",
        );
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(stderr, fail_stderr(MSG_NOT_GZIP));
    }

    #[test]
    fn cl_m5_missing_wasm_is_d1_one_line_no_fix() {
        let tree = passing_tree();
        std::fs::remove_file(tree.0.join(REL_WASM)).unwrap();
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(stderr.matches('\n').count(), 1, "{stderr:?}");
        assert!(!stderr.contains("fix:"), "{stderr:?}");
        if cfg!(target_os = "linux") {
            assert_eq!(
                stderr,
                "console-logic: cannot read \
                 device/console-page/web/src/wasm/console_logic_bg.wasm: \
                 No such file or directory (os error 2)\n"
            );
        } else {
            assert!(
                stderr.starts_with(
                    "console-logic: cannot read \
                     device/console-page/web/src/wasm/console_logic_bg.wasm: "
                ),
                "{stderr:?}"
            );
        }
    }

    #[test]
    fn no_base64_constant() {
        let tree = passing_tree();
        write(&tree.0, REL_TS, b"export const OTHER = 'AAAA';\n");
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(stderr, fail_stderr(MSG_NO_BASE64));
    }

    #[test]
    fn precedence_stale_stamp_beats_glue_url() {
        let tree = passing_tree();
        write(&tree.0, REL_LIB_RS, b"y\n// mutation\n");
        write(
            &tree.0,
            REL_GLUE,
            b"new URL('console_logic_bg.wasm'\npass the wasm bytes to init()\n",
        );
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(stderr, fail_stderr(MSG_STALE));
    }

    #[test]
    fn precedence_read_order_first_missing_input_wins() {
        let tree = passing_tree();
        std::fs::remove_file(tree.0.join(REL_CARGO_TOML)).unwrap();
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert!(!stderr.contains("fix:"), "{stderr:?}");
        if cfg!(target_os = "linux") {
            assert_eq!(
                stderr,
                "console-logic: cannot read device/console-logic/Cargo.toml: \
                 No such file or directory (os error 2)\n"
            );
        } else {
            assert!(
                stderr.starts_with("console-logic: cannot read device/console-logic/Cargo.toml: "),
                "{stderr:?}"
            );
        }
    }

    #[test]
    fn d2_undecodable_capture() {
        let tree = passing_tree();
        write(
            &tree.0,
            REL_TS,
            b"export const CONSOLE_LOGIC_WASM_BASE64 =\n  'A';\n",
        );
        let (code, stdout, stderr) = capture(&tree.0);
        assert_eq!(code, 1);
        assert_eq!(stdout, "");
        assert_eq!(stderr, fail_stderr(MSG_UNDECODABLE));
    }
}
