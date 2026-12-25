use serde_json::{Value, json};
use std::io::{self, ErrorKind};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub async fn read(input: &mut (impl AsyncRead + Unpin), limit: usize) -> io::Result<Value> {
    let length = input.read_u32_le().await? as usize;
    if length == 0 || length > limit {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; length];
    input.read_exact(&mut bytes).await?;
    let v: Value = serde_json::from_slice(&bytes)?;
    if v["jsonrpc"] != "2.0"
        || v.get("id").is_some_and(|id| !id.is_string())
        || (if v.get("method").is_some() {
            !v["method"].is_string() || v.get("result").is_some() || v.get("error").is_some()
        } else {
            v.get("id").is_none() || v.get("result").is_some() == v.get("error").is_some()
        })
    {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(v)
}
pub async fn write(
    output: &mut (impl AsyncWrite + Unpin),
    v: &Value,
    limit: usize,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(v)?;
    if bytes.len() > limit || bytes.len() > u32::MAX as usize {
        return Err(ErrorKind::InvalidData.into());
    }
    output.write_u32_le(bytes.len() as u32).await?;
    output.write_all(&bytes).await?;
    output.flush().await
}
pub fn request(id: &str, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
pub fn notify(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}
pub fn result(id: &str, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
pub fn error(id: &str, key: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":key}})
}
