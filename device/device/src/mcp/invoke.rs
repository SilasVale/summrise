//! Tool invocation: the capability route and the plugin fallback.
//!
//! Extracted from `mcp/dispatch.rs` (seam group G18). `invoke` widens to `pub(super)` because
//! `execute_call` calls it; `dispatch_plugin` stays private because `invoke` is its only caller.

use serde_json::{Map, Value};
use summrise_core::{ClientAttribution, Holder, TaskId};

use super::{DeviceServer, ToolError};

impl DeviceServer {
    pub(super) async fn invoke(
        &self,
        name: &str,
        arguments: Map<String, Value>,
        holder: &Holder,
        session: Option<String>,
        work_session: Option<String>,
        task: Option<&TaskId>,
        client: Option<&ClientAttribution>,
        trace: &str,
        subject: Option<&Value>,
        control: Option<&crate::remote::CallControl>,
    ) -> Result<String, ToolError> {
        // **A CAPABILITY THAT DECLARES ITSELF IS ROUTED BY ITS MODULE (round 15).** The
        // declaration in `summrise_core::capabilities` is the one list; a capability that migrated
        // is dispatched here, before the legacy table, so its tools leave that table as they move.
        if crate::capabilities::owns(name) {
            let bus = self.bus();
            let ctx = crate::capabilities::Ctx {
                holder: holder.clone(),
                files_root: &self.files_root,
                files_shared_root: self.files_shared_root.as_deref(),
                memory: self.memory.as_ref(),
                terminal: self.terminal.as_ref(),
                txns: self.txns.as_ref(),
                browser: self.browser.as_ref(),
                session,
                work_session,
                task,
                client,
                trace,
                subject,
                audit: self.audit.as_ref(),
                baselines: self.baselines.as_ref(),
                monitor: &self.monitor,
                runs: &self.runs,
                forwards: &self.forwards,
                data_dir: self.store.data_dir(),
                supervised: self.supervised,
                restart: &self.restart,
                bus: bus.as_deref(),
                plugins: &self.plugins,
                store: &self.store,
                release_version: &self.release.version,
                control,
            };
            return crate::capabilities::call(name, arguments, &ctx).await;
        }
        self.dispatch_plugin(name, arguments).await
    }

    async fn dispatch_plugin(
        &self,
        name: &str,
        arguments: Map<String, Value>,
    ) -> Result<String, ToolError> {
        let Some((namespace, _)) = name.split_once('.') else {
            return Err(ToolError::Internal(format!(
                "{name} is in the registry but has no implementation"
            )));
        };
        if !self.plugins.is_running(namespace) {
            return Err(ToolError::Internal(format!(
                "{name} has no implementation: plugin {namespace} is not running"
            )));
        }
        match self.plugins.call(name, Value::Object(arguments)).await {
            Ok(text) => Ok(text),
            Err(error) => Err(ToolError::Refused(error.to_text())),
        }
    }
}
