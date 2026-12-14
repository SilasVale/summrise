//! The call-credential assertions: a token is single use, bound to its plugin, and expires.

use std::time::Duration;

use super::*;

const PLUGIN: &str = "com.summrise.kiln";

#[test]
fn call_tokens_are_single_use_and_bound_to_the_plugin() {
    let registry = CallTokenRegistry::default();
    let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_secs(10));
    assert!(registry.consume(&token, "com.example.other").is_none());
    let context = registry
        .consume(&token, PLUGIN)
        .expect("the right plugin may consume it");
    assert_eq!(context.tool_name, "kiln.projects");
    assert!(!context.destructive);
    assert!(registry.consume(&token, PLUGIN).is_none());
}

#[test]
fn expired_call_tokens_are_refused() {
    let registry = CallTokenRegistry::default();
    let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_millis(1));
    std::thread::sleep(Duration::from_millis(5));
    assert!(registry.consume(&token, PLUGIN).is_none());
}
