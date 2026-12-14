//! The page-host role's glue inside the control process.
//!
//! The routes themselves are the page crate ([`summrise_console_page`]): the static page, the icon
//! and the operator's event stream. What stays in the console is the part the page cannot own
//! because it needs control-role state - the reads handed over as [`PageSource`], the build-time
//! stamp, and the operator gate over `/events`. This module is that seam, split from `http.rs` so
//! the role boundary is a module boundary too: nothing here mints, checks or stores a credential.

use std::sync::Arc;

use axum::extract::{FromRequestParts, State};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use summrise_console_page::{Page, PageSource};

use crate::audit::Audit;
use crate::running::Running;
use crate::workspace::WorkspaceId;

use super::{AppState, Now, OperatorSession};

/// The page role's reads, over the control role's own handles.
///
/// This is the whole surface the page crate is handed: the live index it follows, the calls still
/// in flight, and the clock. It holds no decision and no credential - the gate, the registry and the
/// signing key stay in the control role.
pub(super) struct PageReads {
    audit: Audit,
    running: Arc<Running>,
    now: Now,
    /// The workspace the page's event cursor is served for: a request never names it.
    workspace: WorkspaceId,
}

impl PageSource for PageReads {
    fn follow(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.audit.follow()
    }

    /// The page's snapshot seam is synchronous by design, so this reads the record without awaiting.
    /// It is the same read as `Audit::newest`.
    fn newest(&self, limit: usize) -> Vec<Value> {
        self.audit.newest_blocking(limit)
    }

    fn running(&self, now_ms: u64) -> Vec<Value> {
        self.running.current(now_ms)
    }

    fn now_ms(&self) -> u64 {
        (self.now)()
    }

    fn events_after(&self, device: &str, seq: u64) -> Vec<Value> {
        // The page's cursor is owned by the local workspace, never adopted from the request.
        // A foreign owner is refused with no event bytes (`WS_AUDIT_DENIED`).
        self.audit
            .events_after_for(device, seq, &self.workspace)
            .unwrap_or_default()
    }

    fn sentence(&self, line: &Value) -> String {
        crate::activity::line_sentence(line)
    }
}

/// Build the page the console serves, stamped before the first request.
///
/// The page is stamped with this build's version before it is ever served (the
/// hundred-and-ninety-ninth list). `Page::new` is the one stamp: the page crate fixes the claim
/// before the first request. The ops rollout mode rides the same stamp: the page cannot read this
/// process's environment.
///
/// The page directory is an operator override: unset means the embedded build (the bootstrap
/// trust root), exactly as before. It lets a UI change deploy without rebuilding or restarting
/// this console.
///
/// Same caliber as the device entry door (task-55, closing the unverified-directory hole):
/// when a directory is configured the page is served only behind the signed-manifest chain —
/// `root_public_key` is the pin (the console grant key's public half, the same key devices
/// pin), the epoch floor is `SUMMRISE_PAGE_MANIFEST_MIN_EPOCH`, every request re-verifies,
/// and a failed verification is a request-time 500, never the embedded page. No pin with a
/// directory configured fails startup closed.
pub(super) fn build_page(
    version: &str,
    ops_mode: &str,
    audit: Audit,
    running: Arc<Running>,
    now: Now,
    workspace: WorkspaceId,
    root_public_key: Option<[u8; 32]>,
) -> Result<Arc<Page>, crate::config::StartupError> {
    let page_dir = std::env::var_os("SUMMRISE_CONSOLE_PAGE_DIR")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from);
    let page_trust = page_trust(
        &page_dir,
        root_public_key,
        summrise_console_page::manifest::min_epoch_from_env_value(
            std::env::var(summrise_console_page::manifest::MIN_EPOCH_ENV)
                .ok()
                .as_deref(),
        ),
    )?;
    if let Some(dir) = &page_dir {
        eprintln!("console page served from {}", dir.display());
    }
    Ok(Arc::new(
        Page::new(
            Arc::new(PageReads {
                audit,
                running,
                now,
                workspace,
            }),
            version,
            ops_mode,
        )
        .with_page_dir(page_dir)
        .with_page_trust(page_trust),
    ))
}

/// The manifest trust for a configured directory: pinned root plus epoch
/// floor. Pure, so the fail-closed branch is testable without the process
/// environment: a directory with no pin is a startup error, a directory
/// with a pin is served only behind the verified chain, and no directory
/// means the embedded bootstrap page with no trust to configure.
fn page_trust(
    page_dir: &Option<std::path::PathBuf>,
    root_public_key: Option<[u8; 32]>,
    min_epoch: u64,
) -> Result<Option<summrise_console_page::manifest::PageTrust>, crate::config::StartupError> {
    match (page_dir, root_public_key) {
        (Some(_), Some(root)) => Ok(Some(summrise_console_page::manifest::PageTrust {
            root_public_key: root,
            min_epoch,
        })),
        (Some(dir), None) => Err(crate::config::StartupError::PageManifest {
            path: dir.clone(),
            reason: "a page directory is configured but no pinned root key is available; \
                     refusing to serve unverified directory bytes"
                .to_owned(),
        }),
        (None, _) => Ok(None),
    }
}

