//! The console's identity and assembly helpers: the assertion mint, its wire DTOs and the
//! shared mutex/clock helpers.
//!
//! Split from the parent `http.rs` (the `identity` module name is already the operator identity
//! resolution). The parent re-exports these items, so every existing path is unchanged; the
//! parent's own items and imports come in through the glob, keeping the moved block verbatim.

use summrise_protocol::SubkeyCertificate;

use super::*;

/// A device id as the audit records it: canonical lowercase hex, or absent when the caller named
/// something that is not a 32-byte id at all. The audit is not a place for an arbitrary string.
pub(crate) fn audit_device_id(presented: &str) -> Option<String> {
    hex::decode_32(presented).map(|bytes| hex::encode(&bytes))
}

/// `POST /principal/assertion`: one root-signed assertion for the verified caller.
///
/// Mounted only under `SUMMRISE_C1_ASSERTIONS`. The response is the envelope; the client keeps its
/// holder key and builds the proofs. One `auth` audit row names the via and the role label - never
/// the principal id, the holder key or the assertion, which is not persisted anywhere.
pub(crate) async fn mint_assertion(
    State(app): State<AppState>,
    MintCaller { caller, credential }: MintCaller,
    Json(request): Json<MintRequest>,
) -> Result<(HeaderMap, Json<AssertionEnvelope>), ApiError> {
    // A credential the page carried is only a holder-binding fact: the console has no pin to verify
    // it, so it never grants authority here. It must name the key this mint is for, or the client
    // would receive an assertion its proof can never satisfy.
    if let Some(credential) = credential {
        if credential.assertion.assertion.holder != request.holder {
            return Err(app
                .deny(None, ApiError::bad_request("holder_mismatch"))
                .await);
        }
    }
    let workspace = app.workspace();
    let minted = match assertion::mint_configured(
        &app.grant_key,
        app.subkey.as_ref(),
        &caller,
        &request,
        &workspace,
        (app.now)(),
    ) {
        Ok(minted) => minted,
        Err(refusal) => {
            let error = if refusal.is_forbidden() {
                ApiError::forbidden(refusal.code())
            } else {
                ApiError::bad_request(refusal.code())
            };
            return Err(app.deny(None, error).await);
        }
    };
    let _ = app
        .audit
        .append(&crate::audit::Entry {
            ts_ms: (app.now)(),
            kind: "auth",
            device_id: None,
            status: StatusCode::OK.as_u16(),
            detail: Some("assertion"),
            tool: None,
            token_id: None,
            caller: None,
            trace: None,
            txn: None,
            machine_seq: None,
            actor: Some(caller.principal.role.as_str()),
        })
        .await;
    // The epoch subkey certificate rides a response header, never the body: the envelope stays
    // the one wire shape it always was, and a client that does not read the header is exactly as
    // it was. The header is public material (epoch, subkey public key, issue time, root
    // signature) - the subkey's seed is never written anywhere.
    let mut headers = HeaderMap::new();
    if let Some(subkey) = &minted.subkey {
        headers.insert(
            assertion::SUBKEY_HEADER,
            HeaderValue::from_str(&serde_json::to_string(subkey).unwrap_or_default())
                .expect("the certificate JSON is ASCII with no control bytes"),
        );
        // Only the response that carries the header needs to expose it to a cross-origin
        // reader. This console has no CORS layer of its own (the page is same-origin, where
        // every header is readable); a deployment that serves the page from another origin
        // adds `Access-Control-Allow-Origin` in front, and this line is what makes the
        // certificate readable there rather than silently filtered by the browser.
        headers.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            HeaderValue::from_static(assertion::SUBKEY_HEADER),
        );
    }
    Ok((headers, Json(minted.envelope)))
}

#[derive(Deserialize)]
pub(crate) struct AuthRequest {
    /// The operator token, typed into the sign-in form.
    #[serde(default)]
    pub(crate) token: Option<String>,
    /// A one-time code from `--login-link`, which the link puts in the URL.
    #[serde(default)]
    pub(crate) code: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RegisterDevice {
    pub(crate) id: String,
    pub(crate) public_key: String,
    /// The one-time code the operator minted; spent by this registration.
    pub(crate) code: String,
    /// The device's clock when it signed, in Unix milliseconds.
    pub(crate) ts_ms: u64,
    /// The Ed25519 signature over `register\n{id}\n{code}\n{ts_ms}`, in hex.
    pub(crate) signature: String,
    /// An optional display name. It is not covered by the signature; it is presentation only.
    #[serde(default)]
    pub(crate) name: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct AuthResponse {
    pub(crate) token: String,
    pub(crate) expires_at_ms: u64,
}

#[derive(Serialize)]
pub(crate) struct EnrollResponse {
    pub(crate) code: String,
    pub(crate) expires_at_ms: u64,
    #[serde(flatten)]
    pub(crate) status: EnrollmentStatus,
}

#[derive(Serialize)]
pub(crate) struct RegisterResponse {
    #[serde(flatten)]
    pub(crate) device: Device,
    /// The channel token. Returned once, never again; the registry keeps only its hash.
    pub(crate) token: String,
    /// P3-2: the signed `(workspace, node, peer key)` credential, emitted only under
    /// `SUMMRISE_P3_CLAIMS=1`; absent is today's response, byte for byte.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) enrollment: Option<EnrollmentEnvelope>,
    /// The epoch subkey certificate the credential above chains to, when a subkey signed
    /// it: an envelope sibling, exactly as assertions carry theirs. Absent is the root
    /// path and the unchanged wire; a reader that does not know it ignores it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subkey: Option<SubkeyCertificate>,
    /// T4: the workspace's mesh broker record, so a device enrolled into a TLS workspace needs no
    /// per-device pin flag. Absent when the workspace has no record - never null.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mesh: Option<StoredMesh>,
}

/// Lock a mutex, ignoring poisoning: a panic in one handler must not stop the process from serving
/// the rest, and every value guarded here is replaced rather than repaired.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn system_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}
