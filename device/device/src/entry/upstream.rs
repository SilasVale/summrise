//! The entry's two bootstrap calls to the control plane, over the device channel.
//!
//! A browser that is not signed in yet has nothing this device can verify offline, so the entry
//! asks the control plane exactly two questions over the channel it already holds ([`crate::console`]):
//! `auth.exchange` (a typed token or a one-time code becomes an assertion and a refresh token) and
//! `auth.refresh` (a refresh token becomes a fresh assertion, or is revoked). C3-4's S3 relay adds
//! the third call, [`http_request`], over the same client for the control-plane class; Target rows
//! are not proxied here.
//!
//! The trait is the seam a unit test drives: the real implementation is the console link, and a
//! test's fake counts the calls it saw, which is how "a valid cookie is verified without any
//! upstream call" is asserted rather than assumed.

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use serde_json::{json, Value};
use summrise_protocol::principal::Role;
use summrise_protocol::{
    EntryCall, EntryReply, ENTRY_OP_EXCHANGE, ENTRY_OP_HTTP_REQUEST, ENTRY_OP_REFRESH,
};

/// A boxed future, so the trait stays object-safe without an `async-trait` dependency.
pub(crate) type UpstreamFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Why an upstream call did not produce a usable answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpstreamError {
    /// No console channel is live: the device is between connections.
    Unavailable,
    /// The console was asked but did not answer inside the bound.
    Timeout,
    /// The console refused the call with one closed code.
    Refused(String),
    /// The answer was not a well-formed entry reply for this call.
    Malformed,
}

impl fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpstreamError::Unavailable => f.write_str("the control plane is not connected"),
            UpstreamError::Timeout => f.write_str("the control plane did not answer"),
            UpstreamError::Refused(code) => write!(f, "the control plane refused: {code}"),
            UpstreamError::Malformed => f.write_str("the control plane answered malformed data"),
        }
    }
}

/// One call to the control plane, as the entry makes it.
pub(crate) trait ControlPlane: Send + Sync {
    /// Ask one bounded question and wait for its correlated answer.
    fn call<'a>(&'a self, call: EntryCall)
        -> UpstreamFuture<'a, Result<EntryReply, UpstreamError>>;
}

/// What a successful exchange or refresh hands the browser.
#[derive(Clone, Debug)]
pub(crate) struct EntryCredential {
    /// The compact assertion envelope JSON the cookie carries.
    pub(crate) assertion: String,
    /// The refresh token, 64 hex. Only its hash is stored.
    pub(crate) refresh: String,
    /// When the assertion expires.
    pub(crate) expires_at_ms: u64,
    /// The principal the control plane signed for.
    pub(crate) principal_id: String,
    /// The workspace it belongs to, hex.
    pub(crate) workspace: String,
    /// The role it acts with.
    pub(crate) role: Role,
    /// The workspace epoch it carries.
    pub(crate) epoch: u64,
}

/// Ask the control plane to exchange an operator token or a login code.
pub(crate) async fn exchange(
    control: &dyn ControlPlane,
    holder: &str,
    credential: ExchangeCredential<'_>,
) -> Result<EntryCredential, UpstreamError> {
    let credential = match credential {
        ExchangeCredential::Token(token) => json!({ "token": token }),
        ExchangeCredential::Code(code) => json!({ "code": code }),
    };
    let body = json!({ "holder": holder, "credential": credential });
    let reply = control
        .call(EntryCall::new(ENTRY_OP_EXCHANGE, body))
        .await?;
    read_credential(reply)
}

