//! Port of `scripts/check-architecture.mjs` (Checks Slice 4): the workspace
//! dependency-layering gate. `cargo metadata --no-deps` (or a `--metadata`
//! file) is reduced to a package/edge graph and checked against the RULES
//! layering table, which moved into this binary with the port exactly as the
//! source table's own `summrise-xtask` row anticipated (`:78-81`).
//!
//! Parity is byte-exact (streams and exit codes) except deviation register
//! D-A1..D-A4. Adjudication candidates C-A1..C-A4 (Checks Slice 4 pack §6)
//! are recorded here for the Lead; none was silently decided:
//!
//! - C-A1 (adopted for the port phase): `fix:` lines still name
//!   `scripts/check-architecture.mjs`, byte-identical to the source. The
//!   cutover commit repoints them at this module (Slice 4 pack §7).
//! - C-A2 (adopted): the table keeps a runtime `compileRules` equivalent
//!   with unit tests for the bad-table branches, even though the const
//!   table cannot be malformed — same shape as the source, no deviation.
//! - C-A3 (adopted, = D-A2): OS error tails use the Rust one-line form
//!   `cannot read {path}: {error}` (Slice 1 D1 precedent); Node's libuv
//!   sentences necessarily differ.
//! - C-A4 (adopted, = D-A4): violation sorting uses byte order. Verified:
//!   for every pair of the 21 RULES names, byte order and JS `localeCompare`
//!   agree in sign (checked against node over the full name set). Names
//!   outside the set could theoretically diverge (hyphen weighting) and are
//!   an accepted risk registered below.
//!
//! Deviations:
//!
//! - D-A1: the source's 64 MiB `spawnSync` maxBuffer is not replicated; the
//!   cargo output is read in full. Unreachable for `metadata --no-deps` of
//!   this workspace (sub-megabyte); recorded rather than approximated.
//! - D-A2: `cannot read` / cargo-start error tails carry the Rust
//!   `io::Error` display where Node embeds its libuv message (C-A3).
//! - D-A3: JSON parse error tails carry serde_json's message where Node
//!   embeds V8 `JSON.parse`'s (`is not JSON: …`,
//!   `cargo metadata printed invalid JSON: …`). Surfaces and exit codes are
//!   identical; the parenthesised detail necessarily differs between parsers.
//! - D-A4: `localeCompare` is byte order (see C-A4). Equal on the 19-name
//!   RULES set, pairwise verified; exotic names outside the set are the
//!   accepted residual risk. Also: a cargo process killed by a signal is
//!   reported as `signal {number}` where Node reports `signal {name}`.
//!   Both are unreachable on the parity surface (green graphs, mutation
//!   fixtures) and recorded here.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const USAGE: &str =
    "usage: node scripts/check-architecture.mjs [--metadata <cargo-metadata.json>] [--self-test]";
const MANIFEST: &str = "device/Cargo.toml";
const KINDS: [&str; 3] = ["normal", "dev", "build"];

pub fn run(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let code = run_inner(root, args, stdout, stderr);
    // Flush before returning: `main` ends with `process::exit` (spec §1.2, T13).
    let _ = stdout.flush();
    let _ = stderr.flush();
    code
}

fn run_inner(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let fail2 = |message: &str, stderr: &mut dyn Write| -> i32 {
        let _ = writeln!(stderr, "architecture: {message}");
        2
    };
    // The includes-scan quirk (pack §3.5): help anywhere — even as the would-be
    // --metadata value — wins over parsing, exactly like the source.
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        let _ = writeln!(stdout, "{USAGE}");
        return 0;
    }
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(message) => return fail2(&message, stderr),
    };
    let rules = match compile_rules(&rules_table()) {
        Ok(rules) => rules,
        Err(message) => return fail2(&message, stderr),
    };
    if parsed.self_test {
        return run_self_test(&rules, stdout, stderr);
    }
    let metadata_path = parsed.metadata.as_deref().filter(|path| !path.is_empty());
    let graph = match metadata_path {
        Some(path) => graph_from_file(path, root),
        None => graph_from_cargo(root),
    };
    let graph = match graph {
        Ok(graph) => graph,
        Err(message) => return fail2(&message, stderr),
    };
    let violations = check_graph(&graph, &rules);
    if !violations.is_empty() {
        print_violations(&violations, stderr);
        return 1;
    }
    let mut pairs: HashSet<(&str, &str)> = HashSet::new();
    for edge in &graph.edges {
        pairs.insert((&edge.from, &edge.to));
    }
    let _ = writeln!(
        stdout,
        "architecture: ok \u{2014} {} workspace packages, {} workspace dependency edges, 0 upward",
        graph.packages.len(),
        pairs.len()
    );
    0
}

