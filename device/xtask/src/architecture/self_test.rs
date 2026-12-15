//! The self-test: a clean synthetic graph must be accepted and one upward
//! edge must be rejected by name.

use std::io::Write;

use super::{check_graph, describe, CompiledRule, Edge, Graph, Violation};

pub(crate) fn self_test_edges() -> Vec<Edge> {
    let rows: [(&str, &str, Option<&str>); 26] = [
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
        ("summrise-console-page", "summrise-ui", Some("dev")),
        ("summrise-helper", "summrise-winsys", None),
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

pub(crate) fn run_self_test(
    rules: &[CompiledRule],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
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
