//! The splice bridge: length-prefixed relay bodies as a raw byte stream.
//!
//! The relay speaks length-prefixed bodies; rustls speaks bytes. One task
//! bridges the two directions: it reassembles each body for the TLS reader
//! and writes each TLS chunk as one body, over a bounded duplex so a slow
//! reader applies backpressure. The relay therefore still forwards an opaque
//! body and never has to know that TLS is inside it.
//!
//! Visibility note (a pure move from `relay_tls.rs`): `relay_duplex` is
//! `pub(super)` here so `session` and the parent module's tests can reach
//! the stream, as they did when it lived in `relay_tls.rs`. `read_body` and
//! `write_body` stay private to this module.

use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::frame::{LENGTH_PREFIX_BYTES, MAX_FRAME_BYTES};

/// Turn a paired relay splice into a raw byte stream for rustls.
///
/// The relay speaks length-prefixed bodies; rustls speaks bytes. One task
/// bridges the two: it reassembles each body for the TLS reader and writes
/// each TLS chunk as one body. The relay therefore still forwards an opaque
/// body and never has to know that TLS is inside it. The duplex between the
/// task and rustls is bounded, so a slow reader applies backpressure instead
/// of growing a queue.
pub(super) fn relay_duplex(io: TcpStream) -> tokio::io::DuplexStream {
    let (tls_side, bridge_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (mut relay_read, mut relay_write) = io.into_split();
        let (mut from_tls, mut to_tls) = tokio::io::split(bridge_side);

        let body_in = async {
            while let Some(body) = read_body(&mut relay_read).await? {
                to_tls.write_all(&body).await?;
            }
            to_tls.shutdown().await
        };
        let body_out = async {
            let mut buffer = [0u8; 16 * 1024];
            loop {
                let read = from_tls.read(&mut buffer).await?;
                if read == 0 {
                    relay_write.shutdown().await?;
                    return Ok(());
                }
                write_body(&mut relay_write, &buffer[..read]).await?;
            }
        };

        // Whichever direction ends first ends the bridge; dropping the other
        // half closes the relay socket.
        let _ = tokio::select! {
            result = body_in => result,
            result = body_out => result,
        };
    });
    tls_side
}

/// Read one relayed body, or `None` at a clean body boundary.
async fn read_body<R>(reader: &mut R) -> io::Result<Option<Vec<u8>>>
where
    R: AsyncRead + Unpin,
{
    let mut prefix = [0u8; LENGTH_PREFIX_BYTES];
    let mut filled = 0;
    while filled < prefix.len() {
        let read = reader.read(&mut prefix[filled..]).await?;
        if read == 0 {
            if filled == 0 {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "a relay body prefix ended in the middle",
            ));
        }
        filled += read;
    }
    let length = u32::from_be_bytes(prefix) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a relay body announced {length} bytes; the cap is {MAX_FRAME_BYTES}"),
        ));
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).await?;
    Ok(Some(body))
}

/// Write one relayed body and flush it to the relay.
async fn write_body<W>(writer: &mut W, body: &[u8]) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    writer.write_all(&(body.len() as u32).to_be_bytes()).await?;
    writer.write_all(body).await?;
    writer.flush().await
}
