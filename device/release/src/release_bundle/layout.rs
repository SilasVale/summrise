//! The bundle layout: `release_bundle/layout.rs`.
//!
//! Split from `release_bundle.rs`: the bodies are unchanged and the parent imports
//! the layout and path-text helpers the signing, metadata, verify and stage code reads.

use super::*;

pub(super) struct Layout {
    pub(super) artifacts: Vec<(&'static str, String)>,
    pub(super) doc: String,
    pub(super) files: BTreeSet<String>,
}

/// Windows artifact sidecars use the launcher key; Linux artifacts use the release key.
pub(super) fn role_is_linux(role: &str) -> bool {
    matches!(role, "hub" | "broker" | "relay")
}

fn artifact_name(role: &str, version: &str, channel: &str) -> String {
    match role {
        "desktop" => format!("SummriseDesktop-{version}-{channel}.zip"),
        "setup" => format!("SummriseSetup-{version}-{channel}.exe"),
        "hub" | "broker" | "relay" => {
            format!("summrise-{role}-{version}-{channel}-linux-x86_64")
        }
        _ => format!("summrise-{role}-{version}-{channel}.exe"),
    }
}

pub(super) fn layout(version: &str, channel: &str) -> Layout {
    let artifacts: Vec<(&'static str, String)> = ROLES
        .iter()
        .map(|role| (*role, artifact_name(role, version, channel)))
        .collect();
    let doc = format!("release-{version}-{channel}.json");
    let mut files = BTreeSet::new();
    for (_, name) in &artifacts {
        files.insert(name.clone());
        files.insert(sidecar_name(name));
    }
    files.insert(doc.clone());
    files.insert(sidecar_name(&doc));
    Layout {
        artifacts,
        doc,
        files,
    }
}

pub(super) fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
