//! `summrise-stage`: the staging-side tool surface (successor to the
//! `scripts/*.py` release helpers). Each subcommand is a hand-parsed argv
//! front-end over the `summrise-release` library; the workspace has no
//! argument-parsing dependency, so this bin follows the same precedent as
//! `summrise-release.rs`.
//!
//! `check-versioninfo` is a byte-exact port of
//! `scripts/check-windows-versioninfo.py` (see `pe_version`). Two pinned
//! deviations from the Python argparse surface (detail P-37/P-40): only the
//! full long options `--expect`/`--help` and `-h` are accepted (no
//! abbreviations like `--exp`), and the help/usage *text* is this bin's own
//! wording. Exit codes agree with Python: help 0, usage errors 2, a failing
//! file 1, all files passing 0.

#![forbid(unsafe_code)]

#[path = "summrise-stage/finalize_check.rs"]
mod finalize_check;
#[path = "summrise-stage/release_bundle.rs"]
mod release_bundle;

use std::path::Path;
use std::process::ExitCode;

use summrise_release::{check_pe_file, VersionInfo};

const USAGE: &str = "usage: summrise-stage check-versioninfo [--expect X.Y.Z.W] PE...";

const HELP: &str = "\
usage: summrise-stage check-versioninfo [--expect X.Y.Z.W] PE...

Assert every Windows PE carries a non-empty RT_VERSION
FileVersion/ProductVersion.

PE                Windows PE file(s) to inspect, checked in argv order;
                  the first failure aborts the run

--expect X.Y.Z.W  required version for every field
-h, --help        show this help and exit
";

fn usage_error(detail: &str) -> ExitCode {
    eprintln!("{USAGE}");
    eprintln!("summrise-stage check-versioninfo: error: {detail}");
    ExitCode::from(2)
}

fn print_pass(path: &str, info: &VersionInfo) {
    let file_text = info.strings.get("FileVersion").map_or("", String::as_str);
    let product_text = info
        .strings
        .get("ProductVersion")
        .map_or("", String::as_str);
    println!(
        "PASS {path} FileVersion={} ProductVersion={} strings=({file_text}, {product_text})",
        info.fixed_file_version, info.fixed_product_version
    );
}

fn check_versioninfo(args: &[String]) -> ExitCode {
    let mut expect: Option<String> = None;
    let mut files: Vec<&str> = Vec::new();
    let mut only_positional = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if only_positional {
            files.push(arg);
        } else if arg == "--" {
            only_positional = true;
        } else if arg == "-h" || arg == "--help" {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        } else if arg == "--expect" {
            match args.get(i) {
                Some(value) => {
                    expect = Some(value.clone());
                    i += 1;
                }
                None => return usage_error("argument --expect: expected one argument"),
            }
        } else if let Some(value) = arg.strip_prefix("--expect=") {
            expect = Some(value.to_string());
        } else if arg.starts_with('-') && arg.len() > 1 {
            // Python argparse accepts unambiguous abbreviations (e.g.
            // --exp); pinned deviation P-37: full names only.
            return usage_error(&format!("unrecognized arguments: {arg}"));
        } else {
            files.push(arg);
        }
    }
    if files.is_empty() {
        return usage_error("the following arguments are required: PE");
    }
    for path in files {
        match check_pe_file(Path::new(path), expect.as_deref()) {
            Ok(info) => print_pass(path, &info),
            Err(err) => {
                eprintln!("FAIL {err}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check-versioninfo") => check_versioninfo(&args[1..]),
        Some("stage") => release_bundle::run("stage", &args[1..]),
        Some("verify") => release_bundle::run("verify", &args[1..]),
        Some("authority") => release_bundle::run("authority", &args[1..]),
        Some("finalize-check") => finalize_check::run(&args[1..]),
        Some("-h") | Some("--help") => {
            print!("{HELP}");
            println!("Additional subcommands: stage, verify, authority, finalize-check (run `summrise-stage <subcommand> --help` for details).");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            eprintln!("summrise-stage: error: expected subcommand check-versioninfo, stage, verify, authority, or finalize-check");
            ExitCode::from(2)
        }
    }
}
