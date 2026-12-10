use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sky_protocol::{SkyError, Win3WindowChangedEvent, WindowsApprovalRequest};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

use crate::mac_protocol::{read_frame, write_frame};
use crate::transport::{RollingByteBuffer, STDERR_TAIL_LIMIT};

pub const WINDOWS_HELPER_LONG_TIMEOUT_MS: u64 = 15_000;
pub const WINDOWS_HELPER_DEFAULT_TIMEOUT_MS: u64 = 10_000;
pub const WINDOW_CHANGED_BUFFER_CAPACITY: usize = 64;

pub const WINDOWS_NATIVE_PIPE_MAX_OUT_BYTES: usize = 8 * 1024 * 1024;
pub const WINDOWS_NATIVE_PIPE_MAX_IN_BYTES: usize = 64 * 1024 * 1024;

/// Default per-method helper timeout (15000ms for heavier setup/capture/launch methods, 10000ms otherwise).
pub fn default_timeout_for_method(method: &str) -> Duration {
    match method {
        "setup"
        | "get_window_state"
        | "get_screenshot"
        | "launch_app"
        | "activate_window"
        | "list_apps"
        | "list_windows" => Duration::from_millis(WINDOWS_HELPER_LONG_TIMEOUT_MS),
        _ => Duration::from_millis(WINDOWS_HELPER_DEFAULT_TIMEOUT_MS),
    }
}

fn sanitize_marker_id(session_id: &str) -> String {
    let cleaned: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

/// Marker file path used to signal turn-ended cancellation to Windows helper processes.
pub fn turn_ended_marker_path(base_dir: &Path, session_id: &str) -> PathBuf {
    base_dir.join(format!(
        "sky-turn-ended-{}.marker",
        sanitize_marker_id(session_id)
    ))
}

/// Marker file path used to signal Escape-key user interruption to Windows helper processes.
pub fn escape_interrupt_marker_path(base_dir: &Path, session_id: &str) -> PathBuf {
    base_dir.join(format!(
        "sky-escape-interrupt-{}.marker",
        sanitize_marker_id(session_id)
    ))
}

pub fn default_turn_ended_marker_path(session_id: &str) -> PathBuf {
    turn_ended_marker_path(&std::env::temp_dir(), session_id)
}

pub fn default_escape_interrupt_marker_path(session_id: &str) -> PathBuf {
    escape_interrupt_marker_path(&std::env::temp_dir(), session_id)
}

/// Outbound NDJSON request sent to the Windows helper subprocess.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowsHelperRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_protocol_version: Option<u32>,
}

/// Fixed-capacity 64-event ring buffer for asynchronous Windows Window3 `windowChanged` notifications.
#[derive(Debug, Clone)]
pub struct WindowChangedRingBuffer {
    events: VecDeque<Win3WindowChangedEvent>,
    capacity: usize,
}

impl Default for WindowChangedRingBuffer {
    fn default() -> Self {
        Self::new(WINDOW_CHANGED_BUFFER_CAPACITY)
    }
}

