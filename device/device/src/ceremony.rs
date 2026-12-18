//! The offline custody ceremony CLI: one-shot subkey key generation, holder-side certificate
//! signing, and the stopped-hub epoch bump.
//!
//! Every mode runs before serving, touches no network and prints no secret: seed files are read
//! from and written to owner-only files, never argv or stdout; the public key and the epoch are
//! the only custody facts printed. Exit `0` is success; exit `2` is a usage error or a closed
//! refusal (the code is printed once). The exact operator commands live in `docs/OPERATIONS.md`
//! and the M6 runbook.
//!
//! - `--subkey-init --epoch N --key-out <seed> [--pub-out <pub>]`: generate a fresh Ed25519
//!   epoch-subkey seed, refuse an existing seed file, print or write its public key.
//! - `--sign-subkey --root-key-file <seed> --epoch N --subkey-public-key <64hex>
//!   [--issued-at-ms <ms>] --out <cert.json>`: the holder's offline step; signs the epoch
//!   certificate with the root seed (which never leaves the holder) and writes the public cert.
//! - `--control-bump-epoch --data <data> --expect-epoch N`: with the hub **stopped**, take
//!   `control.lock`, verify the store is bound to this hub at epoch N, chain-check the configured
//!   N+1 subkey certificate under the floor, persist `grant_epoch = N + 1` and its audit row.
//!   It starts no listener; the next hub start opens at N + 1 and publishes the new control fact.
//! - `--set-workspace-mesh --data <data> (--broker <URL> --pin <hex> [--pin <hex>] | --clear)`:
//!   with the hub **stopped**, take `control.lock`, verify the store is bound to this hub, run
//!   `Workspace::set_mesh` (the mesh crate's broker/pin policy, at most two pins) or
//!   `Workspace::clear_mesh`, persist `workspace.json` and its `workspace.mesh` audit row. The
//!   actor is the workspace's own admin principal; no root anchor, subkey chain or epoch check
//!   is needed. It starts no listener and prints the public broker/pins only.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ed25519_dalek::{SigningKey, VerifyingKey};
use rand_core::{OsRng, RngCore};

use crate::config::role_file::RoleOverrides;
use crate::config::{
    Role, RoleConfig, ROLE_FLAG, ROOT_PUBLIC_KEY_FILE_FLAG, SUBKEY_CERTIFICATE_FILE_FLAG,
    SUBKEY_KEY_FILE_FLAG, SUBKEY_MIN_EPOCH_FLAG,
};

/// The one-shot modes this module owns.
pub(crate) const SUBKEY_INIT_FLAG: &str = "--subkey-init";
/// The holder-side offline certificate signing mode.
pub(crate) const SIGN_SUBKEY_FLAG: &str = "--sign-subkey";
/// The stopped-hub offline epoch bump mode.
pub(crate) const CONTROL_BUMP_EPOCH_FLAG: &str = "--control-bump-epoch";
/// The stopped-hub offline workspace mesh record mode.
pub(crate) const SET_WORKSPACE_MESH_FLAG: &str = "--set-workspace-mesh";

/// The four ceremony modes, in the order `--help` lists them.
const MODES: [&str; 4] = [
    SUBKEY_INIT_FLAG,
    SIGN_SUBKEY_FLAG,
    CONTROL_BUMP_EPOCH_FLAG,
    SET_WORKSPACE_MESH_FLAG,
];

/// Whether the invocation names one of the one-shot ceremony modes. Checked before the serving
/// configuration is parsed: a ceremony never serves and never needs `--install`.
pub(crate) fn is_ceremony(args: &[OsString]) -> bool {
    args.first()
        .and_then(|argument| argument.to_str())
        .is_some_and(|mode| MODES.contains(&mode))
}

/// Why one ceremony mode refused. `Display` carries the closed code exactly once for a refusal
/// (the usage variant prints the operator-facing sentence only).
#[derive(Debug)]
enum CeremonyError {
    /// A flag is missing, unknown or malformed.
    Usage(String),
    /// A named refusal: closed code plus detail that never repeats the code or a secret.
    Refused { code: &'static str, detail: String },
}

impl CeremonyError {
    fn usage(detail: impl Into<String>) -> Self {
        CeremonyError::Usage(detail.into())
    }

    fn refused(code: &'static str, detail: impl Into<String>) -> Self {
        CeremonyError::Refused {
            code,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for CeremonyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CeremonyError::Usage(detail) => f.write_str(detail),
            CeremonyError::Refused { code, detail } => write!(f, "{code}: {detail}"),
        }
    }
}

impl std::error::Error for CeremonyError {}

/// The process entry's ceremony dispatch: parse one mode, print its one result line (or the
/// refusal) and map that to the process exit code (`0` ok, `2` refused/usage).
pub(crate) async fn ceremony_main(args: &[OsString]) -> ExitCode {
    let mode = args
        .first()
        .and_then(|argument| argument.to_str())
        .unwrap_or_default();
    let result = match mode {
        SUBKEY_INIT_FLAG => subkey_init(&args[1..]),
        SIGN_SUBKEY_FLAG => sign_subkey(&args[1..]),
        CONTROL_BUMP_EPOCH_FLAG => control_bump_epoch(&args[1..]).await,
        SET_WORKSPACE_MESH_FLAG => set_workspace_mesh(&args[1..]).await,
        _ => Err(CeremonyError::usage(
            "unknown ceremony mode (expected --subkey-init, --sign-subkey, --control-bump-epoch \
             or --set-workspace-mesh)",
        )),
    };
    match result {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("summrise-device: {error}");
            ExitCode::from(2)
        }
    }
}

