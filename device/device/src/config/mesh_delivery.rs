//! The mesh broker record a registration answer may deliver into the console link.

use serde::Deserialize;

/// The mesh broker record a registration answer may deliver.
///
/// The console's workspace is the provisioning source: an admin writes the record once, and a
/// device enrolled afterwards receives it here instead of a per-device pin flag. Absent means the
/// workspace has no record, and the file the device already has is left alone.
#[derive(Debug, Deserialize)]
pub(crate) struct MeshDelivery {
    pub(crate) broker: String,
    #[serde(default)]
    pub(crate) pins: Vec<String>,
}

/// Merge a delivered mesh record into the console link, replacing the three mesh keys as one.
///
/// A delivery replaces `mesh_broker`, `mesh_broker_pin` and `mesh_broker_pin_next` together: a
/// record with no pins removes a stale pin, because a leftover pin beside a plaintext broker would
/// make the app refuse to start. An absent delivery preserves every mesh fact the file has - an
/// older console must not erase a pin an operator put there. The broker and pins are shape-checked
/// here; the runtime's own validation stays the authority on whether the pair is usable.
pub(crate) fn merge_mesh_delivery(
    link: &mut serde_json::Map<String, serde_json::Value>,
    delivery: Option<&MeshDelivery>,
) -> Result<(), String> {
    let Some(delivery) = delivery else {
        return Ok(());
    };
    let broker = delivery.broker.trim();
    if broker.is_empty() {
        return Err("the delivered mesh broker is empty".to_owned());
    }
    if delivery.pins.len() > 2 {
        return Err("the delivered mesh names more than two pins".to_owned());
    }
    for pin in &delivery.pins {
        if pin.len() != 64 || !pin.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("a delivered mesh pin is not 64 hex characters".to_owned());
        }
    }
    if delivery.pins.len() == 2 && delivery.pins[0] == delivery.pins[1] {
        return Err("the delivered mesh names one pin twice".to_owned());
    }
    link.insert(
        "mesh_broker".to_owned(),
        serde_json::Value::String(broker.to_owned()),
    );
    for (key, pin) in [
        ("mesh_broker_pin", delivery.pins.first()),
        ("mesh_broker_pin_next", delivery.pins.get(1)),
    ] {
        match pin {
            Some(pin) => {
                link.insert(key.to_owned(), serde_json::Value::String(pin.clone()));
            }
            None => {
                link.remove(key);
            }
        }
    }
    Ok(())
}
