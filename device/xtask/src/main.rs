mod architecture;
mod c6;
mod console_logic;
mod run_limits;

use std::io::Write;
use std::path::{Path, PathBuf};

/// Every subcommand the binary will ever dispatch, in display order (Slice 1 spec §1.2).
/// Handlers land one slice at a time; until then a known name exits 2 (§1.3.5).
const SUBCOMMANDS: [&str; 5] = [
    "architecture",
    "activity-contract",
    "console-logic",
    "c6-contract",
    "run-limits",
];

const USAGE: &str = "usage: summrise-xtask [--root <path>] <subcommand> [args...]\n\
    subcommands: architecture, activity-contract, console-logic, c6-contract, run-limits\n";

fn main() {
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    let code = dispatch(&argv, &mut stdout, &mut stderr);
    // `process::exit` runs no destructors: flush both writers ourselves (spec §1.2, T13).
    let _ = stdout.flush();
    let _ = stderr.flush();
    std::process::exit(code);
}

/// The global argv grammar (spec §1.3): `--root` is extracted in a first pass over the
/// whole argv wherever it appears, then the first remaining token dispatches.
fn dispatch(argv: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let (root, rest) = match extract_root(argv, stderr) {
        Ok(pair) => pair,
        Err(code) => return code,
    };

    let Some(subcommand) = rest.first() else {
        // No subcommand: usage to stdout (exit 0) only when help was the first user arg,
        // otherwise usage to stderr (exit 2) — spec §1.3.2.
        let helped = argv
            .first()
            .is_some_and(|arg| arg == "-h" || arg == "--help");
        if helped {
            let _ = stdout.write_all(USAGE.as_bytes());
            return 0;
        }
        let _ = stderr.write_all(USAGE.as_bytes());
        return 2;
    };

    // `--help` as the only remaining token is the no-subcommand help form above.
    if rest.len() == 1 && (subcommand == "-h" || subcommand == "--help") {
        let _ = stdout.write_all(USAGE.as_bytes());
        return 0;
    }

    let args: &[String] = &rest[1..];
    match subcommand.as_str() {
        "console-logic" => console_logic::run(&root, args, stdout, stderr),
        "c6-contract" => c6::run(&root, args, stdout, stderr),
        "run-limits" => run_limits::run(&root, args, stdout, stderr),
        "architecture" => architecture::run(&root, args, stdout, stderr),
        "activity-contract" => {
            let _ = writeln!(
                stderr,
                "summrise-xtask: '{subcommand}' is not migrated yet \
                 (run: node scripts/check-{subcommand}.mjs)"
            );
            2
        }
        _ => {
            let _ = writeln!(
                stderr,
                "summrise-xtask: unknown subcommand '{subcommand}' (use: {})",
                SUBCOMMANDS.join(", ")
            );
            2
        }
    }
}

