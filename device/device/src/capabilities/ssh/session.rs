//! The shell half of an SSH session: the remote shell handle, its channel writer, and the reader
//! that drains the channel's output.

use std::fmt;
use std::time::Instant;

use russh::client::{Handle, Msg};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};

use super::handler::ClientHandler;
use super::types::SshError;

/// How much one write hands to the channel before checking its deadline.
///
/// A single `data` of a megabyte would be one unbounded await on the channel's flow-control
/// window; chunks let the write notice its deadline and keep one call from asking the transport
/// to accept more than a terminal's queue can hold at once.
const WRITE_CHUNK_BYTES: usize = 1024;

/// A remote shell, with the host key that was checked for it.
pub struct SshSession {
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) user: String,
    /// The output half, taken once by the registry's reader task.
    pub(super) reader: Option<ChannelReadHalf>,
    pub(super) writer: ChannelWriteHalf<Msg>,
    /// Keeps the connection's event loop alive; dropping it ends the transport.
    pub(super) _handle: Handle<ClientHandler>,
}

impl fmt::Debug for SshSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshSession")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

impl SshSession {
    /// The connected host's name or address.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The connected port. This is the port the server bound, not the caller's `0`.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The user the shell runs as.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// `user@host:port`, the session label `terminal.list` reports.
    pub fn label(&self) -> String {
        format!("{}@{}:{}", self.user(), self.host(), self.port())
    }

    /// Take the output half. It can be taken once.
    pub fn take_reader(&mut self) -> Option<SshReader> {
        self.reader.take().map(|read| SshReader { read })
    }

    /// Write bytes to the remote shell, giving up at `deadline`.
    ///
    /// The chunks keep the call's deadline meaningful under flow control: one `data` of a whole
    /// payload would only return once every byte entered the channel's window.
    pub async fn write(&self, bytes: &[u8], deadline: Instant) -> Result<usize, SshError> {
        let mut offset = 0;
        while offset < bytes.len() {
            if Instant::now() >= deadline {
                return Err(SshError::WriteTimeout);
            }
            let end = (offset + WRITE_CHUNK_BYTES).min(bytes.len());
            self.writer
                .data(&bytes[offset..end])
                .await
                .map_err(SshError::from)?;
            offset = end;
        }
        Ok(offset)
    }

    /// Resize the remote pseudo-terminal.
    pub async fn resize(&self, rows: u16, cols: u16) -> Result<(), SshError> {
        self.writer
            .window_change(cols as u32, rows as u32, 0, 0)
            .await
            .map_err(SshError::from)
    }

    /// Ask the server to close the channel.
    pub async fn close(&self) -> Result<(), SshError> {
        self.writer.close().await.map_err(SshError::from)
    }
}

/// The output half of a session: one chunk at a time, `None` when the channel ends.
pub struct SshReader {
    read: ChannelReadHalf,
}

impl SshReader {
    /// The next chunk of output, or `None` once the remote closed the channel.
    pub async fn next_chunk(&mut self) -> Option<Vec<u8>> {
        loop {
            match self.read.wait().await {
                Some(ChannelMsg::Data { data }) => return Some(Vec::from(&*data)),
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => return None,
                Some(_) => {}
            }
        }
    }
}
