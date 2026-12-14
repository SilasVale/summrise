//! The C6 contract's entry point: argv, fixture read, and the rule walk.
//!
//! `run` is the subcommand the xtask main dispatches to; `Ctx` is the mutable
//! state one fixture validation carries (the parsed fixture, its case order and
//! the errors the rules append), and `validate_fixture` runs the parent's
//! `RULES` table over it. The rules and the JS-semantics helpers they use live
//! in the sibling modules.

use super::*;

pub(super) struct Ctx<'a> {
    pub(super) f: &'a Value,
    pub(super) case_order: Option<&'a [String]>,
    pub(super) errors: Vec<(String, String)>,
}

impl<'a> Ctx<'a> {
    pub(super) fn err(&mut self, path: &str, message: String) {
        self.errors.push((path.to_owned(), message));
    }

    pub(super) fn top(&self, key: &str) -> Option<&'a Value> {
        get(Some(self.f), key)
    }

    pub(super) fn sub(&self, key: &str, sub_key: &str) -> Option<&'a Value> {
        get(self.top(key), sub_key)
    }
}

pub fn run(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let code = run_inner(root, args, stdout, stderr);
    // Flush before returning: `main` ends with `process::exit` (spec §1.2, T13).
    let _ = stdout.flush();
    let _ = stderr.flush();
    code
}

fn run_inner(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    // Strict argv parser ported literally from the mjs main loop (spec §1.3):
    // only `--fixture <non-empty>` is accepted; last wins; anything else is an
    // exit-2 unknown-argument on stderr and the file is never read.
    let mut fixture_path: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--fixture" && args.get(index + 1).is_some_and(|value| !value.is_empty())
        {
            fixture_path = args.get(index + 1).cloned();
            index += 2;
        } else {
            let _ = writeln!(
                stderr,
                "c6-contract: unknown argument {} (use: --fixture <path>)",
                args[index]
            );
            return 2;
        }
    }
    let path = fixture_path.unwrap_or_else(|| {
        lexical_normalize(&root.join(DEFAULT_REL))
            .to_string_lossy()
            .into_owned()
    });
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => {
            let _ = writeln!(stderr, "c6-contract: cannot read fixture {path}: {err}");
            return 2;
        }
    };
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(err) => {
            let _ = writeln!(stderr, "c6-contract: cannot read fixture {path}: {err}");
            return 2;
        }
    };
    let order = case_order(&text);
    let (errors, cases) = validate_fixture(&value, order.as_deref());
    if errors.is_empty() {
        let _ = writeln!(
            stdout,
            "c6-contract: PASS \u{2014} {} rules, {} cases, {path}",
            RULES.len(),
            cases
        );
        0
    } else {
        let _ = writeln!(
            stdout,
            "c6-contract: FAIL \u{2014} {} error(s) in {path}",
            errors.len()
        );
        for (err_path, message) in &errors {
            let _ = writeln!(stdout, "  {err_path}: {message}");
        }
        1
    }
}

pub(super) fn validate_fixture(
    f: &Value,
    case_order: Option<&[String]>,
) -> (Vec<(String, String)>, usize) {
    // Non-object top level behaves as an empty object (mjs `fixture ?? {}` path
    // plus the D-C6-3 envelope for arrays/strings).
    let empty = Value::Object(serde_json::Map::new());
    let f = if f.is_object() { f } else { &empty };
    let mut ctx = Ctx {
        f,
        case_order,
        errors: Vec::new(),
    };
    for rule in RULES {
        rule(&mut ctx);
    }
    let cases = match get(Some(f), "cases") {
        Some(Value::Object(map)) => map.len(),
        _ => 0,
    };
    (ctx.errors, cases)
}