/// The `--help` text: the ceremony and hub-custody flags an operator needs, with no secrets and
/// no serving flags that would hide the one-shot modes. `m6-runbook.md` C4 greps it for
/// `subkey|epoch|cert`.
pub(crate) fn help_text() -> String {
    [
        "summrise-device — the Summrise device runtime",
        "",
        "usage:",
        "  summrise-device --install <dir> --data <dir> [serving flags]",
        "  summrise-device --subkey-init --epoch <N> --key-out <file> [--pub-out <file>]",
        "  summrise-device --sign-subkey --root-key-file <seed> --epoch <N> --subkey-public-key <64hex> [--issued-at-ms <ms>] --out <cert.json>",
        "  summrise-device --control-bump-epoch --data <data> --expect-epoch <N>",
        "  summrise-device --set-workspace-mesh --data <data> --broker <URL> --pin <hex> [--pin <hex>]",
        "  summrise-device --set-workspace-mesh --data <data> --clear",
        "  summrise-device --designate-hub --data <data>",
        "  summrise-device --login-link <entry-origin> --data <data>",
        "  summrise-device --enroll <hub-url> <code>",
        "",
        "custody and ceremony flags:",
        "  --subkey-init                 generate a fresh epoch subkey seed (0600) and print or write its public key; refuses an existing key file",
        "  --sign-subkey                 holder-side offline step: sign the epoch subkey certificate with the root seed; never prints the seed",
        "  --control-bump-epoch          stopped-hub offline bump N -> N+1 under control.lock; prints the new epoch",
        "  --set-workspace-mesh          stopped-hub offline workspace mesh record write under control.lock; prints broker and pins",
        "  --broker <URL>                mesh broker origin for --set-workspace-mesh (https needs a pin; plaintext only loopback/private)",
        "  --pin <hex>                   broker public key for --set-workspace-mesh (64 lowercase hex; repeat for a rotation, max 2)",
        "  --clear                       clear the workspace mesh record with --set-workspace-mesh (no --broker/--pin)",
        "  --epoch <N>                   epoch for --subkey-init and --sign-subkey (>= 1)",
        "  --key-out <file>              the new subkey seed file (0600, must not exist)",
        "  --pub-out <file>              write the subkey public key to a file instead of only stdout",
        "  --root-key-file <seed>        the holder's offline root seed (owner-only); read, never printed",
        "  --subkey-public-key <64hex>   the public key the holder signs into the certificate",
        "  --issued-at-ms <ms>           certificate issue time in Unix milliseconds (default: now)",
        "  --out <cert.json>             the certificate JSON file to write (0600)",
        "  --expect-epoch <N>            the epoch the stopped hub store must currently carry",
        "  --data <data>                 the hub's data directory (role.json, control/, identity.key, secrets/)",
        "",
        "hub-only custody flags:",
        "  --root-public-key-file <file> configured workspace root anchor (64 lowercase hex); wins over role.json and is cross-checked against a real build pin",
        "  --subkey-key-file <file>      epoch subkey seed file override (dev/test)",
        "  --subkey-certificate-file <file>  epoch subkey certificate override (dev/test)",
        "  --subkey-min-epoch <N>        accepted epoch floor override (dev/test)",
        "  --designate-hub               bind an existing control store to this hub's node id and exit",
        "  --login-link <entry-origin>  mint a two-minute one-time login code for the hub entry and print the URL",
    ]
    .join("\n")
}

