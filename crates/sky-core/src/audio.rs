use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use sky_protocol::{MediaPayload, SkyError};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

pub const AUDIO_MODEL_ALLOWLIST_ENV: &str = "SKY_AUDIO_MODEL_ALLOWLIST";
pub const DEFAULT_MAX_DURATION_MS: u64 = 60_000;
pub const MIN_MAX_DURATION_MS: u64 = 100;
pub const MAX_MAX_DURATION_MS: u64 = 300_000;

const AUDIO_MODEL_REQUIRED_ERROR: &str =
    "Computer audio recording requires a model that supports audio input";
const FFMPEG_START_TIMEOUT: Duration = Duration::from_secs(10);
const FFMPEG_STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// Enforce model allowlist for computer audio recording.
///
/// When `model_allowlist_env` is `None` or whitespace-only, no restriction applies.
/// Otherwise it must parse as a JSON array of strings, and `request_meta` must
/// contain `x-codex-turn-metadata` (JSON string or JSON object) whose `model`
/// field matches an entry in the allowlist.
pub fn require_audio_model_support(
    model_allowlist_env: Option<&str>,
    request_meta: Option<&Value>,
) -> Result<(), SkyError> {
    let Some(raw) = model_allowlist_env.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };

    let parsed: Value = serde_json::from_str(raw).map_err(|err| {
        SkyError::Validation(format!(
            "Invalid audio model allowlist JSON (expected JSON array of strings): {err}"
        ))
    })?;

    let arr = parsed.as_array().ok_or_else(|| {
        SkyError::Validation(
            "Invalid audio model allowlist: expected a JSON array of strings".to_string(),
        )
    })?;

    let mut allowlist: Vec<String> = Vec::with_capacity(arr.len());
    for entry in arr {
        let s = entry.as_str().ok_or_else(|| {
            SkyError::Validation(
                "Invalid audio model allowlist: every entry must be a string".to_string(),
            )
        })?;
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            allowlist.push(trimmed.to_string());
        }
    }

    let model = extract_turn_metadata_model(request_meta);
    let allowed = model
        .as_deref()
        .is_some_and(|m| allowlist.iter().any(|allowed_model| allowed_model == m));

    if !allowed {
        return Err(SkyError::Validation(AUDIO_MODEL_REQUIRED_ERROR.to_string()));
    }

    Ok(())
}

fn extract_turn_metadata_model(request_meta: Option<&Value>) -> Option<String> {
    let meta_obj = request_meta?.as_object()?;
    let raw_header = meta_obj.get("x-codex-turn-metadata").or_else(|| {
        meta_obj
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("x-codex-turn-metadata"))
            .map(|(_, v)| v)
    })?;

    let parsed_meta = match raw_header {
        Value::String(s) => serde_json::from_str::<Value>(s).ok()?,
        Value::Object(_) => raw_header.clone(),
        _ => return None,
    };

    let model = parsed_meta
        .as_object()?
        .get("model")?
        .as_str()?
        .trim();

    if model.is_empty() {
        None
    } else {
        Some(model.to_string())
    }
}

#[derive(Debug)]
struct ActiveRecording {
    child: Child,
    stdin: ChildStdin,
    stderr_task: JoinHandle<String>,
    filepath: PathBuf,
}

/// Linux PulseAudio/PipeWire monitor audio recorder backed by `pactl` + `ffmpeg`.
#[derive(Debug, Default)]
pub struct LinuxAudioRecorder {
    active: Mutex<Option<ActiveRecording>>,
}

