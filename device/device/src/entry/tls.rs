//! TLS for the public entry door: PEM loading, a key/certificate match check, the server
//! configuration and the leaf's SPKI digest.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
use sha2::{Digest, Sha256};

/// What a loaded certificate and key give the door.
#[derive(Debug)]
pub(crate) struct LoadedTls {
    /// The server configuration the acceptor is built from.
    pub(crate) config: Arc<ServerConfig>,
    /// SHA-256 of the leaf certificate's SubjectPublicKeyInfo: the value the identity document
    /// signs and the page pins.
    pub(crate) spki_sha256: [u8; 32],
}

/// Why the certificate or key could not be used.
#[derive(Debug)]
pub enum TlsError {
    /// The certificate file could not be read or parsed.
    Certificate {
        /// The path as configured.
        path: PathBuf,
        /// The parse or I/O error.
        detail: String,
    },
    /// The key file could not be read or parsed.
    Key {
        /// The path as configured.
        path: PathBuf,
        /// The parse or I/O error.
        detail: String,
    },
    /// The certificate file holds no certificate.
    NoCertificate {
        /// The path as configured.
        path: PathBuf,
    },
    /// The key file holds no private key.
    NoKey {
        /// The path as configured.
        path: PathBuf,
    },
    /// The private key does not belong to the leaf certificate.
    KeyMismatch,
    /// The leaf certificate is not a DER structure this build can read.
    MalformedCertificate,
    /// The key file is readable by someone other than its owner.
    InsecureKey {
        /// The path as configured.
        path: PathBuf,
        /// What the mode check saw.
        detail: String,
    },
}

impl std::fmt::Display for TlsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TlsError::Certificate { path, detail } => {
                write!(
                    f,
                    "cannot use the TLS certificate {}: {detail}",
                    path.display()
                )
            }
            TlsError::Key { path, detail } => {
                write!(f, "cannot use the TLS key {}: {detail}", path.display())
            }
            TlsError::NoCertificate { path } => {
                write!(
                    f,
                    "the TLS certificate {} holds no certificate",
                    path.display()
                )
            }
            TlsError::NoKey { path } => {
                write!(f, "the TLS key {} holds no private key", path.display())
            }
            TlsError::KeyMismatch => {
                write!(f, "the TLS private key does not match the leaf certificate")
            }
            TlsError::MalformedCertificate => {
                write!(f, "the leaf certificate is not a readable DER structure")
            }
            TlsError::InsecureKey { path, detail } => write!(
                f,
                "the TLS key {} is not private to its owner: {detail}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for TlsError {}

/// The PEM certificate chain, leaf first.
fn certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    let pem = std::fs::read(path).map_err(|error| TlsError::Certificate {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })?;
    let chain: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut &pem[..])
        .collect::<Result<_, _>>()
        .map_err(|error| TlsError::Certificate {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
    if chain.is_empty() {
        return Err(TlsError::NoCertificate {
            path: path.to_path_buf(),
        });
    }
    Ok(chain)
}

/// The first private key in the PEM file.
fn private_key(path: &Path) -> Result<PrivateKeyDer<'static>, TlsError> {
    let pem = std::fs::read(path).map_err(|error| TlsError::Key {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })?;
    rustls_pemfile::private_key(&mut &pem[..])
        .map_err(|error| TlsError::Key {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?
        .ok_or_else(|| TlsError::NoKey {
            path: path.to_path_buf(),
        })
}

/// Load the certificate and key into a server configuration.
///
/// The key is checked against the leaf certificate here, at startup: a door that accepted a
/// mismatched pair would fail every handshake later, in the field, instead of refusing to start.
pub(crate) fn load(cert_path: &Path, key_path: &Path) -> Result<LoadedTls, TlsError> {
    verify_private_key(key_path)?;
    let chain = certificates(cert_path)?;
    let key = private_key(key_path)?;
    let spki_sha256 = spki_sha256(chain[0].as_ref())?;
    let mut config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|error| match error {
            rustls::Error::InconsistentKeys(_) => TlsError::KeyMismatch,
            other => TlsError::Certificate {
                path: cert_path.to_path_buf(),
                detail: other.to_string(),
            },
        })?;
    // One HTTP version behind the door: the page and the identity document are HTTP/1.1, and no
    // client is offered a protocol the router does not speak.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(LoadedTls {
        config: Arc::new(config),
        spki_sha256,
    })
}

/// Refuse a key file another user could read: it is the door's whole identity.
///
/// The same rule `entry.json` already follows, applied to the file it names: `0600` on Unix, a
/// protected DACL on Windows. A key the operator made world-readable is a startup refusal, not a
/// warning, because a public listener with a stolen key is every request forged.
fn verify_private_key(path: &Path) -> Result<(), TlsError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .map_err(|error| TlsError::Key {
                path: path.to_path_buf(),
                detail: error.to_string(),
            })?
            .permissions()
            .mode()
            & 0o777;
        if mode & 0o077 != 0 {
            return Err(TlsError::InsecureKey {
                path: path.to_path_buf(),
                detail: format!("mode {mode:04o}; it must be 0600"),
            });
        }
    }
    #[cfg(windows)]
    {
        summrise_winsec::verify(path).map_err(|detail| TlsError::InsecureKey {
            path: path.to_path_buf(),
            detail,
        })?;
    }
    Ok(())
}

