//! The enrolment flow: one registration request, verified before anything is written.

use std::fs;
use std::io;

use ed25519_dalek::VerifyingKey;

use crate::config::CONSOLE_FILE;
use crate::identity;

use summrise_protocol::enrollment::EnrollmentError;
use summrise_protocol::SubkeyCertificate;

use super::{
    devices_url, is_hex_64, merge_console_link, parse_console_url, read_body, read_console_link,
    request, verify_credential_chained, write_private, ConsoleRefusal, EnrollError,
    EnrollInvocation, Enrollment, ErrorBody, RegisterBody, RegisterResponse, TokenFile,
    WireEnrollment, TOKEN_FILE,
};

/// Enrol this device with the console at `invocation.console_url`.
pub(crate) async fn enroll(invocation: &EnrollInvocation) -> Result<Enrollment, EnrollError> {
    enroll_with_key(invocation, crate::console::pinned_console_key().ok()).await
}

/// The same enrolment with an explicit verifier. Production supplies the key pinned at build
/// time; the tests supply their own so verification is exercised without a signed release build.
pub(super) async fn enroll_with_key(
    invocation: &EnrollInvocation,
    console_key: Option<VerifyingKey>,
) -> Result<Enrollment, EnrollError> {
    let url = parse_console_url(&invocation.console_url, invocation.allow_plaintext)?;
    fs::create_dir_all(&invocation.data).map_err(|source| EnrollError::DataDir {
        path: invocation.data.clone(),
        source,
    })?;
    // Windows: the two credentials below are written under `<data>`. Protect the directory before
    // the identity is minted and before the token's temporary sibling exists, so both inherit a DACL
    // that grants SYSTEM and Administrators only. The read-back inside `protect_dir` is the proof.
    #[cfg(windows)]
    summrise_winsec::protect_dir(&invocation.data).map_err(|detail| EnrollError::Protect {
        path: invocation.data.clone(),
        detail,
    })?;
    // Decide the token-file conflict before the request, not after: a registration rotates the
    // console's token and spends the one-time code, so the safe moment to demand `--force` is while
    // both are still untouched. Any existing entry is a conflict — a file, a directory or a broken
    // symlink — because this mode can only ever replace it with a different token.
    let token_path = invocation.data.join(TOKEN_FILE);
    let token_path = std::path::absolute(&token_path).map_err(|source| EnrollError::Write {
        path: token_path.clone(),
        source,
    })?;
    match fs::symlink_metadata(&token_path) {
        Ok(_) if !invocation.force => return Err(EnrollError::TokenConflict { path: token_path }),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(EnrollError::Write {
                path: token_path,
                source,
            })
        }
    }
    // Read and parse the existing link before the request too: a malformed `console.json` is a
    // configuration error the operator must fix, and discovering it after the code was spent would
    // make them mint a second one to learn the same thing.
    let console_path = invocation.data.join(CONSOLE_FILE);
    let link = read_console_link(&console_path)?;
    let identity = identity::load_or_mint(&invocation.data).map_err(EnrollError::Identity)?;

    let id = identity.public_hex();
    let ts_ms = summrise_release::now_ms();
    let message = format!("register\n{}\n{}\n{}", id, invocation.code, ts_ms);
    let signature = summrise_mesh::keys::hex_encode(&identity.sign(message.as_bytes()));
    let body = RegisterBody {
        id: &id,
        public_key: &id,
        code: &invocation.code,
        ts_ms,
        signature: &signature,
    };
    let body = serde_json::to_vec(&body).map_err(|error| EnrollError::BadResponse {
        detail: format!("cannot encode the registration: {error}"),
    })?;

    let request_url = devices_url(&url);
    let response = request(&request_url, &body).await?;
    let status = response.status();
    let bytes = read_body(response, &request_url).await?;
    if status == reqwest::StatusCode::FORBIDDEN {
        let code = serde_json::from_slice::<ErrorBody>(&bytes)
            .map(|body| body.error)
            .unwrap_or_else(|_| "HTTP 403".to_owned());
        let reason = match code.as_str() {
            "unknown_code" => ConsoleRefusal::SpentCode,
            "bad_signature" => ConsoleRefusal::BadSignature,
            "stale_timestamp" => ConsoleRefusal::StaleTimestamp,
            _ => ConsoleRefusal::Other(code),
        };
        return Err(EnrollError::Refused {
            url: request_url.to_string(),
            status: status.as_u16(),
            reason,
        });
    }
    if status != reqwest::StatusCode::OK {
        return Err(EnrollError::Status {
            url: request_url.to_string(),
            status: status.as_u16(),
        });
    }
    let response: RegisterResponse =
        serde_json::from_slice(&bytes).map_err(|error| EnrollError::BadResponse {
            detail: error.to_string(),
        })?;
    if response.id != id {
        return Err(EnrollError::BadResponse {
            detail: format!(
                "the console registered id '{}', not this device's id '{id}'",
                response.id
            ),
        });
    }
    if !is_hex_64(&response.token) {
        return Err(EnrollError::BadResponse {
            detail: "the token is not 64 hex characters".to_owned(),
        });
    }

    // Dual read: an absent member is today's registration; a present one must be a v1 envelope.
    // Verification happens here, before a single byte is written.
    let credential = match response.enrollment.as_ref() {
        None => None,
        Some(value) => match WireEnrollment::from_value(value).map_err(EnrollError::Credential)? {
            WireEnrollment::V1(envelope) => Some(envelope),
            WireEnrollment::Legacy(_) => None,
        },
    };
    // The certificate is an envelope sibling: it is read only beside a v1 credential,
    // and a present-but-malformed one is the duty's fieldless refusal, never a silent
    // fall back to the root path. A legacy answer carries no certificate to read.
    let (credential, subkey) = match credential {
        Some(envelope) => {
            let key = console_key.ok_or(EnrollError::NoConsoleKey)?;
            let certificate = match response.subkey.as_ref() {
                None => None,
                Some(value) => Some(
                    SubkeyCertificate::from_value(value)
                        .map_err(|_| EnrollError::Credential(EnrollmentError::BadSignature))?,
                ),
            };
            let min_epoch = crate::entry::subkey::min_epoch_from(
                std::env::var(crate::entry::subkey::ENTRY_SUBKEY_MIN_EPOCH_FLAG)
                    .ok()
                    .as_deref(),
            );
            verify_credential_chained(
                &envelope,
                certificate.as_ref(),
                &response.id,
                &key,
                min_epoch,
                ts_ms,
            )
            .map_err(EnrollError::Credential)?;
            (Some(envelope), certificate)
        }
        None => (None, None),
    };

    let token_bytes = serde_json::to_vec(&TokenFile {
        id: &response.id,
        token: &response.token,
        enrollment: credential.as_ref(),
        subkey: subkey.as_ref(),
    })
    .map_err(|error| EnrollError::BadResponse {
        detail: format!("cannot encode the registration response: {error}"),
    })?;
    let link_bytes = merge_console_link(
        link,
        &invocation.console_url,
        invocation.allow_plaintext,
        &token_path,
        &console_path,
        response.mesh.as_ref(),
    )?;
    write_private(&token_path, &token_bytes)?;
    write_private(&console_path, &link_bytes)?;

    Ok(Enrollment {
        id: response.id,
        token: response.token,
    })
}