/// The operator's gate over the page role's one authenticated route.
///
/// The page cannot authenticate a caller and holds no credential to try:
/// [`summrise_console_page::router`] mounts `/events` without a check, and this layer - installed by
/// the control router, where the identity lives - asks the same [`OperatorSession`] every other
/// operator route asks, on that path only. The page and its assets stay public by design; the audit
/// stream is not.
///
/// The request is rebuilt rather than cloned: `OperatorSession` reads the peer address out of the
/// extensions, so the parts it inspected are the parts the handler receives.
pub(super) async fn operator_gate(
    State(app): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if request.uri().path() != "/events" {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    match OperatorSession::from_request_parts(&mut parts, &app).await {
        Ok(_) => {
            next.run(axum::extract::Request::from_parts(parts, body))
                .await
        }
        Err(refusal) => refusal.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::page_trust;
    use ed25519_dalek::SigningKey;
    use summrise_console_page::manifest::{
        sha256_hex, sign_manifest, sign_subkey, ManifestFile, PageTrust, MANIFEST_FILE, SUBKEY_FILE,
    };

    fn keys() -> (SigningKey, SigningKey) {
        (
            SigningKey::from_bytes(&[7u8; 32]),
            SigningKey::from_bytes(&[9u8; 32]),
        )
    }

    fn signed_dir(label: &str) -> (std::path::PathBuf, [u8; 32]) {
        let (root, subkey) = keys();
        let dir = std::env::temp_dir().join(format!(
            "summrise-console-pagehost-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("fixture dir");
        std::fs::write(dir.join("index.html"), "CUSTOM-PAGE").expect("fixture page");
        let cert = sign_subkey(&root, 1, &subkey.verifying_key());
        std::fs::write(
            dir.join(SUBKEY_FILE),
            serde_json::to_string(&cert).expect("cert json"),
        )
        .expect("write cert");
        let manifest = sign_manifest(
            &subkey,
            "test",
            1_700_000_000_000,
            1,
            vec![ManifestFile {
                path: "index.html".to_owned(),
                sha256: sha256_hex(b"CUSTOM-PAGE"),
            }],
        );
        std::fs::write(
            dir.join(MANIFEST_FILE),
            serde_json::to_string(&manifest).expect("manifest json"),
        )
        .expect("write manifest");
        (dir, root.verifying_key().to_bytes())
    }

    #[test]
    fn a_directory_without_a_pin_fails_closed_at_startup() {
        let dir = Some(std::path::PathBuf::from("/srv/page"));
        let err = page_trust(&dir, None, 0).expect_err("no pin, no directory serving");
        assert!(
            matches!(err, crate::config::StartupError::PageManifest { .. }),
            "{err}"
        );
        // No directory is the embedded bootstrap: no trust to configure, no error.
        assert!(page_trust(&None, None, 0).expect("no dir").is_none());
        assert!(page_trust(&None, Some([1u8; 32]), 5)
            .expect("no dir")
            .is_none());
    }

    #[test]
    fn a_pinned_directory_trust_carries_root_and_floor() {
        let trust = page_trust(&Some("/srv/page".into()), Some([3u8; 32]), 4)
            .expect("pin constructs")
            .expect("trust present");
        assert_eq!(trust.root_public_key, [3u8; 32]);
        assert_eq!(trust.min_epoch, 4);
    }

    #[test]
    fn a_signed_directory_page_is_served_and_a_tampered_one_is_refused() {
        let (dir, root) = signed_dir("tamper");
        let trust = page_trust(&Some(dir.clone()), Some(root), 0)
            .expect("pin constructs")
            .expect("trust present");
        let page = summrise_console_page::StaticPage::new("", "")
            .with_page_dir(Some(dir.clone()))
            .with_page_trust(Some(trust));
        assert_eq!(page.page_html().expect("signed page serves"), "CUSTOM-PAGE");

        std::fs::write(dir.join("index.html"), "TAMPERED").expect("tamper");
        let refused = page.page_html();
        assert!(
            refused.is_err(),
            "tampered bytes are refused, never served: {refused:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_revoked_epoch_is_refused_at_the_console_door_too() {
        let (dir, root) = signed_dir("revoked");
        let trust = PageTrust {
            root_public_key: root,
            min_epoch: 2, // fixture chain is epoch 1
        };
        let page = summrise_console_page::StaticPage::new("", "")
            .with_page_dir(Some(dir.clone()))
            .with_page_trust(Some(trust));
        assert!(page.page_html().is_err(), "revoked epoch must not serve");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
