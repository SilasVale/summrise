//! `cert install-root`: pin a DER root certificate by SHA-256 and install it into the machine
//! `Root` and/or `TrustedPublisher` stores, idempotently.
//!
//! The flow mirrors the old PowerShell script, without PowerShell: read the DER file, verify its
//! SHA-256 against the operator's pin **first** (a mismatch installs nothing), parse the certificate
//! for its subject and SHA-1 thumbprint, then enumerate each target store and add the encoded
//! certificate only when it is not already there. LocalMachine stores need elevation; an
//! unprivileged caller gets the named `access_denied` refusal (exit 3), never a silent success.

use std::path::Path;

use serde_json::Value;

use crate::error::{CliError, CliResult};

/// The default `--store` list.
pub const DEFAULT_STORES: &str = "root,trusted-publisher";

/// `cert install-root --file PATH --sha256 HEX [--store root,trusted-publisher]`.
pub fn install_root(file: &Path, sha256: &str, stores: &str) -> CliResult<Value> {
    #[cfg(windows)]
    {
        windows_impl::install_root(file, sha256, stores)
    }
    #[cfg(not(windows))]
    {
        let _ = (file, sha256, stores);
        Err(CliError::unsupported("cert install-root"))
    }
}

/// Map a `--store` token to `(reported name, Windows store name)`. Pure so the spelling is tested
/// on every platform.
pub fn parse_store_list(stores: &str) -> Result<Vec<(String, String)>, CliError> {
    let mut parsed = Vec::new();
    for raw in stores.split(',') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let (label, canonical) = match token.to_ascii_lowercase().as_str() {
            "root" => ("root", "Root"),
            "trusted-publisher" | "trustedpublisher" => ("trusted-publisher", "TrustedPublisher"),
            other => {
                return Err(CliError::usage(
                    "invalid_store",
                    format!("unknown certificate store {other:?}; use root or trusted-publisher"),
                ))
            }
        };
        if !parsed.iter().any(|(existing, _)| existing == label) {
            parsed.push((label.to_owned(), canonical.to_owned()));
        }
    }
    if parsed.is_empty() {
        return Err(CliError::usage(
            "invalid_store",
            "--store must name at least one of root,trusted-publisher",
        ));
    }
    Ok(parsed)
}

