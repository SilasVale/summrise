//! `summrise-device hostless-genesis <subcommand>` — the operator's executable migration and
//! anchor ceremony tool.
//!
//! The CLI is deliberately one-shot: it never binds a listener, never opens a mesh session and
//! never starts the hostless runtime. It reads only the paths named on the command line and
//! writes only the output paths (plus the hostless ledger on `import` and the offline backup on
//! `--retire-legacy`). Every command prints one JSON report to stdout; refusals print
//! `summrise-device: hostless-genesis <command>: <code>: <detail>` to stderr and exit 1; usage
//! errors exit 2; `rollback-check` exits 1 while still printing the report when any member still
//! carries 2.2.0 host-mode authority.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::{json, Value};

use crate::group::fence::GroupPolicy;

use super::anchor;
use super::bundle::{self, read_bundle, verify_bundle, ExportOptions};
use super::error::{MigrationError, Result};
use super::genesis::{self, read_genesis, ImportOptions};
use super::legacy;
use super::rollback;
use super::util;

/// One command outcome: the JSON report and the process exit code.
struct Outcome {
    /// The report is printed in full by the handler; the process only consumes the exit code.
    /// Kept so every handler returns a uniform outcome (and for future test assertions).
    #[allow(dead_code)]
    report: Value,
    exit: u8,
}

enum CliError {
    Usage(String),
    Refusal(MigrationError),
}

impl From<MigrationError> for CliError {
    fn from(error: MigrationError) -> Self {
        Self::Refusal(error)
    }
}

fn usage<T>(message: impl Into<String>) -> std::result::Result<T, CliError> {
    Err(CliError::Usage(message.into()))
}

const ROOT_HELP: &str = "\
summrise-device hostless-genesis <subcommand> [options]

Offline/one-shot migration and recovery-anchor tooling for the hostless group design.
It never binds a listener and never starts the hostless runtime.

Migration subcommands:
  export-bundle  --data <hub-data> (--allowlist <csv> | --allowlist-file <path>)
                 (--anchor-pubkey <64hex> | --anchor-file <path>) --out <bundle.json>
                 [--admins <csv>] [--min-admins <n>] [--materialize-legacy-scope]
                 [--allow-member-destructive <true|false>] [--invite-ttl-ms <ms>]
                 [--issuer <64hex>] [--host-key-file <path>] [--audit-db <path>]
                 [--require-audit] [--now-ms <ms>]
  verify-bundle  --bundle <bundle.json> --host-pubkey <64hex>
  prepare        --bundle <bundle.json> --host-pubkey <64hex> --out <genesis-unsigned.json>
                 [--genesis-nonce <64hex>] [--as-of-ms <ms>] [--now-ms <ms>]
  sign           --in <genesis.json> [--in <partial.json> ...] --host-pubkey <64hex>
                 [--key-file <identity.key> ...] --out <genesis.json> [--require-complete]
  build          --bundle <bundle.json> --host-pubkey <64hex>
                 --key-file <identity.key> [--key-file ...]
                 --out <genesis.json> [--genesis-nonce <64hex>] [--as-of-ms <ms>] [--now-ms <ms>]
  verify         --genesis <genesis.json> --host-pubkey <64hex> [--allow-incomplete]
  import         --genesis <genesis.json> --host-pubkey <64hex> --data <member-data>
                 [--identity-key <path>]
                 [--retire-legacy <offline-backup-dir>] [--now-ms <ms>]
  rollback-plan  --bundle <bundle.json> --genesis <genesis.json> --host-pubkey <64hex>
                 --data <member-data> [--out <rollback-plan.json>] [--now-ms <ms>]
  rollback-check --bundle <bundle.json> --genesis <genesis.json> --host-pubkey <64hex>
                 --data <member-data> [--data <member-data> ...]
  inspect        --data <data-dir>

Every bundle/genesis command requires --host-pubkey <64hex>: the old 2.2.0 host's device id
(control/group.json hub_device_id) pinned out of band before cutover. A bundle signed by any other
key, a swapped bundle, or pre-cutover/excluded metadata that differs from the admin-signed genesis
bundle binding is refused. export-bundle and import refuse while the old host's recorded
device.port is accepting connections; stop the 2.2.0 host first. rollback-check exits 1 while
printing the report when a data directory is missing, has no readable identity, or still carries
2.2.0 host-mode authority.