impl LinuxAudioRecorder {
    pub fn new() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }

    pub async fn start_audio_recording(
        &self,
        max_duration_ms: Option<u64>,
    ) -> Result<(), SkyError> {
        let duration_ms = max_duration_ms.unwrap_or(DEFAULT_MAX_DURATION_MS);
        if !(MIN_MAX_DURATION_MS..=MAX_MAX_DURATION_MS).contains(&duration_ms) {
            return Err(SkyError::Validation(format!(
                "max_duration_ms must be an integer between {MIN_MAX_DURATION_MS} and {MAX_MAX_DURATION_MS}"
            )));
        }

        let mut active_guard = self.active.lock().await;
        if active_guard.is_some() {
            return Err(SkyError::Validation(
                "Audio recording is already in progress".to_string(),
            ));
        }

        let pactl_out = Command::new("pactl")
            .arg("get-default-sink")
            .output()
            .await
            .map_err(|err| SkyError::Transport {
                message: format!("Failed to run pactl get-default-sink: {err}"),
                restart: false,
            })?;

        if !pactl_out.status.success() {
            let stderr = String::from_utf8_lossy(&pactl_out.stderr);
            return Err(SkyError::Transport {
                message: format!(
                    "pactl get-default-sink failed ({}): {}",
                    pactl_out.status,
                    stderr.trim()
                ),
                restart: false,
            });
        }

        let default_sink = String::from_utf8_lossy(&pactl_out.stdout).trim().to_string();
        if default_sink.is_empty() {
            return Err(SkyError::Transport {
                message: "pactl get-default-sink returned an empty sink name".to_string(),
                restart: false,
            });
        }
        let monitor_source = format!("{default_sink}.monitor");

        let temp_dir = tempfile::Builder::new().prefix("sky-audio-").tempdir()?;
        #[allow(deprecated)]
        let dir_path = temp_dir.into_path();
        let filepath = dir_path.join("recording.wav");
        let duration_sec = format!("{:.3}", duration_ms as f64 / 1000.0);

        let mut child = match Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-progress",
                "pipe:2",
                "-f",
                "pulse",
                "-i",
                &monitor_source,
                "-t",
                &duration_sec,
                "-ar",
                "24000",
                "-ac",
                "2",
                "-c:a",
                "pcm_s16le",
            ])
            .arg(&filepath)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&dir_path);
                return Err(SkyError::Transport {
                    message: format!("Failed to spawn ffmpeg: {err}"),
                    restart: false,
                });
            }
        };

        let stdin = match child.stdin.take() {
            Some(s) => s,
            None => {
                let _ = child.kill().await;
                let _ = std::fs::remove_dir_all(&dir_path);
                return Err(SkyError::Transport {
                    message: "Failed to capture ffmpeg stdin".to_string(),
                    restart: false,
                });
            }
        };

        let stderr = match child.stderr.take() {
            Some(s) => s,
            None => {
                let _ = child.kill().await;
                let _ = std::fs::remove_dir_all(&dir_path);
                return Err(SkyError::Transport {
                    message: "Failed to capture ffmpeg stderr".to_string(),
                    restart: false,
                });
            }
        };

        let mut reader = BufReader::new(stderr);
        let mut startup_errors = String::new();
        let started = tokio::time::timeout(FFMPEG_START_TIMEOUT, async {
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) => return Ok(false),
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed == "progress=continue" || trimmed == "progress=end" {
                            return Ok(true);
                        }
                        if !trimmed.contains('=') && !trimmed.is_empty() {
                            if !startup_errors.is_empty() {
                                startup_errors.push('\n');
                            }
                            startup_errors.push_str(trimmed);
                        }
                    }
                    Err(err) => return Err(err),
                }
            }
        })
        .await;

        match started {
            Ok(Ok(true)) => {
                let stderr_task = tokio::spawn(async move {
                    let mut tail = startup_errors;
                    let mut line = String::new();
                    while let Ok(n) = reader.read_line(&mut line).await {
                        if n == 0 {
                            break;
                        }
                        let trimmed = line.trim();
                        if !trimmed.contains('=') && !trimmed.is_empty() {
                            if !tail.is_empty() {
                                tail.push('\n');
                            }
                            tail.push_str(trimmed);
                        }
                        line.clear();
                    }
                    tail
                });

                *active_guard = Some(ActiveRecording {
                    child,
                    stdin,
                    stderr_task,
                    filepath,
                });
                Ok(())
            }
            Ok(Ok(false)) => {
                let status = child.wait().await.ok();
                let _ = std::fs::remove_dir_all(&dir_path);
                Err(SkyError::Transport {
                    message: format!(
                        "ffmpeg exited before recording started (status={status:?}): {startup_errors}"
                    ),
                    restart: false,
                })
            }
            Ok(Err(err)) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = std::fs::remove_dir_all(&dir_path);
                Err(SkyError::Transport {
                    message: format!("Error reading ffmpeg stderr: {err}"),
                    restart: false,
                })
            }
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = std::fs::remove_dir_all(&dir_path);
                Err(SkyError::Transport {
                    message: "Timed out waiting for ffmpeg audio recording to start".to_string(),
                    restart: false,
                })
            }
        }
    }

    pub async fn stop_audio_recording(&self) -> Result<MediaPayload, SkyError> {
        let mut rec = {
            let mut guard = self.active.lock().await;
            guard.take().ok_or_else(|| {
                SkyError::Validation("No audio recording is in progress".to_string())
            })?
        };

        // Ignore write errors in case ffmpeg already exited cleanly at `-t`.
        let _ = rec.stdin.write_all(b"q\n").await;
        let _ = rec.stdin.flush().await;
        drop(rec.stdin);

        let status = match tokio::time::timeout(FFMPEG_STOP_TIMEOUT, rec.child.wait()).await {
            Ok(res) => res?,
            Err(_) => {
                let _ = rec.child.kill().await;
                let _ = rec.child.wait().await;
                rec.stderr_task.abort();
                return Err(SkyError::Transport {
                    message: "Timed out waiting for ffmpeg to stop recording".to_string(),
                    restart: false,
                });
            }
        };

        let stderr_tail = rec.stderr_task.await.unwrap_or_default();
        if !status.success() {
            return Err(SkyError::Transport {
                message: format!("ffmpeg exited with {status}: {stderr_tail}"),
                restart: false,
            });
        }

        let bytes = tokio::fs::read(&rec.filepath).await?;
        Ok(MediaPayload::from_bytes(
            rec.filepath.to_string_lossy().into_owned(),
            bytes,
            "audio/wav",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn allowlist_unset_or_blank_allows_all() {
        assert!(require_audio_model_support(None, None).is_ok());
        assert!(require_audio_model_support(Some("   "), None).is_ok());
    }

    #[test]
    fn allowlist_rejects_invalid_json_or_non_string_array() {
        assert!(require_audio_model_support(Some("not-json"), None).is_err());
        assert!(require_audio_model_support(Some(r#"{"a":1}"#), None).is_err());
        assert!(require_audio_model_support(Some(r#"[1, 2]"#), None).is_err());
    }

    #[test]
    fn allowlist_checks_turn_metadata_string_and_object() {
        let allow = Some(r#"["gpt-5-audio", "gpt-4o-audio"]"#);

        let meta_str = json!({
            "x-codex-turn-metadata": r#"{"model":"gpt-5-audio"}"#
        });
        assert!(require_audio_model_support(allow, Some(&meta_str)).is_ok());

        let meta_obj = json!({
            "x-codex-turn-metadata": { "model": "gpt-4o-audio" }
        });
        assert!(require_audio_model_support(allow, Some(&meta_obj)).is_ok());

        let meta_denied = json!({
            "x-codex-turn-metadata": r#"{"model":"gpt-4o-mini"}"#
        });
        let err = require_audio_model_support(allow, Some(&meta_denied)).unwrap_err();
        assert_eq!(err.to_string(), AUDIO_MODEL_REQUIRED_ERROR);

        let err_missing = require_audio_model_support(allow, None).unwrap_err();
        assert_eq!(err_missing.to_string(), AUDIO_MODEL_REQUIRED_ERROR);

        let err_bad_header =
            require_audio_model_support(allow, Some(&json!({"x-codex-turn-metadata": "bad"})))
                .unwrap_err();
        assert_eq!(err_bad_header.to_string(), AUDIO_MODEL_REQUIRED_ERROR);
    }

    #[tokio::test]
    async fn recorder_validates_duration_bounds_and_not_started() {
        let rec = LinuxAudioRecorder::new();
        assert!(rec.start_audio_recording(Some(99)).await.is_err());
        assert!(rec.start_audio_recording(Some(300_001)).await.is_err());
        assert!(rec.stop_audio_recording().await.is_err());
    }
}