// ─── argument parsing ────────────────────────────────────────────────────────

struct ParsedArgs {
    metadata: Option<String>,
    self_test: bool,
}

fn parse_args(args: &[String]) -> Result<ParsedArgs, String> {
    let mut metadata: Option<String> = None;
    let mut self_test = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--self-test" {
            self_test = true;
        } else if arg == "--metadata" {
            let Some(value) = args.get(index + 1) else {
                return Err(format!("--metadata needs a path\n{USAGE}"));
            };
            metadata = Some(value.clone());
            index += 1;
        } else if let Some(value) = arg.strip_prefix("--metadata=") {
            if value.is_empty() {
                return Err(format!("--metadata needs a path\n{USAGE}"));
            }
            metadata = Some(value.to_owned());
        } else {
            return Err(format!(
                "unknown argument {}\n{USAGE}",
                serde_json::to_string(arg).unwrap_or_else(|_| "\"\"".to_owned())
            ));
        }
        index += 1;
    }
    if self_test && metadata.as_deref().is_some_and(|path| !path.is_empty()) {
        return Err(format!(
            "--self-test and --metadata are alternatives\n{USAGE}"
        ));
    }
    Ok(ParsedArgs {
        metadata,
        self_test,
    })
}

// ─── the layering table ──────────────────────────────────────────────────────

struct PermissionSpec {
    name: &'static str,
    kinds: Option<&'static [&'static str]>,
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

/// RULES, row for row as in the source (`:45-152`), including the
/// `summrise-xtask` row that anticipated this port ("the row moves with it").
const RULES: &[(&str, &[PermissionSpec])] = &[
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
    (
        "summrise-console",
        &[
            perm("summrise-bus"),
            perm("summrise-console-page"),
            perm("summrise-core"),
            perm("summrise-mesh"),
            perm("summrise-protocol"),
            perm("summrise-record"),
            perm("summrise-ui"),
            perm("summrise-winsec"),
            perm("summrise-winsys"),
        ],
    ),
    ("summrise-console-page", &[]),
    // The Electron shell's wasm policies: leaf crates over the browser APIs, and the shell
    // policy deliberately does not link the url policy.
    ("summrise-shell-policy", &[]),
    ("summrise-url-policy", &[]),
    ("summrise-shell", &[perm("summrise-winsys")]),
];

struct RawPermission {
    name: Option<String>,
    kinds: Option<Vec<String>>,
}

struct RawTableRow {
    crate_name: String,
    may_use: Option<Vec<RawPermission>>,
}

