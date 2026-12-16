//! `summrise-stage`: the staging-side tool surface (successor to the
//! `scripts/*.py` release helpers). Each subcommand is a hand-parsed argv
//! front-end over the `summrise-release` library; the workspace has no
//! argument-parsing dependency, so this bin follows the same precedent as
//! the `summrise-release` binary (`main.rs`/`commands.rs`).
//!
//! `check-versioninfo` is a byte-exact port of
//! `scripts/check-windows-versioninfo.py` (see `pe_version`). The console staging
//! port (`lockstep`/`render`, `stage_console`) retired with the console in C5e.
//! Two pinned deviations from the Python argparse surface (detail P-37/P-40)
//! apply to every subcommand: only the full long options and `-h`/`--help` are
//! accepted (no abbreviations like `--exp`), and the help/usage *text* is this
//! bin's own wording. Exit codes agree with Python: help 0, usage errors 2,
//! designed refusals 2, unhandled I/O failures 1 (`check-versioninfo` file
//! failures are 1 as in its original).

#![forbid(unsafe_code)]

#[path = "summrise-stage/finalize_check.rs"]
mod finalize_check;
#[path = "summrise-stage/release_bundle.rs"]
mod release_bundle;

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use summrise_release::{check_pe_file, VersionInfo};

const USAGE: &str =
    "usage: summrise-stage <check-versioninfo|stage|verify|authority|finalize-check> [options]";

const HELP: &str = "\
usage: summrise-stage <check-versioninfo|stage|verify|authority|finalize-check> [options]

Staging-side ports of the scripts/*.py release helpers.

check-versioninfo    Assert every Windows PE carries a non-empty
                      RT_VERSION FileVersion/ProductVersion
stage               stage a signed release bundle
verify              verify a staged release bundle
authority           validate release authority receipts
finalize-check      run one offline finalize validator on a JSON envelope
-h, --help          show this help and exit
";

const CHECK_VERSIONINFO_USAGE: &str =
    "usage: summrise-stage check-versioninfo [--expect X.Y.Z.W] PE...";

const CHECK_VERSIONINFO_HELP: &str = "\
usage: summrise-stage check-versioninfo [--expect X.Y.Z.W] PE...

Assert every Windows PE carries a non-empty RT_VERSION
FileVersion/ProductVersion.

PE                Windows PE file(s) to inspect, checked in argv order;
                  the first failure aborts the run

--expect X.Y.Z.W  required version for every field
-h, --help        show this help and exit
";

fn usage_error(usage: &str, subcommand: &str, detail: &str) -> ExitCode {
    eprintln!("{usage}");
    eprintln!("summrise-stage {subcommand}: error: {detail}");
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
            print!("{CHECK_VERSIONINFO_HELP}");
            return ExitCode::SUCCESS;
        } else if arg == "--expect" {
            match args.get(i) {
                Some(value) => {
                    expect = Some(value.clone());
                    i += 1;
                }
                None => {
                    return usage_error(
                        CHECK_VERSIONINFO_USAGE,
                        "check-versioninfo",
                        "argument --expect: expected one argument",
                    )
                }
            }
        } else if let Some(value) = arg.strip_prefix("--expect=") {
            expect = Some(value.to_string());
        } else if arg.starts_with('-') && arg.len() > 1 {
            // Python argparse accepts unambiguous abbreviations (e.g.
            // --exp); pinned deviation P-37: full names only.
            return usage_error(
                CHECK_VERSIONINFO_USAGE,
                "check-versioninfo",
                &format!("unrecognized arguments: {arg}"),
            );
        } else {
            files.push(arg);
        }
    }
    if files.is_empty() {
        return usage_error(
            CHECK_VERSIONINFO_USAGE,
            "check-versioninfo",
            "the following arguments are required: PE",
        );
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

fn lossy(arg: &OsString) -> String {
    arg.to_string_lossy().into_owned()
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.first().map(lossy) {
        Some(first) if first == "check-versioninfo" => {
            // Keep the original std::env::args() behaviour for this
            // subcommand (slice-1): lossy conversion is identical for the
            // UTF-8 argv it was pinned against.
            let rest: Vec<String> = args[1..].iter().map(lossy).collect();
            check_versioninfo(&rest)
        }
        Some(first) if first == "stage" => {
            let rest: Vec<String> = args[1..].iter().map(lossy).collect();
            release_bundle::run("stage", &rest)
        }
        Some(first) if first == "verify" => {
            let rest: Vec<String> = args[1..].iter().map(lossy).collect();
            release_bundle::run("verify", &rest)
        }
        Some(first) if first == "authority" => {
            let rest: Vec<String> = args[1..].iter().map(lossy).collect();
            release_bundle::run("authority", &rest)
        }
        Some(first) if first == "finalize-check" => {
            let rest: Vec<String> = args[1..].iter().map(lossy).collect();
            finalize_check::run(&rest)
        }
        Some(first) if first == "-h" || first == "--help" => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            eprintln!(
                "summrise-stage: error: expected subcommand check-versioninfo, stage, verify, authority, or finalize-check"
            );
            ExitCode::from(2)
        }
    }
}
