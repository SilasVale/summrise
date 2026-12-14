//! The broker-backed executor the plugin drives: the real SDK, plus the endpoint to redact.

use summrise_plugin_sdk::{PluginSdk, SdkError, SshExecRequest, SshExecResponse};

/// A broker-backed executor. Implemented by the real SDK and by test doubles.
pub trait Executor {
    fn exec(
        &self,
        call_token: &str,
        request: SshExecRequest,
    ) -> impl std::future::Future<Output = Result<SshExecResponse, SdkError>> + Send;
    /// Values that must never be echoed back to an MCP client.
    fn secrets(&self) -> Vec<String>;
}

/// The production executor: the real SDK plus the endpoint we must redact.
pub struct PluginExecutor {
    sdk: PluginSdk,
    endpoint: String,
}

impl PluginExecutor {
    pub fn new(sdk: PluginSdk, endpoint: String) -> Self {
        Self { sdk, endpoint }
    }
}

impl Executor for PluginExecutor {
    async fn exec(
        &self,
        call_token: &str,
        request: SshExecRequest,
    ) -> Result<SshExecResponse, SdkError> {
        self.sdk.ssh_exec(call_token, request).await
    }

    fn secrets(&self) -> Vec<String> {
        vec![self.endpoint.clone()]
    }
}