Offline recovery-anchor subcommands (run on the offline medium, never on a runtime device):
  anchor-keygen  --out <offline-dir>
  anchor-inspect --seed-file <anchor.seed>
  anchor-head    --data <synced-member-data> [--out <canonical-head.json>]
  anchor-sign    --fence <recovery-proposal.json> [--prev-fence <canonical-head.json>]
                 --seed-file <anchor.seed> --out <signed-recovery-fence.json>
  anchor-verify  --fence <signed-recovery-fence.json> [--prev-fence <canonical-head.json>]

Exit codes: 0 success; 1 refusal or invalid input; 2 usage error.
";

struct Args {
    values: BTreeMap<String, Vec<String>>,
    flags: BTreeSet<String>,
}

impl Args {
    fn one(&self, name: &str) -> std::result::Result<Option<String>, CliError> {
        match self.values.get(name).map(Vec::as_slice) {
            None | Some([]) => Ok(None),
            Some([value]) => Ok(Some(value.clone())),
            Some(_) => usage(format!("--{name} may be given at most once")),
        }
    }

    fn required(&self, name: &str) -> std::result::Result<String, CliError> {
        self.one(name)?
            .ok_or_else(|| CliError::Usage(format!("--{name} is required")))
    }

    fn many(&self, name: &str) -> Vec<String> {
        self.values.get(name).cloned().unwrap_or_default()
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.contains(name)
    }
}

fn parse_args(
    args: &[OsString],
    value_names: &[&str],
    flag_names: &[&str],
) -> std::result::Result<Args, CliError> {
    let mut values: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut flags: BTreeSet<String> = BTreeSet::new();
    let mut index = 0;
    while index < args.len() {
        let raw = args[index]
            .to_str()
            .ok_or_else(|| CliError::Usage("arguments must be valid UTF-8".to_owned()))?;
        if !raw.starts_with("--") {
            return usage(format!("unexpected positional argument {raw:?}"));
        }
        let (name, inline) = match raw[2..].split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (&raw[2..], None),
        };
        if value_names.contains(&name) {
            let value = match inline {
                Some(value) => value,
                None => {
                    index += 1;
                    let next = args
                        .get(index)
                        .ok_or_else(|| CliError::Usage(format!("--{name} needs a value")))?;
                    next.to_str()
                        .ok_or_else(|| CliError::Usage(format!("--{name} value must be UTF-8")))?
                        .to_owned()
                }
            };
            values.entry(name.to_owned()).or_default().push(value);
        } else if flag_names.contains(&name) {
            if inline.is_some() {
                return usage(format!("--{name} takes no value"));
            }
            flags.insert(name.to_owned());
        } else {
            return usage(format!("unknown option --{name}"));
        }
        index += 1;
    }
    Ok(Args { values, flags })
}

fn parse_u64(name: &str, raw: &str) -> std::result::Result<u64, CliError> {
    raw.trim()
        .parse::<u64>()
        .map_err(|_| CliError::Usage(format!("--{name} must be an unsigned integer")))
}

fn parse_usize(name: &str, raw: &str) -> std::result::Result<usize, CliError> {
    raw.trim()
        .parse::<usize>()
        .map_err(|_| CliError::Usage(format!("--{name} must be a non-negative integer")))
}

fn parse_bool(name: &str, raw: &str) -> std::result::Result<bool, CliError> {
    match raw.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => usage(format!("--{name} must be true or false")),
    }
}

fn now_or_arg(args: &Args) -> std::result::Result<u64, CliError> {
    match args.one("now-ms")? {
        Some(raw) => parse_u64("now-ms", &raw),
        None => Ok(util::now_ms()),
    }
}

/// The pinned old-host device id required by every bundle/genesis command.
///
/// Obtained out of band from the pre-cutover 2.2.0 `control/group.json` (`hub_device_id`) and
/// recorded with the cutover evidence; it is never read from the bundle being verified (a bundle
/// signed by a self-declared host key would otherwise authorize itself).
fn host_pubkey(args: &Args) -> std::result::Result<String, CliError> {
    let raw = args.required("host-pubkey")?;
    let trimmed = raw.trim();
    if !util::is_id(trimmed) {
        return usage(
            "--host-pubkey must be the old host's 64-lowercase-hex device id (control/group.json hub_device_id)",
        );
    }
    Ok(trimmed.to_owned())
}

