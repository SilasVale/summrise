//! `stage`/`verify`/`authority` front-end for `summrise-stage` (py Slice-3, DECISION-1
//! route A). This submodule exists so the `summrise-stage.rs` dispatch shell stays the only
//! shared conflict surface with the Slice-2 lane (pack §6): each slice adds a `mod` line, a
//! match arm, and its own submodule file. Logic lives in `summrise_release::release_bundle`;
//! this file only parses argv (slice-1 conventions: full long names only, `--opt=value` and
//! `--opt value` forms, last occurrence wins, usage errors exit 2) and maps outcomes to the
//! Python helper's stdout/stderr/exit surface.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use summrise_release::release_bundle::{
    authority, invalidate_ready, stage, verify, write_new, AuthorityArgs, BundleArgs, StageArgs,
    READY,
};

fn usage_line(mode: &str) -> &'static str {
    match mode {
        "stage" => {
            "usage: summrise-stage stage --signer PATH --out PATH --version X.Y.Z \
--channel stable|canary --source-sha SHA --mirror URL --launcher-pubkey HEX \
--release-pubkey HEX --release-source-root PATH --launch PATH --device PATH \
--helper PATH --desktop PATH --hub PATH --broker PATH --relay PATH --setup PATH \
--launcher-seed PATH --release-seed PATH \
[--min-version X.Y.Z] [--expected-cli-sha256 HEX --expected-cli-bytes N]"
        }
        "verify" => {
            "usage: summrise-stage verify --signer PATH --out PATH --version X.Y.Z \
--channel stable|canary --source-sha SHA --mirror URL --launcher-pubkey HEX \
--release-pubkey HEX --release-source-root PATH [--min-version X.Y.Z] \
[--expected-cli-sha256 HEX --expected-cli-bytes N]"
        }
        _ => {
            "usage: summrise-stage authority --main PATH --tag-receipt PATH --ci PATH \
--installer PATH --inventory PATH --source-sha SHA --checkout-sha SHA --tag TAG \
--version X.Y.Z --channel stable|canary --installer-run-id ID \
[--release-before PATH --release-after PATH --bundle PATH]"
        }
    }
}

fn help_text(mode: &str) -> String {
    let options = match mode {
        "authority" => {
            "\
--main PATH          receipt JSON of the main-branch head
--tag-receipt PATH   receipt JSON of the tag
--ci PATH            receipt JSON of the exact main CI run
--installer PATH     receipt JSON of the installer workflow run
--inventory PATH     staged bundle inventory JSON
--source-sha SHA     expected source commit (40-hex)
--checkout-sha SHA   checkout HEAD at validation time
--tag TAG            expected tag, v<version>
--version X.Y.Z      expected release version
--channel CHANNEL    expected channel (stable|canary)
--installer-run-id ID expected installer workflow run id
--release-before PATH  optional draft-release snapshot before upload
--release-after PATH   optional draft-release snapshot after upload
--bundle PATH          optional downloaded bundle directory
"
        }
        _ => {
            "\
--signer PATH        trusted summrise-release CLI binary
--out PATH           bundle directory
--version X.Y.Z      release version
--channel CHANNEL    release channel (stable|canary)
--source-sha SHA     source commit (40-hex)
--mirror URL         HTTPS artifact base URL (no trailing slash)
--launcher-pubkey HEX  launcher artifact signing public key
--release-pubkey HEX   release document signing public key
--release-source-root PATH  device/release source tree that built the signer
--min-version X.Y.Z minimum supported version (default 0.1.0)
--expected-cli-sha256 HEX  reader-only pin of the signing CLI sha256 (pair)
--expected-cli-bytes N     reader-only pin of the signing CLI byte length (pair)
"
        }
    };
    let stage_extra = if mode == "stage" {
        "\
--launch PATH        built launcher artifact (summrise-launch-<v>-<ch>.exe)
--device PATH        built device artifact (summrise-device-<v>-<ch>.exe)
--helper PATH        built helper artifact (summrise-helper-<v>-<ch>.exe)
--desktop PATH       built Electron payload archive (SummriseDesktop-<v>-<ch>.zip)
--hub PATH           built Linux hub artifact (summrise-hub-<v>-<ch>-linux-x86_64)
--broker PATH        built Linux broker artifact (summrise-broker-<v>-<ch>-linux-x86_64)
--relay PATH         built Linux relay artifact (summrise-relay-<v>-<ch>-linux-x86_64)
--setup PATH         built setup artifact (SummriseSetup-<v>-<ch>.exe)
--launcher-seed PATH launcher signing seed file
--release-seed PATH  release signing seed file
"
    } else {
        ""
    };
    format!(
        "{}\n\n{}\n{}\n-h, --help        show this help and exit\n",
        usage_line(mode),
        options,
        stage_extra
    )
}

