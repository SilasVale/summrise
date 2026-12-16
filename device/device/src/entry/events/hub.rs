//! The production event fleets: the hub entry's fleet (the hub's own journal plus one follow per
//! online node) and the local entry's self-only fleet.
//!
//! The hub is a forwarder here as everywhere else: its own journal is followed in-process, and
//! each online node is followed over the mesh with a route the opened control role mints and a
//! principal credential built from the viewer's browser assertion. The target's own admission
//! and `journal.read` audit pair decide; the entry writes one `entry_route` ingress row per dial
//! attempt and never a decision.
//!
//! **Presence.** Who is online comes from the control role's [`summrise_control::serve::Presence`]
//! seam (the same source `/health` and `/fleet` read). The hub entry attaches self presence,
//! which reports the hub's own row online and every other device at the closed default; until
//! remote presence is wired the hub's production feed therefore follows only its own journal —
//! it becomes multi-device when remote presence (rendezvous freshness + mesh session path state)
//! is attached, with no change here. The trait and merge engine are complete and tested with a
//! real two-device fixture; no online presence is ever invented at this layer.
//!
//! The remote dial itself ([`dial_follow`]) is split out so the two-device no-console fixture
//! exercises exactly the production credential, route check, dial, handshake and ingress row
//! against a real node target, with only the fleet list and the route minted by the test.

use std::path::Path;
use std::sync::Arc;

use summrise_bus::Bus;
use summrise_protocol::{ServiceName, SubkeyCertificate};

use ed25519_dalek::{SigningKey, VerifyingKey};

use super::dial::{follow_call, route_key, target_credential, CredentialFacts, RemoteFollow};
use super::fleet::{
    EventFleet, EventStream, EventTarget, EventViewer, FollowOpenError, LocalFollow,
};
use super::wire;
use crate::config::Config;
use crate::entry::auth::{random_hex, EntryAuth};
use crate::entry::browser::{check_route, BelievedRoute};
use crate::entry::subkey::SubkeyTrust;
use crate::revocations::RevocationPin;

/// The local entry's fleet: only this device's own journal, followed in-process.
pub(crate) struct LocalFleet {
    bus: Arc<Bus>,
    self_device: String,
}

/// The local entry's self-only fleet (no remote follows, no route, no mesh).
pub(crate) fn local_fleet(bus: Arc<Bus>, self_device: String) -> Arc<dyn EventFleet> {
    Arc::new(LocalFleet { bus, self_device })
}

#[axum::async_trait]
impl EventFleet for LocalFleet {
    fn targets(&self, _viewer: &EventViewer) -> Vec<EventTarget> {
        vec![EventTarget {
            device: self.self_device.clone(),
            online: true,
            is_self: true,
        }]
    }

    async fn open(
        &self,
        target: &EventTarget,
        _viewer: &EventViewer,
        from_seq: u64,
    ) -> Result<Box<dyn EventStream>, FollowOpenError> {
        if !target.is_self {
            return Err(FollowOpenError::Refused);
        }
        Ok(Box::new(LocalFollow::open(&self.bus, from_seq)?))
    }
}

/// The mesh side of the hub fleet: the dialer and the trust facts the route and credential are
/// checked under. Present only when the process pins a workspace root and configures a mesh.
pub(crate) struct RemoteDial {
    dialer: tokio::sync::Mutex<crate::mesh::Dialer>,
    subkey: SubkeyTrust,
    root_key: Option<VerifyingKey>,
    holder: SigningKey,
    subkey_certificate: Option<SubkeyCertificate>,
}

impl RemoteDial {
    /// Build the remote dialer from the entry's verified auth facts and the process config
    /// (`None` without a pinned root key or a configured mesh).
    pub(crate) fn from_facts(config: &Config, auth: &Arc<EntryAuth>) -> Option<RemoteDial> {
        let link = crate::mesh::MeshLink::from_config(config).ok().flatten()?;
        Self::from_link(config, auth, link)
    }

    fn from_link(
        config: &Config,
        auth: &Arc<EntryAuth>,
        link: crate::mesh::MeshLink,
    ) -> Option<RemoteDial> {
        let root_key = auth.root_key?;
        let dialer = crate::mesh::Dialer::new(link, crate::revocations::shared(&config.data));
        Some(RemoteDial {
            dialer: tokio::sync::Mutex::new(dialer),
            subkey: SubkeyTrust {
                root_key,
                min_epoch: auth.subkey_min_epoch,
            },
            root_key: Some(root_key),
            holder: auth.holder.clone(),
            subkey_certificate: auth.subkey_certificate.clone(),
        })
    }

    /// Test-only: the same dialer over a fixture's link (with its dial flag enabled explicitly,
    /// as the mesh fixtures do; production reads the deployment dial flag).
    #[cfg(test)]
    pub(crate) fn from_link_for_test(
        config: &Config,
        auth: &Arc<EntryAuth>,
        link: crate::mesh::MeshLink,
    ) -> Option<RemoteDial> {
        Self::from_link(config, auth, link)
    }
}

