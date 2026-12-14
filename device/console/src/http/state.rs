//! The console state: the `Console` handle, `Inner`, its accessors and the compression policy.
//!
//! Split from the parent `http.rs`; the parent re-exports `Console`, `Inner` and
//! `AppState`, so every existing path is unchanged. The parent's own items and imports
//! come in through the glob, so the moved block stays verbatim.

use super::*;

/// The loaded console. Cloning it is cloning the `Arc`; the router shares this state.
#[derive(Clone)]
pub struct Console {
    pub(crate) inner: Arc<Inner>,
}

impl Console {
    /// The state behind this console, for the entry tests that drive the dispatch through
    /// the same router. Test-only: production wiring in `router()` clones `self.inner`
    /// directly, so no non-test caller exists.
    #[cfg(test)]
    pub(crate) fn app(&self) -> AppState {
        Arc::clone(&self.inner)
    }
}

pub(crate) struct Inner {
    pub(crate) operator_token: [u8; 32],
    pub(crate) grant_key: SigningKey,
    /// The configured epoch subkey, when this console mints with one instead of the root.
    ///
    /// `None` is the root path, unchanged: the grant key signs and no certificate is carried.
    pub(crate) subkey: Option<crate::assertion::Subkey>,
    /// The one local workspace every verified credential is minted into. Loaded once at startup
    /// from `<data>/workspace.json` (the same file the registries adopt into); the request body
    /// never selects it. This is the principal source for every server edge.
    ///
    /// Behind a lock because the profile and its grants are the one part of the workspace an
    /// admin can change while the console runs; the id is never rewritten.
    pub(crate) workspace: Mutex<Workspace>,
    /// Serialises the three admin writes (`/workspace/policy`, `/workspace/grants`,
    /// `/workspace/grants/revoke`). The read state above is a std lock taken briefly; this one is
    /// held across the persist + audit await, so two changes cannot interleave their
    /// read-modify-write.
    pub(crate) workspace_write: tokio::sync::Mutex<()>,
    pub(crate) sessions: Mutex<Vec<Session>>,
    pub(crate) devices: Mutex<DeviceRegistry>,
    /// The operator's permanent API tokens: a credential the console exchanges for a short grant.
    pub(crate) tokens: Mutex<Tokens>,
    /// Saved terminal presets, keyed by device inside the file. Operator convenience, not device state.
    pub(crate) connections: Mutex<connections::Connections>,
    /// The last screen captures, bounded and memory only: an activity row can open the image the
    /// device just sent, and a restart forgets every one of them.
    pub(crate) captures: crate::captures::Captures,
    pub(crate) codes: Mutex<EnrollmentCodes>,
    /// One-time join codes, in their own file so an old console cannot spend one as an enrollment
    /// code. Loaded once; a code is spent by the join that uses it.
    pub(crate) joins: Mutex<JoinCodes>,
    /// `SUMMRISE_P3_PRINCIPALS=1`. Off keeps today's single-admin session: the new routes answer
    /// 404 and no join can mint a lesser session. The members field stays an ignored additive row.
    pub(crate) p3_principals: bool,
    /// `SUMMRISE_C1_ASSERTIONS=1`: the console mints portable principal assertions on
    /// [`assertion::MINT_PATH`]. Off registers no route at all, so the surface is exactly today's.
    pub(crate) c1_assertions: bool,
    /// The whole origins a cookie-ambient state-changing request may carry
    /// (`SUMMRISE_CONSOLE_ALLOWED_ORIGINS`, CSRF-1): `None` derives the one
    /// expected origin from the request Host and forwarded-proto signal.
    pub(crate) allowed_origins: Option<Vec<String>>,
    /// Whether the session cookie carries `Secure`
    /// (`SUMMRISE_CONSOLE_SECURE_COOKIE`, CSRF-1 §8).
    pub(super) secure_cookie: SecureCookieMode,
    pub(crate) channels: ChannelRegistry,
    pub(crate) audit: Audit,
    pub(crate) denials: Denials,
    /// The calls the proxy is still waiting on, for the live stream's running line. Memory only:
    /// it is not the audit and nothing here is written to a file.
    /// Shared with the page role, whose `/events` snapshot names the same in-flight calls.
    pub(crate) running: Arc<crate::running::Running>,
    /// The page role: the built page and the only three reads it is handed. Built at load so the
    /// version is stamped before the first request; the router only mounts it.
    pub(crate) page: Arc<Page>,
    pub(crate) mcp_timeout: Duration,
    pub(crate) now: Now,
    pub(crate) started: Instant,
    /// What `/health` reports as this build.
    pub(crate) version: String,
    /// The data directory: the login-code file lives here.
    pub(crate) data: std::path::PathBuf,
    /// The workspace's signed peer-revocation snapshot: bumped on a device removal, read by the
    /// router and delivered to every live device that advertised it.
    pub(super) revocations: crate::revocations::Revocations,
    /// When set, a verified Cloudflare Access JWT is an operator session.
    pub(crate) access: Option<crate::access::Access>,
    /// When set, a request from exactly this peer is the operator named by [`PROXY_IDENTITY_HEADER`].
    ///
    /// The header alone is never enough: it is what a reverse proxy says, and the address is what
    /// makes the proxy the one entitled to say it.
    pub(crate) trusted_proxy: Option<IpAddr>,
    /// What an authenticated operator may do in `/ops`. Derived at startup; a request header never
    /// widens it (the legacy headers are believed only from the trusted proxy above).
    pub(crate) ops_policy: OpsPolicy,
    /// The mesh broker this console asks about a device, as a canonical `http://host:port`.
    ///
    /// `None` means the console has no mesh view; the readiness route reports that rather than a fake
    /// "unreachable". No operator frame moves over the mesh yet.
    pub(crate) mesh_broker: Option<String>,
    /// What this console trusts about the broker when it asks about a device: the pinned keys
    /// (current and rotation) and whether public plaintext was explicitly allowed.
    pub(crate) mesh_broker_trust: summrise_mesh::BrokerTrust,
    /// The console's own transactions: one device-scope per machine and one per session a person is
    /// using, begun lazily and cached here. Memory only, like the sessions and the device's own book:
    /// a restart forgets them, and a device says `txn_unknown` if the record died with it.
    pub(super) txns: TxnBook,
    /// The ops namespace's rollout mode and bounded event buffer. `off` is the default, so adding
    /// this field changes no legacy route's answer; the buffer is memory-only and forgotten on restart.
    pub(crate) ops: ops::OpsHub,
    /// The frame relay's one registry: where it may dial, with which device token, and the feeds
    /// it owns. All of it comes from startup configuration only; a request can neither read nor
    /// replace it.
    pub(crate) ops_frames: Arc<ops::frames::FeedRegistry>,
    /// `--entry-listener on`: the device-channel entry dispatch is served. Off by default, so a
    /// console that was never told about an entry refuses its frames like any unknown frame.
    pub(crate) entry_listener: bool,
}