/// The deterministic JSON shape of the result; used by the Windows path and by tests.
pub fn install_document(
    root_sha256: &str,
    subject: &str,
    thumbprint: &str,
    stores: &[(String, &'static str)],
) -> Value {
    let rows: Vec<Value> = stores
        .iter()
        .map(|(name, status)| serde_json::json!({ "name": name, "status": status }))
        .collect();
    crate::error::ok(serde_json::json!({
        "root_sha256": root_sha256,
        "subject": subject,
        "thumbprint": thumbprint,
        "stores": rows,
    }))
}

#[cfg(windows)]
mod windows_impl {
    use super::*;

    use serde_json::json;
    use sha2::{Digest, Sha256};
    use windows::Win32::Foundation::{
        GetLastError, CRYPT_E_EXISTS, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
    };
    use windows::Win32::Security::Cryptography::{
        CertAddEncodedCertificateToStore, CertCloseStore, CertCreateCertificateContext,
        CertEnumCertificatesInStore, CertFreeCertificateContext, CertGetCertificateContextProperty,
        CertNameToStrW, CertOpenStore, CERT_CONTEXT, CERT_NAME_STR_COMMA_FLAG,
        CERT_OPEN_STORE_FLAGS, CERT_QUERY_ENCODING_TYPE, CERT_SHA1_HASH_PROP_ID,
        CERT_STORE_ADD_NEW, CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_W,
        CERT_STRING_TYPE, CERT_SYSTEM_STORE_LOCAL_MACHINE, CERT_X500_NAME_STR, CRYPT_INTEGER_BLOB,
        HCERTSTORE, X509_ASN_ENCODING,
    };

    use crate::fsops::{hex_lower, parse_sha256_pin};

    fn wide_null(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// `CN=..., O=..., ...` for a certificate name blob (`CERT_INFO.Subject`/`Issuer`).
    pub(crate) fn name_to_string(name: &CRYPT_INTEGER_BLOB) -> Option<String> {
        let string_type = CERT_STRING_TYPE(CERT_X500_NAME_STR.0 | CERT_NAME_STR_COMMA_FLAG);
        let needed = unsafe {
            CertNameToStrW(
                X509_ASN_ENCODING,
                name as *const CRYPT_INTEGER_BLOB,
                string_type,
                None,
            )
        };
        if needed == 0 {
            return None;
        }
        let mut buffer = vec![0u16; needed as usize];
        let written = unsafe {
            CertNameToStrW(
                X509_ASN_ENCODING,
                name as *const CRYPT_INTEGER_BLOB,
                string_type,
                Some(&mut buffer),
            )
        };
        if written == 0 {
            return None;
        }
        let text = String::from_utf16_lossy(&buffer[..written as usize]);
        Some(text.trim_end_matches('\0').to_owned())
    }

    /// The subject of a `CERT_CONTEXT` (used by `trust verify` for the signer certificate).
    pub(crate) fn subject_of_cert_context(context: *const CERT_CONTEXT) -> Option<String> {
        if context.is_null() {
            return None;
        }
        let info = unsafe { (*context).pCertInfo };
        if info.is_null() {
            return None;
        }
        let subject = unsafe { &(*info).Subject };
        name_to_string(subject)
    }

    /// Parse DER bytes and return `(subject, SHA-1 thumbprint)`, or a named refusal for bytes that
    /// are not a certificate.
    fn cert_details(bytes: &[u8]) -> CliResult<(String, String)> {
        let context = unsafe { CertCreateCertificateContext(X509_ASN_ENCODING, bytes) };
        if context.is_null() {
            let error = unsafe { GetLastError() };
            return Err(CliError::refused(
                "invalid_certificate",
                format!(
                    "cannot parse the certificate ({error:?}); is the file a DER-encoded X.509 certificate?"
                ),
            ));
        }
        let subject = match subject_of_cert_context(context) {
            Some(subject) => subject,
            None => {
                let _ = unsafe { CertFreeCertificateContext(Some(context)) };
                return Err(CliError::refused(
                    "invalid_certificate",
                    "the certificate has no readable subject".to_owned(),
                ));
            }
        };
        let mut length: u32 = 0;
        // First call sizes the SHA-1 property (it returns ERROR_MORE_DATA and sets the length).
        let _ = unsafe {
            CertGetCertificateContextProperty(context, CERT_SHA1_HASH_PROP_ID, None, &mut length)
        };
        if length == 0 {
            let _ = unsafe { CertFreeCertificateContext(Some(context)) };
            return Err(CliError::failure(
                "cert_error",
                "cannot read the certificate's SHA-1 thumbprint".to_owned(),
            ));
        }
        let mut hash = vec![0u8; length as usize];
        let property = unsafe {
            CertGetCertificateContextProperty(
                context,
                CERT_SHA1_HASH_PROP_ID,
                Some(hash.as_mut_ptr() as *mut core::ffi::c_void),
                &mut length,
            )
        };
        let _ = unsafe { CertFreeCertificateContext(Some(context)) };
        property.map_err(|error| {
            CliError::failure(
                "cert_error",
                format!("cannot read SHA-1 thumbprint: {error}"),
            )
        })?;
        hash.truncate(length as usize);
        Ok((subject, hex_lower(&hash)))
    }

    fn open_machine_store(store_name: &str) -> CliResult<HCERTSTORE> {
        let name = wide_null(store_name);
        // LocalMachine\Root and LocalMachine\TrustedPublisher are physical system stores. Read-write
        // open (no READONLY flag) so the add can follow the presence check.
        let flags = CERT_OPEN_STORE_FLAGS(
            CERT_SYSTEM_STORE_LOCAL_MACHINE | CERT_STORE_OPEN_EXISTING_FLAG.0,
        );
        unsafe {
            CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                CERT_QUERY_ENCODING_TYPE(0),
                None,
                flags,
                Some(name.as_ptr() as *const core::ffi::c_void),
            )
        }
        .map_err(|error| {
            let code = error.code().0 as u32;
            if code == 0x8007_0005 || code == ERROR_ACCESS_DENIED.0 {
                CliError::refused(
                    "access_denied",
                    format!(
                        "access denied opening LocalMachine\\{store_name}; elevation is required"
                    ),
                )
            } else {
                CliError::failure(
                    "cert_error",
                    format!("cannot open LocalMachine\\{store_name}: {error}"),
                )
            }
        })
    }

    fn store_contains(store: HCERTSTORE, encoded: &[u8]) -> bool {
        let mut current = unsafe { CertEnumCertificatesInStore(store, None) };
        while !current.is_null() {
            let found = unsafe {
                let context = &*current;
                if context.pbCertEncoded.is_null() || context.cbCertEncoded == 0 {
                    false
                } else {
                    std::slice::from_raw_parts(
                        context.pbCertEncoded,
                        context.cbCertEncoded as usize,
                    ) == encoded
                }
            };
            if found {
                // Returning early must free the matched context (the next enumeration call would
                // have freed it).
                unsafe {
                    let _ = CertFreeCertificateContext(Some(current));
                }
                return true;
            }
            current =
                unsafe { CertEnumCertificatesInStore(store, Some(current as *const CERT_CONTEXT)) };
        }
        false
    }

    fn install_in_store(store_name: &str, encoded: &[u8]) -> CliResult<&'static str> {
        let store = open_machine_store(store_name)?;
        let result = (|| -> CliResult<&'static str> {
            if store_contains(store, encoded) {
                return Ok("present");
            }
            match unsafe {
                CertAddEncodedCertificateToStore(
                    Some(store),
                    X509_ASN_ENCODING,
                    encoded,
                    CERT_STORE_ADD_NEW,
                    None,
                )
            } {
                Ok(()) => Ok("installed"),
                Err(error) => {
                    let code = error.code();
                    if code == CRYPT_E_EXISTS || code.0 as u32 == ERROR_ALREADY_EXISTS.0 {
                        Ok("present")
                    } else if code.0 as u32 == ERROR_ACCESS_DENIED.0 {
                        Err(CliError::refused(
                            "access_denied",
                            format!(
                                "access denied adding to LocalMachine\\{store_name}; elevation is required"
                            ),
                        ))
                    } else {
                        Err(CliError::failure(
                            "cert_error",
                            format!("cannot add to LocalMachine\\{store_name}: {error}"),
                        ))
                    }
                }
            }
        })();
        let _ = unsafe { CertCloseStore(Some(store), 0) };
        result
    }

    pub(super) fn install_root(file: &Path, sha256: &str, stores: &str) -> CliResult<Value> {
        // Input checks before touching a store: a bad pin is usage, a mismatched file installs
        // nothing, and a malformed certificate is a refusal.
        let pin = parse_sha256_pin(sha256)?;
        let store_list = parse_store_list(stores)?;
        let encoded = std::fs::read(file).map_err(|error| {
            let message = format!("cannot read {}: {error}", file.display());
            if error.kind() == std::io::ErrorKind::NotFound {
                CliError::refused("not_found", message)
            } else {
                CliError::failure("io_error", message)
            }
        })?;
        if encoded.is_empty() {
            return Err(CliError::refused(
                "invalid_certificate",
                format!("{} is empty", file.display()),
            ));
        }
        let actual = hex_lower(&Sha256::digest(&encoded));
        if actual != pin {
            return Err(CliError::refused(
                "sha256_mismatch",
                format!(
                    "{} SHA-256 is {actual}, not the pinned {pin}; nothing was installed",
                    file.display()
                ),
            )
            .with_extra(json!({ "expected": pin, "actual": actual })));
        }
        let (subject, thumbprint) = cert_details(&encoded)?;
        let mut results: Vec<(String, &'static str)> = Vec::new();
        for (label, canonical) in &store_list {
            match install_in_store(canonical, &encoded) {
                Ok(status) => results.push((label.clone(), status)),
                Err(error) => {
                    let rows: Vec<Value> = results
                        .iter()
                        .map(|(name, status)| json!({ "name": name, "status": status }))
                        .collect();
                    return Err(error.with_extra(json!({
                        "root_sha256": actual,
                        "subject": subject,
                        "thumbprint": thumbprint,
                        "stores": rows,
                    })));
                }
            }
        }
        Ok(install_document(&actual, &subject, &thumbprint, &results))
    }
}

#[cfg(windows)]
pub(crate) use windows_impl::subject_of_cert_context;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_tokens_map_to_the_machine_store_names() {
        let parsed = parse_store_list("root,trusted-publisher").unwrap();
        assert_eq!(
            parsed,
            vec![
                ("root".to_owned(), "Root".to_owned()),
                (
                    "trusted-publisher".to_owned(),
                    "TrustedPublisher".to_owned()
                ),
            ]
        );
        let single = parse_store_list(" ROOT ").unwrap();
        assert_eq!(single, vec![("root".to_owned(), "Root".to_owned())]);
        let dedup = parse_store_list("root,root").unwrap();
        assert_eq!(dedup.len(), 1);
    }

    #[test]
    fn bad_store_list_is_a_usage_error() {
        assert_eq!(parse_store_list("").unwrap_err().exit, 2);
        assert_eq!(parse_store_list("personal").unwrap_err().exit, 2);
        assert_eq!(parse_store_list("root,unknown").unwrap_err().exit, 2);
    }

    #[test]
    fn install_document_shape() {
        let document = install_document(
            "aa",
            "CN=Summrise Internal Code Signing",
            "bb",
            &[
                ("root".to_owned(), "installed"),
                ("trusted-publisher".to_owned(), "present"),
            ],
        );
        assert_eq!(document["ok"], serde_json::json!(true));
        assert_eq!(document["root_sha256"], serde_json::json!("aa"));
        assert_eq!(
            document["subject"],
            serde_json::json!("CN=Summrise Internal Code Signing")
        );
        assert_eq!(document["thumbprint"], serde_json::json!("bb"));
        assert_eq!(document["stores"][0]["name"], serde_json::json!("root"));
        assert_eq!(
            document["stores"][0]["status"],
            serde_json::json!("installed")
        );
        assert_eq!(
            document["stores"][1]["status"],
            serde_json::json!("present")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_cert_is_unsupported() {
        let error =
            install_root(Path::new("/tmp/root.cer"), &"a".repeat(64), DEFAULT_STORES).unwrap_err();
        assert_eq!(error.code, "unsupported_platform");
        assert_eq!(error.exit, 4);
    }
}
