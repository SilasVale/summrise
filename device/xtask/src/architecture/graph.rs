//! The dependency graph: the Edge/Graph shape and the `cargo metadata` reduction,
//! with Node-compatible lexical path display.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Edge {
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) kind: String,
    pub(crate) target: Option<String>,
    pub(crate) manifest_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Graph {
    pub(crate) packages: Vec<String>,
    pub(crate) edges: Vec<Edge>,
}

pub(crate) fn graph_from_metadata(metadata: &Value, root: &Path) -> Result<Graph, String> {
    let Some(packages) = metadata.get("packages").and_then(Value::as_array) else {
        return Err(
            "the metadata has no packages[] array (is this cargo metadata --format-version 1?)"
                .to_owned(),
        );
    };
    let mut by_id: Vec<(&str, &Value)> = Vec::with_capacity(packages.len());
    for pkg in packages {
        let (Some(id), Some(_name)) = (
            pkg.get("id").and_then(Value::as_str),
            pkg.get("name").and_then(Value::as_str),
        ) else {
            return Err("packages[] has an entry without a string id and name".to_owned());
        };
        if by_id.iter().any(|(existing, _)| *existing == id) {
            return Err(format!("packages[] names {id} twice"));
        }
        by_id.push((id, pkg));
    }
    let member_ids: Vec<String> = match metadata.get("workspace_members").and_then(Value::as_array)
    {
        Some(members) if !members.is_empty() => members
            .iter()
            .map(|member| match member.as_str() {
                Some(id) => id.to_owned(),
                None => member.to_string(),
            })
            .collect(),
        _ => by_id.iter().map(|(id, _)| (*id).to_owned()).collect(),
    };
    let missing: Vec<&String> = member_ids
        .iter()
        .filter(|id| !by_id.iter().any(|(existing, _)| existing == *id))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "workspace_members names {} package(s) absent from packages[]: {}",
            missing.len(),
            missing[0]
        ));
    }
    let members: Vec<&Value> = member_ids
        .iter()
        .map(|id| by_id.iter().find(|(existing, _)| existing == id).unwrap().1)
        .collect();
    let mut package_names: Vec<String> = Vec::new();
    for member in &members {
        let name = member["name"].as_str().unwrap().to_owned();
        if !package_names.contains(&name) {
            package_names.push(name);
        }
    }
    let mut edges: Vec<Edge> = Vec::new();
    for member in &members {
        let from = member["name"].as_str().unwrap().to_owned();
        let dependencies: &[Value] = member
            .get("dependencies")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for dep in dependencies {
            let Some(dep_name) = dep.get("name").and_then(Value::as_str) else {
                continue;
            };
            if !package_names.iter().any(|name| name == dep_name) {
                continue;
            }
            // A registry dependency that happens to share a workspace crate's
            // name is not that crate.
            if dep.get("source").is_some_and(|source| !source.is_null()) {
                continue;
            }
            edges.push(Edge {
                from: from.clone(),
                to: dep_name.to_owned(),
                kind: dep_kind(dep.get("kind")),
                target: dep_target(dep.get("target")),
                manifest_path: display_path(member.get("manifest_path"), root),
            });
        }
    }
    Ok(Graph {
        packages: package_names,
        edges,
    })
}

fn dep_kind(kind: Option<&Value>) -> String {
    match kind {
        None | Some(Value::Null) => "normal".to_owned(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

fn dep_target(target: Option<&Value>) -> Option<String> {
    match target {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => Some(other.to_string()),
    }
}

pub(crate) fn display_path(path: Option<&Value>, root: &Path) -> Option<String> {
    let path = path.and_then(Value::as_str)?;
    if path.is_empty() {
        return None;
    }
    let rel = lexical_relative(root, Path::new(path));
    if !rel.is_empty() && !rel.starts_with("..") && !Path::new(&rel).is_absolute() {
        Some(rel)
    } else {
        Some(path.to_owned())
    }
}

/// Node `path.relative` over lexical paths: both sides are made absolute
/// (relative inputs resolve against the working directory, as Node does)
/// and `.`/`..` segments are folded lexically.
fn lexical_relative(from: &Path, to: &Path) -> String {
    let from_parts = absolute_parts(from);
    let to_parts = absolute_parts(to);
    let mut common = 0;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_parts.len() {
        parts.push("..".to_owned());
    }
    parts.extend(to_parts[common..].iter().cloned());
    parts.join("/")
}

fn absolute_parts(path: &Path) -> Vec<String> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let mut parts: Vec<String> = Vec::new();
    for component in absolute.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            Component::Prefix(prefix) => {
                parts.push(prefix.as_os_str().to_string_lossy().into_owned())
            }
        }
    }
    parts
}
