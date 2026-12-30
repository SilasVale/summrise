//! Tool invocation: the capability route and the plugin fallback.
//!
//! Extracted from `mcp/dispatch.rs` (seam group G18). `invoke` widens to `pub(super)` because
//! `execute_call` calls it; `dispatch_plugin` stays private because `invoke` is its only caller.

use serde_json::{Map, Value};
use summrise_core::{ClientAttribution, Holder, TaskId};

use super::media::{self, CapabilityAnswer, Shaping, Transport};
use super::{DeviceServer, ToolError};

impl DeviceServer {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn invoke(
        &self,
        name: &str,
        mut arguments: Map<String, Value>,
        ai: bool,
        transport: Transport,
        holder: &Holder,
        session: Option<String>,
        work_session: Option<String>,
        task: Option<&TaskId>,
        client: Option<&ClientAttribution>,
        trace: &str,
        subject: Option<&Value>,
        control: Option<&crate::remote::CallControl>,
        loop_driver: Option<std::sync::Arc<dyn crate::capabilities::loops::LoopDriver>>,
    ) -> Result<CapabilityAnswer, ToolError> {
        // **A CAPABILITY THAT DECLARES ITSELF IS ROUTED BY ITS MODULE (round 15).** The
        // declaration in `summrise_core::capabilities` is the one list; a capability that migrated
        // is dispatched here, before the legacy table, so its tools leave that table as they move.
        //
        // Media/caps arguments (`full`, `format`, `max_bytes`, `max_output_bytes`, `files.read`'s
        // `cursor`) are taken out before the capability parses its own arguments, so no capability
        // implementation changes shape; the same values shape the answer after it returns. Only
        // AI doors are shaped: the local page (`Caller::Panel`) and legacy/grant/principal doors
        // receive the capability's raw arguments and raw answer exactly as before (C1).
        let owned = crate::capabilities::owns(name);
        let shaping = if ai && owned {
            media::take_shaping(name, &mut arguments)?
        } else {
            Shaping::None
        };
        // A full capture is up to 8 MiB and cannot ride one 1 MiB group mesh frame. Refuse it
        // before the capture runs (no side effect) instead of returning a `next` that must fail.
        if ai
            && owned
            && transport == Transport::Group
            && matches!(&shaping, Shaping::Image { full: true, .. })
        {
            return Err(ToolError::Refused(format!(
                    "{name}: full:true is not available through /mcp/all because the answer would exceed the 1 MiB group mesh frame; the default 512 KiB / 1280 px capture is available, or use /mcp on the target machine for a full-size image"
                )));
        }
        let result = if owned {
            let bus = self.bus();
            // A loop-starting call carries a driver built from THIS call's authority; the worker
            // keeps it after the call returns. No other capability gets one.
            let ctx = crate::capabilities::Ctx {
                holder: holder.clone(),
                files_root: &self.files_root,
                files_shared_root: self.files_shared_root.as_deref(),
                memory: self.memory.as_ref(),
                records: self.records.as_ref(),
                loops: &self.loops,
                loop_driver: loop_driver.as_ref(),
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
            crate::capabilities::call(name, arguments, &ctx).await
        } else {
            self.dispatch_plugin(name, arguments).await
        };
        // Non-AI doors and plugin tools keep the raw capability text answer; shaping is an AI
        // door contract only, so the page's Screen/Browser/Files JSON parsers never see image
        // blocks or paged text metadata.
        if !ai || !owned {
            return result.map(CapabilityAnswer::plain);
        }
        media::shape(name, shaping, result, transport)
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
