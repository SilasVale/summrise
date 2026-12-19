use super::*;

impl Client {
    /// One tool call as an AI client: a bare call with no legacy transaction. The Task API is the
    /// AI language now — the device binds the call to the connection's current task or creates
    /// an ad-hoc auto task, and `txn.begin` is refused on AI doors (H2), so the harness never
    /// mints transactions through the tool surface.
    pub(crate) async fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.call_raw(name, arguments).await
    }

    /// One tool call with exactly the arguments given: the raw client a refusal test uses.
    pub(crate) async fn call_raw(&mut self, name: &str, arguments: Value) -> Value {
        let response = self
            .request(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
            .await;
        assert_eq!(response.status(), 200, "a tool call is answered");
        message_json(response).await
    }
}

pub(crate) struct Required {
    pub(crate) required: &'static [&'static str],
    pub(crate) optional: &'static [&'static str],
}
impl Required {
    pub(crate) const fn new(
        required: &'static [&'static str],
        optional: &'static [&'static str],
    ) -> Self {
        Self { required, optional }
    }
}

pub(crate) fn fixture_txn(server: &DeviceServer) -> String {
    server
        .txns()
        .begin(
            summrise_core::Holder::install(),
            "test fixture work",
            None,
            None,
            crate::http::now_ms(),
        )
        .expect("the fixture begins a transaction")
        .id()
        .as_str()
        .to_owned()
}
#[allow(dead_code)]
pub(crate) async fn fixture_session_txn(server: &DeviceServer) -> String {
    fixture_session_txn_for(server, summrise_core::Holder::install()).await
}
/// One fixture session and its session-bound transaction, both owned by `holder`.
///
/// O9: only the holder that began a transaction may ride it, so a test calling as a client
/// credential (for example a console token) uses this to give its caller its own umbrella.
pub(crate) async fn fixture_session_txn_for(
    server: &DeviceServer,
    holder: summrise_core::Holder,
) -> String {
    let session = server
        .terminal_registry()
        .create(
            holder.clone(),
            None,
            terminal::CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("a fixture session");
    server
        .txns()
        .begin(
            holder,
            "test fixture session work",
            Some(summrise_core::SessionRef::new(session.as_str())),
            None,
            crate::http::now_ms(),
        )
        .expect("the fixture begins a session-bound transaction")
        .id()
        .as_str()
        .to_owned()
}