impl WindowChangedRingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            events: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    pub fn push(&mut self, event: Win3WindowChangedEvent) {
        if self.capacity == 0 {
            return;
        }
        if self.events.len() == self.capacity {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    pub fn drain(&mut self) -> Vec<Win3WindowChangedEvent> {
        self.events.drain(..).collect()
    }

    pub fn snapshot(&self) -> Vec<Win3WindowChangedEvent> {
        self.events.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// Detect an `approvalRequest` payload inside a helper NDJSON response or notification.
pub fn detect_approval_request(value: &Value) -> Option<WindowsApprovalRequest> {
    if let Some(req) = value.get("approvalRequest") {
        if let Ok(parsed) = serde_json::from_value::<WindowsApprovalRequest>(req.clone()) {
            return Some(parsed);
        }
    }
    if let Some(req) = value.get("error").and_then(|e| e.get("approvalRequest")) {
        if let Ok(parsed) = serde_json::from_value::<WindowsApprovalRequest>(req.clone()) {
            return Some(parsed);
        }
    }
    if let Some(req) = value.get("data").and_then(|d| d.get("approvalRequest")) {
        if let Ok(parsed) = serde_json::from_value::<WindowsApprovalRequest>(req.clone()) {
            return Some(parsed);
        }
    }
    let is_direct = value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t == "approvalRequest")
        || value
            .get("event")
            .and_then(Value::as_str)
            .is_some_and(|e| e == "approvalRequest");
    if is_direct {
        if let Ok(parsed) = serde_json::from_value::<WindowsApprovalRequest>(value.clone()) {
            return Some(parsed);
        }
    }
    None
}

/// Parse an incoming `windowChanged` event notification from a helper NDJSON line.
pub fn parse_window_changed_event(value: &Value) -> Option<Win3WindowChangedEvent> {
    if value.get("event").and_then(Value::as_str) != Some("windowChanged") {
        return None;
    }
    let mut normalized = value.clone();
    if let Some(obj) = normalized.as_object_mut() {
        obj.entry("window_protocol_version".to_string())
            .or_insert_with(|| Value::from(3u32));
    }
    serde_json::from_value::<Win3WindowChangedEvent>(normalized).ok()
}

/// Outcome of a Windows helper RPC call (either normal JSON result or an approval prompt).
#[derive(Debug, Clone, PartialEq)]
pub enum WindowsHelperReply {
    Result(Value),
    ApprovalRequired(WindowsApprovalRequest),
}

#[derive(Debug)]
struct ActiveHelperProcess {
    stdin: AsyncMutex<ChildStdin>,
    child: AsyncMutex<Child>,
    pending: StdMutex<HashMap<u64, oneshot::Sender<Result<WindowsHelperReply, SkyError>>>>,
    stderr_tail: Arc<StdMutex<RollingByteBuffer>>,
    dead: AtomicBool,
}

impl ActiveHelperProcess {
    fn is_dead(&self) -> bool {
        self.dead.load(Ordering::SeqCst)
    }

    async fn kill_and_reject(&self, message: &str, restart: bool) {
        self.dead.store(true, Ordering::SeqCst);
        {
            let mut child = self.child.lock().await;
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        let waiters: Vec<_> = {
            let mut map = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().map(|(_, tx)| tx).collect()
        };
        for tx in waiters {
            let _ = tx.send(Err(SkyError::Transport {
                message: message.to_string(),
                restart,
            }));
        }
    }
}

/// NDJSON subprocess transport for the Windows Sky helper binary.
#[derive(Debug)]
pub struct WindowsHelperTransport {
    binary: PathBuf,
    args: Vec<String>,
    session: Arc<AsyncMutex<Option<Arc<ActiveHelperProcess>>>>,
    window_changed: Arc<StdMutex<WindowChangedRingBuffer>>,
    next_id: AtomicU64,
}

impl WindowsHelperTransport {
    pub fn new(binary: PathBuf, args: Vec<String>) -> Self {
        Self {
            binary,
            args,
            session: Arc::new(AsyncMutex::new(None)),
            window_changed: Arc::new(StdMutex::new(WindowChangedRingBuffer::default())),
            next_id: AtomicU64::new(0),
        }
    }

    pub fn drain_window_changed_events(&self) -> Vec<Win3WindowChangedEvent> {
        self.window_changed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
    }

    pub fn snapshot_window_changed_events(&self) -> Vec<Win3WindowChangedEvent> {
        self.window_changed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot()
    }

    async fn ensure_session(&self) -> Result<Arc<ActiveHelperProcess>, SkyError> {
        let mut guard = self.session.lock().await;
        if let Some(existing) = guard.as_ref() {
            if !existing.is_dead() {
                return Ok(Arc::clone(existing));
            }
        }

        let mut child = {
            let mut attempt = 0u32;
            loop {
                match Command::new(&self.binary)
                    .args(&self.args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()
                {
                    Ok(c) => break c,
                    Err(err) if err.raw_os_error() == Some(26) && attempt < 5 => {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(10 * u64::from(attempt))).await;
                    }
                    Err(err) => {
                        return Err(SkyError::Transport {
                            message: format!(
                                "Failed to spawn Windows helper ({}): {err}",
                                self.binary.display()
                            ),
                            restart: true,
                        });
                    }
                }
            }
        };

        let stdin = child.stdin.take().ok_or_else(|| SkyError::Transport {
            message: "Failed to capture Windows helper stdin".to_string(),
            restart: true,
        })?;
        let stdout = child.stdout.take().ok_or_else(|| SkyError::Transport {
            message: "Failed to capture Windows helper stdout".to_string(),
            restart: true,
        })?;
        let stderr = child.stderr.take().ok_or_else(|| SkyError::Transport {
            message: "Failed to capture Windows helper stderr".to_string(),
            restart: true,
        })?;

        let stderr_tail = Arc::new(StdMutex::new(RollingByteBuffer::new(STDERR_TAIL_LIMIT)));
        let stderr_tail_bg = Arc::clone(&stderr_tail);
        tokio::spawn(async move {
            let mut reader = stderr;
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        stderr_tail_bg
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(&buf[..n]);
                    }
                    Err(_) => break,
                }
            }
        });

        let proc = Arc::new(ActiveHelperProcess {
            stdin: AsyncMutex::new(stdin),
            child: AsyncMutex::new(child),
            pending: StdMutex::new(HashMap::new()),
            stderr_tail,
            dead: AtomicBool::new(false),
        });

        let proc_bg = Arc::clone(&proc);
        let session_slot = Arc::clone(&self.session);
        let events_buf = Arc::clone(&self.window_changed);

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            let reason = loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        let parsed: Value = match serde_json::from_str(&line) {
                            Ok(v) => v,
                            Err(err) => {
                                break format!("Invalid JSON from Windows helper: {err}");
                            }
                        };

                        if let Some(evt) = parse_window_changed_event(&parsed) {
                            events_buf
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(evt);
                            continue;
                        }

                        let Some(id) = parsed.get("id").and_then(Value::as_u64) else {
                            continue;
                        };

                        let waiter = {
                            let mut map =
                                proc_bg.pending.lock().unwrap_or_else(|e| e.into_inner());
                            map.remove(&id)
                        };

                        if let Some(tx) = waiter {
                            if let Some(approval) = detect_approval_request(&parsed) {
                                let _ = tx.send(Ok(WindowsHelperReply::ApprovalRequired(approval)));
                            } else if let Some(err_val) = parsed.get("error").filter(|v| !v.is_null())
                            {
                                let msg = err_val
                                    .as_str()
                                    .map(ToOwned::to_owned)
                                    .or_else(|| {
                                        err_val
                                            .get("message")
                                            .and_then(Value::as_str)
                                            .map(ToOwned::to_owned)
                                    })
                                    .unwrap_or_else(|| err_val.to_string());
                                let _ = tx.send(Err(SkyError::Transport {
                                    message: msg,
                                    restart: false,
                                }));
                            } else {
                                let res = parsed
                                    .get("result")
                                    .or_else(|| parsed.get("output"))
                                    .cloned()
                                    .unwrap_or(Value::Null);
                                let _ = tx.send(Ok(WindowsHelperReply::Result(res)));
                            }
                        }
                    }
                    Ok(None) => {
                        let tail = proc_bg
                            .stderr_tail
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_lossy_trimmed();
                        if tail.is_empty() {
                            break "Windows helper process exited unexpectedly".to_string();
                        } else {
                            break format!("Windows helper process exited unexpectedly: {tail}");
                        }
                    }
                    Err(err) => {
                        break format!("Error reading Windows helper stdout: {err}");
                    }
                }
            };

            proc_bg.kill_and_reject(&reason, true).await;
            let mut slot = session_slot.lock().await;
            if slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, &proc_bg)) {
                *slot = None;
            }
        });

        *guard = Some(Arc::clone(&proc));
        Ok(proc)
    }

    pub async fn request(
        &self,
        method: &str,
        params: Value,
        meta: Option<Value>,
        window_protocol_version: Option<u32>,
        timeout: Option<Duration>,
    ) -> Result<WindowsHelperReply, SkyError> {
        let proc = self.ensure_session().await?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();

        {
            let mut pending = proc.pending.lock().unwrap_or_else(|e| e.into_inner());
            if proc.is_dead() {
                return Err(SkyError::Transport {
                    message: "Windows helper process is not running".to_string(),
                    restart: true,
                });
            }
            pending.insert(id, tx);
        }

        let req = WindowsHelperRequest {
            id,
            method: method.to_string(),
            params,
            meta,
            window_protocol_version,
        };
        let mut line = serde_json::to_string(&req)?;
        line.push('\n');

        let write_res = {
            let mut stdin = proc.stdin.lock().await;
            match stdin.write_all(line.as_bytes()).await {
                Ok(()) => stdin.flush().await,
                Err(e) => Err(e),
            }
        };

        if let Err(err) = write_res {
            let msg = format!("Failed writing to Windows helper stdin: {err}");
            proc.kill_and_reject(&msg, true).await;
            let mut slot = self.session.lock().await;
            if slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, &proc)) {
                *slot = None;
            }
            return Err(SkyError::Transport {
                message: msg,
                restart: true,
            });
        }

        let wait_dur = timeout.unwrap_or_else(|| default_timeout_for_method(method));
        match tokio::time::timeout(wait_dur, rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err(SkyError::Transport {
                message: "Windows helper response channel closed".to_string(),
                restart: true,
            }),
            Err(_) => {
                proc.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                Err(SkyError::Transport {
                    message: format!(
                        "Timed out after {}ms waiting for Windows helper response to '{method}'",
                        wait_dur.as_millis()
                    ),
                    restart: false,
                })
            }
        }
    }

    pub async fn close(&self) {
        let proc = {
            let mut slot = self.session.lock().await;
            slot.take()
        };
        if let Some(p) = proc {
            p.kill_and_reject("Windows helper transport closed", false)
                .await;
        }
    }
}

