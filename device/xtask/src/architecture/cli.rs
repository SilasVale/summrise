//! The CLI shell: argument dispatch, graph construction and the checker
//! report, mapping outcomes onto the gate's exit codes.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use super::{
    check_graph, compile_rules, graph_from_cargo, graph_from_file, parse_args, print_violations,
    rules_table, run_self_test, USAGE,
};

pub(crate) fn run(
    root: &Path,
    args: &[String],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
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