/// SHA-256 of the leaf certificate's SubjectPublicKeyInfo.
///
/// The page pins this value, so it must be the key the TLS session really presented: it is read
/// from the configured leaf certificate itself, not from the key file.
pub(crate) fn spki_sha256(certificate_der: &[u8]) -> Result<[u8; 32], TlsError> {
    let mut at = 0;
    let (_, certificate) = der_element(certificate_der, &mut at)?;
    let mut at = 0;
    let (_, tbs_certificate) = der_element(certificate, &mut at)?;
    let mut at = 0;
    let mut version_seen = false;
    let mut index = 0;
    loop {
        let (full, _) = der_element(tbs_certificate, &mut at)?;
        // version [0] EXPLICIT is optional; it is not one of the six counted members.
        if !version_seen && full.first() == Some(&0xa0) {
            version_seen = true;
            continue;
        }
        version_seen = true;
        // serialNumber, signature, issuer, validity, subject, subjectPublicKeyInfo
        if index == 5 {
            return Ok(Sha256::digest(full).into());
        }
        index += 1;
    }
}

/// One DER TLV: the full bytes (tag and length included) and the value.
fn der_element<'a>(input: &'a [u8], at: &mut usize) -> Result<(&'a [u8], &'a [u8]), TlsError> {
    let start = *at;
    input.get(*at).ok_or(TlsError::MalformedCertificate)?;
    *at += 1;
    let first = *input.get(*at).ok_or(TlsError::MalformedCertificate)?;
    *at += 1;
    let length = if first & 0x80 == 0 {
        usize::from(first)
    } else {
        let bytes = usize::from(first & 0x7f);
        if bytes == 0 || bytes > 4 {
            return Err(TlsError::MalformedCertificate);
        }
        let mut length = 0usize;
        for _ in 0..bytes {
            let byte = *input.get(*at).ok_or(TlsError::MalformedCertificate)?;
            *at += 1;
            length = (length << 8) | usize::from(byte);
        }
        length
    };
    let end = at
        .checked_add(length)
        .ok_or(TlsError::MalformedCertificate)?;
    let value = input.get(*at..end).ok_or(TlsError::MalformedCertificate)?;
    *at = end;
    Ok((&input[start..end], value))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::entry::test_support;

    /// **THE DOOR SPEAKS TLS AND SERVES THE PAGE.** A client that trusts the fixture walks the
    /// handshake and gets the operator page, not an error page.
    #[tokio::test]
    async fn the_tls_door_serves_the_page_over_tls() {
        let door = test_support::start().await;
        let answer = test_support::https(door.address, &test_support::get("localhost", "/")).await;
        assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK");
        assert!(
            test_support::body(&answer).contains("console-version"),
            "the built page carries its version stamp"
        );
    }

    /// **PLAINTEXT GETS NO HTTP ANSWER.** The listener is TLS-first: a raw request fails the
    /// handshake, so no `HTTP/1.1 200` can ever come back on a cleartext connection.
    #[tokio::test]
    async fn plaintext_is_refused_on_the_tls_door() {
        let door = test_support::start().await;
        let mut tcp = tokio::net::TcpStream::connect(door.address)
            .await
            .expect("the door accepts a TCP connection");
        tcp.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .expect("the plaintext request is written");
        let mut answer = Vec::new();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tcp.read_to_end(&mut answer),
        )
        .await;
        assert!(read.is_ok(), "the door closes a plaintext connection");
        let answer = String::from_utf8_lossy(&answer);
        assert!(
            !answer.contains("HTTP/1.1 200"),
            "plaintext never becomes an HTTP answer: {answer:?}"
        );
    }

    /// **THE PINNED DIGEST IS THE CERTIFICATE'S PUBLIC KEY.** It is computed independently
    /// (`openssl x509 -pubkey | openssl pkey -pubin -outform der | sha256sum`), so a DER-walk bug
    /// cannot agree with itself.
    #[test]
    fn the_spki_digest_is_the_certificate_public_key() {
        let chain: Vec<_> = rustls_pemfile::certs(&mut &test_support::FIXTURE_LEAF[..])
            .collect::<Result<_, _>>()
            .expect("the fixture chain");
        let digest = spki_sha256(chain[0].as_ref()).expect("a readable certificate");
        assert_eq!(
            summrise_mesh::keys::hex_encode(&digest),
            test_support::FIXTURE_SPKI_SHA256
        );
    }

    /// **A MISMATCHED PAIR IS A STARTUP REFUSAL.** Accepting it would fail every handshake later,
    /// in the field, instead of here.
    #[test]
    fn a_certificate_and_key_that_do_not_match_are_refused_at_startup() {
        let dir = test_support::temp_dir("mismatch");
        let (cert, _) = test_support::write_fixtures(&dir);
        let other_key = dir.join("other-key.pem");
        std::fs::write(&other_key, test_support::OTHER_KEY).expect("the second key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&other_key, std::fs::Permissions::from_mode(0o600))
                .expect("the second key's mode");
        }
        #[cfg(windows)]
        summrise_winsec::protect_file(&other_key).expect("the second key is protected");
        let error = load(&cert, &other_key).expect_err("a mismatched pair is refused");
        assert!(matches!(error, TlsError::KeyMismatch), "{error:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A certificate file with no certificate is a typed refusal, not an empty chain.
    #[test]
    fn an_empty_certificate_file_is_refused() {
        let dir = test_support::temp_dir("empty-cert");
        let cert = dir.join("leaf.pem");
        std::fs::write(&cert, b"not a certificate").expect("the file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cert, std::fs::Permissions::from_mode(0o600))
                .expect("the file's mode");
        }
        #[cfg(windows)]
        // This file is also the key argument below, so its DACL must pass verify_private_key
        // before load() reaches the missing-certificate check.
        summrise_winsec::protect_file(&cert).expect("the file is protected");
        let error = load(&cert, &cert).expect_err("no certificate");
        assert!(matches!(error, TlsError::NoCertificate { .. }), "{error:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
