use super::*;

impl Client {
    /// One tool call as a client that follows the transaction contract.
    ///
    /// A `Required` tool gets a working transaction of the scope its arguments name: a
    /// session-bound one for a call that names a session, a device-scope one for a call that
    /// names none. The transaction is begun through the tool surface the first time it is
    /// needed, so the audit holds its `txn.begin` row, and its id is passed explicitly.
    pub(crate) async fn call(&mut self, name: &str, mut arguments: Value) -> Value {
        let policy = summrise_core::registry::txn_policy(name);
        if policy == Some(summrise_core::TxnPolicy::Required) {
            let session = summrise_core::registry::session_arg(name)
                .and_then(|argument| arguments.get(argument))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let txn = match session {
                Some(session) => match self.session_txns.get(&session).cloned() {
                    Some(txn) => txn,
                    None => {
                        let opened = self
                            .call_raw(
                                "txn.begin",
                                json!({ "session": session, "purpose": "test harness work" }),
                            )
                            .await;
                        let txn = txn_id_of(&opened);
                        self.session_txns.insert(session, txn.clone());
                        txn
                    }
                },
                None => match self.device_txn.clone() {
                    Some(txn) => txn,
                    None => {
                        let opened = self
                            .call_raw(
                                "txn.begin",
                                json!({ "purpose": "test harness machine work" }),
                            )
                            .await;
                        let txn = txn_id_of(&opened);
                        self.device_txn = Some(txn.clone());
                        txn
                    }
                },
            };
            arguments["txn"] = json!(txn);
        }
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
