use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use serde_json::Value;
use sky_protocol::{ServerRequest, SkyError};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

pub const OAI_SKY_LINUX_BIN_ENV: &str = "OAI_SKY_LINUX_BIN";
pub const STDERR_TAIL_LIMIT: usize = 8192;

/// Rolling fixed-capacity tail buffer (default 8192 bytes) for child stderr diagnostics.
#[derive(Debug, Clone)]
pub struct RollingByteBuffer {
    buf: Vec<u8>,
    limit: usize,
}

impl Default for RollingByteBuffer {
    fn default() -> Self {
        Self::new(STDERR_TAIL_LIMIT)
    }
}

impl RollingByteBuffer {
    pub fn new(limit: usize) -> Self {
        Self {
            buf: Vec::new(),
            limit,
        }
    }

    pub fn push(&mut self, chunk: &[u8]) {
        if self.limit == 0 || chunk.is_empty() {
            return;
        }
        if chunk.len() >= self.limit {
            self.buf.clear();
            self.buf
                .extend_from_slice(&chunk[chunk.len() - self.limit..]);
            return;
        }
        let total = self.buf.len() + chunk.len();
        if total > self.limit {
            self.buf.drain(..total - self.limit);
        }
        self.buf.extend_from_slice(chunk);
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }

    pub fn as_lossy_trimmed(&self) -> String {
        String::from_utf8_lossy(&self.buf).trim().to_string()
    }
}

/// Resolve the `sky_linux` binary path.
///
/// 1. If `OAI_SKY_LINUX_BIN` is set and non-empty after trimming, return it directly
///    (bypassing any existence check).
/// 2. Otherwise search beside the current executable for `sky_linux` and
///    `sky_linux_<arch>` (`x64` / `arm64`).
pub fn resolve_linux_binary() -> Result<PathBuf, SkyError> {
    let env_override = std::env::var(OAI_SKY_LINUX_BIN_ENV).ok();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    resolve_linux_binary_with(
        env_override.as_deref(),
        exe_dir.as_deref(),
        std::env::consts::ARCH,
    )
}

pub fn resolve_linux_binary_with(
    env_override: Option<&str>,
    exe_dir: Option<&Path>,
    arch: &str,
) -> Result<PathBuf, SkyError> {
    if let Some(override_path) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(override_path));
    }

    let arch_suffix = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };

    if let Some(dir) = exe_dir {
        let plain = dir.join("sky_linux");
        if plain.is_file() {
            return Ok(plain);
        }
        let suffixed = dir.join(format!("sky_linux_{arch_suffix}"));
        if suffixed.is_file() {
            return Ok(suffixed);
        }
    }

    Err(SkyError::Transport {
        message: format!(
            "Could not locate sky_linux binary (checked {OAI_SKY_LINUX_BIN_ENV}, sky_linux, and sky_linux_{arch_suffix})"
        ),
        restart: false,
    })
}

#[derive(Debug)]
struct ActiveProcess {
    stdin: AsyncMutex<ChildStdin>,
    child: AsyncMutex<Child>,
    pending: StdMutex<HashMap<u64, oneshot::Sender<Result<Value, SkyError>>>>,
    stderr_tail: Arc<StdMutex<RollingByteBuffer>>,
    dead: AtomicBool,
}

impl ActiveProcess {
    fn is_dead(&self) -> bool {
        self.dead.load(Ordering::SeqCst)
    }

    fn stderr_summary(&self) -> String {
        self.stderr_tail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_lossy_trimmed()
    }

    fn reject_all_pending(&self, message: &str, restart: bool) {
        self.dead.store(true, Ordering::SeqCst);
        let drained: Vec<oneshot::Sender<Result<Value, SkyError>>> = {
            let mut map = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().map(|(_, tx)| tx).collect()
        };
        for tx in drained {
            let _ = tx.send(Err(SkyError::Transport {
                message: message.to_string(),
                restart,
            }));
        }
    }

