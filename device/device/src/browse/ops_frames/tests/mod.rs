//! The ops_frames tests, one file per cluster.

use super::*;
use std::path::PathBuf;
use std::time::Duration;

mod budget;
mod envelope;
mod fallback;
mod fanout;
mod managed;
mod screencast;

fn frame(seq: u64, bytes: usize) -> FrameFields {
    FrameFields {
        frame_id: format!("dev:1:{seq}"),
        ts: 1_700_000_000_000 + seq,
        seq,
        keyframe: seq == 1,
        gen: 1,
        w: 1920,
        h: 1080,
        codec: "h264",
        bytes,
        data: "AAAA".to_owned(),
    }
}

struct TempInstall {
    root: PathBuf,
}

impl TempInstall {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "summrise-ops-frames-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }
}

impl Drop for TempInstall {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