/// Compress only a JSON answer.
#[derive(Clone, Copy, Debug, Default)]
struct OnlyJson;

impl Predicate for OnlyJson {
    fn should_compress<B>(&self, response: &axum::http::Response<B>) -> bool
    where
        B: axum::body::HttpBody,
    {
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
            .unwrap_or(false)
    }
}

/// The smallest body worth encoding: below this a coding's own header costs more than it saves.
const COMPRESS_MIN_BYTES: u16 = 256;

/// What the compression layer may encode: a JSON answer, and nothing else.
///
/// The console carries bodies that must cross untouched: the terminal stream and the page's event
/// feed are server-sent events (a reader consumes them as they are written, so a coding on top
/// would have to buffer to buy anything), the page and the brand mark are already compressed by
/// their own crate, the installer download is a two-hundred-megabyte executable, and a screenshot
/// is PNG. The allow-list is the content type, not a list of paths: every JSON answer - the MCP
/// door included, which answers JSON by contract and refuses a stream-only client - is covered,
/// and a route added later is covered without touching this.
pub(crate) fn compressible() -> impl Predicate {
    SizeAbove::new(COMPRESS_MIN_BYTES)
        .and(NotForContentType::GRPC)
        .and(NotForContentType::IMAGES)
        .and(NotForContentType::SSE)
        .and(OnlyJson)
}

