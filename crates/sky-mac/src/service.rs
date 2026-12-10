//! `SkyMacDaemon` orchestrating `MacBackend`, `ipc`, `policy`, `ax_tree`,
//! `intervention`, `keys`, and `audio`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sky_protocol::{MacAppPolicyStatus, MacScreenshot};
use url::Url;
use uuid::Uuid;

use crate::audio::{AudioRecorderManager, AudioRecordingOwner};
use crate::ax_tree::{MacUiElement, UIElementTreeRevision, UIElementTreeTransformation};
use crate::intervention::UserInterventionTracker;
use crate::ipc::{
    ActionTarget, AppGetSkyshotRequest, AppModifyRequest, AppPerformActionRequest,
    AppPolicyRequest, AppStartRequest, AppStopRequest, BoxIpcFuture, CodexTurnEndedRequest,
    ComputerUseIPCAction, IpcRequestHandler, ListAppsRequest, MacIpcError, MacServerErrorCode,
    REQ_APP_GET_SKYSHOT, REQ_APP_MODIFY, REQ_APP_PERFORM_ACTION, REQ_APP_POLICY, REQ_APP_START,
    REQ_APP_STOP, REQ_CODEX_TURN_ENDED, REQ_LIST_APPS, REQ_START_AUDIO_RECORDING,
    REQ_STOP_AUDIO_RECORDING, StartAudioRecordingRequest, StopAudioRecordingRequest,
};
use crate::keys::parse_key_chord;
use crate::macos_native::{MacBackend, RunningAppInfo};
use crate::policy::{
    AppInstructionCatalog, AppInstructionDeliveryState, AppPolicyEngine, UrlShortener,
    extract_observed_hostnames,
};

const DEFAULT_SESSION_ID: &str = "default";

/// Configuration for [`SkyMacDaemon`].
#[derive(Debug, Clone)]
pub struct SkyMacDaemonConfig {
    pub allow_forbidden_targets: bool,
    pub screenshot_dir: PathBuf,
    pub audio_dir: PathBuf,
}

impl Default for SkyMacDaemonConfig {
    fn default() -> Self {
        let base = std::env::temp_dir().join("sky-mac");
        Self {
            allow_forbidden_targets: false,
            screenshot_dir: base.join("screenshots"),
            audio_dir: base.join("audio"),
        }
    }
}

/// Core `SkyComputerUseService` daemon wiring all subsystems behind `IpcRequestHandler`.
pub struct SkyMacDaemon<B: MacBackend> {
    backend: Arc<B>,
    policy: Mutex<AppPolicyEngine>,
    instructions: AppInstructionCatalog,
    delivery: Mutex<AppInstructionDeliveryState>,
    revisions: Mutex<HashMap<String, UIElementTreeRevision>>,
    intervention: Mutex<UserInterventionTracker>,
    audio: Mutex<AudioRecorderManager>,
    active_sessions: Mutex<HashSet<String>>,
    screenshot_dir: PathBuf,
    transformer: UIElementTreeTransformation,
}

impl<B: MacBackend> SkyMacDaemon<B> {
    pub fn new(backend: Arc<B>, config: SkyMacDaemonConfig) -> Self {
        Self {
            backend,
            policy: Mutex::new(AppPolicyEngine::new(config.allow_forbidden_targets)),
            instructions: AppInstructionCatalog::new(),
            delivery: Mutex::new(AppInstructionDeliveryState::new()),
            revisions: Mutex::new(HashMap::new()),
            intervention: Mutex::new(UserInterventionTracker::new()),
            audio: Mutex::new(AudioRecorderManager::new(config.audio_dir)),
            active_sessions: Mutex::new(HashSet::new()),
            screenshot_dir: config.screenshot_dir,
            transformer: UIElementTreeTransformation::new(UrlShortener::default()),
        }
    }

    pub fn backend(&self) -> &Arc<B> {
        &self.backend
    }

    /// Record physical user interaction with an app (e.g. from CGEventTap monitor or tests).
    pub fn record_user_interaction(&self, app_key: &str, now: Instant) {
        self.intervention
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_user_interaction(app_key, now);
    }

    fn ensure_screen_unlocked(&self) -> Result<(), MacIpcError> {
        if self.backend.is_screen_locked() {
            return Err(MacIpcError::new(
                MacServerErrorCode::ScreenLocked,
                "Cannot perform Computer Use operations while the macOS screen is locked",
            ));
        }
        Ok(())
    }

