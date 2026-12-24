//! Reading a child's two output streams on their own threads: the bounded head, the observed
//! total, and the sealed handoff a worker joins.
//!
//! While a stream is read, its decoded text is also published to the live-run store so the
//! desktop Run window and `runs.status` can follow a command that is still running. Sealing at
//! handoff stops further publication: the live output and the captured head describe the same
//! bytes up to that point.

use std::io::{self, Read};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::runs_live::text::StreamDecoder;
use crate::runs_live::LiveRuns;

use super::lock;

/// Where one capture thread publishes decoded output while the run is in flight.
pub(super) struct LiveSink {
    pub(super) live: Arc<LiveRuns>,
    pub(super) id: String,
}

impl LiveSink {
    fn append(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.live.append_output(&self.id, bytes);
        }
    }
}

/// One stream's retained head, observed byte count, and possible omission of data.
#[derive(Default)]
pub(super) struct Captured {
    /// The head of the stream, at most the cap.
    pub(super) bytes: Vec<u8>,
    /// Bytes published before handoff, including drained excess; possibly a lower bound.
    pub(super) total: u64,
    /// The cap or incomplete capture may have omitted stream data.
    pub(super) truncated: bool,
}

#[derive(Default)]
pub(super) struct CaptureState {
    pub(super) captured: Captured,
    pub(super) eof: bool,
    pub(super) sealed: bool,
}

pub(super) struct CaptureTask {
    pub(super) handle: thread::JoinHandle<()>,
    pub(super) state: Arc<Mutex<CaptureState>>,
}

pub(super) fn spawn_capture(
    stream: impl Read + Send + 'static,
    cap: usize,
    sink: Option<LiveSink>,
) -> CaptureTask {
    let state = Arc::new(Mutex::new(CaptureState::default()));
    let reader_state = Arc::clone(&state);
    let handle = thread::spawn(move || capture(stream, cap, reader_state, sink));
    CaptureTask { handle, state }
}

/// Drain outside the lock, publishing bounded heads, observed totals and live decoded text until
/// handoff. After sealing, continue draining without refilling the transferred head, changing its
/// count or publishing more live bytes.
fn capture(
    mut stream: impl Read,
    cap: usize,
    state: Arc<Mutex<CaptureState>>,
    sink: Option<LiveSink>,
) {
    let mut decoder = StreamDecoder::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => {
                let mut state = lock(&state);
                if !state.sealed {
                    // Flush a held partial character / undecided run once the stream ended, then
                    // close the live stream before EOF is visible to the handoff.
                    if let Some(sink) = sink.as_ref() {
                        sink.append(decoder.finish().as_bytes());
                    }
                    state.eof = true;
                }
                break;
            }
            Ok(read) => {
                let mut state = lock(&state);
                if state.sealed {
                    continue;
                }
                if let Some(sink) = sink.as_ref() {
                    sink.append(decoder.push(&chunk[..read]).as_bytes());
                }
                let captured = &mut state.captured;
                captured.total += read as u64;
                let room = cap.saturating_sub(captured.bytes.len());
                let keep = room.min(read);
                captured.bytes.extend_from_slice(&chunk[..keep]);
                if keep < read {
                    captured.truncated = true;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            // No clean EOF: the child's exit status still describes execution, while handoff
            // marks the capture incomplete and preserves every previously published read.
            Err(_) => break,
        }
    }
}

/// How long each capture thread may keep the call after the child has been reaped.
///
/// A descendant may hold an inherited write end indefinitely. Preserve the existing per-stream
/// two-second grace (stdout then stderr), so both streams can add about four seconds to the call.
const CAPTURE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Seal and transfer published progress, joining only a reader that has finished.
/// An unfinished detached reader retains its read handle, thread and small state until it exits;
/// this bounded handoff does not cancel a blocking read or promise leak-free cancellation.
pub(super) fn join_capture(task: Option<CaptureTask>) -> Captured {
    let Some(task) = task else {
        return Captured {
            truncated: true,
            ..Captured::default()
        };
    };
    let deadline = Instant::now() + CAPTURE_GRACE;
    while !task.handle.is_finished() {
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let panicked = task.handle.is_finished() && task.handle.join().is_err();
    // Inspect poison here rather than hiding it through the recovering lock helper. Recheck EOF
    // under this final lock: it may have arrived as the grace expired. This lock is the snapshot
    // boundary; chunks read but not yet published are deliberately outside the returned count.
    let (mut state, poisoned) = match task.state.lock() {
        Ok(state) => (state, false),
        Err(error) => (error.into_inner(), true),
    };
    state.sealed = true;
    let mut captured = std::mem::take(&mut state.captured);
    captured.truncated |= !state.eof || panicked || poisoned;
    captured
}
