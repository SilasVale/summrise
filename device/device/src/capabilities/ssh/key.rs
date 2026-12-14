//! The SSH credentials: reading the private key and proving it (or a password) to the server.

use std::path::Path;
use std::sync::Arc;

use russh::client::Handle;
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg};

use super::handler::ClientHandler;
use super::types::{Auth, SshError};

/// Load an OpenSSH private key, tolerating the line endings a Windows editor writes.
///
/// The canary proved this matters: `ssh-keygen` on the same Windows machine the device runs on writes
/// CRLF, and `russh`'s own loader reads the file itself and refuses the trailing `\r` — so the key an
/// operator had just generated on that box was the one key the device would not accept. Normalising
/// the line endings before parsing is the whole fix; the file's bytes stay untouched on disk.
fn load_private_key(path: &Path) -> Result<PrivateKey, String> {
    let bytes = std::fs::read(path).map_err(|_| "the key file is not readable".to_owned())?;
    let text = String::from_utf8(bytes)
        .map_err(|_| "the key file is not UTF-8 text; an OpenSSH private key is".to_owned())?;
    let normalized = text.replace("\r\n", "\n");
    PrivateKey::from_openssh(&normalized)
        .map_err(|_| "the file is not a readable OpenSSH private key".to_owned())
}

/// The private key `auth` names, loaded before a socket exists.
///
/// An unreadable path is a configuration error, not a connection attempt; the error deliberately
/// has no path in it.
pub(super) fn private_key(auth: &Auth) -> Result<Option<PrivateKeyWithHashAlg>, SshError> {
    match auth {
        Auth::Password { .. } => Ok(None),
        Auth::Key { path } => {
            if !path.is_absolute() {
                return Err(SshError::Key {
                    message: "the key path is not absolute".to_owned(),
                });
            }
            let key = load_private_key(path).map_err(|message| SshError::Key { message })?;
            Ok(Some(PrivateKeyWithHashAlg::new(Arc::new(key), None)))
        }
    }
}

/// Prove `auth` to the server; a rejection is the typed authentication refusal.
pub(super) async fn authenticate(
    handle: &mut Handle<ClientHandler>,
    host: &str,
    user: &str,
    auth: &Auth,
    private_key: Option<PrivateKeyWithHashAlg>,
) -> Result<(), SshError> {
    match auth {
        Auth::Password { password } => {
            let answer = handle
                .authenticate_password(user, password)
                .await
                .map_err(|error| SshError::Authentication {
                    host: host.to_owned(),
                    reason: error.to_string(),
                })?;
            if !answer.success() {
                return Err(SshError::Authentication {
                    host: host.to_owned(),
                    reason: "the password was rejected".to_owned(),
                });
            }
        }
        Auth::Key { .. } => {
            let key = private_key.expect("the key was loaded before the connection");
            let answer = handle
                .authenticate_publickey(user, key)
                .await
                .map_err(|error| SshError::Authentication {
                    host: host.to_owned(),
                    reason: error.to_string(),
                })?;
            if !answer.success() {
                return Err(SshError::Authentication {
                    host: host.to_owned(),
                    reason: "the public key was rejected".to_owned(),
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key written with CRLF — which is what `ssh-keygen` on Windows produces — is accepted. The
    /// canary refused exactly such a key with "not a readable OpenSSH private key".
    #[test]
    fn a_key_written_with_windows_line_endings_is_accepted() {
        let dir = std::env::temp_dir().join(format!("summrise-ssh-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("key");
        let fixture = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\nQyNTUxOQAAACBt73PrmwidvDpkFRqERBt32N10DpRHCdVrn+3JSnTDQgAAAJANTEDWDUxA\n1gAAAAtzc2gtZWQyNTUxOQAAACBt73PrmwidvDpkFRqERBt32N10DpRHCdVrn+3JSnTDQg\nAAAEDgQZV+5PjjydkZGmJv72AZxNt0ZfdW3Yt8XrTZFWwJqG3vc+ubCJ28OmQVGoREG3fY\n3XQOlEcJ1Wuf7clKdMNCAAAAB2ZpeHR1cmUBAgMEBQY=\n-----END OPENSSH PRIVATE KEY-----\n";
        let crlf = fixture.replace("\n", "\r\n");
        std::fs::write(&path, crlf.as_bytes()).expect("write the CRLF key");
        let loaded = load_private_key(&path).expect("a CRLF OpenSSH key loads");
        assert_eq!(loaded.algorithm(), russh::keys::Algorithm::Ed25519);
        std::fs::remove_dir_all(&dir).ok();
    }
}
