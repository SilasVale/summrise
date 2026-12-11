//! `finalize-check` front-end for `summrise-stage` (py Slice-6, pack
//! `round18/cont-971672ab/l43-py-s6-pack.md` §2/§5). The payload is one JSON
//! envelope on stdin; the answer is exactly one JSON line on stdout.
//!
//! Exit surface (pack §2, DECISION-1 recommended option): business refusal
//! and generic catch-all both print `{"ok":false,"mode":...,"error":...}` on
//! stdout (error text verbatim / `invalid local configuration or
//! operation`) and exit 1 with empty stderr. A malformed envelope (bad JSON,
//! unknown fields, wrong field types, `trusted` without the explicit
//! `--allow-trusted-injection` switch) is this seam's own usage surface:
//! two-line stderr, empty stdout, exit 2. Logic lives in
//! `summrise_release::finalize_validate`; this file only parses argv and the
//! envelope and maps outcomes.

use std::io::Read;
use std::process::ExitCode;

use serde::Serialize;
use serde_json::Value;

use summrise_release::finalize_validate::{
    precheck_authority, validate_authority, validate_config, validate_mapping, AuthorityShas,
    FinalizeValidateError, TrustedPins,
};

const USAGE_LINE: &str =
    "usage: summrise-stage finalize-check [--allow-trusted-injection] < envelope.json";

const HELP: &str = "\
usage: summrise-stage finalize-check [--allow-trusted-injection] < envelope.json

Read one JSON envelope from stdin and run one offline finalize validator
(mode precheck|authority|config|mapping). Print exactly one JSON line:
{\"ok\":true,...} on success, {\"ok\":false,\"error\":...} on refusal.

--allow-trusted-injection  let the envelope's `trusted` object override the
                   pinned helper/signer constants (config mode only)
-h, --help         show this help and exit
";

fn usage_error(detail: &str) -> ExitCode {
    eprintln!("{USAGE_LINE}");
    eprintln!("summrise-stage finalize-check: error: {detail}");
    ExitCode::from(2)
}

#[derive(Serialize)]
struct ShasOut {
    main: Value,
    tag: Value,
    source: Value,
    draft_target: Value,
}

impl From<&AuthorityShas> for ShasOut {
    fn from(shas: &AuthorityShas) -> Self {
        Self {
            main: shas.main.clone(),
            tag: shas.tag.clone(),
            source: shas.source.clone(),
            draft_target: shas.draft_target.clone(),
        }
    }
}

#[derive(Serialize)]
struct OkOut {
    ok: bool,
    mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    shas: Option<ShasOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pointer_url: Option<String>,
}

#[derive(Serialize)]
struct ErrOut {
    ok: bool,
    mode: &'static str,
    error: String,
}

struct Envelope {
    mode: &'static str,
    config: Value,
    snapshot: Option<Value>,
    draft: bool,
    skip_authority_precheck: bool,
    trusted: TrustedPins,
}

fn print_json<T: Serialize>(value: &T) {
    println!(
        "{}",
        serde_json::to_string(value).expect("the outcome shapes always serialize")
    );
}

fn fail(mode: &'static str, error: &FinalizeValidateError) -> ExitCode {
    print_json(&ErrOut {
        ok: false,
        mode,
        error: error.message(),
    });
    ExitCode::FAILURE
}

/// Parse and type-check the envelope (pack §2 matrix). Every failure here is
/// an exit-2 usage error; function-level missing keys inside `config` /
/// `snapshot` objects stay with the validators (exit 1).
fn parse_envelope(text: &str, allow_trusted_injection: bool) -> Result<Envelope, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|_| "stdin is not exactly one JSON object".to_string())?;
    let Value::Object(map) = &value else {
        return Err("stdin is not exactly one JSON object".to_string());
    };
    const ALLOWED: [&str; 6] = [
        "mode",
        "config",
        "snapshot",
        "draft",
        "skip_authority_precheck",
        "trusted",
    ];
    for key in map.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(format!("unknown envelope field: {key}"));
        }
    }
    let mode: &'static str = match map.get("mode") {
        Some(Value::String(text)) => match text.as_str() {
            "precheck" => "precheck",
            "authority" => "authority",
            "config" => "config",
            "mapping" => "mapping",
            _ => {
                return Err(
                    "envelope mode must be precheck, authority, config, or mapping".to_string(),
                )
            }
        },
        _ => return Err("envelope mode is required and must be a string".to_string()),
    };
    let config = match map.get("config") {
        Some(config @ Value::Object(_)) => config.clone(),
        _ => return Err("envelope config is required and must be an object".to_string()),
    };
    // snapshot: required object for authority; optional object-or-null for
    // precheck; not consumed by config/mapping but still type-checked.
    let snapshot = match map.get("snapshot") {
        None | Some(Value::Null) => {
            if mode == "authority" {
                return Err("envelope snapshot is required for authority mode".to_string());
            }
            None
        }
        Some(snap @ Value::Object(_)) => Some(snap.clone()),
        Some(_) => return Err("envelope snapshot must be an object or null".to_string()),
    };
    // draft: required bool for authority; type-checked wherever present.
    let draft = match map.get("draft") {
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("envelope draft must be a boolean".to_string()),
        None => {
            if mode == "authority" {
                return Err("envelope draft is required for authority mode".to_string());
            }
            false
        }
    };
    let skip_authority_precheck = match map.get("skip_authority_precheck") {
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err("envelope skip_authority_precheck must be a boolean".to_string()),
        None => false,
    };
    let trusted = parse_trusted(map.get("trusted"), allow_trusted_injection)?;
    Ok(Envelope {
        mode,
        config,
        snapshot,
        draft,
        skip_authority_precheck,
        trusted,
    })
}