fn usage_error(mode: &str, detail: &str) -> ExitCode {
    eprintln!("{}", usage_line(mode));
    eprintln!("summrise-stage {mode}: error: {detail}");
    ExitCode::from(2)
}

fn business_error(message: &dyn std::fmt::Display) -> ExitCode {
    eprintln!("release-bundle: {message}");
    ExitCode::FAILURE
}

struct Parsed {
    values: BTreeMap<String, String>,
}

/// Hand-rolled argv parser mirroring the Python argparse surface at exit-code granularity:
/// full long option names only (pinned deviation P-37, no abbreviations), `--opt=value` and
/// `--opt value`, repeated options last-wins, `--` terminates options, help anywhere wins
/// over later errors. Help/usage *text* is this bin's own wording (P-40).
fn parse(
    mode: &str,
    args: &[String],
    allowed: &[&str],
    required: &[&str],
) -> Result<Parsed, ExitCode> {
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    let mut only_positional = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if only_positional {
            return Err(usage_error(mode, &format!("unrecognized arguments: {arg}")));
        } else if arg == "--" {
            only_positional = true;
        } else if arg == "-h" || arg == "--help" {
            print!("{}", help_text(mode));
            return Err(ExitCode::SUCCESS);
        } else if let Some(rest) = arg.strip_prefix("--") {
            let (name, inline_value) = match rest.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (rest, None),
            };
            if !allowed.contains(&name) {
                return Err(usage_error(mode, &format!("unrecognized arguments: {arg}")));
            }
            let value = match inline_value {
                Some(value) => value,
                None => match args.get(i) {
                    Some(value) => {
                        i += 1;
                        value.clone()
                    }
                    None => {
                        return Err(usage_error(
                            mode,
                            &format!("argument --{name}: expected one argument"),
                        ));
                    }
                },
            };
            values.insert(name.to_string(), value);
        } else {
            return Err(usage_error(mode, &format!("unrecognized arguments: {arg}")));
        }
    }
    let missing: Vec<&str> = required
        .iter()
        .filter(|name| !values.contains_key(**name))
        .copied()
        .collect();
    if !missing.is_empty() {
        let rendered: Vec<String> = missing.iter().map(|m| format!("--{m}")).collect();
        return Err(usage_error(
            mode,
            &format!(
                "the following arguments are required: {}",
                rendered.join(", ")
            ),
        ));
    }
    Ok(Parsed { values })
}

impl Parsed {
    fn get(&self, name: &str) -> &str {
        // Required-option completeness is proven by parse(); optional reads go through get_opt.
        self.values.get(name).expect("required option parsed")
    }
    fn get_opt(&self, name: &str) -> Option<String> {
        self.values.get(name).cloned()
    }
    fn path(&self, name: &str) -> PathBuf {
        PathBuf::from(self.get(name))
    }
    fn opt_path(&self, name: &str) -> Option<PathBuf> {
        self.values.get(name).map(PathBuf::from)
    }
}

const BUNDLE_OPTIONS: [&str; 12] = [
    "signer",
    "out",
    "version",
    "channel",
    "source-sha",
    "mirror",
    "launcher-pubkey",
    "release-pubkey",
    "release-source-root",
    "min-version",
    "expected-cli-sha256",
    "expected-cli-bytes",
];
const BUNDLE_REQUIRED: [&str; 9] = [
    "signer",
    "out",
    "version",
    "channel",
    "source-sha",
    "mirror",
    "launcher-pubkey",
    "release-pubkey",
    "release-source-root",
];

fn build_bundle(parsed: &Parsed) -> BundleArgs {
    BundleArgs {
        signer: parsed.path("signer"),
        out: parsed.path("out"),
        version: parsed.get("version").to_string(),
        channel: parsed.get("channel").to_string(),
        source_sha: parsed.get("source-sha").to_string(),
        mirror: parsed.get("mirror").to_string(),
        launcher_pubkey: parsed.get("launcher-pubkey").to_string(),
        release_pubkey: parsed.get("release-pubkey").to_string(),
        min_version: parsed
            .get_opt("min-version")
            .unwrap_or_else(|| "0.1.0".to_string()),
        release_source_root: parsed.path("release-source-root"),
        expected_cli_sha256: parsed.get_opt("expected-cli-sha256"),
        expected_cli_bytes: parsed.get_opt("expected-cli-bytes"),
    }
}

