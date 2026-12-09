//! The broker's TLS listener and its persisted identity.
//!
//! The broker's control plane is plaintext by default ([`crate::broker`]). When
//! an operator gives it an identity file, the same router is served over TLS
//! 1.3 instead, and every client pins the broker's Ed25519 public key: there is
//! no CA, no hostname check and no expiry, so the certificate is only an
//! envelope for the key the client already trusts.
//!
//! The identity file is one hex-encoded 32-byte Ed25519 seed with an optional
//! trailing newline, owner-readable only on Unix - the same shape the device's
//! `identity.key` has. It is read, never implicitly minted: `mint_identity` is
//! the explicit one-shot that creates it.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use axum::Router;
use tokio::net::TcpListener;

use crate::endpoint;
use crate::keys::{hex_decode, hex_encode, Identity};

/// The ALPN the broker's HTTPS listener offers: HTTP/1.1 inside TLS.
pub const HTTP11_ALPN: &[u8] = b"http/1.1";

/// Why a broker identity file could not be read, minted or parsed.
#[derive(Debug)]
pub enum IdentityFileError {
    /// The file does not exist. A broker never mints one implicitly.
    Missing(PathBuf),
    /// The path is not a regular file (a directory, or a symlink to one).
    NotAFile(PathBuf),
    /// On Unix, the file has group or other permission bits.
    Insecure {
        /// The identity file.
        path: PathBuf,
        /// The permission bits that were found.
        mode: u32,
    },
    /// The file is not one hex-encoded 32-byte Ed25519 seed.
    Malformed {
        /// The identity file.
        path: PathBuf,
        /// What is wrong with its contents.
        detail: String,
    },
    /// A mint was asked to write a file that already exists.
    Exists(PathBuf),
    /// The file could not be read.
    Read {
        /// The identity file.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// The file could not be written.
    Write {
        /// The identity file.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
}

impl std::fmt::Display for IdentityFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(path) => write!(f, "the identity {} does not exist", path.display()),
            Self::NotAFile(path) => write!(
                f,
                "the identity {} is not a regular file",
                path.display()
            ),
            Self::Insecure { path, mode } => write!(
                f,
                "the identity {} is mode {mode:04o}; it is the broker's private key and must be 0600",
                path.display()
            ),
            Self::Malformed { path, detail } => {
                write!(f, "the identity {} is malformed: {detail}", path.display())
            }
            Self::Exists(path) => write!(f, "the identity {} already exists", path.display()),
            Self::Read { path, source } => {
                write!(f, "cannot read the identity {}: {source}", path.display())
            }
            Self::Write { path, source } => {
                write!(f, "cannot write the identity {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for IdentityFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } | Self::Write { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The broker's pin: its Ed25519 public key, 64 lowercase hex characters.
///
/// The pin is public. It is what every client puts in its configuration, and
/// it is the only thing a client trusts on this hop.
pub fn pin(identity: &Identity) -> String {
    identity.public_hex()
}

/// Read the identity file at `path`.
///
/// The file holds one hex-encoded 32-byte Ed25519 seed, with an optional
/// trailing newline. It must be a regular file (not a symlink, not a
/// directory) and, on Unix, readable only by its owner: a private key anyone
/// on the box can read is refused before its bytes are used.
pub fn load_identity(path: &Path) -> Result<Identity, IdentityFileError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(IdentityFileError::Missing(path.to_path_buf()));
        }
        Err(source) => {
            return Err(IdentityFileError::Read {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(IdentityFileError::NotAFile(path.to_path_buf()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(IdentityFileError::Insecure {
                path: path.to_path_buf(),
                mode,
            });
        }
    }
    let text = fs::read_to_string(path).map_err(|source| IdentityFileError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    parse_seed(path, &text)
}

/// Mint a fresh identity at `path` and return it.
///
/// The create is exclusive (`create_new`): a key that is already published as
/// the broker's pin is never replaced by a second one. On Unix the file is
/// created 0600 and it is flushed to disk before the pin is printed, so the
/// printed pin always names a key that survived a crash.
pub fn mint_identity(path: &Path) -> Result<Identity, IdentityFileError> {
    let identity = Identity::generate();
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|source| {
        if source.kind() == io::ErrorKind::AlreadyExists {
            IdentityFileError::Exists(path.to_path_buf())
        } else {
            IdentityFileError::Write {
                path: path.to_path_buf(),
                source,
            }
        }
    })?;
    writeln!(file, "{}", hex_encode(&identity.private_bytes()))
        .and_then(|()| file.sync_all())
        .map_err(|source| IdentityFileError::Write {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(identity)
}

/// Parse the file's text into an identity.
fn parse_seed(path: &Path, text: &str) -> Result<Identity, IdentityFileError> {
    let raw = hex_decode(text.trim()).map_err(|error| IdentityFileError::Malformed {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })?;
    let seed: [u8; 32] = raw
        .try_into()
        .map_err(|raw: Vec<u8>| IdentityFileError::Malformed {
            path: path.to_path_buf(),
            detail: format!("expected 32 bytes of seed, found {}", raw.len()),
        })?;
    Ok(Identity::from_private_bytes(seed))
}

/// Serve `router` over TLS 1.3 on `listener`, presenting `identity`.
///
/// Each accepted connection gets its own task: a TLS handshake, then HTTP/1.1
/// over the encrypted stream. A failed handshake or connection is dropped;
/// an accept error ends the loop. The plaintext [`crate::Broker::serve`] path
/// is a different function and does not change.
pub async fn serve_tls(
    listener: TcpListener,
    router: Router,
    identity: Identity,
) -> io::Result<()> {
    let config = endpoint::rustls_server_config_with_alpn(&identity, HTTP11_ALPN)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
    loop {
        let (stream, _peer) = listener.accept().await?;
        let acceptor = acceptor.clone();
        let router = router.clone();
        tokio::spawn(async move {
            let Ok(tls) = acceptor.accept(stream).await else {
                return;
            };
            let service = hyper::service::service_fn(
                move |request: hyper::Request<hyper::body::Incoming>| {
                    let router = router.clone();
                    async move {
                        tower::ServiceExt::oneshot(router, request.map(axum::body::Body::new)).await
                    }
                },
            );
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(hyper_util::rt::TokioIo::new(tls), service)
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::{Path, PathBuf};

    use crate::keys::Identity;

    /// A unique path under the system temporary directory: tests run in
    /// parallel and must not share a file.
    fn temp_path(tag: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "summrise-broker-tls-{tag}-{}-{unique}",
            std::process::id()
        ))
    }

    /// Remove the file at the end of the test, including on a panic.
    struct TempFile(PathBuf);

    impl TempFile {
        fn new(tag: &str) -> Self {
            Self(temp_path(tag))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0).or_else(|_| std::fs::remove_dir(&self.0));
        }
    }

    #[test]
    fn an_identity_round_trips_through_its_file() {
        let file = TempFile::new("round-trip");
        let minted = mint_identity(file.path()).expect("a fresh identity is minted");
        let loaded = load_identity(file.path()).expect("the minted identity loads");
        assert_eq!(
            pin(&minted),
            pin(&loaded),
            "the file is the identity, not a copy of it"
        );
    }

    #[test]
    fn a_second_mint_is_refused() {
        let file = TempFile::new("second-mint");
        mint_identity(file.path()).expect("the first mint succeeds");
        let error = mint_identity(file.path()).expect_err("a published key is never replaced");
        let message = error.to_string();
        assert!(
            message.contains("already exists"),
            "the refusal says the file exists: {message}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_group_readable_identity_is_refused() {
        use std::os::unix::fs::PermissionsExt;

        let file = TempFile::new("group-readable");
        mint_identity(file.path()).expect("a fresh identity is minted");
        std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o644))
            .expect("the mode is settable");
        let error = load_identity(file.path()).expect_err("a group-readable key is refused");
        let message = error.to_string();
        assert!(
            message.contains("644"),
            "the error names the mode: {message}"
        );
        assert!(
            message.contains("0600"),
            "the error names the required mode: {message}"
        );
    }

    #[test]
    fn a_missing_identity_is_refused() {
        let file = TempFile::new("missing");
        assert!(
            load_identity(file.path()).is_err(),
            "a broker never invents an identity it was not given"
        );
    }

    #[test]
    fn a_directory_identity_is_refused() {
        let directory = TempFile::new("directory");
        std::fs::create_dir(directory.path()).expect("the temporary directory is creatable");
        let error = load_identity(directory.path()).expect_err("an identity is a file");
        assert!(
            error.to_string().contains("regular file"),
            "the error says what it wants: {error}"
        );
    }

    #[test]
    fn the_pin_is_the_identitys_public_key_in_hex() {
        let identity = Identity::generate();
        let printed = pin(&identity);
        assert_eq!(printed, identity.public_hex());
        assert_eq!(printed.len(), 64);
        assert!(
            printed
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "the pin is lowercase hex: {printed}"
        );
    }
}