    async fn kill_and_reject(&self, message: &str, restart: bool) {
        self.dead.store(true, Ordering::SeqCst);
        {
            let mut child = self.child.lock().await;
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        self.reject_all_pending(message, restart);
    }
}

/// Async NDJSON stdin/stdout transport for `sky_linux [--mouse-size-px N] server`.
#[derive(Debug)]
pub struct SkyLinuxTransport {
    binary_override: Option<PathBuf>,
    mouse_size_px: Option<u32>,
    session: Arc<AsyncMutex<Option<Arc<ActiveProcess>>>>,
    next_id: AtomicU64,
}

impl SkyLinuxTransport {
    pub fn new(mouse_size_px: Option<u32>) -> Self {
        Self {
            binary_override: None,
            mouse_size_px,
            session: Arc::new(AsyncMutex::new(None)),
            next_id: AtomicU64::new(0),
        }
    }

    pub fn with_binary(binary: PathBuf, mouse_size_px: Option<u32>) -> Self {
        Self {
            binary_override: Some(binary),
            mouse_size_px,
            session: Arc::new(AsyncMutex::new(None)),
            next_id: AtomicU64::new(0),
        }
    }

    async fn ensure_session(&self) -> Result<Arc<ActiveProcess>, SkyError> {
        let mut guard = self.session.lock().await;
        if let Some(existing) = guard.as_ref() {
            if !existing.is_dead() {
                return Ok(Arc::clone(existing));
            }
        }

        let bin = match &self.binary_override {
            Some(p) => p.clone(),
            None => resolve_linux_binary()?,
        };

        let mut cmd = Command::new(&bin);
        if let Some(px) = self.mouse_size_px {
            cmd.arg("--mouse-size-px").arg(px.to_string());
        }
        cmd.arg("server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn().map_err(|err| SkyError::Transport {
            message: format!("Failed to spawn sky_linux ({}): {err}", bin.display()),
            restart: true,
        })?;

        let stdin = child.stdin.take().ok_or_else(|| SkyError::Transport {
            message: "Failed to open sky_linux stdin".to_string(),
            restart: true,
        })?;
        let stdout = child.stdout.take().ok_or_else(|| SkyError::Transport {
            message: "Failed to open sky_linux stdout".to_string(),
            restart: true,
        })?;
        let stderr = child.stderr.take().ok_or_else(|| SkyError::Transport {
            message: "Failed to open sky_linux stderr".to_string(),
            restart: true,
        })?;

        let stderr_tail = Arc::new(StdMutex::new(RollingByteBuffer::new(STDERR_TAIL_LIMIT)));
        let stderr_tail_bg = Arc::clone(&stderr_tail);
        let stderr_task = tokio::spawn(async move {
            let mut reader = stderr;
            let mut chunk = [0u8; 4096];
            loop {
                match reader.read(&mut chunk).await {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut buf = stderr_tail_bg.lock().unwrap_or_else(|e| e.into_inner());
                        buf.push(&chunk[..n]);
                    }
                    Err(_) => break,
                }
            }
        });

        let proc = Arc::new(ActiveProcess {
            stdin: AsyncMutex::new(stdin),
            child: AsyncMutex::new(child),
            pending: StdMutex::new(HashMap::new()),
            stderr_tail,
            dead: AtomicBool::new(false),
        });

        let proc_bg = Arc::clone(&proc);
        let session_slot = Arc::clone(&self.session);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            let mut stderr_task = Some(stderr_task);
            let (reason, restart) = loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        let parsed: Value = match serde_json::from_str(&line) {
                            Ok(v) => v,
                            Err(err) => {
                                break (
                                    format!("Invalid JSON from sky_linux: {err}"),
                                    true,
                                );
                            }
                        };

                        let Some(id) = parsed.get("id").and_then(Value::as_u64) else {
                            break (
                                "Missing numeric id in sky_linux response".to_string(),
                                true,
                            );
                        };