    fn resolve_running_app(&self, query: &str) -> Result<RunningAppInfo, MacIpcError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(MacIpcError::new(
                MacServerErrorCode::InvalidApp,
                "Application identifier cannot be empty",
            ));
        }

        let apps = self.backend.list_running_apps()?;

        // 1. Exact bundle ID match (case-insensitive)
        if let Some(exact) = apps
            .iter()
            .find(|a| a.bundle_id.eq_ignore_ascii_case(trimmed))
        {
            return Ok(exact.clone());
        }

        // 2. Exact display name match (case-insensitive)
        let name_matches: Vec<&RunningAppInfo> = apps
            .iter()
            .filter(|a| a.name.eq_ignore_ascii_case(trimmed))
            .collect();
        match name_matches.len() {
            1 => return Ok(name_matches[0].clone()),
            n if n > 1 => {
                return Err(MacIpcError::new(
                    MacServerErrorCode::AmbiguousApp,
                    format!("Multiple running applications match '{trimmed}'"),
                ));
            }
            _ => {}
        }

        // 3. Unique substring match
        let lower = trimmed.to_ascii_lowercase();
        let partial: Vec<&RunningAppInfo> = apps
            .iter()
            .filter(|a| {
                a.name.to_ascii_lowercase().contains(&lower)
                    || a.bundle_id.to_ascii_lowercase().contains(&lower)
            })
            .collect();
        match partial.len() {
            1 => Ok(partial[0].clone()),
            0 => Err(MacIpcError::new(
                MacServerErrorCode::RunningApplicationNotFound,
                format!("Running application '{trimmed}' not found"),
            )),
            _ => Err(MacIpcError::new(
                MacServerErrorCode::AmbiguousApp,
                format!("Application identifier '{trimmed}' is ambiguous"),
            )),
        }
    }

    fn ensure_app_allowed(&self, bundle_id: &str) -> Result<(), MacIpcError> {
        let decision = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .evaluate(bundle_id);
        match decision.status {
            MacAppPolicyStatus::Allowed => Ok(()),
            MacAppPolicyStatus::Forbidden | MacAppPolicyStatus::Denied => Err(MacIpcError::new(
                MacServerErrorCode::AppNotAllowed,
                decision
                    .reason
                    .unwrap_or_else(|| format!("Application '{bundle_id}' is not allowed")),
            )),
        }
    }

    fn handle_list_apps(&self, _req: ListAppsRequest) -> Result<Value, MacIpcError> {
        let apps = self.backend.list_running_apps()?;
        let policy = self.policy.lock().unwrap_or_else(|e| e.into_inner());
        let list: Vec<Value> = apps
            .into_iter()
            .map(|app| {
                let decision = policy.evaluate(&app.bundle_id);
                json!({
                    "name": app.name,
                    "bundleID": app.bundle_id,
                    "pid": app.pid,
                    "active": app.active,
                    "windowCount": app.window_count,
                    "policyStatus": decision.status,
                    "highRisk": decision.high_risk,
                    "warningSubtitle": decision.warning_subtitle,
                })
            })
            .collect();
        Ok(json!({ "apps": list }))
    }

    fn handle_app_policy(&self, req: AppPolicyRequest) -> Result<Value, MacIpcError> {
        let target_bundle = if let Some(bid) = req.bundle_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            bid.to_string()
        } else if let Some(app_q) = req.app.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            match self.resolve_running_app(app_q) {
                Ok(info) => info.bundle_id,
                Err(_) => app_q.to_string(),
            }
        } else {
            return Err(MacIpcError::new(
                MacServerErrorCode::InvalidApp,
                "Either 'app' or 'bundleID' is required for appPolicy",
            ));
        };

        let decision = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .evaluate(&target_bundle);
        serde_json::to_value(decision).map_err(|err| {
            MacIpcError::new(
                MacServerErrorCode::UnknownError,
                format!("Failed serializing policy decision: {err}"),
            )
        })
    }

    fn handle_app_start(&self, req: AppStartRequest) -> Result<Value, MacIpcError> {
        self.ensure_screen_unlocked()?;
        let app = self.resolve_running_app(&req.app)?;
        self.ensure_app_allowed(&app.bundle_id)?;
        self.backend.activate_app(&app)?;

        let sess = req
            .session_id
            .as_deref()
            .unwrap_or(DEFAULT_SESSION_ID)
            .to_string();
        self.active_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(format!("{sess}:{}", app.bundle_id.to_ascii_lowercase()));

        let policy = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .evaluate(&app.bundle_id);

        Ok(json!({
            "started": true,
            "app": app.name,
            "bundleID": app.bundle_id,
            "pid": app.pid,
            "highRisk": policy.high_risk,
            "warningSubtitle": policy.warning_subtitle,
        }))
    }

    fn handle_app_stop(&self, req: AppStopRequest) -> Result<Value, MacIpcError> {
        let sess = req.session_id.as_deref().unwrap_or(DEFAULT_SESSION_ID);
        if let Some(ref app_q) = req.app {
            let key = match self.resolve_running_app(app_q) {
                Ok(info) => info.bundle_id.to_ascii_lowercase(),
                Err(_) => app_q.trim().to_ascii_lowercase(),
            };
            self.active_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&format!("{sess}:{key}"));
            self.revisions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&key);
            self.intervention
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear_app(&key);
        } else {
            let prefix = format!("{sess}:");
            self.active_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|entry| !entry.starts_with(&prefix));
            self.delivery
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reset_session(sess);
        }

        Ok(json!({ "stopped": true }))
    }

    fn handle_app_modify(&self, req: AppModifyRequest) -> Result<Value, MacIpcError> {
        self.ensure_screen_unlocked()?;
        let app = self.resolve_running_app(&req.app)?;
        self.ensure_app_allowed(&app.bundle_id)?;
        self.intervention
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .check_action_allowed_now(&app.bundle_id, &app.name)?;

        self.backend.modify_app(&app, &req.operation)?;
        Ok(json!({
            "ok": true,
            "app": app.name,
            "bundleID": app.bundle_id,
        }))
    }

    fn handle_get_skyshot(&self, req: AppGetSkyshotRequest) -> Result<Value, MacIpcError> {
        self.ensure_screen_unlocked()?;
        let app = self.resolve_running_app(&req.app)?;
        self.ensure_app_allowed(&app.bundle_id)?;

        // Acknowledge state refresh for post-debounce user intervention tracking
        self.intervention
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .acknowledge_app_state_now(&app.bundle_id);

        let raw_tree = self.backend.capture_ax_tree(&app)?;
        let transformed = self.transformer.transform(raw_tree);

        let mut text_refs = Vec::new();
        transformed.collect_texts(&mut text_refs);
        let observed_hostnames = extract_observed_hostnames(&text_refs);

        let diff = {
            let mut revs = self.revisions.lock().unwrap_or_else(|e| e.into_inner());
            let entry = revs
                .entry(app.bundle_id.to_ascii_lowercase())
                .or_insert_with(UIElementTreeRevision::new);
            entry.update(&app.name, Some(&app.bundle_id), &transformed, req.disable_diff)
        };

        let session_id = req.session_id.as_deref().unwrap_or(DEFAULT_SESSION_ID);
        let app_instructions = self
            .delivery
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_for_session(&self.instructions, session_id, &app.bundle_id);

        let include_screenshot = req.include_screenshot.unwrap_or(true);
        let screenshot: Option<MacScreenshot> = if include_screenshot {
            if let Some(shot) = self.backend.capture_screenshot(&app)? {
                std::fs::create_dir_all(&self.screenshot_dir).map_err(|err| {
                    MacIpcError::new(
                        MacServerErrorCode::ScreenCaptureFailed,
                        format!(
                            "Failed creating screenshot dir '{}': {err}",
                            self.screenshot_dir.display()
                        ),
                    )
                })?;
                let file_path = self
                    .screenshot_dir
                    .join(format!("skyshot-{}.png", Uuid::new_v4()));
                std::fs::write(&file_path, &shot.png_bytes).map_err(|err| {
                    MacIpcError::new(
                        MacServerErrorCode::ScreenCaptureFailed,
                        format!("Failed writing screenshot '{}': {err}", file_path.display()),
                    )
                })?;
                let canonical =
                    std::fs::canonicalize(&file_path).unwrap_or_else(|_| file_path.clone());
                let file_url = Url::from_file_path(&canonical).map_err(|()| {
                    MacIpcError::new(
                        MacServerErrorCode::ScreenCaptureFailed,
                        format!("Failed converting '{}' to file:// URL", canonical.display()),
                    )
                })?;
                Some(MacScreenshot {
                    url: file_url.to_string(),
                    width: Some(shot.width),
                    height: Some(shot.height),
                })
            } else {
                None
            }
        } else {
            None
        };

        let mut payload = serde_json::Map::new();
        payload.insert("app".to_string(), Value::String(app.name));
        payload.insert("bundleID".to_string(), Value::String(app.bundle_id));
        payload.insert("text".to_string(), Value::String(diff.text));
        payload.insert(
            "screenshot".to_string(),
            serde_json::to_value(screenshot).unwrap_or(Value::Null),
        );
        payload.insert(
            "observedHostnames".to_string(),
            json!(observed_hostnames),
        );
        if let Some(instructions) = app_instructions {
            payload.insert(
                "appInstructions".to_string(),
                Value::String(instructions.to_string()),
            );
        }

        Ok(Value::Object(payload))
    }

    fn lookup_element(&self, bundle_id: &str, element_id: &str) -> Result<MacUiElement, MacIpcError> {
        let revs = self.revisions.lock().unwrap_or_else(|e| e.into_inner());
        let rev = revs.get(&bundle_id.to_ascii_lowercase()).ok_or_else(|| {
            MacIpcError::new(
                MacServerErrorCode::ElementNotFound,
                format!(
                    "No accessibility snapshot exists for '{bundle_id}'; call get_app_state first"
                ),
            )
        })?;
        rev.get_element_by_str(element_id).cloned().ok_or_else(|| {
            MacIpcError::new(
                MacServerErrorCode::ElementNotFound,
                format!("Element ID '{element_id}' was not found in '{bundle_id}'"),
            )
        })
    }

    fn resolve_target_point(
        &self,
        bundle_id: &str,
        target: &ActionTarget,
    ) -> Result<(f64, f64), MacIpcError> {
        match target {
            ActionTarget::Coordinate(c) => {
                let [x, y] = c.coordinate;
                if !x.is_finite() || !y.is_finite() {
                    return Err(MacIpcError::new(
                        MacServerErrorCode::InvalidActionParameters,
                        "Action coordinate must be finite",
                    ));
                }
                Ok((x, y))
            }
            ActionTarget::ElementId(el_ref) => {
                let el = self.lookup_element(bundle_id, &el_ref.element_id)?;
                if let Some(frame) = el.frame {
                    Ok(frame.center())
                } else {
                    Ok((0.0, 0.0))
                }
            }
        }
    }

    fn handle_perform_action(&self, req: AppPerformActionRequest) -> Result<Value, MacIpcError> {
        self.ensure_screen_unlocked()?;
        let app = self.resolve_running_app(&req.app)?;
        self.ensure_app_allowed(&app.bundle_id)?;

        // Check 5-second user intervention debounce / post-debounce state-refresh gate
        self.intervention
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .check_action_allowed_now(&app.bundle_id, &app.name)?;

        let action_name = req.action.variant_name();

        match req.action {
            ComputerUseIPCAction::Click(click) => {
                if click.mouse_button > 2 {
                    return Err(MacIpcError::new(
                        MacServerErrorCode::InvalidActionParameters,
                        format!("mouseButton must be 0, 1, or 2, got {}", click.mouse_button),
                    ));
                }
                let (x, y) = self.resolve_target_point(&app.bundle_id, &click.at)?;
                let chord = match click.key.as_deref() {
                    Some(k) if !k.trim().is_empty() => Some(parse_key_chord(k).map_err(|err| {
                        MacIpcError::new(MacServerErrorCode::InvalidKeyChord, err.to_string())
                    })?),
                    _ => None,
                };
                self.backend.perform_click(
                    &app,
                    x,
                    y,
                    click.mouse_button,
                    click.click_count,
                    click.duration,
                    chord.as_ref(),
                )?;
            }
            ComputerUseIPCAction::PerformSecondaryAction(sec) => {
                let el = self.lookup_element(&app.bundle_id, &sec.element_id)?;
                self.backend.perform_ax_action(&app, &el, &sec.action)?;
            }
            ComputerUseIPCAction::SetValue(sv) => {
                let el = self.lookup_element(&app.bundle_id, &sv.element_id)?;
                self.backend.set_ax_value(&app, &el, &sv.value)?;
            }
            ComputerUseIPCAction::SelectText(sel) => {
                let el = self.lookup_element(&app.bundle_id, &sel.element_id)?;
                self.backend.select_ax_text(
                    &app,
                    &el,
                    &sel.text,
                    sel.prefix.as_deref(),
                    sel.suffix.as_deref(),
                    sel.selection,
                )?;
            }
            ComputerUseIPCAction::Scroll(scroll) => {
                if !scroll.pages.is_finite() || scroll.pages <= 0.0 {
                    return Err(MacIpcError::new(
                        MacServerErrorCode::InvalidActionParameters,
                        "scroll.pages must be a finite number > 0",
                    ));
                }
                let (x, y) = self.resolve_target_point(&app.bundle_id, &scroll.at)?;
                self.backend
                    .perform_scroll(&app, x, y, scroll.direction, scroll.pages)?;
            }
            ComputerUseIPCAction::Drag(drag) => {
                if !drag.from[0].is_finite()
                    || !drag.from[1].is_finite()
                    || !drag.to[0].is_finite()
                    || !drag.to[1].is_finite()
                {
                    return Err(MacIpcError::new(
                        MacServerErrorCode::InvalidActionParameters,
                        "drag coordinates must be finite",
                    ));
                }
                self.backend.perform_drag(&app, drag.from, drag.to)?;
            }
            ComputerUseIPCAction::PressKey(pk) => {
                let chord = parse_key_chord(&pk.key).map_err(|err| {
                    MacIpcError::new(MacServerErrorCode::InvalidKeyChord, err.to_string())
                })?;
                self.backend.perform_press_key(&app, &chord, pk.duration)?;
            }
            ComputerUseIPCAction::Type(ty) => {
                self.backend.perform_type_text(&app, &ty.text)?;
            }
            ComputerUseIPCAction::Paste(paste) => {
                self.backend
                    .perform_paste(&app, &paste.text, paste.format)?;
            }
        }

        Ok(json!({
            "ok": true,
            "app": app.name,
            "bundleID": app.bundle_id,
            "action": action_name,
        }))
    }

    fn handle_start_audio_recording(
        &self,
        req: StartAudioRecordingRequest,
    ) -> Result<Value, MacIpcError> {
        let owner = AudioRecordingOwner {
            session_id: req.session_id,
            turn_id: req.turn_id,
            sender_pid: req.sender_pid,
        };
        let started = self
            .audio
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .start_recording(owner, req.max_duration_ms)?;
        serde_json::to_value(started).map_err(|err| {
            MacIpcError::new(
                MacServerErrorCode::UnknownError,
                format!("Failed serializing audio start response: {err}"),
            )
        })
    }

    fn handle_stop_audio_recording(
        &self,
        req: StopAudioRecordingRequest,
    ) -> Result<Value, MacIpcError> {
        let owner = AudioRecordingOwner {
            session_id: req.session_id,
            turn_id: req.turn_id,
            sender_pid: req.sender_pid,
        };
        let samples = self.backend.capture_audio_samples(250)?;
        let result = self
            .audio
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stop_recording(&owner, &samples)?;
        serde_json::to_value(result).map_err(|err| {
            MacIpcError::new(
                MacServerErrorCode::UnknownError,
                format!("Failed serializing audio stop response: {err}"),
            )
        })
    }

    fn handle_codex_turn_ended(&self, req: CodexTurnEndedRequest) -> Result<Value, MacIpcError> {
        let aborted = self
            .audio
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .abort_for_turn(req.session_id.as_deref(), req.turn_id.as_deref());
        Ok(json!({
            "ok": true,
            "abortedAudioRecording": aborted,
        }))
    }
}

