//! `kiln-plugin` — MCP stdio server exposing Kiln compile jobs through the
//! Summrise capability broker.

use std::io::Write;

use serde_json::{json, Value};
use summrise_plugin_sdk::PluginSdk;
use tokio::io::{AsyncBufReadExt, BufReader};

#[path = "../mcp.rs"]
mod mcp;
#[path = "../plugin/mod.rs"]
mod plugin;

use mcp::handle_request;
use plugin::PluginExecutor;

#[tokio::main]
async fn main() {
    let sdk = match PluginSdk::from_env() {
        Ok(sdk) => sdk,
        Err(error) => {
            eprintln!("kiln-plugin: {error}");
            std::process::exit(1);
        }
    };
    // The broker endpoint is a secret: keep it only for output redaction.
    let endpoint = std::env::var("SUMMRISE_PLUGIN_BROKER_ENDPOINT").unwrap_or_default();
    let executor = PluginExecutor::new(sdk, endpoint);
    let mut lines = BufReader::new(tokio::io::stdin()).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(request) => handle_request(&executor, request).await,
            Err(_) => json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {"code": -32700, "message": "invalid JSON"}
            }),
        };
        let mut stdout = std::io::stdout().lock();
        let _ = serde_json::to_writer(&mut stdout, &response);
        let _ = stdout.write_all(b"\n");
        let _ = stdout.flush();
    }
}