fn parse_trusted(
    raw: Option<&Value>,
    allow_trusted_injection: bool,
) -> Result<TrustedPins, String> {
    let mut trusted = TrustedPins::default();
    match raw {
        None | Some(Value::Null) => Ok(trusted),
        Some(_) if !allow_trusted_injection => {
            Err("envelope trusted requires the --allow-trusted-injection switch".to_string())
        }
        Some(Value::Object(map)) => {
            for (key, field_value) in map {
                match key.as_str() {
                    "helper_path" | "helper_sha256" | "signer_path" | "signer_sha256" => {
                        let Value::String(text) = field_value else {
                            return Err(format!("trusted.{key} must be a string"));
                        };
                        match key.as_str() {
                            "helper_path" => trusted.helper_path = text.clone(),
                            "helper_sha256" => trusted.helper_sha256 = text.clone(),
                            "signer_path" => trusted.signer_path = text.clone(),
                            _ => trusted.signer_sha256 = text.clone(),
                        }
                    }
                    "signer_bytes" => {
                        if !field_value.is_number() {
                            return Err("trusted.signer_bytes must be a number".to_string());
                        }
                        trusted.signer_bytes = field_value.clone();
                    }
                    other => return Err(format!("unknown trusted field: {other}")),
                }
            }
            Ok(trusted)
        }
        Some(_) => Err("envelope trusted must be an object or null".to_string()),
    }
}

pub fn run(args: &[String]) -> ExitCode {
    let mut allow_trusted_injection = false;
    let mut only_positional = false;
    for arg in args {
        if only_positional {
            return usage_error(&format!("unrecognized arguments: {arg}"));
        } else if arg == "--" {
            only_positional = true;
        } else if arg == "-h" || arg == "--help" {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        } else if arg == "--allow-trusted-injection" {
            allow_trusted_injection = true;
        } else if arg.starts_with('-') && arg.len() > 1 {
            // P-37: full long names only, no abbreviations.
            return usage_error(&format!("unrecognized arguments: {arg}"));
        } else {
            return usage_error(&format!("unrecognized arguments: {arg}"));
        }
    }
    let mut text = String::new();
    if std::io::stdin().read_to_string(&mut text).is_err() {
        return usage_error("failed to read stdin");
    }
    let envelope = match parse_envelope(&text, allow_trusted_injection) {
        Ok(envelope) => envelope,
        Err(detail) => return usage_error(&detail),
    };
    match envelope.mode {
        "precheck" => match precheck_authority(&envelope.config, envelope.snapshot.as_ref()) {
            Ok(Some(shas)) => {
                print_json(&OkOut {
                    ok: true,
                    mode: "precheck",
                    shas: Some(ShasOut::from(&shas)),
                    pointer_url: None,
                });
                ExitCode::SUCCESS
            }
            Ok(None) => {
                let source = envelope
                    .config
                    .as_object()
                    .and_then(|map| map.get("source_sha"))
                    .cloned()
                    .unwrap_or(Value::Null);
                print_json(&OkOut {
                    ok: true,
                    mode: "precheck",
                    shas: Some(ShasOut {
                        main: Value::Null,
                        tag: Value::Null,
                        source,
                        draft_target: Value::Null,
                    }),
                    pointer_url: None,
                });
                ExitCode::SUCCESS
            }
            Err(error) => fail("precheck", &error),
        },
        "authority" => {
            let snapshot = envelope
                .snapshot
                .expect("authority mode requires a snapshot");
            match validate_authority(&envelope.config, &snapshot, envelope.draft) {
                Ok(shas) => {
                    print_json(&OkOut {
                        ok: true,
                        mode: "authority",
                        shas: Some(ShasOut::from(&shas)),
                        pointer_url: None,
                    });
                    ExitCode::SUCCESS
                }
                Err(error) => fail("authority", &error),
            }
        }
        "config" => {
            match validate_config(
                &envelope.config,
                envelope.skip_authority_precheck,
                &envelope.trusted,
            ) {
                Ok(()) => {
                    print_json(&OkOut {
                        ok: true,
                        mode: "config",
                        shas: None,
                        pointer_url: None,
                    });
                    ExitCode::SUCCESS
                }
                Err(error) => fail("config", &error),
            }
        }
        _ => match validate_mapping(&envelope.config) {
            Ok(mapping) => {
                let pointer_url = mapping
                    .as_object()
                    .and_then(|map| map.get("pointer_url"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                print_json(&OkOut {
                    ok: true,
                    mode: "mapping",
                    shas: None,
                    pointer_url: Some(pointer_url),
                });
                ExitCode::SUCCESS
            }
            Err(error) => fail("mapping", &error),
        },
    }
}
