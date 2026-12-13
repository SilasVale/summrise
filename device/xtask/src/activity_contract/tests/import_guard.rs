//! T-V2/T-V3 import-guard tests: the allowed and denied surfaces of
//! `check_imports` over the production source guard, split out of
//! `tests.rs` as one coherent cluster.

use super::super::check_imports;
use super::super::source_guard::{
    reader_writer_methods_hit, ALLOWED_STD_MODULES, FORBIDDEN_IDENTIFIERS,
};
use super::{imports_err, repo_root};

// ─── T-V2 import guard allowed surface ──────────────────────────────

#[test]
fn t_v2_std_allowlist_complete() {
    for module in ALLOWED_STD_MODULES {
        let source = format!("use std::{module};\n");
        assert_eq!(
            check_imports(&source, "activity_contract.rs").unwrap(),
            1,
            "{module}"
        );
    }
}

#[test]
fn t_v2_grouped_std_roots_and_nested_groups() {
    for snippet in [
        "use std::{collections::BTreeMap, fmt};",
        "use std::{collections::{BTreeMap, HashMap}, fmt::{self, Display}};",
    ] {
        check_imports(snippet, "activity_contract.rs").unwrap_or_else(|e| panic!("{snippet}: {e}"));
    }
}

#[test]
fn t_v2_self_serde_prelude_and_local_types_allowed() {
    check_imports(
        r#"
    use self::local::Thing;
    use serde::{Deserialize, Serialize};
    use serde_json::{json, to_string, Value};
    use std::collections::{BTreeMap, HashMap};
    use std::fmt;
    struct Thing;
    enum LocalError { Missing }
    impl Thing {
      fn make() -> Self { Thing }
      fn render(&self) -> Option<String> { None }
    }
    fn run() -> Result<Vec<String>, LocalError> {
      let _ = LocalError::Missing;
      let _ = Thing::make();
      let _ = serde_json::to_string(&json!({"ok": true}));
      Ok(Vec::new())
    }
  "#,
        "activity_contract.rs",
    )
    .unwrap();
}

// ─── T-V3 import guard denied surface ───────────────────────────────

#[test]
fn t_v3_bare_std_and_aliased_roots_denied_exact() {
    let root_msg = "activity_contract.rs: denied: std module '(root)' is not allowlisted";
    assert_eq!(imports_err("use std;"), root_msg);
    for snippet in [
        "use std as hidden; use hidden::fs;",
        "use std::{self as hidden}; use hidden::fs;",
        "use std as hidden; use hidden::net;",
    ] {
        assert_eq!(imports_err(snippet), root_msg, "{snippet}");
    }
    for snippet in [
        "use serde as hidden; use hidden::fs;",
        "use serde_json as hidden; use hidden::net;",
        "use serde::{self as hidden}; use hidden::fs;",
    ] {
        assert_eq!(
            imports_err(snippet),
            "activity_contract.rs: denied: external path root 'hidden' is not allowlisted",
            "{snippet}"
        );
    }
}