/// Handle stdout `--help` and the one-shot ceremony modes before any serving configuration is
/// parsed. `None` means this invocation is not a help/ceremony one: the caller continues to the
/// other modes and the serving start. A returned exit code ends the process with no listener.
pub(crate) async fn one_shot(args: &[OsString]) -> Option<ExitCode> {
    if matches!(
        args.first().and_then(|argument| argument.to_str()),
        Some("--help" | "-h" | "help")
    ) {
        println!("{}", help_text());
        return Some(ExitCode::SUCCESS);
    }
    // The hostless migration/anchor tooling is a one-shot namespace before serving: it never
    // binds a listener and does not touch the running 2.2.0 runtime paths.
    if let Some(exit) = crate::group::migration::cli::one_shot(args) {
        return Some(exit);
    }
    if is_ceremony(args) {
        return Some(ceremony_main(args).await);
    }
    None
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn parse_public_key(text: &str) -> Result<VerifyingKey, CeremonyError> {
    let raw = decode_hex_32(text.trim()).ok_or_else(|| {
        CeremonyError::usage("--subkey-public-key must be one 64-lowercase-hex Ed25519 public key")
    })?;
    if raw == [0u8; 32] {
        return Err(CeremonyError::usage(
            "--subkey-public-key is the all-zero placeholder, not an Ed25519 public key",
        ));
    }
    VerifyingKey::from_bytes(&raw)
        .map_err(|_| CeremonyError::usage("--subkey-public-key is not an Ed25519 public key point"))
}

fn parse_u64(flag: &str, value: &OsString) -> Result<u64, CeremonyError> {
    value
        .to_str()
        .and_then(|text| text.parse::<u64>().ok())
        .ok_or_else(|| CeremonyError::usage(format!("{flag} must be a non-negative integer")))
}

fn parse_epoch(flag: &str, value: &OsString) -> Result<u64, CeremonyError> {
    let epoch = parse_u64(flag, value)?;
    if epoch == 0 {
        return Err(CeremonyError::usage(format!(
            "{flag} must be at least 1; epoch 0 is the legacy root-only workspace and has no \
             subkey epoch"
        )));
    }
    Ok(epoch)
}

fn take_value(
    iter: &mut std::slice::Iter<'_, OsString>,
    flag: &str,
) -> Result<OsString, CeremonyError> {
    iter.next()
        .cloned()
        .ok_or_else(|| CeremonyError::usage(format!("{flag} needs a value")))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Write a new owner-only file, refusing an existing one: the key-out rule.
fn write_private_new(path: &Path, text: &str) -> Result<(), CeremonyError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => CeremonyError::refused(
            "key_exists",
            format!(
                "refusing to overwrite existing file {}; choose a fresh --key-out",
                path.display()
            ),
        ),
        _ => CeremonyError::refused(
            "key_write_failed",
            format!("cannot create {}: {error}", path.display()),
        ),
    })?;
    file.write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|error| {
            CeremonyError::refused(
                "key_write_failed",
                format!("cannot write {}: {error}", path.display()),
            )
        })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(
            |error| {
                CeremonyError::refused(
                    "key_write_failed",
                    format!("cannot set 0600 on {}: {error}", path.display()),
                )
            },
        )?;
    }
    Ok(())
}

/// Write a public file (a public key or certificate) with mode 0600, replacing an existing one.
fn write_public_0600(path: &Path, text: &str, code: &'static str) -> Result<(), CeremonyError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|error| {
        CeremonyError::refused(code, format!("cannot create {}: {error}", path.display()))
    })?;
    file.write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|error| {
            CeremonyError::refused(code, format!("cannot write {}: {error}", path.display()))
        })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(
            |error| {
                CeremonyError::refused(
                    code,
                    format!("cannot set 0600 on {}: {error}", path.display()),
                )
            },
        )?;
    }
    Ok(())
}

