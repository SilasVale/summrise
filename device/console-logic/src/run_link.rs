//! Run link decisions — the pure grammar of `run-link.ts`, split out of `lib.rs`.
//!
//! The fragment assembly and the strict one-device-one-run reading live here; the percent
//! decoding is the surface family's decoder in the root module, referenced, not copied.

use serde_json::json;
use wasm_bindgen::prelude::*;

use super::{surface_decode_uri_component, to_json_string};

// ── Run link decisions (the pure grammar of run-link.ts) ───────────────────────────────────
//
// A run named in the URL: `#run/<device>/<run>`, both percent-encoded — a fragment, not a
// path, so it is never sent to the console on reload. The encoding spellings are the seam's
// (`api_encode_component`, as with surface links); the assembly and the strict
// one-device-one-run reading, with the surface family's percent decoder, are here.

/// The fragment Activity writes when it opens a run, from the seam's encoded spellings.
#[wasm_bindgen]
pub fn run_link_hash_json(
    device_id: &str,
    run_id: &str,
    encoded_device: Option<String>,
    encoded_run: Option<String>,
) -> String {
    format!(
        "#run/{}/{}",
        encoded_device.as_deref().unwrap_or(device_id),
        encoded_run.as_deref().unwrap_or(run_id),
    )
}

/// Read a run link; anything that is not exactly one device and one run is not a link, and
/// a malformed escape is a malformed link, not a crash on boot.
#[wasm_bindgen]
pub fn run_parse_link_json(hash: &str) -> Option<String> {
    let rest = hash.strip_prefix("#run/")?;
    let mut segments = rest.split('/');
    let device = segments.next()?;
    let run = segments.next()?;
    if segments.next().is_some() || device.is_empty() || run.is_empty() {
        return None;
    }
    let device_id = surface_decode_uri_component(device)?;
    let run_id = surface_decode_uri_component(run)?;
    Some(to_json_string(
        &json!({ "deviceId": device_id, "runId": run_id }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn run_parse(hash: &str) -> Option<Value> {
        run_parse_link_json(hash).map(|text| serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn run_link_writes_and_reads_one_device_and_one_run() {
        assert_eq!(
            run_link_hash_json(
                "dev/ice",
                "run 1",
                Some("dev%2Fice".to_string()),
                Some("run%201".to_string())
            ),
            "#run/dev%2Fice/run%201"
        );
        // Fallbacks spell the raw ids when the seam supplied no encoding.
        assert_eq!(run_link_hash_json("d1", "r1", None, None), "#run/d1/r1");
        assert_eq!(
            run_parse("#run/dev%2Fice/run%201"),
            Some(json!({ "deviceId": "dev/ice", "runId": "run 1" }))
        );
        assert_eq!(
            run_parse("#run/%E2%9C%93/%E2%9C%93"),
            Some(json!({ "deviceId": "✓", "runId": "✓" }))
        );
        for hash in [
            "",
            "#run",
            "#run/",
            "#run/d1",
            "#run/d1/",
            "#run//r1",
            "#run/d1/r1/extra",
            "#run/%E0%A4%A/r1",
            "#run/d1/%ZZ",
            "#run/d1/%C0%80",
            "#other/d1/r1",
        ] {
            assert_eq!(run_parse(hash), None, "{hash}");
        }
    }
}
