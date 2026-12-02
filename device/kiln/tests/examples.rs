//! Validation for the optional `examples/plugins/kiln/` example (Task 7).
//!
//! The example is documentation, not production code, but it is shipped with the tree and operators
//! are told to install it. It must therefore parse as a manifest, request exactly one capability,
//! and contain no real credential material. These tests are the proof.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use summrise_kiln::{DeviceConfig, WorkConfig};

fn example_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples/plugins/kiln")
}

fn read(name: &str) -> String {
    fs::read_to_string(example_dir().join(name))
        .unwrap_or_else(|error| panic!("example file {name} must exist: {error}"))
}

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Throwaway example tree for the walk tests.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "kiln-examples-{label}-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn kiln_example_manifest_parses_with_one_capability() {
    let manifest: Value = serde_json::from_str(&read("plugin.json"))
        .expect("the example manifest must be valid JSON");

    assert_eq!(manifest["id"], "com.summrise.kiln");
    assert_eq!(manifest["namespace"], "kiln");
    let capabilities = manifest["capabilities"]
        .as_array()
        .expect("the example must declare capabilities");
    assert_eq!(capabilities.len(), 1);
    assert_eq!(capabilities[0], "ssh.exec");
}

#[test]
fn example_configs_parse_with_the_production_schemas() {
    let device: DeviceConfig = serde_json::from_str(&read("device-config.example.json"))
        .expect("the device config example must use the closed production schema");
    assert_eq!(device.profile, "work-build");
    let work: WorkConfig = serde_json::from_str(&read("work-config.example.json"))
        .expect("the work config example must use the closed production schema");
    assert_eq!(work.version, 1);
    assert_eq!(work.projects["firmware"].build_script, "scripts/build.sh");
}

#[test]
fn readme_grant_marks_preflight_read_only() {
    // The operator README's profile example is the one operators copy. Its grant must match the
    // closed tool contract: kiln.preflight is read-only, and only build.start / job.cancel are
    // destructive. Over-granting preflight would require a destructive consent token for a
    // read-only tool.
    const KILN: &str = "/home/zhengsaisi/.local/bin/kiln";
    let readme = read("README.md");
    let start = readme
        .find("{\n  \"version\": 1,\n  \"profiles\": [")
        .expect("the README must contain the profile JSON example");
    let rest = &readme[start..];
    let end = rest
        .find("\n```")
        .expect("the profile example must be inside a fenced code block");
    let profile: Value =
        serde_json::from_str(&rest[..end]).expect("the profile example must be valid JSON");

    let grant = &profile["profiles"][0]["grants"][0];
    let read_only = grant["read_only_prefixes"]
        .as_array()
        .expect("read_only_prefixes must be an array");
    let destructive = grant["destructive_prefixes"]
        .as_array()
        .expect("destructive_prefixes must be an array");

    let has = |prefixes: &[Value], words: &[&str]| {
        prefixes.iter().any(|prefix| {
            let parts = prefix.as_array().map(Vec::as_slice).unwrap_or_default();
            parts.len() == words.len()
                && parts
                    .iter()
                    .zip(words)
                    .all(|(part, word)| part.as_str() == Some(*word))
        })
    };

    assert!(
        has(read_only, &[KILN, "--json", "preflight"]),
        "kiln.preflight must be granted as read-only"
    );
    assert_eq!(destructive.len(), 2, "only two tools are destructive");
    assert!(has(destructive, &[KILN, "--json", "build", "start"]));
    assert!(has(destructive, &[KILN, "--json", "job", "cancel"]));
}

#[test]
fn examples_are_secret_free() {
    // The shipped example tree is enumerated, not a hand-maintained name list: a new example file
    // is covered the moment it lands, under any name and any depth. The scan has three layers,
    // because each catches what the others cannot:
    //
    // 1. raw-text needles for PEM private-key headers and pinned host-key fingerprints, on every
    //    file;
    // 2. every `*.json` file parsed and checked for credential-shaped fields bound to concrete
    //    values (`check_no_credentials`);
    // 3. every fenced ```json block inside `*.md` parsed and checked the same way, because the
    //    operator README holds the profile JSON operators copy most often (M-25).
    //
    // Residual limits: this is a heuristic guard, not a secret scanner. It does not detect a
    // credential that appears only in prose, in a non-JSON fenced block, under a value/key shape
    // that `check_no_credentials` does not name, inside a binary file, or split across lines. It
    // cannot prove that a placeholder-shaped value is fake. It catches shipped credential
    // material of the shapes the design forbids; it is not proof of absence of secrets.
    let dir = example_dir();
    assert!(dir.is_dir(), "the example directory must exist");
    let files = example_files(&dir);
    assert!(
        files
            .iter()
            .any(|path| path.file_name().and_then(|name| name.to_str()) == Some("plugin.json")),
        "the walk must cover the shipped manifest: {files:?}"
    );
    if let Err(violation) = scan_example_tree(&dir) {
        panic!("{violation}");
    }
}

#[test]
fn the_secret_scan_catches_unnamed_files_anywhere_in_the_tree() {
    // A walk that enumerates the tree must catch credential material added under a name no list
    // has ever heard of. The old hand-maintained `names` list would have passed this tree.
    let temp = TempDir::new("walk-extra");
    fs::create_dir_all(temp.0.join("nested")).unwrap();
    fs::write(
        temp.0.join("nested/operator-notes.txt"),
        "pinned material follows\n-----BEGIN RSA PRIVATE KEY-----\nabc\n",
    )
    .unwrap();
    let error = scan_example_tree(&temp.0)
        .expect_err("an unnamed file with a PEM block must be caught by the walk");
    assert!(error.contains("BEGIN RSA PRIVATE KEY"), "{error}");
    assert!(error.contains("operator-notes.txt"), "{error}");
}