/// The audit facts one remote dial writes its one ingress row into.
pub(crate) struct IngressSink<'a> {
    /// The entry's data directory the audit log lives in.
    pub(crate) data: &'a Path,
    /// The shared revocation pin (a revoked target is never dialed).
    pub(crate) revocations: &'a RevocationPin,
}

/// Write the one `entry_route` row for a dial attempt that started.
async fn record_attempt(data: &Path, request_id: &str, target: &str, status: u16, latency_ms: u64) {
    let audit = crate::mcp::Audit::new(data);
    crate::entry::audit::record_route(
        &audit,
        request_id,
        target,
        wire::EVENT_FOLLOW_ROUTE,
        status,
        0,
        latency_ms,
    )
    .await;
}

/// Dial one remote follow for an already-minted route and write exactly one ingress row once
/// the dial attempt started.
///
/// The caller has decided the target is in the viewer's fleet and online. This checks the
/// route as a fact (signature/chain, caller, target, expiry), refuses a revoked target before
/// dialing, builds the portable principal credential from the viewer's browser assertion for
/// `mcp:<target>` bound to `GET /events {"cursor": from_seq}`, dials the target's
/// `events.follow`, and completes the `hello` handshake:
///
/// - a pre-dial refusal (route check, revocation, credential/call shape, dialer route refusals)
///   writes nothing and is permanent for this feed ([`FollowOpenError::Refused`]);
/// - once the dial starts, exactly one `entry_route` row is written: `200` on `hello`, `403` on
///   a target `Kind::Res` refusal, `502` on a transport/bad-handshake failure.
///
/// [`FollowOpenError::Unavailable`] (transport or bad hello) is retried by the supervisor while
/// the fleet lists the target online; [`FollowOpenError::Refused`] is not.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn dial_follow(
    remote: &RemoteDial,
    self_device: &str,
    target: &str,
    viewer: &EventViewer,
    route: &BelievedRoute,
    from_seq: u64,
    sink: &IngressSink<'_>,
) -> Result<RemoteFollow, FollowOpenError> {
    let Some(assertion) = viewer.assertion.as_deref() else {
        return Err(FollowOpenError::Refused);
    };
    let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    if check_route(route, &remote.subkey, self_device, now).is_err() {
        return Err(FollowOpenError::Refused);
    }
    // A revoked target is a pre-dial refusal: no dial, no row, no audit pair.
    if sink.revocations.is_revoked(target) {
        return Err(FollowOpenError::Refused);
    }
    let Some((credential, principal_certificate)) = target_credential(
        &CredentialFacts {
            holder: &remote.holder,
            root_key: remote.root_key,
            subkey_certificate: remote.subkey_certificate.clone(),
        },
        assertion,
        target,
        from_seq,
        now,
    ) else {
        return Err(FollowOpenError::Refused);
    };
    let request_id = random_hex(16);
    let Some(call) = follow_call(self_device, assertion, from_seq, &request_id) else {
        return Err(FollowOpenError::Refused);
    };
    let Some(key) = route_key(
        &remote.subkey,
        &route.grant,
        route.certificate.as_ref(),
        now,
    ) else {
        return Err(FollowOpenError::Refused);
    };
    let started = std::time::Instant::now();
    let dialed = remote
        .dialer
        .lock()
        .await
        .dial_stream_principal_for_entry(
            &route.grant,
            &key,
            route.certificate.as_ref(),
            principal_certificate.as_ref(),
            call,
            credential,
            wire::EVENT_FOLLOW_TOOL,
        )
        .await;
    let dialed = match dialed {
        Ok(dialed) => dialed,
        Err(error) => {
            // Only a transport failure counts as a started attempt; any pre-dial refusal
            // (route/expiry/revocation) writes nothing and is permanent for the feed.
            if !is_transport_failure(&error) {
                return Err(FollowOpenError::Refused);
            }
            let latency_ms = started.elapsed().as_millis() as u64;
            record_attempt(sink.data, &request_id, target, 502, latency_ms).await;
            return Err(FollowOpenError::Unavailable);
        }
    };
    // The attempt started: one ingress row follows whether the handshake opens, is refused,
    // or fails.
    let outcome = RemoteFollow::open(dialed, target).await;
    let latency_ms = started.elapsed().as_millis() as u64;
    match outcome {
        Ok(follow) => {
            record_attempt(sink.data, &request_id, target, 200, latency_ms).await;
            Ok(follow)
        }
        Err(FollowOpenError::Refused) => {
            record_attempt(sink.data, &request_id, target, 403, latency_ms).await;
            Err(FollowOpenError::Refused)
        }
        Err(FollowOpenError::Unavailable) => {
            record_attempt(sink.data, &request_id, target, 502, latency_ms).await;
            Err(FollowOpenError::Unavailable)
        }
    }
}

