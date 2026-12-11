use std::collections::HashMap;
#[cfg(unix)]
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex, mpsc};
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::protocol::TrustedWorkerRequest;

type DynAsyncWriter = Box<dyn AsyncWrite + Unpin + Send>;

struct PipeEntry {
    writer: Arc<Mutex<DynAsyncWriter>>,
    reader_abort: AbortHandle,
}

/// Async broker for trusted-worker native IPC pipes (Unix domain sockets on Unix,
/// Windows Named Pipes on Windows).
#[derive(Clone)]
pub struct NativePipeBroker {
    pipes: Arc<Mutex<HashMap<String, PipeEntry>>>,
    default_connect_timeout: Option<Duration>,
    event_tx: mpsc::UnboundedSender<TrustedWorkerRequest>,
}

impl NativePipeBroker {
    pub fn new(
        default_connect_timeout_ms: Option<u64>,
        event_tx: mpsc::UnboundedSender<TrustedWorkerRequest>,
    ) -> Self {
        Self {
            pipes: Arc::new(Mutex::new(HashMap::new())),
            default_connect_timeout: default_connect_timeout_ms.map(Duration::from_millis),
            event_tx,
        }
    }

    pub async fn connect(
        &self,
        socket_path: &str,
        timeout_ms: Option<u64>,
    ) -> Result<String, String> {
        let connect_timeout = timeout_ms
            .map(Duration::from_millis)
            .or(self.default_connect_timeout);

        let (read_half, write_half) =
            connect_platform_pipe(socket_path, connect_timeout).await?;

        let pipe_id = Uuid::new_v4().to_string();
        let writer: Arc<Mutex<DynAsyncWriter>> = Arc::new(Mutex::new(write_half));

        let pipes_ref = Arc::clone(&self.pipes);
        let event_tx = self.event_tx.clone();
        let reader_pipe_id = pipe_id.clone();

        let handle = tokio::spawn(async move {
            let mut read_half = read_half;
            let mut buf = vec![0u8; 64 * 1024];
            let close_err = loop {
                match read_half.read(&mut buf).await {
                    Ok(0) => break None,
                    Ok(n) => {
                        let data_base64 =
                            base64::engine::general_purpose::STANDARD.encode(&buf[..n]);
                        let _ = event_tx.send(TrustedWorkerRequest::NativePipeData {
                            connection_id: reader_pipe_id.clone(),
                            data_base64,
                        });
                    }
                    Err(e) => break Some(e.to_string()),
                }
            };

            pipes_ref.lock().await.remove(&reader_pipe_id);
            let _ = event_tx.send(TrustedWorkerRequest::NativePipeClosed {
                connection_id: reader_pipe_id,
                error: close_err,
            });
        });

        self.pipes.lock().await.insert(
            pipe_id.clone(),
            PipeEntry {
                writer,
                reader_abort: handle.abort_handle(),
            },
        );

        Ok(pipe_id)
    }

    pub async fn write(&self, pipe_id: &str, data_base64: &str) -> Result<(), String> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data_base64)
            .map_err(|e| format!("Invalid base64 payload for native pipe write: {e}"))?;

        let writer = {
            let guard = self.pipes.lock().await;
            let entry = guard
                .get(pipe_id)
                .ok_or_else(|| format!("Unknown or closed native pipe '{pipe_id}'"))?;
            Arc::clone(&entry.writer)
        };

        let mut w = writer.lock().await;
        w.write_all(&bytes)
            .await
            .map_err(|e| format!("Failed writing to native pipe '{pipe_id}': {e}"))?;
        w.flush()
            .await
            .map_err(|e| format!("Failed flushing native pipe '{pipe_id}': {e}"))?;
        Ok(())
    }

    pub async fn close(&self, pipe_id: &str) -> Result<(), String> {
        let removed = self.pipes.lock().await.remove(pipe_id);
        if let Some(entry) = removed {
            entry.reader_abort.abort();
            let mut w = entry.writer.lock().await;
            let _ = w.shutdown().await;
        }
        Ok(())
    }

    pub async fn close_all(&self) {
        let entries: Vec<PipeEntry> = {
            let mut guard = self.pipes.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for entry in entries {
            entry.reader_abort.abort();
            let mut w = entry.writer.lock().await;
            let _ = w.shutdown().await;
        }
    }
}

#[cfg(unix)]
async fn connect_platform_pipe(
    socket_path: &str,
    connect_timeout: Option<Duration>,
) -> Result<(Box<dyn AsyncRead + Unpin + Send>, DynAsyncWriter), String> {
    use std::os::unix::fs::FileTypeExt as _;
    use tokio::net::UnixStream;

    let path = Path::new(socket_path);
    if !path.is_absolute() {
        return Err(format!(
            "Native pipe path must be absolute: '{socket_path}'"
        ));
    }

    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|e| format!("Failed to stat native pipe socket '{socket_path}': {e}"))?;

    if !meta.file_type().is_socket() {
        return Err(format!(
            "Native pipe path is not a Unix domain socket: '{socket_path}'"
        ));
    }

    let stream = match connect_timeout {
        Some(dur) => tokio::time::timeout(dur, UnixStream::connect(path))
            .await
            .map_err(|_| {
                format!(
                    "Timed out connecting to native pipe socket '{socket_path}' after {}ms",
                    dur.as_millis()
                )
            })?
            .map_err(|e| format!("Failed to connect to native pipe '{socket_path}': {e}"))?,
        None => UnixStream::connect(path)
            .await
            .map_err(|e| format!("Failed to connect to native pipe '{socket_path}': {e}"))?,
    };

    let (read_half, write_half) = stream.into_split();
    Ok((Box::new(read_half), Box::new(write_half)))
}

#[cfg(windows)]
async fn connect_platform_pipe(
    socket_path: &str,
    connect_timeout: Option<Duration>,
) -> Result<(Box<dyn AsyncRead + Unpin + Send>, DynAsyncWriter), String> {
    use tokio::net::windows::named_pipe::ClientOptions;

    if socket_path.trim().is_empty() {
        return Err("Native pipe path must not be empty".to_string());
    }

    let deadline = connect_timeout.map(|d| tokio::time::Instant::now() + d);
    let client = loop {
        match ClientOptions::new().open(socket_path) {
            Ok(c) => break c,
            Err(e) if e.raw_os_error() == Some(231) => {
                // ERROR_PIPE_BUSY: wait briefly and retry until deadline
                if let Some(dl) = deadline {
                    if tokio::time::Instant::now() >= dl {
                        return Err(format!(
                            "Timed out connecting to Windows named pipe '{socket_path}'"
                        ));
                    }
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Err(e) => {
                return Err(format!(
                    "Failed to connect to Windows named pipe '{socket_path}': {e}"
                ));
            }
        }
    };

    let (read_half, write_half) = tokio::io::split(client);
    Ok((Box::new(read_half), Box::new(write_half)))
}