fn print_json(value: &Value) -> std::result::Result<(), CliError> {
    let text = serde_json::to_string_pretty(value).map_err(|error| {
        CliError::Refusal(MigrationError::new("encode_failed", error.to_string()))
    })?;
    println!("{text}");
    Ok(())
}

fn cmd_export(args: &Args) -> std::result::Result<Outcome, CliError> {
    let data_dir = PathBuf::from(args.required("data")?);
    let out = PathBuf::from(args.required("out")?);
    let allowlist = match (args.one("allowlist")?, args.one("allowlist-file")?) {
        (Some(_), Some(_)) => {
            return usage("pass either --allowlist or --allowlist-file, not both");
        }
        (Some(csv), None) => bundle::split_id_list(&csv),
        (None, Some(path)) => bundle::parse_id_list_file(&PathBuf::from(path))?,
        (None, None) => {
            return Err(CliError::Refusal(MigrationError::new(
                "allowlist_required",
                "an explicit member allowlist is required (--allowlist or --allowlist-file); use the OPS-1 allowlist so stale rows stay out of the group",
            )))
        }
    };
    let anchor_pubkey = match (args.one("anchor-pubkey")?, args.one("anchor-file")?) {
        (Some(_), Some(_)) => {
            return usage("pass either --anchor-pubkey or --anchor-file, not both");
        }
        (Some(key), None) => key.trim().to_owned(),
        (None, Some(path)) => anchor::read_or_parse_pubkey_file(&PathBuf::from(path))?,
        (None, None) => {
            return Err(CliError::Refusal(MigrationError::new(
                "anchor_required",
                "the offline recovery anchor public key is required (--anchor-pubkey or --anchor-file); generate it with `anchor-keygen` on the offline medium",
            )))
        }
    };
    let admins = args.one("admins")?.map(|csv| bundle::split_id_list(&csv));
    let min_admins = match args.one("min-admins")? {
        Some(raw) => parse_usize("min-admins", &raw)?,
        None => 3,
    };
    let mut policy = GroupPolicy::default();
    if let Some(raw) = args.one("allow-member-destructive")? {
        policy.allow_member_destructive = parse_bool("allow-member-destructive", &raw)?;
    }
    if let Some(raw) = args.one("invite-ttl-ms")? {
        policy.invite_ttl_ms = parse_u64("invite-ttl-ms", &raw)?;
    }
    let now_ms = now_or_arg(args)?;
    let options = ExportOptions {
        data_dir: data_dir.clone(),
        allowlist,
        admins,
        anchor_pubkey,
        policy,
        min_admins,
        materialize_legacy_scope: args.flag("materialize-legacy-scope"),
        issuer: args.one("issuer")?,
        now_ms,
        host_key_file: args.one("host-key-file")?.map(PathBuf::from),
        audit_db: args.one("audit-db")?.map(PathBuf::from),
        require_audit: args.flag("require-audit"),
    };
    let exported = bundle::export_bundle(&options)?;
    bundle::write_bundle(&out, &exported)?;
    let report = verify_bundle(&exported, &exported.signature.signer)?;
    print_json(&json!({
        "status": "exported",
        "out": out.display().to_string(),
        "report": report,
        "excluded_tokens": exported.body.excluded_tokens.iter().map(|token| json!({
            "id": token.id,
            "name": token.name,
            "kind": token.kind,
            "reason": token.reason,
        })).collect::<Vec<_>>(),
        "materialized_legacy_scopes": exported.body.materialized_legacy_scopes,
        "pre_cutover_tokens": exported.body.pre_cutover_tokens.len(),
        "audit_db": exported.body.source.audit_db,
    }))?;
    Ok(Outcome {
        report: json!({"out": out.display().to_string()}),
        exit: 0,
    })
}

fn cmd_verify_bundle(args: &Args) -> std::result::Result<Outcome, CliError> {
    let path = PathBuf::from(args.required("bundle")?);
    let expected = host_pubkey(args)?;
    let report = genesis::verify_bundle_file(&path, &expected)?;
    print_json(
        &json!({"status": "valid", "bundle": path.display().to_string(), "report": report}),
    )?;
    Ok(Outcome {
        report: json!({"status": "valid"}),
        exit: 0,
    })
}