/// Whether a dial failure happened after the attempt started (the transport leg), as opposed to
/// one of the pre-dial route/revocation checks.
fn is_transport_failure(error: &crate::mesh::DialError) -> bool {
    matches!(
        error,
        crate::mesh::DialError::Session(_) | crate::mesh::DialError::Timeout
    )
}

/// The hub entry's fleet: the hub's own journal in-process, plus every fleet device its
/// presence source lists online (dialed over the mesh when the remote leg is configured).
pub(crate) struct HubFleet {
    bus: Arc<Bus>,
    control: Option<summrise_control::serve::ControlState>,
    remote: Option<RemoteDial>,
    self_device: String,
    data: std::path::PathBuf,
    revocations: Arc<RevocationPin>,
}

/// Build the hub entry's fleet from the same facts the browser door reads.
///
/// `None` is never returned: the hub always follows its own journal. A missing root key or mesh
/// configuration only drops the remote leg (remote devices then open as a permanent refusal:
/// not dialed, no route, no retry loop). Presence stays whatever the control state's seam
/// reports — this builder never invents an online device.
pub(crate) fn hub_fleet(
    config: &Config,
    control: Option<summrise_control::serve::ControlState>,
    auth: &Arc<EntryAuth>,
    bus: Arc<Bus>,
    self_device: String,
) -> Arc<dyn EventFleet> {
    Arc::new(HubFleet {
        bus,
        control,
        remote: RemoteDial::from_facts(config, auth),
        self_device,
        data: config.data.clone(),
        revocations: crate::revocations::shared(&config.data),
    })
}

impl HubFleet {
    /// The workspace's registered devices, self included, with presence marking each online.
    /// With no control state the fleet is self-only; with self presence every other device is
    /// offline (the seam's closed default) until remote presence is wired.
    fn fleet_targets(&self, _viewer: &EventViewer) -> Vec<EventTarget> {
        let mut targets = vec![EventTarget {
            device: self.self_device.clone(),
            online: true,
            is_self: true,
        }];
        let Some(control) = self.control.as_ref() else {
            return targets;
        };
        let workspace = control.workspace_id();
        let devices = control
            .role()
            .devices
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .list_for(&workspace);
        for device in devices {
            if device.public_key == self.self_device || device.id == self.self_device {
                // The hub's own row: already the in-process target above.
                continue;
            }
            let online = control.presence().is_online(&workspace, &device.id);
            targets.push(EventTarget {
                device: device.public_key,
                online,
                is_self: false,
            });
        }
        targets
    }

    /// Mint the target's route from the opened control role and dial the remote follow.
    async fn open_remote(
        &self,
        target: &EventTarget,
        viewer: &EventViewer,
        from_seq: u64,
    ) -> Result<Box<dyn EventStream>, FollowOpenError> {
        let Some(remote) = self.remote.as_ref() else {
            // No mesh/root facts: never dial, never retry.
            return Err(FollowOpenError::Refused);
        };
        let Some(control) = self.control.as_ref() else {
            return Err(FollowOpenError::Refused);
        };
        if viewer.assertion.is_none() {
            return Err(FollowOpenError::Refused);
        }
        let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let service = ServiceName::parse("journal").map_err(|_| FollowOpenError::Refused)?;
        // The route the hub's control role mints for this viewer and target. A broker/signing
        // failure is retryable while the device is listed online; every other refusal (policy,
        // unknown service, caller role) will not change for this feed.
        let issued = match summrise_control::serve::route_for_browser(
            control,
            summrise_control::serve::BrowserRouteRequest {
                workspace: &viewer.workspace,
                role: summrise_control::serve::store_role(viewer.role),
                service: &service,
                device: Some(&target.device),
                now_ms: now,
            },
        )
        .await
        {
            Ok(route) => route,
            Err(summrise_control::serve::BrowserRouteRefusal::Unavailable) => {
                return Err(FollowOpenError::Unavailable);
            }
            Err(_) => return Err(FollowOpenError::Refused),
        };
        let route = BelievedRoute {
            grant: issued.envelope().clone(),
            certificate: issued.certificate().cloned(),
        };
        let follow = dial_follow(
            remote,
            &self.self_device,
            &target.device,
            viewer,
            &route,
            from_seq,
            &IngressSink {
                data: &self.data,
                revocations: &self.revocations,
            },
        )
        .await?;
        Ok(Box::new(follow))
    }
}

#[axum::async_trait]
impl EventFleet for HubFleet {
    fn targets(&self, viewer: &EventViewer) -> Vec<EventTarget> {
        self.fleet_targets(viewer)
    }

    async fn open(
        &self,
        target: &EventTarget,
        viewer: &EventViewer,
        from_seq: u64,
    ) -> Result<Box<dyn EventStream>, FollowOpenError> {
        if target.is_self {
            return Ok(Box::new(LocalFollow::open(&self.bus, from_seq)?));
        }
        self.open_remote(target, viewer, from_seq).await
    }
}
