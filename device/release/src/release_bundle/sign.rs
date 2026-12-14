//! Signing and artifact verification primitives: `release_bundle/sign.rs`.
//!
//! Split from `release_bundle.rs`: the bodies are unchanged and the parent imports them
//! for the stage and verify commands.

use super::*;

/// Python `run()`: invoke the signer subprocess, 120s timeout, stdout trimmed on success and
/// `'{cmd} failed (exit {rc}): {stderr}'` on failure.
pub(super) fn run_signer(signer: &Path, command: &str, args: &[String]) -> Result<String> {
    let mut child = Command::new(signer)
        .arg(command)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_thread.join();
                    let _ = stderr_thread.join();
                    return fail(format!(
                        "Command '{} {}' timed out after 120 seconds",
                        signer.display(),
                        command
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    let code = status.code().unwrap_or(-1);
    require(
        code == 0,
        format!(
            "{command} failed (exit {code}): {}",
            String::from_utf8_lossy(&stderr).trim()
        ),
    )?;
    Ok(String::from_utf8_lossy(&stdout).trim().to_string())
}

pub(super) fn sign_sidecar(bundle: &BundleArgs, artifact: &str, seed: &Path) -> Result<()> {
    let out = bundle.out.join(artifact);
    run_signer(
        &bundle.signer,
        "sidecar",
        &[
            "--key-file".to_string(),
            path_text(seed),
            "--artifact".to_string(),
            path_text(&out),
            "--version".to_string(),
            bundle.version.clone(),
            "--channel".to_string(),
            bundle.channel.clone(),
            "--out".to_string(),
            path_text(&bundle.out.join(sidecar_name(artifact))),
        ],
    )?;
    Ok(())
}

pub(super) fn verify_artifact(bundle: &BundleArgs, artifact: &str, public_key: &str) -> Result<()> {
    run_signer(
        &bundle.signer,
        "verify-artifact",
        &[
            "--artifact".to_string(),
            path_text(&bundle.out.join(artifact)),
            "--sidecar".to_string(),
            path_text(&bundle.out.join(sidecar_name(artifact))),
            "--public-key".to_string(),
            public_key.to_string(),
            "--version".to_string(),
            bundle.version.clone(),
            "--channel".to_string(),
            bundle.channel.clone(),
        ],
    )?;
    Ok(())
}