#[test]
fn t_v3_unsafe_std_modules_and_bare_paths_denied_exact() {
    let cases: Vec<(&str, &str)> = vec![
        (
            "use std::{fmt, fs};",
            "activity_contract.rs: denied: std module 'fs' is not allowlisted",
        ),
        (
            "use std::{collections::BTreeMap, net::TcpStream};",
            "activity_contract.rs: denied: std module 'net' is not allowlisted",
        ),
        (
            "use std as hidden; hidden::net::TcpStream;",
            "activity_contract.rs: denied: std module '(root)' is not allowlisted",
        ),
        (
            "use std::{self as hidden}; hidden::net::TcpStream;",
            "activity_contract.rs: denied: std module '(root)' is not allowlisted",
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(imports_err(source), expected, "{source}");
    }
    // Bare `std::…` in body position reaches the final bare-path scan,
    // which checks the root alone — the source's `(root)` message.
    let root_msg = "activity_contract.rs: denied: std module '(root)' is not allowlisted";
    for snippet in [
        "std::fs::read(\"file\");",
        "std :: fs :: read(\"file\");",
        "std /* gap */ :: /* gap */ fs :: read(\"file\");",
    ] {
        assert_eq!(imports_err(snippet), root_msg, "{snippet}");
    }
    let module_cases: Vec<(&str, &str)> = vec![
        ("use std::net::TcpStream;", "net"),
        ("use std::process::Command;", "process"),
        ("use std::env;", "env"),
        ("use std::time::SystemTime;", "time"),
        ("use std::io::{Read, Write};", "io"),
        ("use std::thread;", "thread"),
        ("use std::sync::Mutex;", "sync"),
        ("use std::path::Path;", "path"),
        ("use std::ffi::CString;", "ffi"),
        ("use std::os::unix::fs::MetadataExt;", "os"),
    ];
    for (source, module) in module_cases {
        assert_eq!(
            imports_err(source),
            format!("activity_contract.rs: denied: std module '{module}' is not allowlisted"),
            "{source}"
        );
    }
}

#[test]
fn t_v3_crate_and_super_denied_exact() {
    let cases: Vec<(&str, &str)> = vec![
        (
            "use crate::panel;",
            "activity_contract.rs: denied: parent/crate path 'crate::panel' is forbidden",
        ),
        (
            "crate::panel::render();",
            "activity_contract.rs: denied: parent/crate path 'crate' is forbidden",
        ),
        (
            "crate :: panel :: render();",
            "activity_contract.rs: denied: parent/crate path 'crate' is forbidden",
        ),
        (
            "crate /* gap */ :: /* gap */ panel :: render();",
            "activity_contract.rs: denied: parent/crate path 'crate' is forbidden",
        ),
        (
            "use super::fsutil;",
            "activity_contract.rs: denied: parent/crate path 'super::fsutil' is forbidden",
        ),
        (
            "super::identity::id();",
            "activity_contract.rs: denied: parent/crate path 'super' is forbidden",
        ),
        (
            "super :: identity :: id();",
            "activity_contract.rs: denied: parent/crate path 'super' is forbidden",
        ),
        (
            "super /* gap */ :: /* gap */ identity :: id();",
            "activity_contract.rs: denied: parent/crate path 'super' is forbidden",
        ),
        (
            "super::some_module::thing();",
            "activity_contract.rs: denied: parent/crate path 'super' is forbidden",
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(imports_err(source), expected, "{source}");
    }
}

#[test]
fn t_v3_forbidden_identifiers_and_external_roots_exact() {
    for (source, root) in [
        ("use maud::html;", "maud"),
        ("use axum::Router;", "axum"),
        ("use tokio::task;", "tokio"),
        ("use chrono::Utc;", "chrono"),
        ("use summrise_ui::Button;", "summrise_ui"),
    ] {
        assert_eq!(
            imports_err(source),
            format!("activity_contract.rs: denied: external path root '{root}' is not allowlisted"),
            "{source}"
        );
    }
    // Every table entry as a bare identifier (the whole register).
    for identifier in FORBIDDEN_IDENTIFIERS {
        assert_eq!(
            imports_err(&format!("fn forbidden(value: &{identifier}) {{}}\n")),
            format!("activity_contract.rs: denied: forbidden identifier '{identifier}'"),
            "{identifier}"
        );
    }
    // Forbidden identifiers hiding inside allowlisted use trees are
    // still caught (the forbidden scan runs before uses are masked).
    for (source, identifier) in [
        ("use std::collections::Audit;", "Audit"),
        ("use self::panel_token;", "panel_token"),
        ("use serde::SystemTime;", "SystemTime"),
    ] {
        assert_eq!(
            imports_err(source),
            format!("activity_contract.rs: denied: forbidden identifier '{identifier}'"),
            "{source}"
        );
    }
}

#[test]
fn t_v3_include_macros_and_path_attributes_denied_exact() {
    let include_msg = "activity_contract.rs: denied: source/file inclusion macros are forbidden";
    for snippet in [
        "include!(\"impure.rs\");",
        "include ! (\"impure.rs\");",
        "include /* gap */ ! /* gap */ (\"impure.rs\");",
        "include_str!(\"fixture.txt\");",
        "include_str ! (\"fixture.txt\");",
        "include_str/* gap */!(\"fixture.txt\");",
        "include_bytes!(\"fixture.bin\");",
        "include_bytes ! (\"fixture.bin\");",
        "include_bytes/* gap */!(\"fixture.bin\");",
        "include_concat!(\"impure\", \".rs\");",
        "include_from_file!(\"impure.rs\");",
    ] {
        assert_eq!(imports_err(snippet), include_msg, "{snippet}");
    }
    let path_msg = "activity_contract.rs: denied: #[path] attributes are forbidden";
    for snippet in [
        "#[path = \"impure.rs\"] mod impure;",
        "#[path=\"impure.rs\"] mod impure;",
        "#[ path = \"impure.rs\" ] mod impure;",
        "#[path /* gap */ = /* gap */ \"impure.rs\"] mod impure;",
        "#[path = concat!(\"impure\", \".rs\")] mod impure;",
        "#[cfg_attr(unix, path = \"impure.rs\")] mod impure;",
        "#[r#path = \"impure.rs\"] mod impure;",
    ] {
        assert_eq!(imports_err(snippet), path_msg, "{snippet}");
    }
}

#[test]
fn t_v3_reader_writer_rules_and_method_boundary_c_s5_5() {
    let denied = "activity_contract.rs: denied: reader/writer I/O helpers are forbidden";
    for snippet in [
        "serde_json::from_reader(reader);",
        "serde_json::to_writer(writer, &value);",
        "use serde_json::{from_reader, to_writer};",
        // Rejected by the identifier table (`read_to_string`); the
        // method face itself does not hit — see predicate asserts.
        "reader.read_to_string(&mut text);",
        "writer.write_all(bytes);",
        "value.read(buf);",
        "value.write(buf);",
        "value.flush();",
    ] {
        assert_eq!(imports_err(snippet), denied, "{snippet}");
    }
    // Use-tree parsing (std allowlist) fires before the identifier
    // scan, so a BufReader import is denied at the std layer.
    assert_eq!(
        imports_err("use std::io::BufReader;"),
        "activity_contract.rs: denied: std module 'io' is not allowlisted"
    );
    // C-S5-5 boundary at the predicate layer, aligned to the source
    // regex `/\.\s*(?:read|read_exact|write|write_all|flush)\s*\(/`
    // (mjs:40): full-name comparison, with JS `\s*` admitted after
    // the dot and before `(` and pre-dot whitespace irrelevant.
    // The three spaced forms were pinned negative before the
    // alignment (false negatives vs the source); near-name and
    // no-paren forms stay negative so the scan cannot over-broaden
    // into false positives.
    for (code, expected) in [
        (".read(x)", true),
        ("value.read(x)", true),
        ("value.write(x)", true),
        ("foo().write_all(x)", true),
        ("foo().read_exact(x)", true),
        ("value.flush()", true),
        ("x .read(", true),
        ("x. read(", true),
        ("x.read (", true),
        ("x\t.\nread\t(", true),
        ("x . read\t(", true),
        ("value.flush (", true),
        ("x.read_to_string(", false),
        ("x.read_to_end(", false),
        ("x.write_to(", false),
        ("x.readx(", false),
        ("x.read", false),
    ] {
        assert_eq!(reader_writer_methods_hit(code), expected, "{code}");
    }
    // The spaced faces hit the whole guard, exactly as the source
    // regex rejects them.
    assert_eq!(imports_err("x .read(1); y. write(2); z.read (3);"), denied);
}

#[test]
fn t_v3_env_access_denied_exact() {
    let denied = "activity_contract.rs: denied: environment/timezone access is forbidden";
    for snippet in [
        "env!(\"HOME\")",
        "option_env!(\"HOME\")",
        "env ! (\"HOME\")",
        "getenv(\"HOME\")",
        "setenv(\"A\", \"B\")",
        "let _ = localtime();",
        "let _ = gmtime();",
        "tzset();",
    ] {
        assert_eq!(imports_err(snippet), denied, "{snippet}");
    }
    assert_eq!(
        imports_err("use std::env;"),
        "activity_contract.rs: denied: std module 'env' is not allowlisted"
    );
    assert_eq!(
        imports_err("std::env::var(\"HOME\");"),
        "activity_contract.rs: denied: std module '(root)' is not allowlisted"
    );
}

#[test]
fn t_v3_masking_immunity_cfg_test_and_scanner_edges() {
    let masked = r##"
    // use crate::panel; std::fs::read panel_token
    /* use super::identity; std::process::Command */
    const TEXT: &str = "use crate::panel; std::env::var";
    const RAW: &str = r#"use super::fsutil; std::net::TcpStream"#;
    const BRACE: char = '{';
    // include!("impure.rs"); #[path = "impure.rs"]
    const INCLUDED: &str = "include_bytes!(\"fixture.bin\"); #[cfg_attr(unix, path = \"x.rs\")]";
  "##;
    assert_eq!(check_imports(masked, "activity_contract.rs").unwrap(), 0);

    let cfg_snippet = r#"
    use std::collections::BTreeMap;
    #[cfg(test)]
    mod tests {
      use crate::panel;
      use std::fs;
      fn helper() { super::some_module::thing(); }
    }
    fn production(values: &BTreeMap<String, String>) -> usize { values.len() }
  "#;
    assert_eq!(
        check_imports(cfg_snippet, "activity_contract.rs").unwrap(),
        1
    );

    // Nested block comments, line comment at EOF, unterminated
    // string masking to EOF, raw strings with hashes, char literals.
    check_imports(
        "/* outer /* inner */ use crate::panel; still comment */ fn ok_fn() {}",
        "activity_contract.rs",
    )
    .unwrap();
    check_imports("// panel_token std::fs::read", "activity_contract.rs").unwrap();
    check_imports(
        "const X: &str = \"panel_token std::fs::read",
        "activity_contract.rs",
    )
    .unwrap();
    check_imports(
        "const RAW: &str = r##\"use crate::panel; panel_token\"##;",
        "activity_contract.rs",
    )
    .unwrap();
    check_imports(
        "const Q: char = '\\''; const B: char = '\\\\'; fn ok_fn() {}",
        "activity_contract.rs",
    )
    .unwrap();
    // `pub(crate)` cfg(test) form is recognised and excluded too.
    check_imports(
        "#[cfg(test)] pub(crate) mod tests { use crate::panel; } fn production() {}",
        "activity_contract.rs",
    )
    .unwrap();
    assert_eq!(
        imports_err("#[cfg(test)] mod tests { fn helper() {"),
        "source: unclosed #[cfg(test)] module"
    );
}

#[test]
fn t_v3_real_production_source_passes_import_guard() {
    let source =
        std::fs::read_to_string(repo_root().join("device/device/src/activity_contract.rs"))
            .unwrap();
    assert_eq!(check_imports(&source, "activity_contract.rs").unwrap(), 2);
}
