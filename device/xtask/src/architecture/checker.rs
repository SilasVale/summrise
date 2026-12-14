//! The checker: the violation set, the layering check over the graph and its
//! sorted, human-readable report.

use std::collections::HashSet;
use std::io::Write;

use super::{find_rule, CompiledPermission, CompiledRule, Edge, Graph};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Violation {
    NoRule {
        crate_name: String,
    },
    StaleRule {
        crate_name: String,
    },
    StalePermission {
        crate_name: String,
        allowed: String,
        kinds: Option<Vec<String>>,
    },
    Kind {
        edge: Edge,
        allowed_kinds: Vec<String>,
    },
    Edge {
        edge: Edge,
        allowed: Vec<CompiledPermission>,
    },
}

impl Violation {
    fn rank(&self) -> u8 {
        match self {
            Violation::NoRule { .. } => 0,
            Violation::StaleRule { .. } => 1,
            Violation::StalePermission { .. } => 2,
            Violation::Kind { .. } => 3,
            Violation::Edge { .. } => 4,
        }
    }

    fn crate_or_from(&self) -> &str {
        match self {
            Violation::NoRule { crate_name } | Violation::StaleRule { crate_name } => crate_name,
            Violation::StalePermission { crate_name, .. } => crate_name,
            Violation::Kind { edge, .. } | Violation::Edge { edge, .. } => &edge.from,
        }
    }

    fn allowed_or_to(&self) -> &str {
        match self {
            Violation::StalePermission { allowed, .. } => allowed,
            Violation::Kind { edge, .. } | Violation::Edge { edge, .. } => &edge.to,
            Violation::NoRule { .. } | Violation::StaleRule { .. } => "",
        }
    }
}

pub(crate) fn check_graph(graph: &Graph, rules: &[CompiledRule]) -> Vec<Violation> {
    let mut violations: Vec<Violation> = Vec::new();

    let mut sorted_packages: Vec<&String> = graph.packages.iter().collect();
    sorted_packages.sort();
    for crate_name in sorted_packages {
        if find_rule(rules, crate_name).is_none() {
            violations.push(Violation::NoRule {
                crate_name: (*crate_name).clone(),
            });
        }
    }
    for rule in rules {
        if !graph.packages.iter().any(|name| name == &rule.crate_name) {
            violations.push(Violation::StaleRule {
                crate_name: rule.crate_name.clone(),
            });
            continue;
        }
        for permission in &rule.allow {
            if !graph.packages.iter().any(|name| name == &permission.name) {
                violations.push(Violation::StalePermission {
                    crate_name: rule.crate_name.clone(),
                    allowed: permission.name.clone(),
                    kinds: permission.kinds.clone(),
                });
            }
        }
    }

    let mut seen: HashSet<(String, String, String, String)> = HashSet::new();
    for edge in &graph.edges {
        let Some(rule) = find_rule(rules, &edge.from) else {
            // A crate with no rule is already one violation; its edges would
            // only repeat that.
            continue;
        };
        let key = (
            edge.from.clone(),
            edge.to.clone(),
            edge.kind.clone(),
            edge.target.clone().unwrap_or_default(),
        );
        if !seen.insert(key) {
            continue;
        }
        let permission = rule
            .allow
            .iter()
            .find(|candidate| candidate.name == edge.to);
        match permission {
            None => violations.push(Violation::Edge {
                edge: edge.clone(),
                allowed: rule.allow.clone(),
            }),
            Some(permission) => {
                if let Some(kinds) = &permission.kinds {
                    if !kinds.contains(&edge.kind) {
                        violations.push(Violation::Kind {
                            edge: edge.clone(),
                            allowed_kinds: kinds.clone(),
                        });
                    }
                }
            }
        }
    }

    violations.sort_by(|left, right| {
        left.rank()
            .cmp(&right.rank())
            .then_with(|| left.crate_or_from().cmp(right.crate_or_from()))
            .then_with(|| left.allowed_or_to().cmp(right.allowed_or_to()))
    });
    violations
}

fn table_name(kind: &str) -> &str {
    match kind {
        "normal" => "dependencies",
        "dev" => "dev-dependencies",
        "build" => "build-dependencies",
        _ => "undefined",
    }
}

fn kind_text(kinds: &[String]) -> String {
    let mut sorted: Vec<&String> = kinds.iter().collect();
    sorted.sort();
    sorted
        .iter()
        .map(|kind| format!("[{}]", table_name(kind)))
        .collect::<Vec<String>>()
        .join(" or ")
}

fn allowed_text(entries: &[CompiledPermission]) -> String {
    if entries.is_empty() {
        return "no workspace crate".to_owned();
    }
    entries
        .iter()
        .map(|entry| match &entry.kinds {
            Some(kinds) => format!("`{}` ({} only)", entry.name, kind_text(kinds)),
            None => format!("`{}`", entry.name),
        })
        .collect::<Vec<String>>()
        .join(", ")
}

pub(crate) fn describe(violation: &Violation) -> Vec<String> {
    match violation {
        Violation::NoRule { crate_name } => vec![
            format!("  {crate_name} has no rule in the layering table"),
            "      fix: add an entry to RULES at the top of scripts/check-architecture.mjs; a new crate"
                .to_owned(),
            "           is placed in a layer, never exempted from one.".to_owned(),
        ],
        Violation::StaleRule { crate_name } => vec![
            format!(
                "  RULES names {crate_name}, but the workspace has no package with that name"
            ),
            "      fix: delete the entry, or restore the crate.".to_owned(),
        ],
        Violation::StalePermission {
            crate_name, allowed, ..
        } => vec![
            format!(
                "  {crate_name} allows {allowed}, but the workspace has no package with that name"
            ),
            "      fix: correct the name in RULES, or delete the permission.".to_owned(),
        ],
        Violation::Kind {
            edge,
            allowed_kinds,
        } => vec![
            edge_header(edge),
            format!(
                "      {} may depend on {} only as {}.",
                edge.from,
                edge.to,
                kind_text(allowed_kinds)
            ),
            "      fix: move the dependency to the matching Cargo.toml table, or widen the rule."
                .to_owned(),
        ],
        Violation::Edge { edge, allowed } => vec![
            edge_header(edge),
            format!("      {} may not depend on {}.", edge.from, edge.to),
            format!("      allowed for {}: {}", edge.from, allowed_text(allowed)),
            "      fix: remove the dependency, or add the edge to RULES with the architecture change that allows it."
                .to_owned(),
        ],
    }
}

fn edge_header(edge: &Edge) -> String {
    let where_part = match edge
        .manifest_path
        .as_deref()
        .filter(|path| !path.is_empty())
    {
        Some(path) => format!("; {path}"),
        None => String::new(),
    };
    let target_part = match edge.target.as_deref().filter(|target| !target.is_empty()) {
        Some(target) => format!(", target {target}"),
        None => String::new(),
    };
    format!(
        "  {} -> {}  ([{table}]{target_part}{where_part})",
        edge.from,
        edge.to,
        table = table_name(&edge.kind)
    )
}

pub(crate) fn print_violations(violations: &[Violation], stderr: &mut dyn Write) {
    let _ = writeln!(
        stderr,
        "architecture: {} violation{} in the workspace dependency graph",
        violations.len(),
        if violations.len() == 1 { "" } else { "s" }
    );
    let _ = writeln!(stderr);
    for violation in violations {
        for line in describe(violation) {
            let _ = writeln!(stderr, "{line}");
        }
        let _ = writeln!(stderr);
    }
    let _ = writeln!(
        stderr,
        "architecture: FAILED \u{2014} dependencies do not point one way"
    );
}