fn cmd_prepare(args: &Args) -> std::result::Result<Outcome, CliError> {
    let bundle_path = PathBuf::from(args.required("bundle")?);
    let out = PathBuf::from(args.required("out")?);
    let expected = host_pubkey(args)?;
    let nonce = args.one("genesis-nonce")?;
    let as_of_ms = match args.one("as-of-ms")? {
        Some(raw) => Some(parse_u64("as-of-ms", &raw)?),
        None => None,
    };
    let now_ms = now_or_arg(args)?;
    let bundle = read_bundle(&bundle_path)?;
    let prepared =
        genesis::prepare_genesis(&bundle, &expected, nonce.as_deref(), as_of_ms, now_ms)?;
    genesis::write_genesis(&out, &prepared)?;
    let report = genesis::verify_genesis(&prepared, &expected, false)?;
    print_json(&json!({
        "status": "prepared",
        "out": out.display().to_string(),
        "complete": false,
        "report": report,
        "required_signatures": prepared.fence.snapshot.admins.len(),
        "hint": "send this file to every genesis admin; each runs `sign --in <file> --key-file <identity.key> --out <partial>`; assemble with `sign --in ... --out <genesis.json>` or `build`",
    }))?;
    Ok(Outcome {
        report: json!({"out": out.display().to_string()}),
        exit: 0,
    })
}

fn cmd_sign(args: &Args) -> std::result::Result<Outcome, CliError> {
    let inputs_raw = args.many("in");
    if inputs_raw.is_empty() {
        return usage("at least one --in genesis file is required");
    }
    let out = PathBuf::from(args.required("out")?);
    let expected = host_pubkey(args)?;
    let key_files = args.many("key-file");
    let mut inputs = Vec::with_capacity(inputs_raw.len());
    for path in &inputs_raw {
        inputs.push(read_genesis(&PathBuf::from(path))?);
    }
    let mut keys = Vec::with_capacity(key_files.len());
    for path in &key_files {
        keys.push(genesis::read_admin_key(&PathBuf::from(path))?);
    }
    let signed = genesis::sign_genesis(&inputs, &expected, &keys, args.flag("require-complete"))?;
    genesis::write_genesis(&out, &signed)?;
    let report = genesis::verify_genesis(&signed, &expected, false)?;
    print_json(&json!({
        "status": if report.complete { "signed" } else { "partial" },
        "out": out.display().to_string(),
        "report": report,
    }))?;
    Ok(Outcome {
        report: json!({"out": out.display().to_string()}),
        exit: 0,
    })
}

fn cmd_build(args: &Args) -> std::result::Result<Outcome, CliError> {
    let bundle_path = PathBuf::from(args.required("bundle")?);
    let out = PathBuf::from(args.required("out")?);
    let expected = host_pubkey(args)?;
    let key_files = args.many("key-file");
    if key_files.is_empty() {
        return usage("at least one --key-file is required for build");
    }
    let nonce = args.one("genesis-nonce")?;
    let as_of_ms = match args.one("as-of-ms")? {
        Some(raw) => Some(parse_u64("as-of-ms", &raw)?),
        None => None,
    };
    let now_ms = now_or_arg(args)?;
    let bundle = read_bundle(&bundle_path)?;
    let mut keys = Vec::with_capacity(key_files.len());
    for path in &key_files {
        keys.push(genesis::read_admin_key(&PathBuf::from(path))?);
    }
    let genesis = genesis::build_genesis(
        &bundle,
        &expected,
        &keys,
        nonce.as_deref(),
        as_of_ms,
        now_ms,
    )?;
    genesis::write_genesis(&out, &genesis)?;
    let report = genesis::verify_genesis(&genesis, &expected, true)?;
    print_json(&json!({
        "status": "built",
        "out": out.display().to_string(),
        "report": report,
    }))?;
    Ok(Outcome {
        report: json!({"out": out.display().to_string()}),
        exit: 0,
    })
}

fn cmd_verify(args: &Args) -> std::result::Result<Outcome, CliError> {
    let path = PathBuf::from(args.required("genesis")?);
    let expected = host_pubkey(args)?;
    let genesis = read_genesis(&path)?;
    let report = genesis::verify_genesis(&genesis, &expected, !args.flag("allow-incomplete"))?;
    print_json(
        &json!({"status": "valid", "genesis": path.display().to_string(), "report": report}),
    )?;
    Ok(Outcome {
        report: json!({"status": "valid"}),
        exit: 0,
    })
}