#[derive(Clone, Debug, PartialEq)]
struct CompiledPermission {
    name: String,
    kinds: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
struct CompiledRule {
    crate_name: String,
    allow: Vec<CompiledPermission>,
}

fn rules_table() -> Vec<RawTableRow> {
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
fn compile_rules(table: &[RawTableRow]) -> Result<Vec<CompiledRule>, String> {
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

fn find_rule<'a>(rules: &'a [CompiledRule], crate_name: &str) -> Option<&'a CompiledRule> {
    rules.iter().find(|rule| rule.crate_name == crate_name)
}

// ─── the graph ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
struct Edge {
    from: String,
    to: String,
    kind: String,
    target: Option<String>,
    manifest_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Graph {
    packages: Vec<String>,
    edges: Vec<Edge>,
}

fn graph_from_metadata(metadata: &Value, root: &Path) -> Result<Graph, String> {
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

fn display_path(path: Option<&Value>, root: &Path) -> Option<String> {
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

// ─── the checker ─────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
enum Violation {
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

fn check_graph(graph: &Graph, rules: &[CompiledRule]) -> Vec<Violation> {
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

fn describe(violation: &Violation) -> Vec<String> {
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

fn print_violations(violations: &[Violation], stderr: &mut dyn Write) {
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

// ─── graph sources ───────────────────────────────────────────────────────────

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

fn graph_from_cargo(root: &Path) -> Result<Graph, String> {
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

fn graph_from_file(path: &str, root: &Path) -> Result<Graph, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    // Node reads utf8 lossily; mirror that so invalid bytes surface as a
    // JSON error, not a read error.
    let text = String::from_utf8_lossy(&bytes);
    let metadata: Value =
        serde_json::from_str(&text).map_err(|error| format!("{path} is not JSON: {error}"))?;
    graph_from_metadata(&metadata, root)
}

// ─── self-test ───────────────────────────────────────────────────────────────

fn self_test_edges() -> Vec<Edge> {
    let rows: [(&str, &str, Option<&str>); 25] = [
        ("summrise-bus", "summrise-core", None),
        ("summrise-plugin-host", "summrise-bus", None),
        ("summrise-plugin-host", "summrise-core", None),
        ("summrise-mesh", "summrise-core", None),
        ("summrise-release", "summrise-core", None),
        ("summrise-release", "summrise-launch", Some("dev")),
        ("summrise-launch", "summrise-core", None),
        ("summrise-launch", "summrise-winsec", None),
        ("summrise-device", "summrise-bus", None),
        ("summrise-device", "summrise-console-page", None),
        ("summrise-device", "summrise-core", None),
        ("summrise-device", "summrise-mesh", None),
        ("summrise-device", "summrise-plugin-host", None),
        ("summrise-device", "summrise-plugin-host", Some("dev")),
        ("summrise-device", "summrise-release", None),
        ("summrise-device", "summrise-ui", None),
        ("summrise-device", "summrise-winsec", None),
        ("summrise-device", "summrise-winsys", None),
        ("summrise-device", "portable-pty", None),
        ("summrise-device", "summrise-launch", Some("dev")),
        ("summrise-console", "summrise-core", None),
        ("summrise-console", "summrise-console-page", None),
        ("summrise-console", "summrise-mesh", None),
        ("summrise-console", "summrise-ui", None),
        ("summrise-shell", "summrise-winsys", None),
    ];
    rows.iter()
        .map(|(from, to, kind)| Edge {
            from: (*from).to_owned(),
            to: (*to).to_owned(),
            kind: kind.unwrap_or("normal").to_owned(),
            target: None,
            manifest_path: None,
        })
        .collect()
}

fn run_self_test(rules: &[CompiledRule], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let packages: Vec<String> = rules.iter().map(|rule| rule.crate_name.clone()).collect();
    let edges = self_test_edges();
    let clean_graph = Graph {
        packages: packages.clone(),
        edges: edges.clone(),
    };
    let clean = check_graph(&clean_graph, rules);
    if !clean.is_empty() {
        let _ = writeln!(
            stderr,
            "self-test: FAILED \u{2014} the clean graph was rejected:"
        );
        for violation in &clean {
            for line in describe(violation) {
                let _ = writeln!(stderr, "{line}");
            }
        }
        return 1;
    }
    let upward = Edge {
        from: "summrise-core".to_owned(),
        to: "summrise-bus".to_owned(),
        kind: "normal".to_owned(),
        target: None,
        manifest_path: None,
    };
    let mut dirty_edges = edges;
    dirty_edges.push(upward);
    let dirty_graph = Graph {
        packages,
        edges: dirty_edges,
    };
    let dirty = check_graph(&dirty_graph, rules);
    let dirty_code = if dirty.is_empty() { 0 } else { 1 };
    if dirty_code != 1 {
        let _ = writeln!(
            stderr,
            "self-test: FAILED \u{2014} one upward edge produced exit code {dirty_code}, expected 1"
        );
        return 1;
    }
    let named = dirty.iter().any(|violation| {
        matches!(
            violation,
            Violation::Edge { edge, .. }
                if edge.from == "summrise-core" && edge.to == "summrise-bus"
        )
    });
    if !named {
        let _ = writeln!(
            stderr,
            "self-test: FAILED \u{2014} the rejection did not name core -> bus"
        );
        return 1;
    }
    let _ = writeln!(
        stdout,
        "self-test: ok \u{2014} clean graph accepted (exit 0); core -> bus rejected (exit 1)"
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(from: &str, to: &str, kind: &str) -> Edge {
        Edge {
            from: from.to_owned(),
            to: to.to_owned(),
            kind: kind.to_owned(),
            target: None,
            manifest_path: None,
        }
    }

    fn real_rules() -> Vec<CompiledRule> {
        compile_rules(&rules_table()).unwrap()
    }

    /// T-A1: the clean self-test graph is accepted; adding core->bus is
    /// rejected with exactly one edge violation naming that edge.
    #[test]
    fn t_a1_clean_graph_and_one_upward_edge() {
        let rules = real_rules();
        let packages: Vec<String> = rules.iter().map(|rule| rule.crate_name.clone()).collect();
        let clean = Graph {
            packages: packages.clone(),
            edges: self_test_edges(),
        };
        assert!(check_graph(&clean, &rules).is_empty());

        let mut dirty_edges = self_test_edges();
        dirty_edges.push(edge("summrise-core", "summrise-bus", "normal"));
        let dirty = Graph {
            packages,
            edges: dirty_edges,
        };
        let violations = check_graph(&dirty, &rules);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(matches!(
            &violations[0],
            Violation::Edge { edge, .. }
                if edge.from == "summrise-core" && edge.to == "summrise-bus"
        ));
    }

    /// T-A2: all five violation kinds appear in rank order
    /// (no-rule < stale-rule < stale-permission < kind < edge), stale
    /// permissions name-sorted; the dev-narrowed kind rule accepts dev and
    /// rejects normal.
    #[test]
    fn t_a2_five_kinds_in_order_and_kind_narrowing() {
        let rules = real_rules();
        let mut packages: Vec<String> = rules.iter().map(|rule| rule.crate_name.clone()).collect();
        packages.retain(|name| name != "summrise-ui");
        packages.push("summrise-bogus".to_owned());
        let graph = Graph {
            packages,
            edges: vec![
                edge("summrise-release", "summrise-launch", "normal"),
                edge("summrise-core", "summrise-bus", "normal"),
            ],
        };
        let violations = check_graph(&graph, &rules);
        let summary: Vec<String> = violations
            .iter()
            .map(|violation| match violation {
                Violation::NoRule { crate_name } => format!("no-rule:{crate_name}"),
                Violation::StaleRule { crate_name } => format!("stale-rule:{crate_name}"),
                Violation::StalePermission {
                    crate_name,
                    allowed,
                    ..
                } => format!("stale-permission:{crate_name}->{allowed}"),
                Violation::Kind { edge, .. } => format!("kind:{}->{}", edge.from, edge.to),
                Violation::Edge { edge, .. } => {
                    format!("edge:{}->{}", edge.from, edge.to)
                }
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                "no-rule:summrise-bogus",
                "stale-rule:summrise-ui",
                "stale-permission:summrise-console->summrise-ui",
                "stale-permission:summrise-device->summrise-ui",
                "kind:summrise-release->summrise-launch",
                "edge:summrise-core->summrise-bus",
            ]
        );

        // The dev narrowing in both directions (release and device rows).
        let dev_graph = Graph {
            packages: rules.iter().map(|rule| rule.crate_name.clone()).collect(),
            edges: vec![
                edge("summrise-release", "summrise-launch", "dev"),
                edge("summrise-device", "summrise-launch", "dev"),
            ],
        };
        assert!(check_graph(&dev_graph, &rules).is_empty());
        let normal_graph = Graph {
            packages: rules.iter().map(|rule| rule.crate_name.clone()).collect(),
            edges: vec![edge("summrise-device", "summrise-launch", "normal")],
        };
        let violations = check_graph(&normal_graph, &rules);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(matches!(violations[0], Violation::Kind { .. }));
    }

    /// T-A3: exact-duplicate edges report once; the same pair in another
    /// kind is a distinct edge.
    #[test]
    fn t_a3_edge_dedupe_by_full_tuple() {
        let rules = real_rules();
        let graph = Graph {
            packages: rules.iter().map(|rule| rule.crate_name.clone()).collect(),
            edges: vec![
                edge("summrise-core", "summrise-bus", "normal"),
                edge("summrise-core", "summrise-bus", "normal"),
                edge("summrise-core", "summrise-bus", "normal"),
                edge("summrise-core", "summrise-bus", "dev"),
            ],
        };
        let violations = check_graph(&graph, &rules);
        assert_eq!(violations.len(), 2, "{violations:?}");
        assert!(violations
            .iter()
            .all(|violation| matches!(violation, Violation::Edge { .. })));
    }

    fn pkg_with(id: &str, name: &str, deps: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "name": name,
            "manifest_path": "device/x/Cargo.toml",
            "dependencies": deps,
        })
    }

    /// T-A4: graphFromMetadata reduction rules.
    #[test]
    fn t_a4_graph_from_metadata() {
        let root = Path::new("/repo");

        // workspace_members naming an absent package is an error.
        let metadata = serde_json::json!({
            "packages": [pkg_with("id-a", "summrise-core", serde_json::json!([]))],
            "workspace_members": ["id-missing"],
        });
        assert_eq!(
            graph_from_metadata(&metadata, root).unwrap_err(),
            "workspace_members names 1 package(s) absent from packages[]: id-missing"
        );

        // An empty workspace_members falls back to all packages.
        let metadata = serde_json::json!({
            "packages": [pkg_with("id-a", "summrise-core", serde_json::json!([]))],
            "workspace_members": [],
        });
        let graph = graph_from_metadata(&metadata, root).unwrap();
        assert_eq!(graph.packages, vec!["summrise-core".to_owned()]);

        // A registry dep sharing a workspace name is not an edge; a path dep
        // in the same manifest is.
        let metadata = serde_json::json!({
            "packages": [
                pkg_with("id-a", "summrise-core", serde_json::json!([
                    {"name": "summrise-bus", "source": "registry+https://example.invalid", "kind": null, "target": null},
                ])),
                pkg_with("id-b", "summrise-bus", serde_json::json!([
                    {"name": "summrise-core", "source": null, "kind": null, "target": null},
                ])),
            ],
            "workspace_members": ["id-a", "id-b"],
        });
        let graph = graph_from_metadata(&metadata, root).unwrap();
        assert_eq!(graph.edges.len(), 1, "{:?}", graph.edges);
        assert_eq!(graph.edges[0].from, "summrise-bus");
        assert_eq!(graph.edges[0].to, "summrise-core");
        assert_eq!(graph.edges[0].kind, "normal");

        // Duplicate package ids are an error.
        let metadata = serde_json::json!({
            "packages": [
                pkg_with("id-a", "summrise-core", serde_json::json!([])),
                pkg_with("id-a", "summrise-core", serde_json::json!([])),
            ],
        });
        assert_eq!(
            graph_from_metadata(&metadata, root).unwrap_err(),
            "packages[] names id-a twice"
        );

        // Missing id/name, and a missing/non-array packages[], are errors.
        let metadata = serde_json::json!({"packages": [{"name": "summrise-core"}]});
        assert_eq!(
            graph_from_metadata(&metadata, root).unwrap_err(),
            "packages[] has an entry without a string id and name"
        );
        let metadata = serde_json::json!({"packages": {"not": "an array"}});
        assert_eq!(
            graph_from_metadata(&metadata, root).unwrap_err(),
            "the metadata has no packages[] array (is this cargo metadata --format-version 1?)"
        );
    }

    fn raw(crate_name: &str, may_use: Option<Vec<RawPermission>>) -> RawTableRow {
        RawTableRow {
            crate_name: crate_name.to_owned(),
            may_use,
        }
    }

    fn raw_perm(name: Option<&str>, kinds: Option<Vec<&str>>) -> RawPermission {
        RawPermission {
            name: name.map(str::to_owned),
            kinds: kinds.map(|list| list.iter().map(|kind| (*kind).to_owned()).collect()),
        }
    }

    /// T-A5: the four bad-table shapes are checker errors with the source's
    /// exact messages.
    #[test]
    fn t_a5_compile_rules_bad_tables() {
        // No mayUse array.
        let table = vec![raw("crate-a", None)];
        assert_eq!(
            compile_rules(&table).unwrap_err(),
            "RULES[\"crate-a\"] needs a mayUse array"
        );
        // Permission with no name (missing and empty spellings).
        for name in [None, Some("")] {
            let table = vec![raw("crate-a", Some(vec![raw_perm(name, None)]))];
            assert_eq!(
                compile_rules(&table).unwrap_err(),
                "RULES[crate-a] has a permission with no name"
            );
        }
        // Duplicate permission.
        let table = vec![raw(
            "crate-a",
            Some(vec![
                raw_perm(Some("crate-b"), None),
                raw_perm(Some("crate-b"), None),
            ]),
        )];
        assert_eq!(
            compile_rules(&table).unwrap_err(),
            "RULES[crate-a] lists crate-b twice"
        );
        // Empty kinds array.
        let table = vec![raw(
            "crate-a",
            Some(vec![raw_perm(Some("crate-b"), Some(vec![]))]),
        )];
        assert_eq!(
            compile_rules(&table).unwrap_err(),
            "RULES[crate-a -> crate-b] needs a non-empty kinds array"
        );
        // Unknown kind.
        let table = vec![raw(
            "crate-a",
            Some(vec![raw_perm(Some("crate-b"), Some(vec!["bogus"]))]),
        )];
        assert_eq!(
            compile_rules(&table).unwrap_err(),
            "RULES[crate-a -> crate-b] has unknown kind \"bogus\""
        );
    }

    /// T-A6: displayPath relativizes inside the root, keeps outside paths
    /// verbatim, and yields None for empty/non-string values.
    #[test]
    fn t_a6_display_path() {
        let root = Path::new("/repo");
        let inside = serde_json::json!("/repo/device/core/Cargo.toml");
        assert_eq!(
            display_path(Some(&inside), root).as_deref(),
            Some("device/core/Cargo.toml")
        );
        let outside = serde_json::json!("/elsewhere/Cargo.toml");
        assert_eq!(
            display_path(Some(&outside), root).as_deref(),
            Some("/elsewhere/Cargo.toml")
        );
        let at_root = serde_json::json!("/repo");
        assert_eq!(display_path(Some(&at_root), root).as_deref(), Some("/repo"));
        let empty = serde_json::json!("");
        assert_eq!(display_path(Some(&empty), root), None);
        let number = serde_json::json!(42);
        assert_eq!(display_path(Some(&number), root), None);
        assert_eq!(display_path(None, root), None);
    }

    /// The shipped const table compiles clean (C-A2: runtime validation is
    /// kept even though the const table cannot be malformed).
    #[test]
    fn shipped_table_compiles_with_every_row() {
        let rules = real_rules();
        // No row count here: adding a crate must not make this test lie.
        assert!(!rules.is_empty());
        assert!(rules.iter().any(|rule| rule.crate_name == "summrise-xtask"));
    }
}
