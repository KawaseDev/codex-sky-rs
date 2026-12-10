use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use serde_json::Value;
use sky_protocol::SkyServiceRequest;

use crate::error::CuaError;

/// Dyn-compatible boxed future returned by [`NodeReplHost`] methods.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Host bridge abstraction mirroring `@oai/cua`'s `nodeRepl` runtime surface.
pub trait NodeReplHost: Send + Sync {
    fn env(&self) -> HashMap<String, String>;

    fn request_meta(&self) -> Option<Value>;

    fn has_write(&self) -> bool;

    fn has_emit_audio(&self) -> bool;

    fn rpc<'a>(
        &'a self,
        service: &'a str,
        request: Value,
    ) -> BoxFuture<'a, Result<Value, CuaError>>;

    fn write<'a>(
        &'a self,
        text: String,
        item_id: Option<String>,
    ) -> BoxFuture<'a, Result<(), CuaError>>;

    fn emit_image<'a>(&'a self, bytes: Vec<u8>) -> BoxFuture<'a, Result<(), CuaError>>;

    fn emit_audio<'a>(&'a self, data_url: String) -> BoxFuture<'a, Result<(), CuaError>>;
}

/// Emit text to the host with `item_id = Some("cua.state")` unless `emit == Some(false)`.
pub async fn display_text(
    host: &dyn NodeReplHost,
    value: impl AsRef<str>,
    emit: Option<bool>,
) -> Result<(), CuaError> {
    if emit == Some(false) {
        return Ok(());
    }
    if host.has_write() {
        host.write(value.as_ref().to_string(), Some("cua.state".to_string()))
            .await?;
    }
    Ok(())
}

/// Format a JSON value (raw string or pretty-printed JSON) and emit it with `item_id = Some("cua.state")`.
pub async fn display_value(
    host: &dyn NodeReplHost,
    value: &Value,
    emit: Option<bool>,
) -> Result<(), CuaError> {
    if emit == Some(false) {
        return Ok(());
    }
    let text = match value.as_str() {
        Some(s) => s.to_string(),
        None => serde_json::to_string_pretty(value)?,
    };
    display_text(host, text, emit).await
}

/// Emit image bytes to the host unless `emit == Some(false)`.
pub async fn display_image(
    host: &dyn NodeReplHost,
    bytes: Vec<u8>,
    emit: Option<bool>,
) -> Result<(), CuaError> {
    if emit == Some(false) {
        return Ok(());
    }
    host.emit_image(bytes).await
}

/// Emit an audio data URL to the host unless `emit == Some(false)`.
pub async fn display_audio(
    host: &dyn NodeReplHost,
    data_url: String,
    emit: Option<bool>,
) -> Result<(), CuaError> {
    if emit == Some(false) {
        return Ok(());
    }
    if host.has_emit_audio() {
        host.emit_audio(data_url).await?;
    }
    Ok(())
}

/// Execute a method against the `"sky"` RPC service via [`SkyServiceRequest::Execute`].
pub(crate) async fn sky_execute(
    host: &dyn NodeReplHost,
    method: &str,
    args: Vec<Value>,
    client_id: Option<String>,
    window_protocol_version: Option<u32>,
) -> Result<Value, CuaError> {
    let req = SkyServiceRequest::Execute {
        method: method.to_string(),
        args,
        client_id,
        window_protocol_version,
    };
    host.rpc("sky", serde_json::to_value(req)?).await
}