fn cmd_import(args: &Args) -> std::result::Result<Outcome, CliError> {
    let genesis_path = PathBuf::from(args.required("genesis")?);
    let data_dir = PathBuf::from(args.required("data")?);
    let expected = host_pubkey(args)?;
    let genesis = read_genesis(&genesis_path)?;
    let options = ImportOptions {
        data_dir,
        identity_key_file: args.one("identity-key")?.map(PathBuf::from),
        retire_legacy: args.one("retire-legacy")?.map(PathBuf::from),
        now_ms: now_or_arg(args)?,
    };
    let report = genesis::import_genesis(&genesis, &expected, &options)?;
    print_json(&json!({"status": "imported", "report": report}))?;
    Ok(Outcome {
        report: json!({"status": "imported"}),
        exit: 0,
    })
}

fn cmd_rollback_plan(args: &Args) -> std::result::Result<Outcome, CliError> {
    let bundle_path = PathBuf::from(args.required("bundle")?);
    let genesis_path = PathBuf::from(args.required("genesis")?);
    let data_dir = PathBuf::from(args.required("data")?);
    let expected = host_pubkey(args)?;
    let now_ms = now_or_arg(args)?;
    let bundle = read_bundle(&bundle_path)?;
    let genesis = read_genesis(&genesis_path)?;
    let plan = rollback::build_rollback_plan(&bundle, &genesis, &expected, &data_dir, now_ms)?;
    let written = match args.one("out")? {
        Some(path) => {
            let path = PathBuf::from(path);
            rollback::write_rollback_plan(&path, &plan)?;
            Some(path.display().to_string())
        }
        None => None,
    };
    print_json(&json!({"written_to": written, "plan": plan}))?;
    Ok(Outcome {
        report: json!({"written_to": written}),
        exit: 0,
    })
}

fn cmd_rollback_check(args: &Args) -> std::result::Result<Outcome, CliError> {
    let bundle_path = PathBuf::from(args.required("bundle")?);
    let genesis_path = PathBuf::from(args.required("genesis")?);
    let expected = host_pubkey(args)?;
    let dirs: Vec<PathBuf> = args.many("data").into_iter().map(PathBuf::from).collect();
    if dirs.is_empty() {
        return usage("at least one --data directory is required");
    }
    let bundle = read_bundle(&bundle_path)?;
    let genesis = read_genesis(&genesis_path)?;
    let report = rollback::rollback_check(&dirs, &bundle, &genesis, &expected)?;
    let status = if report.clean { "clean" } else { "not_clean" };
    print_json(&json!({"status": status, "report": report}))?;
    let exit = if report.clean { 0 } else { 1 };
    Ok(Outcome {
        report: json!({"status": status}),
        exit,
    })
}

fn cmd_inspect(args: &Args) -> std::result::Result<Outcome, CliError> {
    let data_dir = PathBuf::from(args.required("data")?);
    let facts = legacy::inspect_legacy_facts(&data_dir);
    let (old_group, hostless_ledger) = legacy::authority_paths(&data_dir);
    print_json(&json!({
        "data_dir": data_dir.display().to_string(),
        "identity_id": facts.identity_id,
        "identity_error": facts.identity_error,
        "device_port": facts.device_port,
        "hostless_ledger": facts.hostless_state_present,
        "hostless_ledger_path": hostless_ledger.display().to_string(),
        "old_group_document": old_group.display().to_string(),
        "legacy": facts,
        "preserved": legacy::preserved_files(&data_dir),
    }))?;
    Ok(Outcome {
        report: json!({"status": "inspected"}),
        exit: 0,
    })
}

fn cmd_anchor_keygen(args: &Args) -> std::result::Result<Outcome, CliError> {
    let out = match (args.one("out")?, args.one("dir")?) {
        (Some(_), Some(_)) => return usage("pass either --out or --dir, not both"),
        (Some(path), None) | (None, Some(path)) => PathBuf::from(path),
        (None, None) => return usage("--out <offline-dir> is required"),
    };
    let report = anchor::keygen(&out)?;
    print_json(&json!({
        "status": "generated",
        "report": report,
        "warning": "anchor.seed is the offline root of recovery: keep it off every runtime device and make an offline backup; only anchor.pub travels to the bundle",
    }))?;
    Ok(Outcome {
        report: json!({"status": "generated"}),
        exit: 0,
    })
}

