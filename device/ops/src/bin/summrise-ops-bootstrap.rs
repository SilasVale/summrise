//! Migration bridge for devices that predate `summrise-ops`.
//!
//! A 2.2.15 device has no `summrise-ops.exe`, and the MCP `files.write` request frame carries at
//! most 1 MiB, so the full binary cannot be uploaded in one call. This tiny binary is uploaded
//! once through `files.write`; the full binary is uploaded beside it in parts and this bridge
//! concatenates them into the final path, verifies the pinned SHA-256 and only then renames the
//! result into place. It is used only during the 2.2.15 -> 2.2.16 migration; the installer and
//! every steady-state operation use the full `summrise-ops.exe` directly.
//!
//! It has no dependencies beyond `std` and `sha2` so the bridge stays uploadable. It does not
//! download anything and starts no other program.
//!
//! ```text
//! summrise-ops-bootstrap --out PATH --sha256 HEX --part PATH [--part PATH ...] [--keep-parts]
//! ```
//!
//! Exit codes match `summrise-ops`: 0 done, 2 usage, 3 refused (missing part or hash mismatch),
//! 4 filesystem failure. One JSON object is printed to stdout.

use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use sha2::{Digest, Sha256};

const USAGE: &str = "usage: summrise-ops-bootstrap --out PATH --sha256 HEX --part PATH [--part PATH ...] [--keep-parts]";

struct Args {
    out: PathBuf,
    sha256: String,
    parts: Vec<PathBuf>,
    keep_parts: bool,
}

#[derive(Debug)]
enum BridgeError {
    Usage(String),
    Refused(String),
    Failure(String),
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn fail(error: &BridgeError) -> ExitCode {
    let (exit, code, message) = match error {
        BridgeError::Usage(message) => (2, "usage", message),
        BridgeError::Refused(message) => (3, "refused", message),
        BridgeError::Failure(message) => (4, "io_failure", message),
    };
    println!(
        "{{\"ok\":false,\"error\":{{\"code\":{},\"message\":{}}}}}",
        json_escape(code),
        json_escape(message)
    );
    ExitCode::from(exit)
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Args, BridgeError> {
    let mut out: Option<PathBuf> = None;
    let mut sha256: Option<String> = None;
    let mut parts: Vec<PathBuf> = Vec::new();
    let mut keep_parts = false;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--out" => {
                let value = iter
                    .next()
                    .ok_or_else(|| BridgeError::Usage("--out needs a path".to_owned()))?;
                out = Some(PathBuf::from(value));
            }
            "--sha256" => {
                let value = iter
                    .next()
                    .ok_or_else(|| BridgeError::Usage("--sha256 needs a hex digest".to_owned()))?;
                sha256 = Some(value);
            }
            "--part" => {
                let value = iter
                    .next()
                    .ok_or_else(|| BridgeError::Usage("--part needs a path".to_owned()))?;
                parts.push(PathBuf::from(value));
            }
            "--keep-parts" => keep_parts = true,
            "--help" | "-h" => return Err(BridgeError::Usage(USAGE.to_owned())),
            other => {
                return Err(BridgeError::Usage(format!(
                    "unknown argument {other:?}\n{USAGE}"
                )));
            }
        }
    }
    let out = out.ok_or_else(|| BridgeError::Usage(format!("--out is required\n{USAGE}")))?;
    let sha256 =
        sha256.ok_or_else(|| BridgeError::Usage(format!("--sha256 is required\n{USAGE}")))?;
    let sha256 = sha256.trim().to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(BridgeError::Usage(
            "--sha256 must be a 64-character hex digest".to_owned(),
        ));
    }
    if parts.is_empty() {
        return Err(BridgeError::Usage(format!(
            "at least one --part is required\n{USAGE}"
        )));
    }
    Ok(Args {
        out,
        sha256,
        parts,
        keep_parts,
    })
}

fn assemble(args: &Args) -> Result<(u64, usize), BridgeError> {
    let parent = args
        .out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = args
        .out
        .file_name()
        .ok_or_else(|| BridgeError::Usage("--out needs a file name".to_owned()))?;
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(".bootstrap.tmp");
    let tmp = parent.join(tmp_name);
    let _ = fs::remove_file(&tmp);

    let mut hash = Sha256::new();
    let mut bytes = 0u64;
    {
        let file = File::create(&tmp)
            .map_err(|e| BridgeError::Failure(format!("cannot create {}: {e}", tmp.display())))?;
        let mut writer = BufWriter::new(file);
        for part in &args.parts {
            let mut input = File::open(part).map_err(|e| {
                let _ = fs::remove_file(&tmp);
                BridgeError::Refused(format!("cannot read part {}: {e}", part.display()))
            })?;
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let read = input.read(&mut buffer).map_err(|e| {
                    let _ = fs::remove_file(&tmp);
                    BridgeError::Failure(format!("cannot read part {}: {e}", part.display()))
                })?;
                if read == 0 {
                    break;
                }
                hash.update(&buffer[..read]);
                bytes += read as u64;
                writer.write_all(&buffer[..read]).map_err(|e| {
                    let _ = fs::remove_file(&tmp);
                    BridgeError::Failure(format!("cannot write {}: {e}", tmp.display()))
                })?;
            }
        }
        writer
            .flush()
            .and_then(|_| writer.get_ref().sync_all())
            .map_err(|e| {
                let _ = fs::remove_file(&tmp);
                BridgeError::Failure(format!("cannot flush {}: {e}", tmp.display()))
            })?;
    }

    let actual = format!("{:x}", hash.finalize());
    if actual != args.sha256 {
        let _ = fs::remove_file(&tmp);
        return Err(BridgeError::Refused(format!(
            "assembled SHA-256 {actual} does not match the pinned {}",
            args.sha256
        )));
    }
    fs::rename(&tmp, &args.out).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        BridgeError::Failure(format!(
            "cannot move {} into place at {}: {e}",
            tmp.display(),
            args.out.display()
        ))
    })?;
    let mut removed = 0usize;
    if !args.keep_parts {
        for part in &args.parts {
            if fs::remove_file(part).is_ok() {
                removed += 1;
            }
        }
    }
    Ok((bytes, removed))
}

