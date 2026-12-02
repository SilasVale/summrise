//! Closed wire contracts and local transport for the per-plugin capability broker.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::SdkError;

const MAX_RESPONSE_BYTES: usize = 512 * 1024;

#[derive(Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WireRequest {
    pub(crate) kind: &'static str,
    pub(crate) broker_token: String,
    pub(crate) tool_name: String,
    pub(crate) profile: String,
    pub(crate) argv: Vec<String>,
    pub(crate) timeout_ms: u64,
    pub(crate) max_output_bytes: usize,
    pub(crate) call_token: String,
}

#[derive(Debug, Default)]
pub(crate) enum Field<T> {
    #[default]
    Absent,
    Null,
    Value(T),
}

impl<'de, T> Deserialize<'de> for Field<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        if value.is_null() {
            Ok(Self::Null)
        } else {
            T::deserialize(value)
                .map(Self::Value)
                .map_err(serde::de::Error::custom)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WireResponse {
    pub(crate) ok: bool,
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) exit_code: Field<Option<i32>>,
    #[serde(default)]
    pub(crate) stdout: Field<String>,
    #[serde(default)]
    pub(crate) stderr: Field<String>,
    #[serde(default)]
    pub(crate) duration_ms: Field<u128>,
    #[serde(default)]
    pub(crate) stdout_truncated: Field<bool>,
    #[serde(default)]
    pub(crate) stderr_truncated: Field<bool>,
    #[serde(default)]
    pub(crate) message: Field<String>,
}

pub(crate) async fn exchange_stream<S>(
    stream: S,
    request: &WireRequest,
) -> Result<WireResponse, SdkError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let bytes = serde_json::to_vec(request).map_err(|_| SdkError::Protocol)?;
    let (read, mut write) = tokio::io::split(stream);
    write.write_all(&bytes).await.map_err(|_| SdkError::Io)?;
    write.write_all(b"\n").await.map_err(|_| SdkError::Io)?;
    write.flush().await.map_err(|_| SdkError::Io)?;
    let mut reader = BufReader::new(read);
    let mut line = String::new();
    let read = (&mut reader)
        .take((MAX_RESPONSE_BYTES + 1) as u64)
        .read_line(&mut line)
        .await
        .map_err(|_| SdkError::Io)?;
    if read == 0 || line.len() > MAX_RESPONSE_BYTES {
        return Err(SdkError::Protocol);
    }
    serde_json::from_str(&line).map_err(|_| SdkError::Protocol)
}