fn cmd_anchor_inspect(args: &Args) -> std::result::Result<Outcome, CliError> {
    let seed = PathBuf::from(args.required("seed-file")?);
    let report = anchor::inspect_seed(&seed)?;
    print_json(&json!({"status": "inspected", "report": report}))?;
    Ok(Outcome {
        report: json!({"status": "inspected"}),
        exit: 0,
    })
}

fn cmd_anchor_head(args: &Args) -> std::result::Result<Outcome, CliError> {
    let data = PathBuf::from(args.required("data")?);
    let head = anchor::canonical_head_from_ledger(&data, args.one("fence")?.as_deref())?;
    let written = match args.one("out")? {
        Some(path) => {
            let path = PathBuf::from(path);
            anchor::write_fence(&path, &head)?;
            Some(path.display().to_string())
        }
        None => None,
    };
    print_json(&json!({
        "status": "exported",
        "written_to": written,
        "head_fence": head.id,
        "generation": head.generation,
        "group_id": head.group_id,
        "epoch": head.snapshot.epoch,
        "members": head.snapshot.members,
        "admins": head.snapshot.admins,
    }))?;
    Ok(Outcome {
        report: json!({"head_fence": head.id}),
        exit: 0,
    })
}

fn cmd_anchor_sign(args: &Args) -> std::result::Result<Outcome, CliError> {
    let fence_path = PathBuf::from(args.required("fence")?);
    let seed_path = PathBuf::from(args.required("seed-file")?);
    let out = PathBuf::from(args.required("out")?);
    let prev_override = args.one("prev-fence")?.map(PathBuf::from);
    let (prev, proposal) = anchor::read_recovery_proposal(&fence_path, prev_override.as_deref())?;
    let (signed, report) = anchor::sign_recovery(&prev, &proposal, &seed_path)?;
    anchor::write_fence(&out, &signed)?;
    print_json(&json!({
        "status": "signed",
        "out": out.display().to_string(),
        "report": report,
        "hint": "deliver the signed recovery fence to members through slice 2/4's recovery import/merge path; the core re-validates the chain",
    }))?;
    Ok(Outcome {
        report: json!({"recovery_fence": signed.id}),
        exit: 0,
    })
}

fn cmd_anchor_verify(args: &Args) -> std::result::Result<Outcome, CliError> {
    let fence_path = PathBuf::from(args.required("fence")?);
    let prev_override = args.one("prev-fence")?.map(PathBuf::from);
    let (prev, signed) = anchor::read_recovery_proposal(&fence_path, prev_override.as_deref())?;
    let report = anchor::verify_recovery(&prev, &signed, None)?;
    print_json(&json!({"status": "valid", "report": report}))?;
    Ok(Outcome {
        report: json!({"status": "valid"}),
        exit: 0,
    })
}