/// Read one owner-only seed file (64 lowercase hex, optional trailing newline). A missing,
/// unreadable, loose or malformed file is a distinct closed refusal; the seed is never printed.
fn read_private_seed(
    path: &Path,
    read_code: &'static str,
    malformed_code: &'static str,
) -> Result<[u8; 32], CeremonyError> {
    let metadata = std::fs::metadata(path).map_err(|error| {
        CeremonyError::refused(
            read_code,
            format!("cannot read root key file {}: {error}", path.display()),
        )
    })?;
    if !metadata.is_file() {
        return Err(CeremonyError::refused(
            read_code,
            format!("{} is not a regular file", path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(CeremonyError::refused(
                "subkey_seed_permissions",
                format!(
                    "root key file {} has mode {mode:04o}; it must be owner-only (0600)",
                    path.display()
                ),
            ));
        }
    }
    let bytes = std::fs::read(path).map_err(|error| {
        CeremonyError::refused(
            read_code,
            format!("cannot read root key file {}: {error}", path.display()),
        )
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        CeremonyError::refused(
            malformed_code,
            format!("root key file {} is not UTF-8 hex", path.display()),
        )
    })?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    let seed = decode_hex_32(text).ok_or_else(|| {
        CeremonyError::refused(
            malformed_code,
            format!(
                "root key file {} must contain one 64-lowercase-hex Ed25519 seed",
                path.display()
            ),
        )
    })?;
    if seed == [0u8; 32] {
        return Err(CeremonyError::refused(
            malformed_code,
            format!(
                "root key file {} is the all-zero placeholder",
                path.display()
            ),
        ));
    }
    Ok(seed)
}

/// `--subkey-init --epoch N --key-out <seed> [--pub-out <pub>]`.
fn subkey_init(args: &[OsString]) -> Result<String, CeremonyError> {
    let mut epoch: Option<u64> = None;
    let mut key_out: Option<PathBuf> = None;
    let mut pub_out: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let text = argument
            .to_str()
            .ok_or_else(|| CeremonyError::usage("arguments must be UTF-8"))?;
        match text {
            "--epoch" => {
                epoch = Some(parse_epoch(text, &take_value(&mut iter, text)?)?);
            }
            "--key-out" => key_out = Some(PathBuf::from(take_value(&mut iter, text)?)),
            "--pub-out" => pub_out = Some(PathBuf::from(take_value(&mut iter, text)?)),
            other => {
                return Err(CeremonyError::usage(format!(
                    "unexpected argument '{other}' (usage: summrise-device --subkey-init --epoch \
                     <N> --key-out <file> [--pub-out <file>])"
                )))
            }
        }
    }
    let epoch = epoch.ok_or_else(|| CeremonyError::usage("--subkey-init needs --epoch <N>"))?;
    let key_out =
        key_out.ok_or_else(|| CeremonyError::usage("--subkey-init needs --key-out <file>"))?;
    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let public = SigningKey::from_bytes(&seed).verifying_key();
    let public_hex = hex(public.as_bytes());
    write_private_new(&key_out, &format!("{}\n", hex(&seed)))?;
    if let Some(pub_out) = &pub_out {
        write_public_0600(
            pub_out,
            &format!("{public_hex}\n"),
            "public_key_write_failed",
        )?;
        Ok(format!(
            "subkey-init: epoch={epoch} public_key={public_hex} key_out={} pub_out={}",
            key_out.display(),
            pub_out.display()
        ))
    } else {
        Ok(public_hex)
    }
}

/// `--sign-subkey --root-key-file <seed> --epoch N --subkey-public-key <64hex>
/// [--issued-at-ms <ms>] --out <cert.json>`.
fn sign_subkey(args: &[OsString]) -> Result<String, CeremonyError> {
    let mut root_key_file: Option<PathBuf> = None;
    let mut epoch: Option<u64> = None;
    let mut subkey_public_key: Option<String> = None;
    let mut issued_at_ms: Option<u64> = None;
    let mut out: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let text = argument
            .to_str()
            .ok_or_else(|| CeremonyError::usage("arguments must be UTF-8"))?;
        match text {
            "--root-key-file" => {
                root_key_file = Some(PathBuf::from(take_value(&mut iter, text)?));
            }
            "--epoch" => {
                epoch = Some(parse_epoch(text, &take_value(&mut iter, text)?)?);
            }
            "--subkey-public-key" => {
                let value = take_value(&mut iter, text)?;
                subkey_public_key = Some(
                    value
                        .to_str()
                        .ok_or_else(|| CeremonyError::usage("--subkey-public-key must be UTF-8"))?
                        .trim()
                        .to_owned(),
                );
            }
            "--issued-at-ms" => {
                issued_at_ms = Some(parse_u64(text, &take_value(&mut iter, text)?)?);
            }
            "--out" => out = Some(PathBuf::from(take_value(&mut iter, text)?)),
            other => {
                return Err(CeremonyError::usage(format!(
                    "unexpected argument '{other}' (usage: summrise-device --sign-subkey \
                     --root-key-file <seed> --epoch <N> --subkey-public-key <64hex> \
                     [--issued-at-ms <ms>] --out <cert.json>)"
                )))
            }
        }
    }
    let root_key_file = root_key_file
        .ok_or_else(|| CeremonyError::usage("--sign-subkey needs --root-key-file <seed>"))?;
    let epoch = epoch.ok_or_else(|| CeremonyError::usage("--sign-subkey needs --epoch <N>"))?;
    let subkey_public_key = subkey_public_key
        .ok_or_else(|| CeremonyError::usage("--sign-subkey needs --subkey-public-key <64hex>"))?;
    let out = out.ok_or_else(|| CeremonyError::usage("--sign-subkey needs --out <cert.json>"))?;
    if out == root_key_file {
        return Err(CeremonyError::usage(
            "--out must not name the --root-key-file: the certificate never replaces the root seed",
        ));
    }
    let subkey = parse_public_key(&subkey_public_key)?;
    let root_seed = read_private_seed(
        &root_key_file,
        "subkey_seed_unreadable",
        "subkey_seed_malformed",
    )?;
    let issued_at_ms = issued_at_ms.unwrap_or_else(now_ms);
    let certificate = summrise_protocol::sign_subkey(
        &SigningKey::from_bytes(&root_seed),
        epoch,
        &subkey,
        issued_at_ms,
    );
    let mut json = serde_json::to_string_pretty(&certificate.to_value()).map_err(|_| {
        CeremonyError::refused(
            "certificate_write_failed",
            "cannot serialize the certificate",
        )
    })?;
    json.push('\n');
    write_public_0600(&out, &json, "certificate_write_failed")?;
    Ok(format!(
        "sign-subkey: epoch={epoch} public_key={} issued_at_ms={issued_at_ms} out={}",
        hex(subkey.as_bytes()),
        out.display()
    ))
}