fn decode_req<T: DeserializeOwned>(request_type: &str, data: Value) -> Result<T, MacIpcError> {
    serde_json::from_value(data).map_err(|err| {
        MacIpcError::new(
            MacServerErrorCode::CouldNotGetRequestData,
            format!("Invalid payload for {request_type}: {err}"),
        )
        .with_request_type(request_type)
    })
}

impl<B: MacBackend> IpcRequestHandler for SkyMacDaemon<B> {
    fn handle_request<'a>(&'a self, request_type: &'a str, data: Value) -> BoxIpcFuture<'a> {
        Box::pin(async move {
            let result = match request_type {
                REQ_LIST_APPS => {
                    let req: ListAppsRequest = if data.is_null() {
                        ListAppsRequest::default()
                    } else {
                        decode_req(request_type, data)?
                    };
                    self.handle_list_apps(req)
                }
                REQ_APP_POLICY => {
                    let req: AppPolicyRequest = decode_req(request_type, data)?;
                    self.handle_app_policy(req)
                }
                REQ_APP_START => {
                    let req: AppStartRequest = decode_req(request_type, data)?;
                    self.handle_app_start(req)
                }
                REQ_APP_STOP => {
                    let req: AppStopRequest = if data.is_null() {
                        AppStopRequest::default()
                    } else {
                        decode_req(request_type, data)?
                    };
                    self.handle_app_stop(req)
                }
                REQ_APP_MODIFY => {
                    let req: AppModifyRequest = decode_req(request_type, data)?;
                    self.handle_app_modify(req)
                }
                REQ_APP_GET_SKYSHOT => {
                    let req: AppGetSkyshotRequest = decode_req(request_type, data)?;
                    self.handle_get_skyshot(req)
                }
                REQ_APP_PERFORM_ACTION => {
                    let req: AppPerformActionRequest = decode_req(request_type, data)?;
                    self.handle_perform_action(req)
                }
                REQ_START_AUDIO_RECORDING => {
                    let req: StartAudioRecordingRequest = if data.is_null() {
                        StartAudioRecordingRequest::default()
                    } else {
                        decode_req(request_type, data)?
                    };
                    self.handle_start_audio_recording(req)
                }
                REQ_STOP_AUDIO_RECORDING => {
                    let req: StopAudioRecordingRequest = if data.is_null() {
                        StopAudioRecordingRequest::default()
                    } else {
                        decode_req(request_type, data)?
                    };
                    self.handle_stop_audio_recording(req)
                }
                REQ_CODEX_TURN_ENDED => {
                    let req: CodexTurnEndedRequest = if data.is_null() {
                        CodexTurnEndedRequest::default()
                    } else {
                        decode_req(request_type, data)?
                    };
                    self.handle_codex_turn_ended(req)
                }
                other => Err(MacIpcError::new(
                    MacServerErrorCode::CouldNotResolveRequestType,
                    format!("Unknown requestType '{other}'"),
                )),
            };
            result.map_err(|err| {
                if err.request_type.is_none() {
                    err.with_request_type(request_type)
                } else {
                    err
                }
            })
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use tokio::net::UnixStream;
    use tokio::sync::watch;

    use super::*;
    use crate::ipc::{
        IPC_PROTOCOL_VERSION, IpcServer, MAX_FRAME_BYTES, read_frame, write_frame,
    };
    use crate::macos_native::{MockMacBackend, RecordedMockAction};
    use crate::policy::HIGH_RISK_APP_WARNING_SUBTITLE;

    async fn rpc_call(stream: &mut UnixStream, id: u64, method: &str, params: Value) -> Value {
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let bytes = serde_json::to_vec(&req).unwrap();
        write_frame(stream, &bytes, MAX_FRAME_BYTES).await.unwrap();
        let resp_bytes = read_frame(stream, MAX_FRAME_BYTES).await.unwrap();
        serde_json::from_slice(&resp_bytes).unwrap()
    }

    #[tokio::test]
    async fn live_unix_socket_end_to_end_ipc5_protocol_and_all_actions() {
        let tmp = tempfile::tempdir().unwrap();
        let ipc_dir = tmp.path().join("ipc");
        let sock_path = ipc_dir.join("computeruse.sock");

        let backend = Arc::new(MockMacBackend::with_default_apps());
        let daemon = Arc::new(SkyMacDaemon::new(
            Arc::clone(&backend),
            SkyMacDaemonConfig {
                allow_forbidden_targets: false,
                screenshot_dir: tmp.path().join("shots"),
                audio_dir: tmp.path().join("audio"),
            },
        ));

        let server = IpcServer::bind(&sock_path).unwrap();

        // Verify socket hygiene: 0o700 parent dir & 0o600 socket permissions
        let dir_mode = std::fs::metadata(&ipc_dir).unwrap().permissions().mode() & 0o777;
        let sock_mode = std::fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(sock_mode, 0o600);

        // Advisory lock prevents binding a second server on the same socket
        assert!(IpcServer::bind(&sock_path).is_err());

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server_task = tokio::spawn(server.serve(Arc::clone(&daemon), shutdown_rx));

        let mut client = UnixStream::connect(&sock_path).await.unwrap();

        // 1. Ping version mismatch -> -10013
        let bad_ping = rpc_call(
            &mut client,
            1,
            "ping",
            json!({ "clientApiVersion": "CodexComputerUseIPC-4" }),
        )
        .await;
        assert_eq!(bad_ping["error"]["code"], -10013);
        assert_eq!(
            bad_ping["error"]["data"]["errorName"],
            "IncompatibleClientVersion"
        );

        // 2. Valid ping handshake -> {"serverApiVersion": "CodexComputerUseIPC-5"}
        let ok_ping = rpc_call(
            &mut client,
            2,
            "ping",
            json!({ "clientApiVersion": IPC_PROTOCOL_VERSION }),
        )
        .await;
        assert_eq!(
            ok_ping["result"],
            json!({ "serverApiVersion": IPC_PROTOCOL_VERSION })
        );

        // 3. listApps
        let list_resp = rpc_call(
            &mut client,
            3,
            "request",
            json!({ "requestType": REQ_LIST_APPS, "data": {} }),
        )
        .await;
        assert_eq!(list_resp["result"]["apps"].as_array().unwrap().len(), 3);

        // 4. appPolicy (forbidden + high-risk terminal)
        let forbidden_policy = rpc_call(
            &mut client,
            4,
            "request",
            json!({
                "requestType": REQ_APP_POLICY,
                "data": { "bundleID": "com.apple.Passwords" }
            }),
        )
        .await;
        assert_eq!(forbidden_policy["result"]["status"], "forbidden");

        let term_policy = rpc_call(
            &mut client,
            5,
            "request",
            json!({
                "requestType": REQ_APP_POLICY,
                "data": { "bundleID": "com.apple.Terminal" }
            }),
        )
        .await;
        assert_eq!(term_policy["result"]["status"], "allowed");
        assert_eq!(term_policy["result"]["highRisk"], true);
        assert_eq!(
            term_policy["result"]["warningSubtitle"],
            HIGH_RISK_APP_WARNING_SUBTITLE
        );

        // 5. getSkyshot (first call delivers Spotify instructions + screenshot + hostnames)
        let shot1 = rpc_call(
            &mut client,
            6,
            "request",
            json!({
                "requestType": REQ_APP_GET_SKYSHOT,
                "data": { "app": "Spotify", "sessionID": "sess-test" }
            }),
        )
        .await;
        assert_eq!(shot1["result"]["app"], "Spotify");
        assert!(
            shot1["result"]["appInstructions"]
                .as_str()
                .unwrap()
                .contains("Spotify Computer Use")
        );
        assert!(
            shot1["result"]["screenshot"]["url"]
                .as_str()
                .unwrap()
                .starts_with("file://")
        );
        assert!(
            shot1["result"]["observedHostnames"]
                .as_array()
                .unwrap()
                .contains(&json!("open.spotify.com"))
        );

        // Second getSkyshot in same session: no-change message and no duplicate appInstructions
        let shot2 = rpc_call(
            &mut client,
            7,
            "request",
            json!({
                "requestType": REQ_APP_GET_SKYSHOT,
                "data": { "app": "Spotify", "sessionID": "sess-test" }
            }),
        )
        .await;
        assert!(shot2["result"].get("appInstructions").is_none());
        assert!(
            shot2["result"]["text"]
                .as_str()
                .unwrap()
                .starts_with("There has been no change in the accessibility tree for Spotify.")
        );

        // 6. Dispatch all 9 ComputerUseIPCAction variants over live Unix socket!
        let all_actions = vec![
            // 1a. click by elementID (Play button is element 2)
            json!({
                "click": {
                    "at": { "elementID": { "_0": "2" } },
                    "mouseButton": 0,
                    "clickCount": 1
                }
            }),
            // 1b. click by coordinate with modifier key
            json!({
                "click": {
                    "at": { "coordinate": { "_0": [320.0, 240.0] } },
                    "mouseButton": 1,
                    "clickCount": 2,
                    "duration": 0.05,
                    "key": "Super+Shift+a"
                }
            }),
            // 2. performSecondaryAction
            json!({
                "performSecondaryAction": {
                    "elementID": "2",
                    "action": "AXShowMenu"
                }
            }),
            // 3. setValue (Search field is element 3)
            json!({
                "setValue": {
                    "elementID": "3",
                    "value": "Synthwave"
                }
            }),
            // 4. selectText
            json!({
                "selectText": {
                    "elementID": "3",
                    "text": "Beats",
                    "prefix": "Lo-Fi ",
                    "selection": "cursor_after"
                }
            }),
            // 5. scroll
            json!({
                "scroll": {
                    "at": { "coordinate": { "_0": [400.0, 400.0] } },
                    "direction": "down",
                    "pages": 2.0
                }
            }),
            // 6. drag
            json!({
                "drag": {
                    "from": [100.0, 100.0],
                    "to": [250.0, 250.0]
                }
            }),
            // 7. pressKey
            json!({
                "pressKey": {
                    "_0": "Super+Shift+f",
                    "duration": 0.1
                }
            }),
            // 8. type
            json!({
                "type": {
                    "_0": "Daft Punk"
                }
            }),
            // 9. paste
            json!({
                "paste": {
                    "text": "<b>hello</b>",
                    "format": "html"
                }
            }),
        ];

        for (i, action) in all_actions.into_iter().enumerate() {
            let resp = rpc_call(
                &mut client,
                100 + i as u64,
                "request",
                json!({
                    "requestType": REQ_APP_PERFORM_ACTION,
                    "data": {
                        "app": "Spotify",
                        "action": action
                    }
                }),
            )
            .await;
            assert_eq!(
                resp["result"]["ok"], true,
                "action #{i} failed: {resp:#?}"
            );
        }

        let recorded = backend.recorded_actions();
        assert_eq!(recorded.len(), 10);
        assert!(matches!(recorded[0], RecordedMockAction::Click { .. }));
        assert!(matches!(recorded[2], RecordedMockAction::SecondaryAction { .. }));
        assert!(matches!(recorded[3], RecordedMockAction::SetValue { .. }));
        assert!(matches!(recorded[4], RecordedMockAction::SelectText { .. }));
        assert!(matches!(recorded[5], RecordedMockAction::Scroll { .. }));
        assert!(matches!(recorded[6], RecordedMockAction::Drag { .. }));
        assert!(matches!(recorded[7], RecordedMockAction::PressKey { .. }));
        assert!(matches!(recorded[8], RecordedMockAction::TypeText { .. }));
        assert!(matches!(recorded[9], RecordedMockAction::Paste { .. }));

        // 7. User intervention blocks actions with -10016
        daemon.record_user_interaction("com.spotify.client", Instant::now());
        let blocked = rpc_call(
            &mut client,
            200,
            "request",
            json!({
                "requestType": REQ_APP_PERFORM_ACTION,
                "data": {
                    "app": "Spotify",
                    "action": { "type": { "_0": "blocked" } }
                }
            }),
        )
        .await;
        assert_eq!(blocked["error"]["code"], -10016);
        assert_eq!(
            blocked["error"]["message"],
            "The user is still interacting with 'Spotify'. Wait 5 seconds and retry."
        );

        // 8. Start & Stop audio recording -> 24 kHz stereo WAV file:// URL
        let start_audio = rpc_call(
            &mut client,
            201,
            "request",
            json!({
                "requestType": REQ_START_AUDIO_RECORDING,
                "data": {
                    "maxDurationMs": 5000,
                    "sessionID": "sess-audio",
                    "turnID": "turn-1",
                    "senderPID": 999
                }
            }),
        )
        .await;
        assert_eq!(start_audio["result"]["sampleRate"], 24_000);
        assert_eq!(start_audio["result"]["channels"], 2);

        let stop_audio = rpc_call(
            &mut client,
            202,
            "request",
            json!({
                "requestType": REQ_STOP_AUDIO_RECORDING,
                "data": {
                    "sessionID": "sess-audio",
                    "turnID": "turn-1",
                    "senderPID": 999
                }
            }),
        )
        .await;
        let audio_url = stop_audio["result"]["url"].as_str().unwrap();
        let audio_path = stop_audio["result"]["filepath"].as_str().unwrap();
        assert!(audio_url.starts_with("file://"));
        assert!(audio_path.contains("sky-computer-audio-"));
        let wav = std::fs::read(audio_path).unwrap();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 96_000);

        // 9. Clean close
        let close_resp = rpc_call(&mut client, 203, "close", json!({})).await;
        assert_eq!(close_resp["result"]["closed"], true);

        // 10. Oversized frame (> 8 MiB) over live Unix socket returns exact error message
        let mut oversized_client = UnixStream::connect(&sock_path).await.unwrap();
        use tokio::io::AsyncWriteExt;
        oversized_client
            .write_all(&((MAX_FRAME_BYTES + 1) as u32).to_le_bytes())
            .await
            .unwrap();
        oversized_client.flush().await.unwrap();
        let err_frame = read_frame(&mut oversized_client, MAX_FRAME_BYTES)
            .await
            .unwrap();
        let err_json: Value = serde_json::from_slice(&err_frame).unwrap();
        assert_eq!(err_json["error"]["message"], "Frame exceeds maximum size");

        let _ = shutdown_tx.send(true);
        server_task.await.unwrap().unwrap();
    }
}
