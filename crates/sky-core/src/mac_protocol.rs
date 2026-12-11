use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sky_protocol::{ServerErrorCode, SkyError};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Mutex;

pub const MAC_IPC_PROTOCOL_VERSION: &str = "CodexComputerUseIPC-5";
pub const MAC_MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
pub const MAC_DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub const MAC_SOCKET_ENV: &str = "SKY_CUA_SERVICE_NATIVE_PIPE_PATH";
pub const MAC_DEFAULT_SOCKET_REL: &str =
    "Library/Group Containers/2DC432GLL2.com.openai.sky.CUAService/IPC/computeruse.sock";

/// Resolve the macOS CUA native IPC Unix socket path.
pub fn resolve_mac_socket_path() -> Result<PathBuf, SkyError> {
    let env_val = std::env::var(MAC_SOCKET_ENV).ok();
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    resolve_mac_socket_path_with(env_val.as_deref(), home.as_deref())
}

pub fn resolve_mac_socket_path_with(
    env_override: Option<&str>,
    home_dir: Option<&Path>,
) -> Result<PathBuf, SkyError> {
    if let Some(p) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let home = home_dir.ok_or_else(|| SkyError::Transport {
        message: "HOME is not set; cannot resolve default macOS CUA socket path".to_string(),
        restart: false,
    })?;
    Ok(home.join(MAC_DEFAULT_SOCKET_REL))
}