/// `--control-bump-epoch --data <data> --expect-epoch <N>`, plus the hub custody dev flags the
/// role file otherwise supplies. The hub must be stopped; the lock is authoritative.
async fn control_bump_epoch(args: &[OsString]) -> Result<String, CeremonyError> {
    let mut data: Option<PathBuf> = None;
    let mut expect_epoch: Option<u64> = None;
    let mut overrides = RoleOverrides::default();
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let text = argument
            .to_str()
            .ok_or_else(|| CeremonyError::usage("arguments must be UTF-8"))?;
        match text {
            "--data" => data = Some(PathBuf::from(take_value(&mut iter, text)?)),
            "--expect-epoch" => {
                expect_epoch = Some(parse_u64(text, &take_value(&mut iter, text)?)?)
            }
            ROOT_PUBLIC_KEY_FILE_FLAG => {
                overrides.root_public_key_file = Some(PathBuf::from(take_value(&mut iter, text)?));
            }
            SUBKEY_KEY_FILE_FLAG => {
                overrides.subkey_key_file = Some(PathBuf::from(take_value(&mut iter, text)?));
            }
            SUBKEY_CERTIFICATE_FILE_FLAG => {
                overrides.subkey_certificate_file =
                    Some(PathBuf::from(take_value(&mut iter, text)?));
            }
            SUBKEY_MIN_EPOCH_FLAG => {
                overrides.subkey_min_epoch = Some(parse_u64(text, &take_value(&mut iter, text)?)?);
            }
            ROLE_FLAG => {
                let raw = take_value(&mut iter, text)?;
                let role = raw
                    .to_str()
                    .and_then(Role::parse)
                    .ok_or_else(|| CeremonyError::usage("--role must be hub or node"))?;
                overrides.role = Some(role);
            }
            other => {
                return Err(CeremonyError::usage(format!(
                    "unexpected argument '{other}' (usage: summrise-device --control-bump-epoch \
                     --data <data> --expect-epoch <N>)"
                )))
            }
        }
    }
    let data =
        data.ok_or_else(|| CeremonyError::usage("--control-bump-epoch needs --data <data>"))?;
    let expect_epoch = expect_epoch
        .ok_or_else(|| CeremonyError::usage("--control-bump-epoch needs --expect-epoch <N>"))?;
    let role_config = RoleConfig::resolve(&data, overrides)
        .map_err(|error| CeremonyError::usage(format!("the role facts are unusable: {error}")))?;
    if role_config.role != Role::Hub {
        return Err(CeremonyError::usage(
            "requires the hub role: write <data>/role.json with \"role\": \"hub\" or pass --role hub",
        ));
    }
    if !data.join(crate::identity::IDENTITY_FILE).is_file() {
        return Err(CeremonyError::refused(
            "hub_identity_unusable",
            format!(
                "{} has no {}; the store cannot be bound to this hub",
                data.display(),
                crate::identity::IDENTITY_FILE
            ),
        ));
    }
    let identity = crate::identity::load_or_mint(&data).map_err(|error| {
        CeremonyError::refused(
            "hub_identity_unusable",
            format!("the device identity cannot be used: {error}"),
        )
    })?;
    let hub_node_id = identity.public_hex();
    let now = crate::http::now_ms().max(0) as u64;
    // The same floor the serving hub opens under: the configured/process floor plus the
    // persisted pin file's floor (read-only here; the serving boot installs it).
    let persisted = crate::node::load_or_seed(&data, &identity, None, now)
        .map_err(|error| CeremonyError::refused(error.code(), error.to_string()))?;
    let mut control = crate::hub::control_config_from_role(&data, &role_config);
    control.subkey.min_epoch = control.subkey.min_epoch.max(persisted.floor);
    let build_pin = crate::hub::build_root_pin().map_err(|error| match error {
        crate::hub::HubError::Refused { code, detail } => CeremonyError::refused(code, detail),
        crate::hub::HubError::Usage(detail) => CeremonyError::usage(detail),
    })?;
    let root_key = control
        .load_root_anchor(build_pin)
        .map_err(|error| CeremonyError::refused(error.code(), error.to_string()))?;
    let audit = crate::hub::DeviceControlAudit::new(&data);
    let bump = summrise_control::offline::bump_epoch_offline(
        &control.control_dir,
        &control,
        &hub_node_id,
        &root_key,
        expect_epoch,
        &audit,
        now,
    )
    .await
    .map_err(|error| CeremonyError::refused(error.code(), error.to_string()))?;
    Ok(format!(
        "control bump-epoch: workspace={} hub={} epoch {} -> {}",
        bump.workspace, bump.hub, bump.from_epoch, bump.to_epoch
    ))
}

