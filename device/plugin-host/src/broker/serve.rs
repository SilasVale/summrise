//! The transport half of the broker: one framed request in, one framed answer out.
//!
//! A connection is bounded by a frame timeout and a request byte cap before it is parsed; every
//! refusal is the same safe shape, so a bad frame never echoes its bytes back.

use std::sync::Arc;
use std::time::Duration;

use subtle::ConstantTimeEq;
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, BufWriter,
};

use super::{BrokerRequest, BrokerResponse, BrokerServer, SafeBrokerError, MAX_REQUEST_BYTES};

pub(super) fn refused(message: &str) -> BrokerResponse {
    BrokerResponse::Refused(SafeBrokerError::new(message))
}

pub(super) fn constant_time_eq(left: &str, right: &str) -> bool {
    left.as_bytes().ct_eq(right.as_bytes()).into()
}

pub(super) async fn serve_stream<S>(
    stream: S,
    server: Arc<BrokerServer>,
    frame_timeout: Duration,
) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (read, write) = tokio::io::split(stream);
    let mut reader = BufReader::new(read);
    let mut writer = BufWriter::new(write);
    let mut line = String::new();
    let read = tokio::time::timeout(frame_timeout, async {
        (&mut reader)
            .take((MAX_REQUEST_BYTES + 1) as u64)
            .read_line(&mut line)
            .await
    })
    .await;
    let read = match read {
        Ok(Ok(read)) => read,
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::InvalidData => {
            write_response(&mut writer, &refused("the broker request was refused")).await?;
            return Ok(());
        }
        Ok(Err(error)) => return Err(error),
        Err(_) => {
            write_response(&mut writer, &refused("the broker request was refused")).await?;
            return Ok(());
        }
    };
    if read == 0 || line.len() > MAX_REQUEST_BYTES {
        write_response(&mut writer, &refused("the broker request was refused")).await?;
        return Ok(());
    }
    let response = match serde_json::from_str::<BrokerRequest>(&line) {
        Ok(request) => server.handle(request).await,
        Err(_) => refused("the broker request was refused"),
    };
    write_response(&mut writer, &response).await
}

async fn write_response<W>(writer: &mut W, response: &BrokerResponse) -> std::io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    let bytes = serde_json::to_vec(response).map_err(std::io::Error::other)?;
    writer.write_all(&bytes).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}