/// Write a 4-byte little-endian length-prefixed frame, enforcing `max_bytes`.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
    max_bytes: usize,
) -> Result<(), SkyError> {
    if payload.len() > max_bytes {
        return Err(SkyError::Protocol(format!(
            "Outbound frame size {} exceeds maximum {} bytes",
            payload.len(),
            max_bytes
        )));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| SkyError::Protocol("Outbound frame length overflows u32".to_string()))?;
    writer.write_all(&len.to_le_bytes()).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Read a 4-byte little-endian length-prefixed frame, enforcing `max_bytes`.
pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Vec<u8>, SkyError> {
    let mut header = [0u8; 4];
    reader.read_exact(&mut header).await?;
    let len = u32::from_le_bytes(header) as usize;
    if len == 0 || len > max_bytes {
        return Err(SkyError::Protocol(format!(
            "Inbound frame size {len} outside valid range 1..={max_bytes}"
        )));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    Ok(buf)
}

#[derive(Debug, Serialize)]
struct JsonRpcRequest<'a> {
    jsonrpc: &'static str,
    id: u64,
    method: &'a str,
    params: Value,
}

#[derive(Debug, Deserialize)]
struct JsonRpcResponse {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    result: Option<Value>,
    error: Option<JsonRpcError>,
}

#[derive(Debug, Deserialize)]
struct JsonRpcError {
    code: i32,
    message: String,
    #[serde(default)]
    data: Option<Value>,
}

/// macOS native IPC transport using 4-byte LE framed JSON-RPC 2.0 over a Unix domain socket
/// with `CodexComputerUseIPC-5` ping handshake.
#[derive(Debug)]
pub struct MacNativePipeTransport {
    socket_path: PathBuf,
    timeout: Duration,
    next_id: AtomicU64,
    #[cfg(unix)]
    stream: Mutex<Option<tokio::net::UnixStream>>,
    #[cfg(not(unix))]
    stream: Mutex<Option<()>>,
}

impl MacNativePipeTransport {
    pub fn new() -> Result<Self, SkyError> {
        let socket_path = resolve_mac_socket_path()?;
        Ok(Self::with_path_and_timeout(
            socket_path,
            Duration::from_millis(MAC_DEFAULT_TIMEOUT_MS),
        ))
    }

    pub fn with_path_and_timeout(socket_path: PathBuf, timeout: Duration) -> Self {
        Self {
            socket_path,
            timeout,
            next_id: AtomicU64::new(0),
            stream: Mutex::new(None),
        }
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub async fn close(&self) {
        let mut guard = self.stream.lock().await;
        *guard = None;
    }

    #[cfg(not(unix))]
    pub async fn request(&self, _method: &str, _params: Value) -> Result<Value, SkyError> {
        Err(SkyError::Transport {
            message: "MacNativePipeTransport requires a Unix platform".to_string(),
            restart: false,
        })
    }

    #[cfg(unix)]
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, SkyError> {
        let mut guard = self.stream.lock().await;
        if guard.is_none() {
            let mut stream = tokio::time::timeout(
                self.timeout,
                tokio::net::UnixStream::connect(&self.socket_path),
            )
            .await
            .map_err(|_| SkyError::Transport {
                message: format!(
                    "Timed out connecting to macOS IPC socket {}",
                    self.socket_path.display()
                ),
                restart: true,
            })?
            .map_err(|err| SkyError::Transport {
                message: format!(
                    "Failed connecting to macOS IPC socket {}: {err}",
                    self.socket_path.display()
                ),
                restart: true,
            })?;

            // Perform CodexComputerUseIPC-5 ping handshake.
            let ping_id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
            let ping_res = tokio::time::timeout(
                self.timeout,
                Self::round_trip(
                    &mut stream,
                    ping_id,
                    "ping",
                    json!({ "protocolVersion": MAC_IPC_PROTOCOL_VERSION }),
                ),
            )
            .await
            .map_err(|_| SkyError::Transport {
                message: "Timed out during macOS IPC ping handshake".to_string(),
                restart: true,
            })??;

            if let Some(version) = ping_res
                .get("protocolVersion")
                .and_then(Value::as_str)
            {
                if version != MAC_IPC_PROTOCOL_VERSION {
                    return Err(SkyError::ComputerUse {
                        code: Some(ServerErrorCode::IncompatibleClientVersion),
                        error_name: "IncompatibleClientVersion".to_string(),
                        message: format!(
                            "Expected protocol {MAC_IPC_PROTOCOL_VERSION}, got {version}"
                        ),
                        request_type: Some("ping".to_string()),
                    });
                }
            }

            *guard = Some(stream);
        }

        let stream = guard.as_mut().expect("stream initialized");
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;

        match tokio::time::timeout(self.timeout, Self::round_trip(stream, id, method, params)).await
        {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(err)) => {
                // Drop connection on transport/IO/protocol errors so the next call reconnects.
                if matches!(
                    err,
                    SkyError::Io(_) | SkyError::Protocol(_) | SkyError::Transport { .. }
                ) {
                    *guard = None;
                }
                Err(err)
            }
            Err(_) => {
                *guard = None;
                Err(SkyError::Transport {
                    message: format!("Timed out waiting for macOS IPC response to '{method}'"),
                    restart: true,
                })
            }
        }
    }

    #[cfg(unix)]
    async fn round_trip(
        stream: &mut tokio::net::UnixStream,
        id: u64,
        method: &str,
        params: Value,
    ) -> Result<Value, SkyError> {
        let req = JsonRpcRequest {
            jsonrpc: "2.0",
            id,
            method,
            params,
        };
        let payload = serde_json::to_vec(&req)?;
        write_frame(stream, &payload, MAC_MAX_FRAME_BYTES).await?;

        let raw = read_frame(stream, MAC_MAX_FRAME_BYTES).await?;
        let resp: JsonRpcResponse = serde_json::from_slice(&raw)?;

        if let Some(resp_id) = resp.id.as_ref().and_then(Value::as_u64) {
            if resp_id != id {
                return Err(SkyError::Protocol(format!(
                    "Mismatched JSON-RPC response id: expected {id}, got {resp_id}"
                )));
            }
        }

        if let Some(err) = resp.error {
            let code = ServerErrorCode::from_i32(err.code);
            let error_name = err
                .data
                .as_ref()
                .and_then(|d| d.get("errorName").and_then(Value::as_str))
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| {
                    code.map(|c| format!("{c:?}"))
                        .unwrap_or_else(|| format!("Error({})", err.code))
                });
            return Err(SkyError::ComputerUse {
                code,
                error_name,
                message: err.message,
                request_type: Some(method.to_string()),
            });
        }

        Ok(resp.result.unwrap_or(Value::Null))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_mac_socket_path_from_env_or_home() {
        let from_env = resolve_mac_socket_path_with(Some(" /tmp/custom.sock "), None).unwrap();
        assert_eq!(from_env, PathBuf::from("/tmp/custom.sock"));

        let from_home =
            resolve_mac_socket_path_with(None, Some(Path::new("/Users/alice"))).unwrap();
        assert_eq!(
            from_home,
            PathBuf::from(
                "/Users/alice/Library/Group Containers/2DC432GLL2.com.openai.sky.CUAService/IPC/computeruse.sock"
            )
        );
    }

    #[tokio::test]
    async fn frame_roundtrip_and_limit_enforcement() {
        let mut wire = Vec::new();
        write_frame(&mut wire, b"hello", MAC_MAX_FRAME_BYTES)
            .await
            .unwrap();
        assert_eq!(&wire[..4], &5u32.to_le_bytes());

        let mut cursor = std::io::Cursor::new(wire);
        let decoded = read_frame(&mut cursor, MAC_MAX_FRAME_BYTES).await.unwrap();
        assert_eq!(decoded, b"hello");

        let mut sink = Vec::new();
        assert!(write_frame(&mut sink, b"123456789", 4).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn performs_ping_handshake_and_rpc_over_unix_socket() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("cua.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // 1. Expect ping handshake
            let ping_bytes = read_frame(&mut stream, MAC_MAX_FRAME_BYTES).await.unwrap();
            let ping: Value = serde_json::from_slice(&ping_bytes).unwrap();
            assert_eq!(ping["method"], "ping");
            assert_eq!(ping["params"]["protocolVersion"], MAC_IPC_PROTOCOL_VERSION);
            let resp = serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": ping["id"],
                "result": { "protocolVersion": MAC_IPC_PROTOCOL_VERSION }
            }))
            .unwrap();
            write_frame(&mut stream, &resp, MAC_MAX_FRAME_BYTES)
                .await
                .unwrap();

            // 2. Expect actual method call
            let req_bytes = read_frame(&mut stream, MAC_MAX_FRAME_BYTES).await.unwrap();
            let req: Value = serde_json::from_slice(&req_bytes).unwrap();
            assert_eq!(req["method"], "list_apps");
            let resp2 = serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": ["Safari"]
            }))
            .unwrap();
            write_frame(&mut stream, &resp2, MAC_MAX_FRAME_BYTES)
                .await
                .unwrap();
        });

        let client =
            MacNativePipeTransport::with_path_and_timeout(sock, Duration::from_secs(5));
        let apps = client.request("list_apps", json!({})).await.unwrap();
        assert_eq!(apps, json!(["Safari"]));
        client.close().await;
        server.await.unwrap();
    }
}