fn dispatch(args: &[OsString]) -> std::result::Result<Outcome, CliError> {
    let Some(command) = args.first().and_then(|arg| arg.to_str()) else {
        return usage("missing subcommand; run `summrise-device hostless-genesis --help`");
    };
    let rest = &args[1..];
    if rest.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{ROOT_HELP}");
        return Ok(Outcome {
            report: json!({"status": "help"}),
            exit: 0,
        });
    }
    match command {
        "help" | "--help" | "-h" => {
            print!("{ROOT_HELP}");
            Ok(Outcome {
                report: json!({"status": "help"}),
                exit: 0,
            })
        }
        "export-bundle" => {
            let parsed = parse_args(
                rest,
                &[
                    "data",
                    "allowlist",
                    "allowlist-file",
                    "anchor-pubkey",
                    "anchor-file",
                    "admins",
                    "min-admins",
                    "allow-member-destructive",
                    "invite-ttl-ms",
                    "issuer",
                    "host-key-file",
                    "audit-db",
                    "now-ms",
                    "out",
                ],
                &["materialize-legacy-scope", "require-audit"],
            )?;
            cmd_export(&parsed)
        }
        "verify-bundle" => {
            let parsed = parse_args(rest, &["bundle", "host-pubkey"], &[])?;
            cmd_verify_bundle(&parsed)
        }
        "prepare" => {
            let parsed = parse_args(
                rest,
                &[
                    "bundle",
                    "host-pubkey",
                    "out",
                    "genesis-nonce",
                    "as-of-ms",
                    "now-ms",
                ],
                &[],
            )?;
            cmd_prepare(&parsed)
        }
        "sign" => {
            let parsed = parse_args(
                rest,
                &["in", "host-pubkey", "key-file", "out"],
                &["require-complete"],
            )?;
            cmd_sign(&parsed)
        }
        "build" => {
            let parsed = parse_args(
                rest,
                &[
                    "bundle",
                    "host-pubkey",
                    "key-file",
                    "out",
                    "genesis-nonce",
                    "as-of-ms",
                    "now-ms",
                ],
                &[],
            )?;
            cmd_build(&parsed)
        }
        "verify" => {
            let parsed = parse_args(rest, &["genesis", "host-pubkey"], &["allow-incomplete"])?;
            cmd_verify(&parsed)
        }
        "import" => {
            let parsed = parse_args(
                rest,
                &[
                    "genesis",
                    "host-pubkey",
                    "data",
                    "identity-key",
                    "retire-legacy",
                    "now-ms",
                ],
                &[],
            )?;
            cmd_import(&parsed)
        }
        "rollback-plan" => {
            let parsed = parse_args(
                rest,
                &["bundle", "genesis", "host-pubkey", "data", "now-ms", "out"],
                &[],
            )?;
            cmd_rollback_plan(&parsed)
        }
        "rollback-check" => {
            let parsed = parse_args(rest, &["bundle", "genesis", "host-pubkey", "data"], &[])?;
            cmd_rollback_check(&parsed)
        }
        "inspect" => {
            let parsed = parse_args(rest, &["data"], &[])?;
            cmd_inspect(&parsed)
        }
        "anchor-keygen" => {
            let parsed = parse_args(rest, &["out", "dir"], &[])?;
            cmd_anchor_keygen(&parsed)
        }
        "anchor-inspect" => {
            let parsed = parse_args(rest, &["seed-file"], &[])?;
            cmd_anchor_inspect(&parsed)
        }
        "anchor-head" => {
            let parsed = parse_args(rest, &["data", "out", "fence"], &[])?;
            cmd_anchor_head(&parsed)
        }
        "anchor-sign" => {
            let parsed = parse_args(rest, &["fence", "prev-fence", "seed-file", "out"], &[])?;
            cmd_anchor_sign(&parsed)
        }
        "anchor-verify" => {
            let parsed = parse_args(rest, &["fence", "prev-fence"], &[])?;
            cmd_anchor_verify(&parsed)
        }
        other => usage(format!(
            "unknown subcommand {other:?}; run `summrise-device hostless-genesis --help`"
        )),
    }
}

/// Dispatch `hostless-genesis` when the process was invoked with that subcommand.
///
/// `main` calls this before any other one-shot; a different first argument returns `None` so
/// normal device startup is untouched.
pub fn one_shot(args: &[OsString]) -> Option<ExitCode> {
    let first = args.first()?.to_str()?;
    if first != "hostless-genesis" {
        return None;
    }
    let rest = &args[1..];
    let command = rest
        .first()
        .and_then(|arg| arg.to_str())
        .unwrap_or("")
        .to_owned();
    match dispatch(rest) {
        Ok(outcome) => {
            // The rollback-check report was printed by its handler; the exit code carries the
            // verdict so scripts can gate on it.
            Some(ExitCode::from(outcome.exit))
        }
        Err(CliError::Usage(message)) => {
            eprintln!("summrise-device: hostless-genesis: usage error: {message}");
            eprintln!("run `summrise-device hostless-genesis --help` for usage");
            Some(ExitCode::from(2))
        }
        Err(CliError::Refusal(error)) => {
            eprintln!(
                "summrise-device: hostless-genesis {}: {}: {}",
                if command.is_empty() {
                    "<none>"
                } else {
                    &command
                },
                error.code,
                error.detail
            );
            Some(ExitCode::from(1))
        }
    }
}

// Keep the explicit `Result` import used by the handlers' signatures in one place.
#[allow(dead_code)]
fn _result_alias_check<T>(value: Result<T>) -> Result<T> {
    value
}