/// Write a 4-byte LE framed message enforcing the 8 MiB outbound limit.
pub async fn write_windows_pipe_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> Result<(), SkyError> {
    write_frame(writer, payload, WINDOWS_NATIVE_PIPE_MAX_OUT_BYTES).await
}

/// Read a 4-byte LE framed message enforcing the 64 MiB inbound limit.
pub async fn read_windows_pipe_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>, SkyError> {
    read_frame(reader, WINDOWS_NATIVE_PIPE_MAX_IN_BYTES).await
}

/// Windows native named-pipe transport (4-byte LE framing, 8 MiB outbound / 64 MiB inbound).
#[derive(Debug)]
pub struct WindowsNativePipeTransport {
    pipe_path: String,
    timeout: Duration,
}

impl WindowsNativePipeTransport {
    pub fn new(pipe_path: impl Into<String>, timeout: Duration) -> Self {
        Self {
            pipe_path: pipe_path.into(),
            timeout,
        }
    }

    pub fn pipe_path(&self) -> &str {
        &self.pipe_path
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Perform a single framed JSON request/response exchange over an already-connected duplex stream.
    pub async fn exchange_json<S: AsyncRead + AsyncWrite + Unpin>(
        stream: &mut S,
        payload: &Value,
        timeout: Duration,
    ) -> Result<Value, SkyError> {
        let out_bytes = serde_json::to_vec(payload)?;
        tokio::time::timeout(timeout, async {
            write_windows_pipe_frame(stream, &out_bytes).await?;
            let in_bytes = read_windows_pipe_frame(stream).await?;
            let parsed: Value = serde_json::from_slice(&in_bytes)?;
            Ok::<Value, SkyError>(parsed)
        })
        .await
        .map_err(|_| SkyError::Transport {
            message: format!(
                "Timed out after {}ms on Windows native pipe exchange",
                timeout.as_millis()
            ),
            restart: true,
        })?
    }

    /// Connect to the configured named pipe (on Windows) or Unix socket (on Unix for local testing)
    /// and perform a framed JSON exchange.
    pub async fn send_json(&self, payload: &Value) -> Result<Value, SkyError> {
        #[cfg(windows)]
        {
            use tokio::net::windows::named_pipe::ClientOptions;
            let mut client = ClientOptions::new().open(&self.pipe_path).map_err(|err| {
                SkyError::Transport {
                    message: format!("Failed opening Windows named pipe {}: {err}", self.pipe_path),
                    restart: true,
                }
            })?;
            Self::exchange_json(&mut client, payload, self.timeout).await
        }

        #[cfg(unix)]
        {
            let mut stream = tokio::time::timeout(
                self.timeout,
                tokio::net::UnixStream::connect(&self.pipe_path),
            )
            .await
            .map_err(|_| SkyError::Transport {
                message: format!("Timed out connecting to pipe {}", self.pipe_path),
                restart: true,
            })?
            .map_err(|err| SkyError::Transport {
                message: format!("Failed connecting to pipe {}: {err}", self.pipe_path),
                restart: true,
            })?;
            Self::exchange_json(&mut stream, payload, self.timeout).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ring_buffer_evicts_oldest_after_64_events() {
        let mut ring = WindowChangedRingBuffer::default();
        for i in 0..70u64 {
            let mut payload = serde_json::Map::new();
            payload.insert("seq".to_string(), Value::from(i));
            ring.push(Win3WindowChangedEvent {
                event: "windowChanged".to_string(),
                window_protocol_version: 3,
                payload,
            });
        }
        assert_eq!(ring.len(), 64);
        let drained = ring.drain();
        assert_eq!(drained.len(), 64);
        assert_eq!(drained[0].payload["seq"], 6);
        assert_eq!(drained[63].payload["seq"], 69);
        assert!(ring.is_empty());
    }

    #[test]
    fn detects_approval_requests_and_marker_paths() {
        let direct = json!({
            "approvalRequest": {
                "app": "notepad.exe",
                "displayName": "Notepad",
                "riskLevel": "medium",
                "allowPersistentApproval": true
            }
        });
        let parsed = detect_approval_request(&direct).unwrap();
        assert_eq!(parsed.app, "notepad.exe");
        assert_eq!(parsed.display_name, "Notepad");
        assert!(parsed.allow_persistent_approval);

        let base = Path::new("/tmp");
        assert_eq!(
            turn_ended_marker_path(base, "sess/1:a"),
            PathBuf::from("/tmp/sky-turn-ended-sess_1_a.marker")
        );
        assert_eq!(
            escape_interrupt_marker_path(base, "sess-2"),
            PathBuf::from("/tmp/sky-escape-interrupt-sess-2.marker")
        );
        assert_eq!(
            default_timeout_for_method("setup"),
            Duration::from_millis(15_000)
        );
        assert_eq!(
            default_timeout_for_method("click"),
            Duration::from_millis(10_000)
        );
    }

    #[tokio::test]
    async fn windows_pipe_framing_enforces_8mib_out_and_64mib_in() {
        let mut sink = Vec::new();
        let ok_payload = vec![b'x'; 16];
        write_windows_pipe_frame(&mut sink, &ok_payload)
            .await
            .unwrap();
        let mut cursor = std::io::Cursor::new(sink);
        assert_eq!(read_windows_pipe_frame(&mut cursor).await.unwrap(), ok_payload);

        // Exceeds 8 MiB outbound limit
        let too_big_out = vec![0u8; WINDOWS_NATIVE_PIPE_MAX_OUT_BYTES + 1];
        let mut sink2 = Vec::new();
        assert!(write_windows_pipe_frame(&mut sink2, &too_big_out).await.is_err());

        // Header claiming > 64 MiB inbound fails immediately without allocating
        let bad_hdr = ((WINDOWS_NATIVE_PIPE_MAX_IN_BYTES as u32) + 1).to_le_bytes();
        let mut cursor2 = std::io::Cursor::new(bad_hdr.to_vec());
        assert!(read_windows_pipe_frame(&mut cursor2).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn helper_transport_buffers_window_changed_and_detects_approval() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock_win_helper.sh");
        let body = r#"#!/usr/bin/env sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"emit_events"'*)
      printf '{"event":"windowChanged","window_protocol_version":3,"windowId":"w1"}\n'
      printf '{"id":%s,"result":{"ok":true}}\n' "$id"
      ;;
    *'"method":"need_approval"'*)
      printf '{"id":%s,"approvalRequest":{"app":"calc.exe","displayName":"Calculator","allowPersistentApproval":false}}\n' "$id"
      ;;
  esac
done
"#;
        fs::write(&script, body).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let transport = WindowsHelperTransport::new(script, vec![]);
        let reply = transport
            .request("emit_events", json!({}), None, Some(3), None)
            .await
            .unwrap();
        assert_eq!(reply, WindowsHelperReply::Result(json!({"ok": true})));

        let evts = transport.drain_window_changed_events();
        assert_eq!(evts.len(), 1);
        assert_eq!(evts[0].payload["windowId"], "w1");

        let reply2 = transport
            .request("need_approval", json!({}), None, Some(3), None)
            .await
            .unwrap();
        match reply2 {
            WindowsHelperReply::ApprovalRequired(req) => {
                assert_eq!(req.app, "calc.exe");
                assert_eq!(req.display_name, "Calculator");
            }
            other => panic!("expected approval required, got {other:?}"),
        }

        transport.close().await;
    }
}