fn run_stage(args: &[String]) -> ExitCode {
    let mut allowed: Vec<&str> = BUNDLE_OPTIONS.to_vec();
    allowed.extend([
        "launch",
        "device",
        "helper",
        "desktop",
        "hub",
        "broker",
        "relay",
        "setup",
        "launcher-seed",
        "release-seed",
    ]);
    let mut required: Vec<&str> = BUNDLE_REQUIRED.to_vec();
    required.extend([
        "launch",
        "device",
        "helper",
        "desktop",
        "hub",
        "broker",
        "relay",
        "setup",
        "launcher-seed",
        "release-seed",
    ]);
    let parsed = match parse("stage", args, &allowed, &required) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let bundle = build_bundle(&parsed);
    let source_sha = bundle.source_sha.clone();
    let stage_args = StageArgs {
        bundle,
        inputs: [
            parsed.path("launch"),
            parsed.path("device"),
            parsed.path("helper"),
            parsed.path("desktop"),
            parsed.path("hub"),
            parsed.path("broker"),
            parsed.path("relay"),
            parsed.path("setup"),
        ],
        launcher_seed: parsed.path("launcher-seed"),
        release_seed: parsed.path("release-seed"),
    };
    match stage(&stage_args) {
        Ok(()) => {
            println!("READY: complete signed bundle verified for source {source_sha}");
            ExitCode::SUCCESS
        }
        Err(err) => business_error(&err),
    }
}

fn run_verify(args: &[String]) -> ExitCode {
    let parsed = match parse("verify", args, &BUNDLE_OPTIONS, &BUNDLE_REQUIRED) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let bundle = build_bundle(&parsed);
    let source_sha = bundle.source_sha.clone();
    match verify(&bundle) {
        Ok(ready_text) => {
            if !bundle.out.join(READY).exists() {
                if let Err(err) = write_new(&bundle.out.join(READY), &ready_text) {
                    return match invalidate_ready(&bundle.out) {
                        Ok(()) => business_error(&err),
                        Err(invalidation) => business_error(&invalidation),
                    };
                }
            }
            println!("READY: complete signed bundle verified for source {source_sha}");
            ExitCode::SUCCESS
        }
        Err(err) => match invalidate_ready(&bundle.out) {
            Ok(()) => business_error(&err),
            Err(invalidation) => business_error(&invalidation),
        },
    }
}

fn run_authority(args: &[String]) -> ExitCode {
    let allowed: [&str; 14] = [
        "main",
        "tag-receipt",
        "ci",
        "installer",
        "inventory",
        "source-sha",
        "checkout-sha",
        "tag",
        "version",
        "channel",
        "installer-run-id",
        "release-before",
        "release-after",
        "bundle",
    ];
    let required: [&str; 11] = [
        "main",
        "tag-receipt",
        "ci",
        "installer",
        "inventory",
        "source-sha",
        "checkout-sha",
        "tag",
        "version",
        "channel",
        "installer-run-id",
    ];
    let parsed = match parse("authority", args, &allowed, &required) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let authority_args = AuthorityArgs {
        main: parsed.path("main"),
        tag_receipt: parsed.path("tag-receipt"),
        ci: parsed.path("ci"),
        installer: parsed.path("installer"),
        inventory: parsed.path("inventory"),
        source_sha: parsed.get("source-sha").to_string(),
        checkout_sha: parsed.get("checkout-sha").to_string(),
        tag: parsed.get("tag").to_string(),
        version: parsed.get("version").to_string(),
        channel: parsed.get("channel").to_string(),
        installer_run_id: parsed.get("installer-run-id").to_string(),
        release_before: parsed.opt_path("release-before"),
        release_after: parsed.opt_path("release-after"),
        bundle: parsed.opt_path("bundle"),
    };
    let source_sha = authority_args.source_sha.clone();
    match authority(&authority_args) {
        Ok(()) => {
            println!("AUTHORITY: checkout/main/tag/CI/installer/inventory agree for {source_sha}");
            ExitCode::SUCCESS
        }
        Err(err) => business_error(&err),
    }
}

/// Dispatch entry for the `stage`/`verify`/`authority` subcommands.
pub fn run(mode: &str, args: &[String]) -> ExitCode {
    match mode {
        "stage" => run_stage(args),
        "verify" => run_verify(args),
        _ => run_authority(args),
    }
}