                        let ok = parsed.get("ok").and_then(Value::as_bool).unwrap_or(false);
                        let restart = parsed
                            .get("restart")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let output = parsed.get("output").cloned().unwrap_or(Value::Null);
                        let error_msg = parsed
                            .get("error")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);

                        if restart {
                            let msg = error_msg.unwrap_or_else(|| {
                                "sky_linux requested transport restart".to_string()
                            });
                            let waiter = {
                                let mut map =
                                    proc_bg.pending.lock().unwrap_or_else(|e| e.into_inner());
                                map.remove(&id)
                            };
                            if let Some(tx) = waiter {
                                let _ = tx.send(Err(SkyError::Transport {
                                    message: msg.clone(),
                                    restart: true,
                                }));
                            }
                            break (msg, true);
                        }

                        let waiter = {
                            let mut map =
                                proc_bg.pending.lock().unwrap_or_else(|e| e.into_inner());
                            map.remove(&id)
                        };
                        if let Some(tx) = waiter {
                            if ok {
                                let _ = tx.send(Ok(output));
                            } else {
                                let msg = error_msg.unwrap_or_else(|| {
                                    "sky_linux command failed".to_string()
                                });
                                let _ = tx.send(Err(SkyError::Transport {
                                    message: msg,
                                    restart: false,
                                }));
                            }
                        }
                    }
                    Ok(None) => {
                        if let Some(t) = stderr_task.take() {
                            let _ = tokio::time::timeout(
                                std::time::Duration::from_millis(200),
                                t,
                            )
                            .await;
                        }
                        let exit_status = {
                            let mut child = proc_bg.child.lock().await;
                            child.try_wait().ok().flatten()
                        };
                        let tail = proc_bg.stderr_summary();
                        let msg = if tail.is_empty() {
                            format!("sky_linux process exited unexpectedly ({exit_status:?})")
                        } else {
                            format!(
                                "sky_linux process exited unexpectedly ({exit_status:?}): {tail}"
                            )
                        };
                        break (msg, true);
                    }
                    Err(err) => {
                        break (
                            format!("Failed reading sky_linux stdout: {err}"),
                            true,
                        );
                    }
                }
            };

            let tail = proc_bg.stderr_summary();
            let full_reason = if !tail.is_empty() && !reason.contains(&tail) {
                format!("{reason} (stderr: {tail})")
            } else {
                reason
            };
            proc_bg.kill_and_reject(&full_reason, restart).await;
            let mut slot = session_slot.lock().await;
            if slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, &proc_bg)) {
                *slot = None;
            }
        });

        *guard = Some(Arc::clone(&proc));
        Ok(proc)
    }

    /// Send a single NDJSON command and await its multiplexed response.
    pub async fn request(&self, command: &str, input: Value) -> Result<Value, SkyError> {
        let proc = self.ensure_session().await?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();

        {
            let mut pending = proc.pending.lock().unwrap_or_else(|e| e.into_inner());
            if proc.is_dead() {
                return Err(SkyError::Transport {
                    message: "sky_linux process is no longer running".to_string(),
                    restart: true,
                });
            }
            pending.insert(id, tx);
        }

        let req = ServerRequest {
            id: Value::from(id),
            command: command.to_string(),
            input,
        };
        let mut line = serde_json::to_string(&req)?;
        line.push('\n');

        let write_result = {
            let mut stdin = proc.stdin.lock().await;
            match stdin.write_all(line.as_bytes()).await {
                Ok(()) => stdin.flush().await,
                Err(e) => Err(e),
            }
        };

        if let Err(err) = write_result {
            let msg = format!("Failed writing request to sky_linux stdin: {err}");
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

        rx.await.unwrap_or_else(|_| {
            Err(SkyError::Transport {
                message: "sky_linux request channel closed unexpectedly".to_string(),
                restart: true,
            })
        })
    }

    /// Terminate any running `sky_linux` child process.
    pub async fn close(&self) {
        let proc = {
            let mut slot = self.session.lock().await;
            slot.take()
        };
        if let Some(p) = proc {
            p.kill_and_reject("sky_linux transport closed", false).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rolling_buffer_keeps_last_n_bytes() {
        let mut buf = RollingByteBuffer::new(8);
        buf.push(b"12345");
        assert_eq!(buf.as_bytes(), b"12345");
        buf.push(b"67890");
        assert_eq!(buf.as_bytes(), b"34567890");
        buf.push(b"abcdefghijkl");
        assert_eq!(buf.as_bytes(), b"efghijkl");
    }

    #[test]
    fn resolve_binary_env_override_bypasses_existence_check() {
        let path = resolve_linux_binary_with(
            Some("  /nonexistent/custom/sky_linux_bin  "),
            None,
            "x86_64",
        )
        .unwrap();
        assert_eq!(path, PathBuf::from("/nonexistent/custom/sky_linux_bin"));
    }

    #[test]
    fn resolve_binary_finds_sibling_or_arch_binary() {
        let dir = tempfile::tempdir().unwrap();
        let arch_bin = dir.path().join("sky_linux_x64");
        fs::write(&arch_bin, b"stub").unwrap();
        assert_eq!(
            resolve_linux_binary_with(None, Some(dir.path()), "x86_64").unwrap(),
            arch_bin
        );

        let plain_bin = dir.path().join("sky_linux");
        fs::write(&plain_bin, b"stub").unwrap();
        assert_eq!(
            resolve_linux_binary_with(None, Some(dir.path()), "x86_64").unwrap(),
            plain_bin
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn transport_multiplexes_and_respawns_after_restart_or_invalid_json() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock_sky_linux.sh");
        // Echoes ok response; triggers restart or invalid JSON on specific commands.
        let body = r#"#!/usr/bin/env sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"command":"ping"'*)
      printf '{"id":%s,"ok":true,"output":{"pong":true},"error":null,"restart":false}\n' "$id"
      ;;
    *'"command":"trigger_restart"'*)
      printf '{"id":%s,"ok":false,"output":null,"error":"need restart","restart":true}\n' "$id"
      ;;
    *'"command":"bad_json"'*)
      printf 'not-valid-json\n'
      ;;
    *'"command":"no_id"'*)
      printf '{"ok":true,"output":null,"error":null,"restart":false}\n'
      ;;
    *)
      printf '{"id":%s,"ok":false,"output":null,"error":"unknown","restart":false}\n' "$id"
      ;;
  esac
done
"#;
        fs::write(&script, body).unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let transport = SkyLinuxTransport::with_binary(script, Some(24));

        // Normal request
        let res = transport.request("ping", serde_json::json!({})).await.unwrap();
        assert_eq!(res, serde_json::json!({"pong": true}));

        // Trigger restart -> fails with restart=true, kills process, auto-respawns on next call
        let err = transport
            .request("trigger_restart", serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(matches!(err, SkyError::Transport { restart: true, .. }));
        let res2 = transport.request("ping", serde_json::json!({})).await.unwrap();
        assert_eq!(res2, serde_json::json!({"pong": true}));

        // Invalid JSON -> fails and auto-respawns on next call
        assert!(transport
            .request("bad_json", serde_json::json!({}))
            .await
            .is_err());
        let res3 = transport.request("ping", serde_json::json!({})).await.unwrap();
        assert_eq!(res3, serde_json::json!({"pong": true}));

        // Missing numeric id -> fails and auto-respawns
        assert!(transport
            .request("no_id", serde_json::json!({}))
            .await
            .is_err());
        let res4 = transport.request("ping", serde_json::json!({})).await.unwrap();
        assert_eq!(res4, serde_json::json!({"pong": true}));

        transport.close().await;
    }
}