/// First pass (spec §1.3.1): every `--root <v>` / `--root=<v>` is removed wherever it
/// appears; last wins; the value is consumed verbatim (it may start with `-`).
/// Returns the resolved root and the remaining args, or the exit code already reported.
///
/// Slice-2 amendment (c6 spec §1.3): once the subcommand token has been identified as
/// `c6-contract`, a token immediately following a kept `--fixture` token is never
/// treated as a `--root` flag — it stays verbatim as that handler's fixture value.
///
/// Slice-4 amendment (checks S4, design ruling G1): the same protection for
/// `architecture`'s `--metadata` value token.
fn extract_root(argv: &[String], stderr: &mut dyn Write) -> Result<(PathBuf, Vec<String>), i32> {
    let mut root: Option<PathBuf> = None;
    let mut rest: Vec<String> = Vec::with_capacity(argv.len());
    let mut c6_seen = false;
    let mut architecture_seen = false;
    let mut keep_next_verbatim = false;
    let mut index = 0;
    while index < argv.len() {
        let arg = &argv[index];
        if keep_next_verbatim {
            rest.push(arg.clone());
            keep_next_verbatim = false;
            index += 1;
            continue;
        }
        if arg == "--root" {
            let Some(value) = argv.get(index + 1) else {
                let _ = writeln!(stderr, "summrise-xtask: --root requires a value");
                return Err(2);
            };
            if value.is_empty() {
                let _ = writeln!(stderr, "summrise-xtask: --root requires a value");
                return Err(2);
            }
            root = Some(PathBuf::from(value));
            index += 2;
        } else if let Some(value) = arg.strip_prefix("--root=") {
            if value.is_empty() {
                let _ = writeln!(stderr, "summrise-xtask: --root requires a value");
                return Err(2);
            }
            root = Some(PathBuf::from(value));
            index += 1;
        } else {
            if rest.is_empty() && arg == "c6-contract" {
                c6_seen = true;
            }
            if rest.is_empty() && arg == "architecture" {
                architecture_seen = true;
            }
            if c6_seen && arg == "--fixture" {
                keep_next_verbatim = true;
            }
            if architecture_seen && arg == "--metadata" {
                keep_next_verbatim = true;
            }
            rest.push(arg.clone());
            index += 1;
        }
    }
    // Default: this crate's manifest dir (`device/xtask`) up to the repo root — a lexical
    // join only, no canonicalization (spec §1.4).
    let root = root.unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    Ok((root, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(argv: &[&str]) -> (i32, Vec<u8>, Vec<u8>) {
        let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_owned()).collect();
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        let code = dispatch(&argv, &mut stdout, &mut stderr);
        (code, stdout, stderr)
    }

    #[test]
    fn no_args_is_usage_to_stderr_exit_2() {
        let (code, stdout, stderr) = run(&[]);
        assert_eq!(code, 2);
        assert!(stdout.is_empty());
        assert_eq!(String::from_utf8(stderr).unwrap(), USAGE);
    }

    #[test]
    fn help_as_first_arg_is_usage_to_stdout_exit_0() {
        for help in ["-h", "--help"] {
            let (code, stdout, stderr) = run(&[help]);
            assert_eq!(code, 0, "{help}");
            assert_eq!(String::from_utf8(stdout).unwrap(), USAGE, "{help}");
            assert!(stderr.is_empty(), "{help}");
        }
    }

    #[test]
    fn unknown_subcommand_is_exit_2_with_the_use_list() {
        let (code, stdout, stderr) = run(&["bogus"]);
        assert_eq!(code, 2);
        assert!(stdout.is_empty());
        assert_eq!(
            String::from_utf8(stderr).unwrap(),
            "summrise-xtask: unknown subcommand 'bogus' \
             (use: architecture, activity-contract, console-logic, c6-contract, run-limits)\n"
        );
    }

    #[test]
    fn unmigrated_subcommands_are_exit_2_stubs_naming_their_script() {
        let name = "activity-contract";
        let (code, stdout, stderr) = run(&[name]);
        assert_eq!(code, 2, "{name}");
        assert!(stdout.is_empty(), "{name}");
        assert_eq!(
            String::from_utf8(stderr).unwrap(),
            format!(
                "summrise-xtask: '{name}' is not migrated yet \
                 (run: node scripts/check-{name}.mjs)\n"
            ),
            "{name}"
        );
    }

    #[test]
    fn fixture_value_named_like_root_flag_stays_a_fixture_value() {
        // Slice-2 amendment: `--fixture --root` must reach the c6 handler as a
        // fixture value (cannot-read exit 2), never the global root error.
        let (code, stdout, stderr) = run(&["c6-contract", "--fixture", "--root"]);
        assert_eq!(code, 2);
        assert!(stdout.is_empty());
        let stderr = String::from_utf8(stderr).unwrap();
        assert!(
            stderr.starts_with("c6-contract: cannot read fixture --root: "),
            "{stderr}"
        );
    }

    #[test]
    fn metadata_value_named_like_root_flag_stays_a_metadata_value() {
        // Slice-4 amendment (G1): `--metadata --root` must reach the
        // architecture handler as a metadata value (cannot-read exit 2),
        // never the global root error — symmetric to the c6 case above.
        let (code, stdout, stderr) = run(&["architecture", "--metadata", "--root"]);
        assert_eq!(code, 2);
        assert!(stdout.is_empty());
        let stderr = String::from_utf8(stderr).unwrap();
        assert!(
            stderr.starts_with("architecture: cannot read --root: "),
            "{stderr}"
        );
    }

    #[test]
    fn root_without_a_value_is_a_usage_error_exit_2() {
        for argv in [
            vec!["--root"],
            vec!["--root="],
            vec!["console-logic", "--root"],
            vec!["--root", "/tmp", "--root="],
        ] {
            let (code, stdout, stderr) = run(&argv);
            assert_eq!(code, 2, "{argv:?}");
            assert!(stdout.is_empty(), "{argv:?}");
            assert_eq!(
                String::from_utf8(stderr).unwrap(),
                "summrise-xtask: --root requires a value\n",
                "{argv:?}"
            );
        }
    }
}
