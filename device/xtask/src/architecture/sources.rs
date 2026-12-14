//! Graph sources: obtaining the dependency graph from a `cargo metadata`
//! run or from a metadata file.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use super::{graph_from_metadata, Graph, MANIFEST};

fn cargo_candidates() -> Vec<String> {
    if let Some(cargo) = std::env::var_os("CARGO").filter(|value| !value.is_empty()) {
        return vec![cargo.to_string_lossy().into_owned()];
    }
    let exe = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    let cargo_home = std::env::var_os("CARGO_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from));
    let fallback = cargo_home.map(|home| home.join("bin").join(exe));
    match fallback {
        Some(fallback) if fallback.to_string_lossy() != exe => {
            vec![exe.to_owned(), fallback.to_string_lossy().into_owned()]
        }
        _ => vec![exe.to_owned()],
    }
}

fn signal_name(status: &std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    "signal unknown".to_owned()
}

pub(crate) fn graph_from_cargo(root: &Path) -> Result<Graph, String> {
    let args = [
        "metadata",
        "--manifest-path",
        MANIFEST,
        "--no-deps",
        "--format-version",
        "1",
    ];
    let mut tried: Vec<String> = Vec::new();
    for candidate in cargo_candidates() {
        tried.push(candidate.clone());
        let output = Command::new(&candidate)
            .args(args)
            .current_dir(root)
            .output();
        let output = match output {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(format!("cargo ({candidate}) could not be started: {error}"));
            }
        };
        if !output.status.success() {
            let stderr_text = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            let how = match output.status.code() {
                Some(code) => format!("exit {code}"),
                None => signal_name(&output.status),
            };
            return Err(if stderr_text.is_empty() {
                format!("cargo metadata failed ({how})")
            } else {
                format!("cargo metadata failed ({how}):\n{stderr_text}")
            });
        }
        // Node decodes spawnSync utf8 lossily; mirror that before parsing.
        let text = String::from_utf8_lossy(&output.stdout);
        let metadata: Value = serde_json::from_str(&text)
            .map_err(|error| format!("cargo metadata printed invalid JSON: {error}"))?;
        return graph_from_metadata(&metadata, root);
    }
    Err(format!(
        "cargo was not found (tried {}); put it on PATH or set CARGO",
        tried.join(", ")
    ))
}

pub(crate) fn graph_from_file(path: &str, root: &Path) -> Result<Graph, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    // Node reads utf8 lossily; mirror that so invalid bytes surface as a
    // JSON error, not a read error.
    let text = String::from_utf8_lossy(&bytes);
    let metadata: Value =
        serde_json::from_str(&text).map_err(|error| format!("{path} is not JSON: {error}"))?;
    graph_from_metadata(&metadata, root)
}
