//! `summrise-stage`: the staging-side tool surface (successor to the
//! `scripts/*.py` release helpers). Each subcommand is a hand-parsed argv
//! front-end over the `summrise-release` library; the workspace has no
//! argument-parsing dependency, so this bin follows the same precedent as
//! `summrise-release.rs`.
//!
//! `check-versioninfo` is a byte-exact port of
//! `scripts/check-windows-versioninfo.py` (see `pe_version`). `lockstep` and
//! `render` are byte-exact ports of the two subcommands of
//! `scripts/stage-console-linux.py` (see `stage_console`), deviations pinned
//! there. Two pinned deviations from the Python argparse surface (detail
//! P-37/P-40) apply to every subcommand: only the full long options and
//! `-h`/`--help` are accepted (no abbreviations like `--exp`), and the
//! help/usage *text* is this bin's own wording. Exit codes agree with
//! Python: help 0, usage errors 2, designed refusals 2, unhandled I/O
//! failures 1 (`check-versioninfo` file failures are 1 as in its original).

#![forbid(unsafe_code)]

#[path = "summrise-stage/finalize_check.rs"]
mod finalize_check;
#[path = "summrise-stage/release_bundle.rs"]
mod release_bundle;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use summrise_release::{
    check_pe_file, lockstep, render, LockstepRequest, RenderRequest, StageConsoleError, VersionInfo,
};

const USAGE: &str =
    "usage: summrise-stage <check-versioninfo|lockstep|render|stage|verify|authority|finalize-check> [options]";

const HELP: &str = "\
usage: summrise-stage <check-versioninfo|lockstep|render|stage|verify|authority|finalize-check> [options]

