//! The broker's call credentials: one short-lived token per tool call, bound to its plugin.
//!
//! A token carries the tool name and whether the call is destructive, is single use, and expires;
//! the registry is the only holder, so a replay after a successful consume cannot find a record.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use rand_core::{OsRng, RngCore};

#[derive(Clone, Debug)]
pub struct CallContext {
    pub tool_name: String,
    pub destructive: bool,
}

struct CallToken {
    plugin_id: String,
    context: CallContext,
    expires_at: Instant,
}

#[derive(Default)]
pub struct CallTokenRegistry {
    inner: Mutex<HashMap<String, CallToken>>,
}

pub fn new_broker_token() -> String {
    let mut bytes = [0_u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

impl CallTokenRegistry {
    pub fn issue(
        &self,
        plugin_id: &str,
        tool_name: &str,
        destructive: bool,
        ttl: Duration,
    ) -> String {
        let token = new_broker_token();
        let mut tokens = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let now = Instant::now();
        tokens.retain(|_, record| record.expires_at > now);
        tokens.insert(
            token.clone(),
            CallToken {
                plugin_id: plugin_id.to_owned(),
                context: CallContext {
                    tool_name: tool_name.to_owned(),
                    destructive,
                },
                expires_at: now + ttl,
            },
        );
        token
    }

    pub fn consume(&self, token: &str, plugin_id: &str) -> Option<CallContext> {
        let mut tokens = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let record = tokens.get(token)?;
        if record.plugin_id != plugin_id || record.expires_at <= Instant::now() {
            return None;
        }
        let context = record.context.clone();
        tokens.remove(token);
        Some(context)
    }
}

#[cfg(test)]
mod tests;