fn run(args: Args) -> Result<(), BridgeError> {
    let (bytes, removed) = assemble(&args)?;
    println!(
        "{{\"ok\":true,\"path\":{},\"bytes\":{},\"sha256\":{},\"parts_removed\":{}}}",
        json_escape(&args.out.display().to_string()),
        bytes,
        json_escape(&args.sha256),
        removed
    );
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(error) => return fail(&error),
    };
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "summrise-ops-bootstrap-{}-{}-{tag}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn hex(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn args(tmp: &Path, parts: &[&Path], digest: &str) -> Args {
        Args {
            out: tmp.join("out").join("summrise-ops.exe"),
            sha256: digest.to_owned(),
            parts: parts.iter().map(|p| p.to_path_buf()).collect(),
            keep_parts: false,
        }
    }

    #[test]
    fn parts_are_assembled_verified_and_removed() {
        let tmp = TempDir::new("assemble");
        fs::create_dir_all(tmp.path().join("out")).unwrap();
        let a = tmp.path().join("a.part");
        let b = tmp.path().join("b.part");
        fs::write(&a, b"hello ").unwrap();
        fs::write(&b, b"world").unwrap();
        let content = b"hello world";
        let result = args(tmp.path(), &[&a, &b], &hex(content));
        assert_eq!(assemble(&result).unwrap(), (11, 2));
        assert_eq!(
            fs::read(tmp.path().join("out").join("summrise-ops.exe")).unwrap(),
            content
        );
        assert!(!a.exists() && !b.exists());
        assert!(!tmp
            .path()
            .join("out")
            .join(".summrise-ops.exe.bootstrap.tmp")
            .exists());
    }

    #[test]
    fn a_hash_mismatch_leaves_no_output_and_no_temp_file() {
        let tmp = TempDir::new("mismatch");
        fs::create_dir_all(tmp.path().join("out")).unwrap();
        let a = tmp.path().join("a.part");
        fs::write(&a, b"tampered").unwrap();
        let result = args(tmp.path(), &[&a], &hex(b"expected"));
        assert!(matches!(assemble(&result), Err(BridgeError::Refused(_))));
        assert!(!tmp.path().join("out").join("summrise-ops.exe").exists());
        assert!(!tmp
            .path()
            .join("out")
            .join(".summrise-ops.exe.bootstrap.tmp")
            .exists());
        assert!(
            a.exists(),
            "a refused assembly keeps the parts for inspection"
        );
    }

    #[test]
    fn a_missing_part_is_refused_and_keeps_the_rest() {
        let tmp = TempDir::new("missing");
        fs::create_dir_all(tmp.path().join("out")).unwrap();
        let a = tmp.path().join("a.part");
        let missing = tmp.path().join("missing.part");
        fs::write(&a, b"x").unwrap();
        let result = args(tmp.path(), &[&a, &missing], &hex(b"x"));
        assert!(matches!(assemble(&result), Err(BridgeError::Refused(_))));
        assert!(a.exists());
        assert!(!tmp.path().join("out").join("summrise-ops.exe").exists());
    }

    #[test]
    fn keep_parts_leaves_them_in_place() {
        let tmp = TempDir::new("keep");
        fs::create_dir_all(tmp.path().join("out")).unwrap();
        let a = tmp.path().join("a.part");
        fs::write(&a, b"content").unwrap();
        let mut result = args(tmp.path(), &[&a], &hex(b"content"));
        result.keep_parts = true;
        assert_eq!(assemble(&result).unwrap(), (7, 0));
        assert!(a.exists());
    }

    #[test]
    fn usage_errors_are_exit_two() {
        assert!(matches!(
            parse_args(["--out".to_owned(), "x".to_owned()].into_iter()),
            Err(BridgeError::Usage(_))
        ));
        assert!(matches!(
            parse_args(
                ["--out", "x", "--sha256", "nothex", "--part", "p"]
                    .map(str::to_owned)
                    .into_iter()
            ),
            Err(BridgeError::Usage(_))
        ));
        assert!(matches!(
            parse_args(
                [
                    "--out".to_owned(),
                    "x".to_owned(),
                    "--sha256".to_owned(),
                    "0".repeat(64)
                ]
                .into_iter()
            ),
            Err(BridgeError::Usage(_))
        ));
    }
}
