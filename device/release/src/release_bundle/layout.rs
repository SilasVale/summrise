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

pub(super) fn layout(version: &str, channel: &str) -> Layout {
    let artifacts: Vec<(&'static str, String)> = ROLES
        .iter()
        .map(|role| {
            let name = if *role == "setup" {
                format!("SummriseSetup-{version}-{channel}.exe")
            } else {
                format!("summrise-{role}-{version}-{channel}.exe")
            };
            (*role, name)
        })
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