/// `--set-workspace-mesh --data <data> --broker <URL> --pin <hex> [--pin <hex>]`, or
/// `--set-workspace-mesh --data <data> --clear`. The hub must be stopped; the lock is
/// authoritative. No root anchor or epoch check applies: this is the workspace's mesh record,
/// not custody.
async fn set_workspace_mesh(args: &[OsString]) -> Result<String, CeremonyError> {
    let mut data: Option<PathBuf> = None;
    let mut broker: Option<String> = None;
    let mut pins: Vec<String> = Vec::new();
    let mut clear = false;
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let text = argument
            .to_str()
            .ok_or_else(|| CeremonyError::usage("arguments must be UTF-8"))?;
        match text {
            "--data" => data = Some(PathBuf::from(take_value(&mut iter, text)?)),
            "--broker" => {
                let value = take_value(&mut iter, text)?;
                broker = Some(
                    value
                        .to_str()
                        .ok_or_else(|| CeremonyError::usage("--broker must be UTF-8"))?
                        .trim()
                        .to_owned(),
                );
            }
            "--pin" => {
                let value = take_value(&mut iter, text)?;
                pins.push(
                    value
                        .to_str()
                        .ok_or_else(|| CeremonyError::usage("--pin must be UTF-8"))?
                        .trim()
                        .to_owned(),
                );
            }
            "--clear" => clear = true,
            other => {
                return Err(CeremonyError::usage(format!(
                    "unexpected argument '{other}' (usage: summrise-device --set-workspace-mesh \
                     --data <data> --broker <URL> --pin <hex> [--pin <hex>] | --clear)"
                )))
            }
        }
    }
    let data =
        data.ok_or_else(|| CeremonyError::usage("--set-workspace-mesh needs --data <data>"))?;
    if clear {
        if broker.is_some() || !pins.is_empty() {
            return Err(CeremonyError::usage(
                "--clear cannot be combined with --broker or --pin",
            ));
        }
    } else {
        if broker.as_deref().is_none_or(str::is_empty) {
            return Err(CeremonyError::usage(
                "--set-workspace-mesh needs --broker <URL>",
            ));
        }
        if pins.is_empty() {
            return Err(CeremonyError::usage(
                "--set-workspace-mesh needs at least one --pin <hex>",
            ));
        }
    }
    let role_config = RoleConfig::resolve(&data, RoleOverrides::default())
        .map_err(|error| CeremonyError::usage(format!("the role facts are unusable: {error}")))?;
    if role_config.role != Role::Hub {
        return Err(CeremonyError::usage(
            "requires the hub role: write <data>/role.json with \"role\": \"hub\"",
        ));
    }
    if !data.join(crate::identity::IDENTITY_FILE).is_file() {
        return Err(CeremonyError::refused(
            "hub_identity_unusable",
            format!(
                "{} has no {}; the store cannot be bound to this hub",
                data.display(),
                crate::identity::IDENTITY_FILE
            ),
        ));
    }
    let identity = crate::identity::load_or_mint(&data).map_err(|error| {
        CeremonyError::refused(
            "hub_identity_unusable",
            format!("the device identity cannot be used: {error}"),
        )
    })?;
    let hub_node_id = identity.public_hex();
    let now = crate::http::now_ms().max(0) as u64;
    // Only the control directory is needed: the mesh record is admin state, not custody, so no
    // root anchor load, subkey chain check or pin-floor resolution runs here (and a hub with a
    // missing/stale certificate can still receive its mesh record while stopped).
    let control = crate::hub::control_config_from_role(&data, &role_config);
    let audit = crate::hub::DeviceControlAudit::new(&data);
    if clear {
        let cleared = summrise_control::offline::clear_mesh_offline(
            &control.control_dir,
            &hub_node_id,
            &audit,
            now,
        )
        .await
        .map_err(|error| CeremonyError::refused(error.code(), error.to_string()))?;
        if cleared.cleared {
            Ok(format!(
                "workspace mesh clear: workspace={} hub={} cleared=true broker={} pins={}",
                cleared.workspace,
                cleared.hub,
                cleared.broker.as_deref().unwrap_or(""),
                cleared.pins.join(",")
            ))
        } else {
            Ok(format!(
                "workspace mesh clear: workspace={} hub={} cleared=false",
                cleared.workspace, cleared.hub
            ))
        }
    } else {
        let broker = broker.expect("checked above");
        let outcome = summrise_control::offline::set_mesh_offline(
            &control.control_dir,
            &hub_node_id,
            &broker,
            &pins,
            &audit,
            now,
        )
        .await
        .map_err(|error| CeremonyError::refused(error.code(), error.to_string()))?;
        Ok(format!(
            "workspace mesh set: workspace={} hub={} broker={} pins={}",
            outcome.workspace,
            outcome.hub,
            outcome.broker,
            outcome.pins.join(",")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_four_ceremony_modes_are_recognized_before_serving() {
        for mode in MODES {
            assert!(is_ceremony(&args(&[mode])));
        }
        assert!(!is_ceremony(&args(&["--designate-hub"])));
        assert!(!is_ceremony(&args(&[
            "--install",
            "/opt/s",
            "--data",
            "/var/lib/s"
        ])));
        assert!(!is_ceremony(&[]));
    }

    #[test]
    fn help_lists_every_ceremony_and_custody_flag() {
        let help = help_text();
        for needle in [
            "--subkey-init",
            "--sign-subkey",
            "--control-bump-epoch",
            "--set-workspace-mesh",
            "--broker",
            "--pin",
            "--clear",
            "--epoch",
            "--root-public-key-file",
            "--subkey-certificate-file",
            "--issued-at-ms",
            "--expect-epoch",
            "--designate-hub",
            "--login-link",
        ] {
            assert!(help.contains(needle), "help names {needle}: {help}");
        }
        // The runbook's C4 verification greps these three case-insensitively.
        for needle in ["subkey", "epoch", "cert"] {
            assert!(
                help.to_ascii_lowercase().contains(needle),
                "help contains {needle}"
            );
        }
    }

    #[tokio::test]
    async fn set_workspace_mesh_refuses_missing_or_contradictory_arguments_before_touching_data() {
        // No data path: the usage error names the missing required flag, never a secret.
        let error = set_workspace_mesh(&args(&[]))
            .await
            .expect_err("--data is required");
        assert!(error.to_string().contains("--data"));
        let error = set_workspace_mesh(&args(&["--data", "/nonexistent"]))
            .await
            .expect_err("--broker is required for a set");
        assert!(error.to_string().contains("--broker"));
        let error = set_workspace_mesh(&args(&["--data", "/nonexistent", "--broker", "https://x"]))
            .await
            .expect_err("at least one --pin is required for a set");
        assert!(error.to_string().contains("--pin"));
        let error = set_workspace_mesh(&args(&[
            "--data",
            "/nonexistent",
            "--broker",
            "https://x",
            "--pin",
            "aa",
            "--pin",
            "bb",
        ]))
        .await
        .expect_err("a node role is refused before a record write");
        assert!(
            error.to_string().contains("requires the hub role"),
            "{error}"
        );
        let error = set_workspace_mesh(&args(&[
            "--data",
            "/nonexistent",
            "--clear",
            "--broker",
            "https://x",
        ]))
        .await
        .expect_err("--clear cannot carry a broker");
        assert!(error.to_string().contains("--clear cannot be combined"));
        let error =
            set_workspace_mesh(&args(&["--data", "/nonexistent", "--clear", "--pin", "aa"]))
                .await
                .expect_err("--clear cannot carry pins");
        assert!(error.to_string().contains("--clear cannot be combined"));
        let error = set_workspace_mesh(&args(&["--data", "/nonexistent", "--bogus"]))
            .await
            .expect_err("unknown flags are usage");
        assert!(error.to_string().contains("unexpected argument '--bogus'"));
    }

    #[test]
    fn subkey_init_refuses_epoch_zero_and_missing_arguments_without_touching_key_out() {
        let dir = crate::test_support::TempDir::new("ceremony-usage");
        let key_out = dir.join("epoch-0.seed");
        let error = subkey_init(&args(&[
            "--epoch",
            "0",
            "--key-out",
            key_out.to_str().expect("utf8"),
        ]))
        .expect_err("epoch 0 is refused");
        assert!(matches!(error, CeremonyError::Usage(_)));
        assert!(!key_out.exists(), "a refused init writes no seed file");

        let error = subkey_init(&args(&["--epoch", "1"])).expect_err("--key-out is required");
        assert!(error.to_string().contains("--key-out"));
        let error = subkey_init(&args(&["--key-out", "x"])).expect_err("--epoch is required");
        assert!(error.to_string().contains("--epoch"));
    }

    #[test]
    fn subkey_init_writes_a_private_seed_refuses_an_existing_one_and_prints_only_the_public_key() {
        let dir = crate::test_support::TempDir::new("ceremony-init");
        let key_out = dir.join("epoch-1.seed");
        let public = subkey_init(&args(&[
            "--epoch",
            "1",
            "--key-out",
            key_out.to_str().expect("utf8"),
        ]))
        .expect("a fresh key-out initializes");
        let seed_text = std::fs::read_to_string(&key_out).expect("the seed file exists");
        let seed = decode_hex_32(seed_text.trim()).expect("the seed is 64 hex");
        let expected = hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes());
        assert_eq!(public, expected, "stdout is the 64-hex public key");
        assert!(
            !public.contains(&seed_text.trim().to_owned()),
            "the seed never appears on stdout"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&key_out)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the seed file is owner-only");
        }

        // An existing key-out is never overwritten.
        let before = std::fs::read(&key_out).expect("seed bytes");
        let error = subkey_init(&args(&[
            "--epoch",
            "1",
            "--key-out",
            key_out.to_str().expect("utf8"),
        ]))
        .expect_err("an existing key-out refuses");
        assert_eq!(
            error.to_string(),
            format!(
                "key_exists: refusing to overwrite existing file {}; choose a fresh --key-out",
                key_out.display()
            )
        );
        assert_eq!(std::fs::read(&key_out).expect("seed bytes"), before);

        // With --pub-out the public key is written there and the summary line names it.
        let key_two = dir.join("epoch-2.seed");
        let pub_two = dir.join("epoch-2.pub");
        let line = subkey_init(&args(&[
            "--epoch",
            "2",
            "--key-out",
            key_two.to_str().expect("utf8"),
            "--pub-out",
            pub_two.to_str().expect("utf8"),
        ]))
        .expect("a fresh pub-out initializes");
        let pub_text = std::fs::read_to_string(&pub_two).expect("the pub file exists");
        let pub_two_hex = pub_text.trim().to_owned();
        assert_eq!(pub_two_hex.len(), 64);
        assert!(
            line.contains(&format!("public_key={pub_two_hex}")),
            "{line}"
        );
        assert!(line.contains("epoch=2"), "{line}");
    }

    #[test]
    fn sign_subkey_signs_a_verifiable_certificate_and_never_prints_the_root_seed() {
        let dir = crate::test_support::TempDir::new("ceremony-sign");
        let root_seed = [0x31u8; 32];
        let root_file = dir.join("root.seed");
        std::fs::write(&root_file, format!("{}\n", hex(&root_seed))).expect("root seed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&root_file, std::fs::Permissions::from_mode(0o600))
                .expect("0600");
        }
        let subkey = SigningKey::from_bytes(&[0x32u8; 32]);
        let subkey_hex = hex(subkey.verifying_key().as_bytes());
        let out = dir.join("epoch-1.cert.json");
        let line = sign_subkey(&args(&[
            "--root-key-file",
            root_file.to_str().expect("utf8"),
            "--epoch",
            "1",
            "--subkey-public-key",
            &subkey_hex,
            "--issued-at-ms",
            "1700000000000",
            "--out",
            out.to_str().expect("utf8"),
        ]))
        .expect("the holder signs");
        assert!(
            !line.contains(&hex(&root_seed)),
            "never prints the root seed"
        );
        assert!(line.contains("epoch=1"), "{line}");
        assert!(line.contains(&subkey_hex), "{line}");
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&out).expect("cert file"))
                .expect("cert json");
        let certificate = summrise_protocol::SubkeyCertificate::from_value(&value)
            .expect("the certificate shape");
        assert_eq!(certificate.epoch, 1);
        assert_eq!(certificate.public_key, subkey_hex);
        assert_eq!(certificate.issued_at_ms, 1_700_000_000_000);
        let chained = certificate
            .verify_chain(
                &SigningKey::from_bytes(&root_seed).verifying_key(),
                1,
                1,
                1_700_000_001_000,
            )
            .expect("the certificate chains to the root");
        assert_eq!(chained, subkey.verifying_key());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&out)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the certificate is owner-only");
        }
    }

    #[test]
    fn sign_subkey_refuses_loose_or_malformed_root_seed_and_a_bad_public_key() {
        let dir = crate::test_support::TempDir::new("ceremony-sign-bad");
        let subkey = SigningKey::from_bytes(&[0x32u8; 32]);
        let subkey_hex = hex(subkey.verifying_key().as_bytes());
        let out = dir.join("cert.json");

        let malformed = dir.join("malformed.seed");
        std::fs::write(&malformed, "not-a-seed").expect("file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&malformed, std::fs::Permissions::from_mode(0o600))
                .expect("0600");
            let loose = dir.join("loose.seed");
            std::fs::write(&loose, format!("{}\n", hex(&[0x31u8; 32]))).expect("file");
            std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o644)).expect("0644");
            let error = sign_subkey(&args(&[
                "--root-key-file",
                loose.to_str().expect("utf8"),
                "--epoch",
                "1",
                "--subkey-public-key",
                &subkey_hex,
                "--out",
                out.to_str().expect("utf8"),
            ]))
            .expect_err("a loose root seed refuses");
            assert_eq!(
                error.to_string().split(':').next(),
                Some("subkey_seed_permissions")
            );
        }
        let error = sign_subkey(&args(&[
            "--root-key-file",
            malformed.to_str().expect("utf8"),
            "--epoch",
            "1",
            "--subkey-public-key",
            &subkey_hex,
            "--out",
            out.to_str().expect("utf8"),
        ]))
        .expect_err("a malformed root seed refuses");
        assert!(
            error.to_string().starts_with("subkey_seed_malformed: "),
            "{error}"
        );
        assert!(!out.exists(), "a refused sign writes no certificate");

        let good_root = dir.join("root.seed");
        std::fs::write(&good_root, format!("{}\n", hex(&[0x31u8; 32]))).expect("file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&good_root, std::fs::Permissions::from_mode(0o600))
                .expect("0600");
        }
        let error = sign_subkey(&args(&[
            "--root-key-file",
            good_root.to_str().expect("utf8"),
            "--epoch",
            "1",
            "--subkey-public-key",
            "zz",
            "--out",
            out.to_str().expect("utf8"),
        ]))
        .expect_err("a malformed public key refuses");
        assert!(error.to_string().contains("--subkey-public-key"), "{error}");
        assert!(!out.exists());
    }
}