Staging-side ports of the scripts/*.py release helpers.

check-versioninfo    Assert every Windows PE carries a non-empty
                      RT_VERSION FileVersion/ProductVersion
lockstep            G1: verify the page files are embedded in the binary,
                      write the manifest and bundle
render              fill __TOKEN__ placeholders and refuse a leftover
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

const LOCKSTEP_USAGE: &str = "usage: summrise-stage lockstep --exe BIN --page-dir DIR \
    --version V --manifest OUT.json --bundle OUT.tar.gz [--icon FILE]";

const LOCKSTEP_HELP: &str = "\
usage: summrise-stage lockstep --exe BIN --page-dir DIR --version V --manifest OUT.json --bundle OUT.tar.gz [--icon FILE]

G1: verify the page files are embedded in the binary, write the manifest
and bundle.

--exe BIN           console binary that must embed the version and pages
--page-dir DIR      directory holding index.html (and usually icon.png)
--icon FILE         fallback icon.png when the page directory has none
--version V         build version string that must occur in the binary
--manifest OUT.json manifest to write
--bundle OUT.tar.gz deterministic gzipped-tar bundle to write
-h, --help          show this help and exit
";

const RENDER_USAGE: &str =
    "usage: summrise-stage render --template FILE --out FILE [--set KEY=VALUE]...";

const RENDER_HELP: &str = "\
usage: summrise-stage render --template FILE --out FILE [--set KEY=VALUE]...

fill __TOKEN__ placeholders and refuse a leftover.

--template FILE   template file to fill
--out FILE        rendered output file
--set KEY=VALUE   replacement for __KEY__ (repeatable)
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

/// Hand-parse `--name value` / `--name=value` options (full names only, the
/// pinned P-37 deviation), `-h`/`--help`, and a repeatable `--set`-style
/// option when `repeat` names one. Returns `Err(code)` when the bin must
/// exit with `code` (help already printed, or a usage error reported).
fn parse_options(
    args: &[OsString],
    usage: &str,
    subcommand: &str,
    help: &str,
    value_options: &[&str],
    repeat: Option<&str>,
) -> Result<Vec<(String, OsString)>, ExitCode> {
    let mut seen: Vec<(String, OsString)> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = lossy(&args[i]);
        i += 1;
        if arg == "-h" || arg == "--help" {
            print!("{help}");
            return Err(ExitCode::SUCCESS);
        }
        let (name, inline_value) = match arg.split_once('=') {
            Some((name, value)) => (name.to_string(), Some(value.to_string())),
            None => (arg.clone(), None),
        };
        let known = value_options.contains(&name.as_str()) || repeat == Some(name.as_str());
        if !known || !name.starts_with("--") {
            return Err(usage_error(
                usage,
                subcommand,
                &format!("unrecognized arguments: {arg}"),
            ));
        }
        let value: OsString = match inline_value {
            Some(value) => OsString::from(value),
            None => match args.get(i) {
                Some(value) => {
                    i += 1;
                    value.clone()
                }
                None => {
                    return Err(usage_error(
                        usage,
                        subcommand,
                        &format!("argument {name}: expected one argument"),
                    ))
                }
            },
        };
        seen.push((name, value));
    }
    Ok(seen)
}

fn take_option<'a>(seen: &'a [(String, OsString)], name: &str) -> Option<&'a OsString> {
    // argparse: a repeated single-value option keeps the last occurrence.
    seen.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v)
}

fn required(
    seen: &[(String, OsString)],
    names: &[&str],
    usage: &str,
    subcommand: &str,
) -> Result<(), ExitCode> {
    let missing: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| take_option(seen, name).is_none())
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(usage_error(
            usage,
            subcommand,
            &format!(
                "the following arguments are required: {}",
                missing.join(", ")
            ),
        ))
    }
}

fn stage_outcome(result: Result<(), StageConsoleError>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(StageConsoleError::Refusal(message)) => {
            // Exit 2 is the scripts' refusal code (not a crash).
            eprintln!("stage-console-linux: {message}");
            ExitCode::from(2)
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn run_lockstep(args: &[OsString]) -> ExitCode {
    let value_options = [
        "--exe",
        "--page-dir",
        "--icon",
        "--version",
        "--manifest",
        "--bundle",
    ];
    let seen = match parse_options(
        args,
        LOCKSTEP_USAGE,
        "lockstep",
        LOCKSTEP_HELP,
        &value_options,
        None,
    ) {
        Ok(seen) => seen,
        Err(code) => return code,
    };
    if let Err(code) = required(
        &seen,
        &["--exe", "--page-dir", "--version", "--manifest", "--bundle"],
        LOCKSTEP_USAGE,
        "lockstep",
    ) {
        return code;
    }
    let path = |name: &str| PathBuf::from(take_option(&seen, name).unwrap());
    let request = LockstepRequest {
        exe: path("--exe"),
        page_dir: path("--page-dir"),
        icon: take_option(&seen, "--icon").map(PathBuf::from),
        version: lossy(take_option(&seen, "--version").unwrap()),
        manifest: path("--manifest"),
        bundle: path("--bundle"),
    };
    stage_outcome(lockstep(&request))
}

fn run_render(args: &[OsString]) -> ExitCode {
    let seen = match parse_options(
        args,
        RENDER_USAGE,
        "render",
        RENDER_HELP,
        &["--template", "--out"],
        Some("--set"),
    ) {
        Ok(seen) => seen,
        Err(code) => return code,
    };
    if let Err(code) = required(&seen, &["--template", "--out"], RENDER_USAGE, "render") {
        return code;
    }
    let out = take_option(&seen, "--out").unwrap().clone();
    let request = RenderRequest {
        template: PathBuf::from(take_option(&seen, "--template").unwrap()),
        out: PathBuf::from(&out),
        set: seen
            .iter()
            .filter(|(name, _)| name == "--set")
            .map(|(_, value)| lossy(value))
            .collect(),
        out_display: lossy(&out),
    };
    stage_outcome(render(&request))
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
        Some(first) if first == "lockstep" => run_lockstep(&args[1..]),
        Some(first) if first == "render" => run_render(&args[1..]),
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
                "summrise-stage: error: expected subcommand check-versioninfo, lockstep, render, stage, verify, authority, or finalize-check"
            );
            ExitCode::from(2)
        }
    }
}