#[test]
fn the_secret_scan_parses_fenced_json_in_markdown() {
    // M-25: the README's fenced JSON is the profile operators copy. It must be parsed as JSON and
    // checked for credential fields, not merely skimmed as raw text.
    let temp = TempDir::new("markdown-fence");
    fs::write(
        temp.0.join("README.md"),
        "# Example\n\n```json\n{\n  \"password\": \"hunter2\"\n}\n```\n",
    )
    .unwrap();
    let error = scan_example_tree(&temp.0)
        .expect_err("a credential inside a fenced ```json block must be caught");
    assert!(error.contains("password"), "{error}");
    assert!(error.contains("README.md"), "{error}");
}

/// Scans every file under `dir`, returning the first violation found.
fn scan_example_tree(dir: &Path) -> Result<(), String> {
    let files = example_files(dir);
    if files.is_empty() {
        return Err(format!(
            "{}: the example directory contains no files",
            dir.display()
        ));
    }
    for path in &files {
        let label = path.strip_prefix(dir).unwrap_or(path).display().to_string();
        let text = fs::read_to_string(path).map_err(|error| {
            format!("{label}: an example file must be readable UTF-8 text: {error}")
        })?;
        for needle in SECRET_NEEDLES {
            if text.contains(needle) {
                return Err(format!(
                    "{label}: the example must not contain credential material ({needle:?})"
                ));
            }
        }
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match extension.as_str() {
            "json" => {
                let value: Value = serde_json::from_str(&text).map_err(|error| {
                    format!("{label}: an example JSON file must parse: {error}")
                })?;
                check_no_credentials(&value, &label)?;
            }
            "md" => {
                for (line, block) in fenced_json_blocks(&text, &label)? {
                    let value: Value = serde_json::from_str(&block).map_err(|error| {
                        format!("{label}:{line}: a fenced ```json block must parse: {error}")
                    })?;
                    check_no_credentials(&value, &format!("{label}:{line}"))?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Every regular file under `dir`, recursively, sorted for deterministic diagnostics.
///
/// Symlinks and special files are refused rather than followed: an example tree that ships them is
/// itself a review problem, and following a symlink would scan outside the tree.
fn example_files(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
        let entries = fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("{} must be readable: {error}", dir.display()));
        for entry in entries {
            let entry = entry
                .unwrap_or_else(|error| panic!("{}: unreadable entry: {error}", dir.display()));
            let path = entry.path();
            let file_type = entry.file_type().unwrap_or_else(|error| {
                panic!("{}: unreadable file type: {error}", path.display())
            });
            assert!(
                !file_type.is_symlink(),
                "the example tree must not contain symlinks: {}",
                path.display()
            );
            if file_type.is_dir() {
                walk(&path, files);
            } else if file_type.is_file() {
                files.push(path);
            } else {
                panic!(
                    "the example tree must not contain special files: {}",
                    path.display()
                );
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, &mut files);
    files.sort();
    files
}

/// Extracts every fenced ```json block from Markdown, with its opening-fence line number.
fn fenced_json_blocks(markdown: &str, label: &str) -> Result<Vec<(usize, String)>, String> {
    let mut blocks = Vec::new();
    let mut lines = markdown.lines().enumerate();
    while let Some((index, line)) = lines.next() {
        if line.trim().eq_ignore_ascii_case("```json") {
            let start = index + 1;
            let mut body = String::new();
            let mut terminated = false;
            for (_, inner) in lines.by_ref() {
                if inner.trim() == "```" {
                    terminated = true;
                    break;
                }
                body.push_str(inner);
                body.push('\n');
            }
            if !terminated {
                return Err(format!(
                    "{label}: unterminated ```json fence starting at line {start}"
                ));
            }
            blocks.push((start, body));
        }
    }
    Ok(blocks)
}

/// Raw-text markers that are never acceptable in a shipped example.
const SECRET_NEEDLES: [&str; 4] = [
    "BEGIN OPENSSH PRIVATE KEY",
    "BEGIN RSA PRIVATE KEY",
    "BEGIN PRIVATE KEY",
    "SHA256:",
];

fn check_no_credentials(value: &Value, where_: &str) -> Result<(), String> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let lower = key.to_ascii_lowercase();
                if lower.contains("password")
                    || lower.contains("passwd")
                    || lower == "token"
                    || lower.ends_with("_token")
                    || lower.contains("private_key")
                    || lower == "key_path"
                    || lower == "host_key"
                {
                    let text = child.as_str().unwrap_or("");
                    if !(text.is_empty()
                        || text.starts_with('<')
                        || text.to_ascii_lowercase().contains("example")
                        || text.to_ascii_lowercase().contains("placeholder"))
                    {
                        return Err(format!(
                            "{where_}: field {key:?} must be absent or a placeholder, not a value"
                        ));
                    }
                }
                check_no_credentials(child, where_)?;
            }
        }
        Value::Array(items) => {
            for child in items {
                check_no_credentials(child, where_)?;
            }
        }
        Value::String(text) if text.starts_with("-----BEGIN") => {
            return Err(format!(
                "{where_}: a PEM block is never allowed in an example"
            ));
        }
        _ => {}
    }
    Ok(())
}
