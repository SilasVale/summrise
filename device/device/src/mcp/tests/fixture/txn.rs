use super::*;

impl Client {
    /// One tool call as an AI client: a bare call with no legacy transaction. The Task API is the
    /// AI language now — the device binds the call to the connection's current task, and on the
    /// real `/mcp` door a non-ambient call with no running task is refused `task_required`. The
    /// fixture begins a task through the same door on that refusal and retries (see `auto_task`);
    /// `txn.begin` is refused on AI doors (H2), so the harness never mints transactions through
    /// the tool surface.
    pub(crate) async fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.call_raw(name, arguments).await
    }

    /// One tool call with exactly the arguments given: the raw client a refusal test uses. With
    /// the fixture default (`auto_task`), a non-ambient, non-`task.*` call on the real `/mcp` door
    /// first begins a task through that same door (and tracks it as the current task), so tests
    /// written before the hard contract keep exercising their subject; a call that still answers
    /// `task_required` (the tracked task ended or expired) begins one more and retries once.
    /// Refusal tests that observe `task_required`/`client_identity_required` themselves use
    /// [`Client::with_manual_task`].
    pub(crate) async fn call_raw(&mut self, name: &str, arguments: Value) -> Value {
        let needs_task = needs_fixture_task(name);
        if self.auto_task && self.current_task.is_none() && needs_task {
            let _ = self.begin_fixture_task().await;
        }
        let message = self.post_tool_call(name, arguments.clone()).await;
        let code = message
            .pointer("/result/structuredContent/code")
            .and_then(Value::as_str);
        if self.auto_task
            && needs_task
            && code == Some("task_required")
            && self.begin_fixture_task().await
        {
            let retried = self.post_tool_call(name, arguments.clone()).await;
            self.track_task(name, &arguments, &retried);
            return retried;
        }
        self.track_task(name, &arguments, &message);
        message
    }

    /// Begin the fixture's task through the real `/mcp` door and remember its id.
    async fn begin_fixture_task(&mut self) -> bool {
        let arguments = json!({ "title": "test fixture task" });
        let begun = self.post_tool_call("task.begin", arguments.clone()).await;
        let ok = begun["result"]["isError"] == false;
        if ok {
            self.track_task("task.begin", &arguments, &begun);
        }
        ok
    }

    /// Remember the current task after a successful `task.begin` / clear it after `task.end`.
    fn track_task(&mut self, name: &str, arguments: &Value, message: &Value) {
        if message["result"]["isError"] != false {
            return;
        }
        match name {
            "task.begin" => {
                if let Some(id) = message
                    .pointer("/result/content/0/text")
                    .and_then(Value::as_str)
                    .and_then(|text| serde_json::from_str::<Value>(text).ok())
                    .and_then(|answer| answer["task_id"].as_str().map(str::to_owned))
                {
                    self.current_task = Some(id);
                }
            }
            "task.end" => {
                let ending = arguments.get("task_id").and_then(Value::as_str);
                if ending.is_none() || ending == self.current_task.as_deref() {
                    self.current_task = None;
                }
            }
            _ => {}
        }
    }

    /// One `tools/call` request with no fixture task automation.
    pub(crate) async fn post_tool_call(&mut self, name: &str, arguments: Value) -> Value {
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

/// Whether the fixture must satisfy the running-task contract for this tool: every non-ambient
/// call except `task.*` (which are allowed task-free) and internal tools (refused before scope).
fn needs_fixture_task(name: &str) -> bool {
    !name.starts_with("task.")
        && !summrise_core::registry::ambient_read(name)
        && !crate::operator::access::AI_INTERNAL_TOOLS.contains(&name)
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
            terminal::CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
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