/// The state axum hands to every handler and extractor.
pub(crate) type AppState = Arc<Inner>;

impl Inner {
    /// The local workspace as it stands now: the id is fixed, the profile and grants are not.
    ///
    /// The lock is held only for the clone, never across an await, so a caller may use the copy
    /// freely and a writer is never blocked by a slow request.
    pub(super) fn workspace(&self) -> Workspace {
        lock(&self.workspace).clone()
    }

    /// The one workspace id, copied out of the lock.
    pub(crate) fn workspace_id(&self) -> WorkspaceId {
        lock(&self.workspace).id
    }

    /// The broker and the keys this console would dial with: the workspace record wins when it
    /// exists, the command line is the fallback. One answer for `/mesh` and the readiness probe,
    /// so the two cannot disagree about what this console trusts.
    pub(super) fn effective_mesh(&self) -> Option<(String, summrise_mesh::BrokerTrust)> {
        let workspace = self.workspace();
        if let Some(mesh) = &workspace.mesh {
            return Some((mesh.broker.clone(), mesh.pins.clone()));
        }
        self.mesh_broker
            .clone()
            .map(|broker| (broker, self.mesh_broker_trust.clone()))
    }

    /// The workspace's signed peer-revocation snapshot.
    pub(crate) fn revocations(&self) -> &crate::revocations::Revocations {
        &self.revocations
    }

    /// The verified local principal for every server edge.
    ///
    /// Sessions, enrollment codes and device tokens are all minted into the one workspace persisted
    /// in `<data>/workspace.json`; that id is therefore the workspace behind a verified credential.
    /// It is never read from a request body, a header or a self-reported email.
    pub(super) fn principal(&self) -> Principal {
        // The verified session is the workspace's admin: it is the one credential that can change
        // the workspace profile. Token and device edges still only use the workspace id.
        Principal::admin(self.workspace_id())
    }

    /// Resolve a caller-named device id against the principal's workspace.
    ///
    /// The owner comes from the registry row, never from request data. An id this workspace does
    /// not hold is answered exactly like one that exists nowhere: the registry is keyed by
    /// (owner, id), so another workspace's row is simply absent here, and telling the two apart
    /// would make every device-naming door an existence oracle for ids it was never given.
    pub(super) fn device_for(
        &self,
        principal: &Principal,
        device_id: &str,
        code: &'static str,
    ) -> Result<Device, ApiError> {
        if let Some(device) = lock(&self.devices).get_for(device_id, &principal.workspace) {
            owned(self, principal, &device.owner, code)?;
            return Ok(device.clone());
        }
        Err(unknown_device(device_id))
    }
}

/// The one ownership gate shared by every server edge.
///
/// Both the principal and the resource owner must name this console's workspace; a mismatch becomes
/// a bare wire code with no workspace id, device content or body. The plan abbreviates this as a
/// three-argument helper; the code is passed explicitly because the seven `WS_*_DENIED` values are
/// distinct per-edge wire facts (the same necessity that gives `grant_from_headers_for` its registry
/// argument). Address-shaped routes pick `not_found` at their call site, collections `forbidden`.
fn owned(
    app: &Inner,
    principal: &Principal,
    owner: &WorkspaceId,
    code: &'static str,
) -> Result<(), ApiError> {
    if principal.workspace == app.workspace_id() && owns(principal, owner) {
        Ok(())
    } else {
        Err(ApiError::forbidden(code))
    }
}