/// The one credential an exchange redeems.
#[derive(Clone, Copy)]
pub(crate) enum ExchangeCredential<'a> {
    /// The operator's typed token.
    Token(&'a str),
    /// A one-time sign-in code.
    Code(&'a str),
}

/// Ask the control plane for a fresh assertion from a refresh token, or revoke it.
///
/// A revocation is best effort by contract: the caller clears its own cookies either way, and a
/// control plane that cannot be reached leaves the refresh to expire on its own.
pub(crate) async fn refresh(
    control: &dyn ControlPlane,
    holder: &str,
    refresh: &str,
    revoke: bool,
    assertion: Option<&str>,
) -> Result<EntryCredential, UpstreamError> {
    let mut body = json!({ "holder": holder, "refresh": refresh, "revoke": revoke });
    if let Some(assertion) = assertion {
        body["assertion"] = Value::String(assertion.to_owned());
    }
    let reply = control.call(EntryCall::new(ENTRY_OP_REFRESH, body)).await?;
    read_credential(reply)
}

/// Relay one inner `entry.request.v1` page request to the control plane (`http.request`, C3-4 S3).
///
/// Mirrors [`exchange`]'s shape over the same [`ControlPlane`] call - the trait is unchanged. The
/// reply is handed back uninterpreted: its defensive parsing (`entry.reply.v1` closed shape, the
/// Q2/Q6/Q7 rules) lives in [`super::proxy`], the device-side consumer, not here.
pub(crate) async fn http_request(
    control: &dyn ControlPlane,
    body: Value,
) -> Result<EntryReply, UpstreamError> {
    control
        .call(EntryCall::new(ENTRY_OP_HTTP_REQUEST, body))
        .await
}

/// Read the answer of an exchange/refresh: one credential, or the closed refusal code.
fn read_credential(reply: EntryReply) -> Result<EntryCredential, UpstreamError> {
    if !reply.ok {
        let code = reply
            .body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("upstream_refused");
        return Err(UpstreamError::Refused(code.to_owned()));
    }
    let text = |name: &str| reply.body.get(name).and_then(Value::as_str);
    let assertion = text("assertion").ok_or(UpstreamError::Malformed)?;
    let refresh = text("refresh").ok_or(UpstreamError::Malformed)?;
    let principal_id = text("principal_id").ok_or(UpstreamError::Malformed)?;
    let workspace = text("workspace").ok_or(UpstreamError::Malformed)?;
    let role = text("role")
        .and_then(|role| Role::parse(role).ok())
        .ok_or(UpstreamError::Malformed)?;
    let expires_at_ms = reply
        .body
        .get("expires_at_ms")
        .and_then(Value::as_u64)
        .ok_or(UpstreamError::Malformed)?;
    let epoch = reply
        .body
        .get("epoch")
        .and_then(Value::as_u64)
        .ok_or(UpstreamError::Malformed)?;
    Ok(EntryCredential {
        assertion: assertion.to_owned(),
        refresh: refresh.to_owned(),
        expires_at_ms,
        principal_id: principal_id.to_owned(),
        workspace: workspace.to_owned(),
        role,
        epoch,
    })
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// A control plane that answers from a script and counts what it was asked.
    #[derive(Default)]
    pub(crate) struct FakeControlPlane {
        calls: AtomicUsize,
        /// Replies in order; an empty script answers [`UpstreamError::Unavailable`].
        script: Mutex<Vec<Result<EntryReply, UpstreamError>>>,
        /// Every call body the fake saw, so a test can read what was sent.
        seen: Mutex<Vec<EntryCall>>,
        /// How long each answer takes, so a test can overlap two requests.
        delay: std::time::Duration,
    }

    impl FakeControlPlane {
        pub(crate) fn new() -> Self {
            Self::default()
        }

        pub(crate) fn answer(&self, replies: Vec<Result<EntryReply, UpstreamError>>) {
            *self.script.lock().unwrap() = replies;
        }

        pub(crate) fn with_delay(self, delay: std::time::Duration) -> Self {
            Self { delay, ..self }
        }

        pub(crate) fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        pub(crate) fn seen(&self) -> Vec<EntryCall> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl ControlPlane for FakeControlPlane {
        fn call<'a>(
            &'a self,
            call: EntryCall,
        ) -> UpstreamFuture<'a, Result<EntryReply, UpstreamError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.seen.lock().unwrap().push(call);
            let reply = {
                let mut script = self.script.lock().unwrap();
                if script.is_empty() {
                    Err(UpstreamError::Unavailable)
                } else {
                    script.remove(0)
                }
            };
            let delay = self.delay;
            Box::pin(async move {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                reply
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeControlPlane;
    use super::*;

    fn credential_reply() -> EntryReply {
        EntryReply::ok(json!({
            "assertion": "{\"assertion\":{}}",
            "refresh": "ab".repeat(32),
            "expires_at_ms": 5_000,
            "principal_id": "00".repeat(16),
            "workspace": "07".repeat(16),
            "role": "operator",
            "epoch": 3,
        }))
    }

    #[tokio::test]
    async fn an_exchange_names_the_credential_and_reads_one_reply() {
        let control = FakeControlPlane::new();
        control.answer(vec![Ok(credential_reply())]);
        let holder = "cd".repeat(32);
        let credential = exchange(&control, &holder, ExchangeCredential::Token("tok"))
            .await
            .expect("an answer");
        assert_eq!(credential.role, Role::Operator);
        assert_eq!(credential.epoch, 3);
        let seen = control.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].op, ENTRY_OP_EXCHANGE);
        assert_eq!(seen[0].body["holder"], holder);
        assert_eq!(seen[0].body["credential"]["token"], "tok");
    }

    #[tokio::test]
    async fn a_refusal_and_a_malformed_reply_are_distinct_errors() {
        let control = FakeControlPlane::new();
        control.answer(vec![
            Ok(EntryReply::refused("bad_credential")),
            Ok(EntryReply::ok(json!({"assertion": "x"}))),
        ]);
        assert_eq!(
            refresh(&control, "cd", "ef", false, None).await.err(),
            Some(UpstreamError::Refused("bad_credential".to_owned()))
        );
        assert_eq!(
            refresh(&control, "cd", "ef", true, None).await.err(),
            Some(UpstreamError::Malformed)
        );
        assert_eq!(control.calls(), 2);
        assert!(control.seen()[1].body["revoke"].as_bool().unwrap_or(false));
    }
}
