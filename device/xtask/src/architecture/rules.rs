//! The layering table: the RULES matrix, its raw and compiled shapes, and the
//! compile step that validates the table.

use super::KINDS;

pub(crate) struct PermissionSpec {
    pub(crate) name: &'static str,
    pub(crate) kinds: Option<&'static [&'static str]>,
}

const fn perm(name: &'static str) -> PermissionSpec {
    PermissionSpec { name, kinds: None }
}

const fn perm_kinds(name: &'static str, kinds: &'static [&'static str]) -> PermissionSpec {
    PermissionSpec {
        name,
        kinds: Some(kinds),
    }
}

/// RULES, row for row as in the source (`scripts/check-architecture.mjs`), including the
/// `summrise-xtask` row that anticipated this port ("the row moves with it") and the
/// `summrise-control` row the C5b M3b crate added.
pub(crate) const RULES: &[(&str, &[PermissionSpec])] = &[
    ("summrise-core", &[]),
    ("summrise-protocol", &[perm("summrise-core")]),
    ("summrise-record", &[]),
    (
        "summrise-bus",
        &[perm("summrise-core"), perm("summrise-record")],
    ),
    (
        "summrise-plugin-host",
        &[
            perm("summrise-core"),
            perm("summrise-bus"),
            perm("summrise-winsec"),
        ],
    ),
    ("summrise-plugin-sdk", &[]),
    ("summrise-kiln", &[perm("summrise-plugin-sdk")]),
    ("summrise-winsec", &[]),
    ("summrise-winsys", &[]),
    ("summrise-ui", &[]),
    // The checks binary: a host tool over the whole tree. It names no
    // workspace crate, and nothing may name it — it is run, never linked
    // (Slice 4 ports this table into the binary itself; the row moves with it).
    ("summrise-xtask", &[]),
    ("portable-pty", &[]),
    ("summrise-mesh", &[perm("summrise-core")]),
    (
        "summrise-release",
        &[
            perm("summrise-core"),
            perm_kinds("summrise-launch", &["dev"]),
        ],
    ),
    (
        "summrise-launch",
        &[perm("summrise-core"), perm("summrise-winsec")],
    ),
    (
        "summrise-device",
        &[
            perm("summrise-bus"),
            perm("summrise-console-page"),
            perm("summrise-control"),
            perm("summrise-core"),
            perm("summrise-mesh"),
            perm("summrise-plugin-host"),
            perm("summrise-protocol"),
            perm("summrise-release"),
            perm("summrise-ui"),
            perm("summrise-winsec"),
            perm("summrise-winsys"),
            perm("portable-pty"),
            perm_kinds("summrise-launch", &["dev"]),
        ],
    ),
    // The control role: the hosted control stores, subkey-only minting and the in-process
    // router the hub entry mounts. A library over the core, protocol and mesh crates; it names
    // neither the device app nor the console.
    (
        "summrise-control",
        &[
            perm("summrise-core"),
            perm("summrise-mesh"),
            perm("summrise-protocol"),
        ],
    ),
    (
        "summrise-console",
        &[
            perm("summrise-bus"),
            perm("summrise-console-page"),
            perm("summrise-control"),
            perm("summrise-core"),
            perm("summrise-mesh"),
            perm("summrise-protocol"),
            perm("summrise-record"),
            perm("summrise-ui"),
            perm("summrise-winsec"),
            perm("summrise-winsys"),
        ],
    ),
    (
        "summrise-console-page",
        &[perm_kinds("summrise-ui", &["dev"])],
    ),
    // The Electron tree's wasm policies: leaf crates over the browser APIs, and the shell
    // policy deliberately does not link the url policy.
    ("summrise-shell-policy", &[]),
    ("summrise-url-policy", &[]),
    // The Electron-owned native helper: the OS boundary only (capture, parent pin, lease).
    ("summrise-helper", &[perm("summrise-winsys")]),
];

pub(crate) struct RawPermission {
    pub(crate) name: Option<String>,
    pub(crate) kinds: Option<Vec<String>>,
}

pub(crate) struct RawTableRow {
    pub(crate) crate_name: String,
    pub(crate) may_use: Option<Vec<RawPermission>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompiledPermission {
    pub(crate) name: String,
    pub(crate) kinds: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompiledRule {
    pub(crate) crate_name: String,
    pub(crate) allow: Vec<CompiledPermission>,
}

pub(crate) fn rules_table() -> Vec<RawTableRow> {
    RULES
        .iter()
        .map(|(crate_name, permissions)| RawTableRow {
            crate_name: (*crate_name).to_owned(),
            may_use: Some(
                permissions
                    .iter()
                    .map(|permission| RawPermission {
                        name: Some(permission.name.to_owned()),
                        kinds: permission
                            .kinds
                            .map(|kinds| kinds.iter().map(|kind| (*kind).to_owned()).collect()),
                    })
                    .collect(),
            ),
        })
        .collect()
}

/// The `compileRules` equivalent: a malformed table is a checker error
/// (exit 2), never a verdict. Error strings mirror the source exactly.
pub(crate) fn compile_rules(table: &[RawTableRow]) -> Result<Vec<CompiledRule>, String> {
    let mut rules: Vec<CompiledRule> = Vec::with_capacity(table.len());
    for row in table {
        let Some(may_use) = &row.may_use else {
            return Err(format!(
                "RULES[{}] needs a mayUse array",
                serde_json::to_string(&row.crate_name).unwrap_or_else(|_| "\"\"".to_owned())
            ));
        };
        let mut allow: Vec<CompiledPermission> = Vec::with_capacity(may_use.len());
        for permission in may_use {
            let Some(name) = permission.name.as_ref().filter(|name| !name.is_empty()) else {
                return Err(format!(
                    "RULES[{}] has a permission with no name",
                    row.crate_name
                ));
            };
            if allow.iter().any(|existing| &existing.name == name) {
                return Err(format!("RULES[{}] lists {name} twice", row.crate_name));
            }
            let kinds = match &permission.kinds {
                Some(kinds) => {
                    if kinds.is_empty() {
                        return Err(format!(
                            "RULES[{} -> {name}] needs a non-empty kinds array",
                            row.crate_name
                        ));
                    }
                    let mut deduped: Vec<String> = Vec::with_capacity(kinds.len());
                    for kind in kinds {
                        if !deduped.contains(kind) {
                            deduped.push(kind.clone());
                        }
                    }
                    for kind in &deduped {
                        if !KINDS.contains(&kind.as_str()) {
                            return Err(format!(
                                "RULES[{} -> {name}] has unknown kind {}",
                                row.crate_name,
                                serde_json::to_string(kind).unwrap_or_else(|_| "\"\"".to_owned())
                            ));
                        }
                    }
                    Some(deduped)
                }
                None => None,
            };
            allow.push(CompiledPermission {
                name: name.clone(),
                kinds,
            });
        }
        rules.push(CompiledRule {
            crate_name: row.crate_name.clone(),
            allow,
        });
    }
    Ok(rules)
}

pub(crate) fn find_rule<'a>(
    rules: &'a [CompiledRule],
    crate_name: &str,
) -> Option<&'a CompiledRule> {
    rules.iter().find(|rule| rule.crate_name == crate_name)
}
