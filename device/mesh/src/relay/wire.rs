//! The relay's wire I/O: length-prefixed frame bodies and pairing control messages.
//!
//! [`read_frame_body`] and [`write_frame_body`] move one length-prefixed body,
//! checking the cap before allocating; [`copy_frames`] uses them to forward
//! bodies without interpreting them, which is what keeps the relay opaque.
//! [`read_control`], [`write_control`] and [`write_reply`] speak the pairing
//! protocol, and [`validate_session_id`] refuses an id the relay cannot key a
//! table on.
//!
//! Visibility note (a pure move from `relay.rs`): the items are `pub(super)`
//! here and re-exported by the parent module, so their existing paths keep
//! working for the server, the client and the tests.

use std::io;

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::frame::{LENGTH_PREFIX_BYTES, MAX_FRAME_BYTES};

use super::{PairReply, RelayError, MAX_CONTROL_BYTES, MAX_SESSION_ID_BYTES};

/// Forward length-prefixed bodies without interpreting them.
///
/// This is the function that makes the relay opaque: it owns a four-byte
/// prefix and a byte vector, and it never asks what kind of frame the body
/// is. The cap is checked before the vector is allocated.
pub(super) async fn copy_frames<R, W>(reader: &mut R, writer: &mut W) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    while let Some(body) = read_frame_body(reader, MAX_FRAME_BYTES).await? {
        write_frame_body(writer, &body).await?;
    }
    Ok(())
}

/// Read one length-prefixed body, or `None` at a clean frame boundary.
///
/// The length is capped **before** the body buffer exists, so a peer cannot
/// announce four gigabytes and make the relay allocate it.
pub(super) async fn read_frame_body<R>(reader: &mut R, max: usize) -> io::Result<Option<Vec<u8>>>
where
    R: AsyncRead + Unpin,
{
    let mut prefix = [0u8; LENGTH_PREFIX_BYTES];
    let mut filled = 0;
    while filled < prefix.len() {
        match reader.read(&mut prefix[filled..]).await {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "a frame prefix ended in the middle",
                ))
            }
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    let length = u32::from_be_bytes(prefix) as usize;
    if length > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a frame announced {length} bytes; the cap is {max}"),
        ));
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).await?;
    Ok(Some(body))
}

/// Write one length-prefixed body unchanged.
pub(super) async fn write_frame_body<W>(writer: &mut W, body: &[u8]) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    writer.write_all(&(body.len() as u32).to_be_bytes()).await?;
    writer.write_all(body).await?;
    writer.flush().await
}

/// Read one pairing control message.
pub(super) async fn read_control<T>(reader: &mut TcpStream) -> Result<T, RelayError>
where
    T: serde::de::DeserializeOwned,
{
    let body = read_frame_body(reader, MAX_CONTROL_BYTES)
        .await?
        .ok_or_else(|| {
            RelayError::MalformedHandshake("the control stream ended before a message".to_owned())
        })?;
    serde_json::from_slice(&body).map_err(|error| RelayError::MalformedHandshake(error.to_string()))
}

/// Write one pairing control message.
pub(super) async fn write_control<T>(writer: &mut TcpStream, value: &T) -> Result<(), RelayError>
where
    T: Serialize,
{
    let body = serde_json::to_vec(value)
        .map_err(|error| RelayError::MalformedHandshake(error.to_string()))?;
    write_frame_body(writer, &body).await?;
    Ok(())
}

/// Answer a pairing request.
pub(super) async fn write_reply(
    writer: &mut TcpStream,
    ok: bool,
    reason: Option<&str>,
) -> Result<(), RelayError> {
    write_control(
        writer,
        &PairReply {
            ok,
            reason: reason.map(str::to_owned),
        },
    )
    .await
}

/// Refuse a session id the relay cannot key a table on.
pub(super) fn validate_session_id(session: &str) -> Result<(), RelayError> {
    if session.is_empty() {
        return Err(RelayError::BadSessionId(
            "a session id must not be empty".to_owned(),
        ));
    }
    if session.len() > MAX_SESSION_ID_BYTES {
        return Err(RelayError::BadSessionId(format!(
            "a session id is at most {MAX_SESSION_ID_BYTES} bytes; this one is {}",
            session.len()
        )));
    }
    Ok(())
}
