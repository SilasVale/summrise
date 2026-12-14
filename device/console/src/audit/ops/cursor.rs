//! The Ops resume cursor and the answer it produces, split out of `ops.rs`.
//!
//! [`LastEventId`] parses the canonical `ops:` header (and the legacy `device:` one) and
//! rebuilds both the header and the single-flight reread URL; [`OpsReplay`] is what a resume
//! answered. The row filters scope a replay to one machine. The replay ring stays in the
//! parent module.

use serde_json::Value;

use super::gap::GapEvent;

/// A resume cursor. The canonical header is
/// `ops:<source>:<epoch>:<boot>:<device>:<seq>` (`-` for absent epoch/boot/device); the legacy
/// `device:<device>:<seq>` form is accepted so old `Last-Event-ID` values still resume. The cursor
/// carries `(source, epoch, boot, device, seq)` per master §4.3, never a bare timestamp, and the
/// device is **in** the cursor so a plain `ops_resume` cannot serve another machine's rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct LastEventId {
    pub(crate) source: String,
    pub(crate) epoch: Option<String>,
    pub(crate) boot: Option<String>,
    pub(crate) device: Option<String>,
    pub(crate) seq: u64,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl LastEventId {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        if let Some(rest) = raw.strip_prefix("ops:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() != 5 {
                return None;
            }
            let optional = |part: &str| (part != "-").then(|| part.to_owned());
            return Some(LastEventId {
                source: parts[0].to_owned(),
                epoch: optional(parts[1]),
                boot: optional(parts[2]),
                device: optional(parts[3]),
                seq: parts[4].parse().ok()?,
            });
        }
        if let Some(rest) = raw.strip_prefix("device:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() != 2 {
                return None;
            }
            return Some(LastEventId {
                source: "device_journal".to_owned(),
                device: Some(parts[0].to_owned()),
                seq: parts[1].parse().ok()?,
                ..Default::default()
            });
        }
        None
    }

    /// The cursor a real row carries, or `None` when it cannot be paged by sequence.
    pub(crate) fn from_row(row: &Value) -> Option<Self> {
        let event = row
            .get("device_event")
            .and_then(|v| v.get("event"))
            .unwrap_or(row);
        let seq = event
            .get("seq")
            .and_then(Value::as_u64)
            .or_else(|| row.get("seq").and_then(Value::as_u64))
            .or_else(|| row.get("machine_seq").and_then(Value::as_u64))?;
        let device = row
            .get("device_event")
            .and_then(|v| v.get("device"))
            .and_then(Value::as_str)
            .or_else(|| row.get("device_id").and_then(Value::as_str))
            .or_else(|| row.get("device").and_then(Value::as_str));
        let text = |value: Option<&Value>| {
            value.and_then(|v| match v {
                Value::String(raw) => Some(raw.clone()),
                Value::Number(number) => Some(number.to_string()),
                _ => None,
            })
        };
        Some(LastEventId {
            source: row
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("device_journal")
                .to_owned(),
            epoch: text(row.get("epoch").or_else(|| event.get("epoch"))),
            boot: text(row.get("boot").or_else(|| event.get("boot"))),
            device: device.map(str::to_owned),
            seq,
        })
    }

    pub(crate) fn to_header(&self) -> String {
        format!(
            "ops:{}:{}:{}:{}:{}",
            self.source,
            self.epoch.as_deref().unwrap_or("-"),
            self.boot.as_deref().unwrap_or("-"),
            self.device.as_deref().unwrap_or("-"),
            self.seq
        )
    }

    pub(super) fn reread(&self) -> String {
        match &self.device {
            Some(device) => format!("/ops/query?after={}&device={device}", self.to_header()),
            None => format!("/ops/query?after={}", self.to_header()),
        }
    }
}

/// What a resume answered: only real buffered rows, explicit gaps, and the next cursor.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct OpsReplay {
    pub(crate) events: Vec<Value>,
    pub(crate) gaps: Vec<GapEvent>,
    pub(crate) newest: Option<String>,
    /// A malformed `Last-Event-ID` is reported, never treated as "no cursor" and served a snapshot.
    pub(crate) rejected_cursor: bool,
    /// Gap markers folded into others before this answer; 0 when every gap was still distinct.
    pub(crate) coalesced_gaps: usize,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(super) fn row_matches_device(row: &Value, device: Option<&str>) -> bool {
    let Some(device) = device else { return true };
    row.get("device_event")
        .and_then(|v| v.get("device"))
        .and_then(Value::as_str)
        .or_else(|| row.get("device_id").and_then(Value::as_str))
        .or_else(|| row.get("device").and_then(Value::as_str))
        == Some(device)
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(super) fn different_domain(left: Option<&str>, right: Option<&str>) -> bool {
    matches!((left, right), (Some(left), Some(right)) if left != right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{Audit, AUDIT_MAX_BYTES};

    /// A directory this module owns; the parent test module has its own copy.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("summrise-ops-unit-{}-{label}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory is creatable");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn cursor_headers_parse_and_a_bad_one_is_reported() {
        let id = LastEventId {
            source: "device_journal".to_owned(),
            epoch: Some("e1".to_owned()),
            boot: Some("b1".to_owned()),
            device: Some("d".to_owned()),
            seq: 9,
        };
        let header = id.to_header();
        assert_eq!(header, "ops:device_journal:e1:b1:d:9");
        assert_eq!(LastEventId::parse(&header), Some(id));
        assert_eq!(
            LastEventId::parse("device:d:3"),
            Some(LastEventId {
                source: "device_journal".to_owned(),
                device: Some("d".to_owned()),
                seq: 3,
                ..Default::default()
            })
        );
        assert_eq!(LastEventId::parse("device:d"), None);
        assert_eq!(LastEventId::parse("ops:device_journal:-:b1:d:bad"), None);
        assert_eq!(
            LastEventId::parse("ops:device_journal:-:b1:9"),
            None,
            "the device is part of the cursor"
        );

        let dir = TempDir::new("cursor-bad");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        let replay = audit.ops_resume(Some("not-a-cursor"));
        assert!(replay.rejected_cursor);
        assert!(
            replay.events.is_empty(),
            "a bad cursor serves no silent snapshot"
        );
    }
}
